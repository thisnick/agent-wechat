//! Local interface enumeration and exclusive TCP listener binding.
use std::{
    io,
    net::{Ipv4Addr, SocketAddr, TcpListener},
};

/// Bind a TCP listener exclusively to `addr`.
///
/// On Windows, sets `SO_EXCLUSIVEADDRUSE` before binding and checks the system
/// IPv4/IPv6 TCP listener tables before calling `listen` so an existing
/// wildcard (`0.0.0.0` or `[::]`) listener on the same port is also rejected
/// without blocking unrelated single-address listeners on other interfaces.
/// Because Windows `GetTcp6Table` does not expose `IPV6_V6ONLY`, an IPv4 bind
/// rejects any existing `[::]` listener on that port. When `addr` is a specific
/// IP (such as `127.0.0.1`), Winsock still allows another non-exclusive socket
/// owned by the same user to bind the wildcard address on the same port for
/// other interfaces, while continuing to route connections to `addr` strictly
/// to this listener.
/// On Unix, delegates directly to [`std::net::TcpListener::bind`] so Linux and
/// macOS keep existing socket and quick-restart behavior unchanged.
pub fn bind_tcp_exclusive(addr: SocketAddr) -> io::Result<TcpListener> {
    #[cfg(unix)]
    {
        TcpListener::bind(addr)
    }
    #[cfg(windows)]
    {
        bind_tcp_exclusive_windows(addr)
    }
}

/// Return whether a TCP bind error means the port is already in use or (on
/// Windows) blocked by an exclusive bind or system port reservation.
///
/// Matches [`io::ErrorKind::AddrInUse`] on every platform. On Windows, also
/// matches `WSAEACCES` (`10013` / [`io::ErrorKind::PermissionDenied`]), which
/// Winsock reports both when another socket holds the port with
/// `SO_EXCLUSIVEADDRUSE` and when Windows excludes or reserves the port range.
pub fn is_port_unavailable(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::AddrInUse
        || (cfg!(windows)
            && (error.kind() == io::ErrorKind::PermissionDenied
                || error.raw_os_error() == Some(10013)))
}

pub fn local_ipv4_addresses() -> io::Result<Vec<Ipv4Addr>> {
    let mut addresses = interfaces()?;
    addresses.retain(|ip| usable(*ip));
    addresses.sort_unstable();
    addresses.dedup();
    if addresses.len() > 64 {
        return Err(io::Error::other("Too many local IPv4 addresses"));
    }
    Ok(addresses)
}

fn usable(ip: Ipv4Addr) -> bool {
    !ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_multicast()
        && !ip.is_broadcast()
        && ip.octets()[0] != 0
}

#[cfg(unix)]
fn interfaces() -> io::Result<Vec<Ipv4Addr>> {
    struct Addresses(*mut libc::ifaddrs);
    impl Drop for Addresses {
        fn drop(&mut self) {
            unsafe { libc::freeifaddrs(self.0) };
        }
    }
    let mut head = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let guard = Addresses(head);
    let mut cursor = guard.0;
    let mut out = Vec::new();
    let mut count = 0;
    while !cursor.is_null() {
        count += 1;
        if count > 4096 {
            return Err(io::Error::other("Too many local interfaces"));
        }
        // getifaddrs owns this linked list and all sockaddr storage until free.
        let entry = unsafe { &*cursor };
        if entry.ifa_flags & libc::IFF_UP as u32 != 0
            && entry.ifa_flags & libc::IFF_LOOPBACK as u32 == 0
            && !entry.ifa_addr.is_null()
            && unsafe { (*entry.ifa_addr).sa_family as i32 } == libc::AF_INET
        {
            let address = unsafe { &*entry.ifa_addr.cast::<libc::sockaddr_in>() };
            out.push(Ipv4Addr::from(address.sin_addr.s_addr.to_ne_bytes()));
        }
        cursor = entry.ifa_next;
    }
    Ok(out)
}

#[cfg(windows)]
fn interfaces() -> io::Result<Vec<Ipv4Addr>> {
    use std::{
        ffi::c_void,
        mem::{offset_of, size_of},
        net::UdpSocket,
        os::windows::io::AsRawSocket,
    };
    #[repr(C)]
    struct SocketAddress {
        address: *const u8,
        length: i32,
    }
    #[repr(C)]
    struct AddressList {
        count: i32,
        first: SocketAddress,
    }
    #[link(name = "ws2_32")]
    extern "system" {
        fn WSAIoctl(
            socket: usize,
            code: u32,
            input: *const c_void,
            input_len: u32,
            output: *mut c_void,
            output_len: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
            completion: *mut c_void,
        ) -> i32;
        fn WSAGetLastError() -> i32;
    }
    // SIO_ADDRESS_LIST_QUERY on an IPv4 socket returns local bindings only.
    // std initializes Winsock; no UDP packet is sent and no peer is connected.
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    let mut storage = vec![0usize; 65536 / size_of::<usize>()];
    let mut returned = 0;
    if unsafe {
        WSAIoctl(
            socket.as_raw_socket() as usize,
            0x48000016,
            std::ptr::null(),
            0,
            storage.as_mut_ptr().cast(),
            65536,
            &mut returned,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } != 0
    {
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }
    let base = storage.as_ptr() as usize;
    let end = base + returned as usize;
    let offset = offset_of!(AddressList, first);
    if returned as usize > 65536 || (returned as usize) < offset {
        return Err(io::Error::other("Invalid local address list"));
    }
    let count = unsafe { *storage.as_ptr().cast::<i32>() };
    if !(0..=4096).contains(&count)
        || offset + count as usize * size_of::<SocketAddress>() > returned as usize
    {
        return Err(io::Error::other("Invalid local address count"));
    }
    let first = unsafe {
        storage
            .as_ptr()
            .cast::<u8>()
            .add(offset)
            .cast::<SocketAddress>()
    };
    let mut out = Vec::new();
    for n in 0..count as usize {
        let entry = unsafe { &*first.add(n) };
        let ptr = entry.address as usize;
        if entry.length < 8 || ptr < base || ptr.checked_add(8).is_none_or(|v| v > end) {
            return Err(io::Error::other("Invalid local address"));
        }
        let bytes = unsafe { std::slice::from_raw_parts(entry.address, 8) };
        if u16::from_ne_bytes([bytes[0], bytes[1]]) == 2 {
            out.push(Ipv4Addr::new(bytes[4], bytes[5], bytes[6], bytes[7]));
        }
    }
    Ok(out)
}

#[cfg(windows)]
mod windows_tcp {
    use std::{
        ffi::c_void,
        io,
        mem::size_of,
        net::{SocketAddr, TcpListener},
        os::windows::io::{FromRawSocket, RawSocket},
        sync::atomic::{AtomicBool, Ordering},
    };

    type Socket = usize;
    const INVALID_SOCKET: Socket = !0;
    const SOCKET_ERROR: i32 = -1;
    const AF_INET: i32 = 2;
    const AF_INET6: i32 = 23;
    const SOCK_STREAM: i32 = 1;
    const IPPROTO_TCP: i32 = 6;
    const SOL_SOCKET: i32 = 0xffff;
    const SO_EXCLUSIVEADDRUSE: i32 = !0x0004;
    const WSA_FLAG_OVERLAPPED: u32 = 0x01;
    const WSA_FLAG_NO_HANDLE_INHERIT: u32 = 0x80;
    const SOMAXCONN: i32 = 0x7fff_ffff;
    const WSAEADDRINUSE: i32 = 10048;
    const NO_ERROR: u32 = 0;
    const ERROR_NOT_SUPPORTED: u32 = 50;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const ERROR_NO_DATA: u32 = 232;
    const MIB_TCP_STATE_LISTEN: u32 = 2;
    const MAX_TCP_TABLE_BYTES: usize = 64 * 1024 * 1024;
    #[cfg(test)]
    const IPPROTO_IPV6: i32 = 41;
    #[cfg(test)]
    const IPV6_V6ONLY: i32 = 27;

    #[allow(dead_code)]
    #[repr(C, align(8))]
    struct WsaData([u8; 512]);

    #[allow(dead_code)]
    #[repr(C, align(4))]
    struct SockAddrIn {
        sin_family: u16,
        sin_port: u16,
        sin_addr: [u8; 4],
        sin_zero: [u8; 8],
    }

    #[allow(dead_code)]
    #[repr(C)]
    struct SockAddrIn6 {
        sin6_family: u16,
        sin6_port: u16,
        sin6_flowinfo: u32,
        sin6_addr: [u8; 16],
        sin6_scope_id: u32,
    }

    #[allow(dead_code)]
    #[repr(C)]
    struct MibTcpRow {
        dw_state: u32,
        dw_local_addr: u32,
        dw_local_port: u32,
        dw_remote_addr: u32,
        dw_remote_port: u32,
    }

    #[allow(dead_code)]
    #[repr(C)]
    struct MibTcp6Row {
        state: u32,
        local_addr: [u8; 16],
        dw_local_scope_id: u32,
        dw_local_port: u32,
        remote_addr: [u8; 16],
        dw_remote_scope_id: u32,
        dw_remote_port: u32,
    }

    const _: () = assert!(size_of::<MibTcpRow>() == 20);
    const _: () = assert!(size_of::<MibTcp6Row>() == 52);

    #[link(name = "ws2_32")]
    extern "system" {
        fn WSAStartup(version_requested: u16, wsa_data: *mut c_void) -> i32;
        fn WSASocketW(
            af: i32,
            socket_type: i32,
            protocol: i32,
            protocol_info: *mut c_void,
            group: u32,
            flags: u32,
        ) -> Socket;
        fn setsockopt(s: Socket, level: i32, optname: i32, optval: *const u8, optlen: i32) -> i32;
        fn bind(s: Socket, name: *const c_void, namelen: i32) -> i32;
        fn getsockname(s: Socket, name: *mut c_void, namelen: *mut i32) -> i32;
        fn listen(s: Socket, backlog: i32) -> i32;
        fn closesocket(s: Socket) -> i32;
        fn WSAGetLastError() -> i32;
    }

    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetTcpTable(table: *mut c_void, size: *mut u32, order: i32) -> u32;
        fn GetTcp6Table(table: *mut c_void, size: *mut u32, order: i32) -> u32;
    }

    struct OwnedSocket(Socket);
    impl OwnedSocket {
        fn into_raw(mut self) -> Socket {
            let raw = self.0;
            self.0 = INVALID_SOCKET;
            raw
        }
    }
    impl Drop for OwnedSocket {
        fn drop(&mut self) {
            if self.0 != INVALID_SOCKET {
                unsafe {
                    closesocket(self.0);
                }
            }
        }
    }

    fn ensure_winsock_ready() -> io::Result<()> {
        static WINSOCK_READY: AtomicBool = AtomicBool::new(false);
        if !WINSOCK_READY.load(Ordering::Acquire) {
            let mut data = WsaData([0; 512]);
            let rc = unsafe { WSAStartup(0x0202, (&mut data as *mut WsaData).cast()) };
            if rc != 0 {
                return Err(io::Error::from_raw_os_error(rc));
            }
            WINSOCK_READY.store(true, Ordering::Release);
        }
        Ok(())
    }

    fn bind_raw_addr(socket: Socket, addr: SocketAddr) -> io::Result<()> {
        let bind_rc = match addr {
            SocketAddr::V4(v4) => {
                let raw_addr = SockAddrIn {
                    sin_family: AF_INET as u16,
                    sin_port: v4.port().to_be(),
                    sin_addr: v4.ip().octets(),
                    sin_zero: [0; 8],
                };
                unsafe {
                    bind(
                        socket,
                        (&raw_addr as *const SockAddrIn).cast(),
                        size_of::<SockAddrIn>() as i32,
                    )
                }
            }
            SocketAddr::V6(v6) => {
                let raw_addr = SockAddrIn6 {
                    sin6_family: AF_INET6 as u16,
                    sin6_port: v6.port().to_be(),
                    sin6_flowinfo: v6.flowinfo(),
                    sin6_addr: v6.ip().octets(),
                    sin6_scope_id: v6.scope_id(),
                };
                unsafe {
                    bind(
                        socket,
                        (&raw_addr as *const SockAddrIn6).cast(),
                        size_of::<SockAddrIn6>() as i32,
                    )
                }
            }
        };
        if bind_rc == SOCKET_ERROR {
            return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
        }
        Ok(())
    }

    fn read_tcp_table(
        query: unsafe extern "system" fn(*mut c_void, *mut u32, i32) -> u32,
        allow_not_supported: bool,
    ) -> io::Result<Vec<u32>> {
        let mut size: u32 = 0;
        let first = unsafe { query(std::ptr::null_mut(), &mut size, 0) };
        match first {
            NO_ERROR | ERROR_NO_DATA => return Ok(Vec::new()),
            ERROR_NOT_SUPPORTED if allow_not_supported => return Ok(Vec::new()),
            ERROR_INSUFFICIENT_BUFFER => {}
            code => return Err(io::Error::from_raw_os_error(code as i32)),
        }
        for _ in 0..4 {
            let required = size as usize;
            if required == 0 || required > MAX_TCP_TABLE_BYTES {
                return Err(io::Error::other("unexpected Windows TCP table size"));
            }
            // Add headroom so new connections opened between size query and
            // table read do not trigger avoidable retries on a busy host.
            let alloc_bytes = required
                .saturating_add(required / 4)
                .saturating_add(4096)
                .min(MAX_TCP_TABLE_BYTES);
            let mut buffer = vec![0u32; alloc_bytes.div_ceil(size_of::<u32>())];
            let mut capacity = (buffer.len() * size_of::<u32>()) as u32;
            let rc = unsafe { query(buffer.as_mut_ptr().cast(), &mut capacity, 0) };
            match rc {
                NO_ERROR => return Ok(buffer),
                ERROR_NO_DATA => return Ok(Vec::new()),
                ERROR_NOT_SUPPORTED if allow_not_supported => return Ok(Vec::new()),
                ERROR_INSUFFICIENT_BUFFER => {
                    size = capacity;
                }
                code => return Err(io::Error::from_raw_os_error(code as i32)),
            }
        }
        Err(io::Error::other(
            "Windows TCP table kept growing during listener check",
        ))
    }

    fn has_ipv4_wildcard_listener(port: u16) -> io::Result<bool> {
        let buffer = read_tcp_table(GetTcpTable, false)?;
        let Some(&count) = buffer.first() else {
            return Ok(false);
        };
        let count = count as usize;
        let byte_len = buffer.len() * size_of::<u32>();
        let needed = size_of::<u32>()
            .checked_add(
                count
                    .checked_mul(size_of::<MibTcpRow>())
                    .ok_or_else(|| io::Error::other("Windows IPv4 TCP table row count overflow"))?,
            )
            .ok_or_else(|| io::Error::other("Windows IPv4 TCP table size overflow"))?;
        if needed > byte_len {
            return Err(io::Error::other("truncated Windows IPv4 TCP table"));
        }
        let rows = unsafe {
            let base = buffer.as_ptr().add(1).cast::<MibTcpRow>();
            std::slice::from_raw_parts(base, count)
        };
        Ok(rows.iter().any(|row| {
            row.dw_state == MIB_TCP_STATE_LISTEN
                && row.dw_local_addr == 0
                && u16::from_be(row.dw_local_port as u16) == port
        }))
    }

    fn has_ipv6_wildcard_listener(port: u16) -> io::Result<bool> {
        let buffer = read_tcp_table(GetTcp6Table, true)?;
        let Some(&count) = buffer.first() else {
            return Ok(false);
        };
        let count = count as usize;
        let byte_len = buffer.len() * size_of::<u32>();
        let needed = size_of::<u32>()
            .checked_add(
                count
                    .checked_mul(size_of::<MibTcp6Row>())
                    .ok_or_else(|| io::Error::other("Windows IPv6 TCP table row count overflow"))?,
            )
            .ok_or_else(|| io::Error::other("Windows IPv6 TCP table size overflow"))?;
        if needed > byte_len {
            return Err(io::Error::other("truncated Windows IPv6 TCP table"));
        }
        let rows = unsafe {
            let base = buffer.as_ptr().add(1).cast::<MibTcp6Row>();
            std::slice::from_raw_parts(base, count)
        };
        Ok(rows.iter().any(|row| {
            row.state == MIB_TCP_STATE_LISTEN
                && row.local_addr == [0u8; 16]
                && u16::from_be(row.dw_local_port as u16) == port
        }))
    }

    fn has_conflicting_wildcard_listener(bound_addr: SocketAddr) -> io::Result<bool> {
        let port = bound_addr.port();
        match bound_addr {
            SocketAddr::V4(v4) => {
                // On Windows (same user account), SO_EXCLUSIVEADDRUSE on a specific
                // address still permits binding over an existing non-exclusive
                // 0.0.0.0:P listener, and IPv4 binds can also overlap a dual-stack
                // [::]:P listener. Querying the system TCP tables rejects those
                // wildcard listeners without blocking unrelated single-IP listeners.
                Ok(
                    (!v4.ip().is_unspecified() && has_ipv4_wildcard_listener(port)?)
                        || has_ipv6_wildcard_listener(port)?,
                )
            }
            SocketAddr::V6(v6) => {
                Ok(!v6.ip().is_unspecified() && has_ipv6_wildcard_listener(port)?)
            }
        }
    }

    fn bound_socket_addr(socket: Socket, requested: SocketAddr) -> io::Result<SocketAddr> {
        if requested.port() != 0 {
            return Ok(requested);
        }
        match requested {
            SocketAddr::V4(v4) => {
                let mut raw = SockAddrIn {
                    sin_family: 0,
                    sin_port: 0,
                    sin_addr: [0; 4],
                    sin_zero: [0; 8],
                };
                let mut len = size_of::<SockAddrIn>() as i32;
                if unsafe { getsockname(socket, (&mut raw as *mut SockAddrIn).cast(), &mut len) }
                    == SOCKET_ERROR
                {
                    return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
                }
                Ok(SocketAddr::V4(std::net::SocketAddrV4::new(
                    *v4.ip(),
                    u16::from_be(raw.sin_port),
                )))
            }
            SocketAddr::V6(v6) => {
                let mut raw = SockAddrIn6 {
                    sin6_family: 0,
                    sin6_port: 0,
                    sin6_flowinfo: 0,
                    sin6_addr: [0; 16],
                    sin6_scope_id: 0,
                };
                let mut len = size_of::<SockAddrIn6>() as i32;
                if unsafe { getsockname(socket, (&mut raw as *mut SockAddrIn6).cast(), &mut len) }
                    == SOCKET_ERROR
                {
                    return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
                }
                Ok(SocketAddr::V6(std::net::SocketAddrV6::new(
                    *v6.ip(),
                    u16::from_be(raw.sin6_port),
                    v6.flowinfo(),
                    v6.scope_id(),
                )))
            }
        }
    }

    fn bind_exclusive_unbound_listen(addr: SocketAddr) -> io::Result<(OwnedSocket, SocketAddr)> {
        ensure_winsock_ready()?;
        let family = match addr {
            SocketAddr::V4(_) => AF_INET,
            SocketAddr::V6(_) => AF_INET6,
        };
        let raw = unsafe {
            WSASocketW(
                family,
                SOCK_STREAM,
                IPPROTO_TCP,
                std::ptr::null_mut(),
                0,
                WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT,
            )
        };
        if raw == INVALID_SOCKET {
            return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
        }
        let socket = OwnedSocket(raw);

        let exclusive: i32 = 1;
        if unsafe {
            setsockopt(
                socket.0,
                SOL_SOCKET,
                SO_EXCLUSIVEADDRUSE,
                (&exclusive as *const i32).cast(),
                size_of::<i32>() as i32,
            )
        } == SOCKET_ERROR
        {
            return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
        }

        bind_raw_addr(socket.0, addr)?;
        let bound_addr = bound_socket_addr(socket.0, addr)?;
        Ok((socket, bound_addr))
    }

    pub(super) fn bind_exclusive(addr: SocketAddr) -> io::Result<TcpListener> {
        let max_attempts = if addr.port() == 0 { 4 } else { 1 };
        let mut collided = Vec::new();
        for _ in 0..max_attempts {
            // Check the TCP listener tables after bind() (holding
            // SO_EXCLUSIVEADDRUSE against races) and before listen() so a
            // rejected probe never accepts or resets incoming SYNs for an
            // existing 0.0.0.0:P listener.
            let (socket, bound_addr) = bind_exclusive_unbound_listen(addr)?;
            if !has_conflicting_wildcard_listener(bound_addr)? {
                if unsafe { listen(socket.0, SOMAXCONN) } == SOCKET_ERROR {
                    return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
                }
                return Ok(unsafe { TcpListener::from_raw_socket(socket.into_raw() as RawSocket) });
            }
            // For ephemeral port 0, keep collided bound (non-listening) sockets
            // open while retrying so Winsock picks a distinct port.
            collided.push(socket);
        }
        drop(collided);
        Err(io::Error::from_raw_os_error(WSAEADDRINUSE))
    }

    #[cfg(test)]
    pub(super) fn bind_dual_stack_ipv6_wildcard(port: u16) -> io::Result<TcpListener> {
        ensure_winsock_ready()?;
        let raw = unsafe {
            WSASocketW(
                AF_INET6,
                SOCK_STREAM,
                IPPROTO_TCP,
                std::ptr::null_mut(),
                0,
                WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT,
            )
        };
        if raw == INVALID_SOCKET {
            return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
        }
        let socket = OwnedSocket(raw);
        let v6_only: i32 = 0;
        if unsafe {
            setsockopt(
                socket.0,
                IPPROTO_IPV6,
                IPV6_V6ONLY,
                (&v6_only as *const i32).cast(),
                size_of::<i32>() as i32,
            )
        } == SOCKET_ERROR
        {
            return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
        }
        bind_raw_addr(socket.0, (std::net::Ipv6Addr::UNSPECIFIED, port).into())?;
        if unsafe { listen(socket.0, SOMAXCONN) } == SOCKET_ERROR {
            return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
        }
        Ok(unsafe { TcpListener::from_raw_socket(socket.into_raw() as RawSocket) })
    }
}

#[cfg(windows)]
fn bind_tcp_exclusive_windows(addr: SocketAddr) -> io::Result<TcpListener> {
    windows_tcp::bind_exclusive(addr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::{Ipv6Addr, TcpStream},
    };
    #[test]
    fn advertised_addresses_are_unicast_interface_addresses() {
        for ip in [
            "0.0.0.0",
            "0.1.2.3",
            "127.0.0.1",
            "224.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!usable(ip.parse().unwrap()));
        }
        for ip in [
            "192.168.1.2",
            "10.0.0.2",
            "172.20.0.2",
            "100.64.0.2",
            "169.254.1.2",
        ] {
            assert!(usable(ip.parse().unwrap()));
        }
    }
    #[test]
    fn enumeration_is_bounded_sorted_and_filtered() {
        let addresses = local_ipv4_addresses().unwrap();
        assert!(addresses.len() <= 64);
        assert!(addresses.iter().all(|ip| usable(*ip)));
        assert!(addresses.windows(2).all(|w| w[0] < w[1]));
    }
    #[test]
    fn bind_tcp_exclusive_allows_traffic_and_immediate_rebind() {
        let listener = bind_tcp_exclusive((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream.write_all(b"ping").unwrap();
            let mut reply = [0u8; 4];
            stream.read_exact(&mut reply).unwrap();
            assert_eq!(&reply, b"pong");
        });
        let (mut accepted, _) = listener.accept().unwrap();
        let mut req = [0u8; 4];
        accepted.read_exact(&mut req).unwrap();
        assert_eq!(&req, b"ping");
        accepted.write_all(b"pong").unwrap();
        // Close the server side first so accepted socket transitions through TIME_WAIT.
        drop(accepted);
        client.join().unwrap();
        drop(listener);

        let rebound = bind_tcp_exclusive(addr).unwrap();
        assert_eq!(rebound.local_addr().unwrap(), addr);
        drop(rebound);

        // Also cover IPv6 loopback when supported by the host.
        if let Ok(probe) = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)) {
            let v6_addr = probe.local_addr().unwrap();
            drop(probe);
            let v6 = bind_tcp_exclusive(v6_addr).unwrap();
            assert_eq!(v6.local_addr().unwrap(), v6_addr);
        }
    }
    #[test]
    fn is_port_unavailable_matches_addr_in_use_and_windows_wsa_acces() {
        let addr_in_use = io::Error::from(io::ErrorKind::AddrInUse);
        assert!(is_port_unavailable(&addr_in_use));

        let addr_not_avail = io::Error::from(io::ErrorKind::AddrNotAvailable);
        assert!(!is_port_unavailable(&addr_not_avail));

        let perm_denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert_eq!(is_port_unavailable(&perm_denied), cfg!(windows));

        let wsa_acces = io::Error::from_raw_os_error(10013);
        assert_eq!(is_port_unavailable(&wsa_acces), cfg!(windows));
    }
    #[cfg(any(windows, target_os = "linux"))]
    fn free_exclusive_port() -> u16 {
        let probe = bind_tcp_exclusive((Ipv4Addr::UNSPECIFIED, 0).into()).unwrap();
        probe.local_addr().unwrap().port()
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn bind_tcp_exclusive_rejects_loopback_when_raw_wildcard_is_bound() {
        let port = free_exclusive_port();
        let raw_wild = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).unwrap();
        let err = bind_tcp_exclusive((Ipv4Addr::LOCALHOST, port).into()).unwrap_err();
        assert!(
            is_port_unavailable(&err),
            "wildcard->loopback unexpected err: {err}"
        );
        drop(raw_wild);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn bind_tcp_exclusive_rejects_wildcard_when_raw_loopback_is_bound() {
        let port = free_exclusive_port();
        let raw_loop = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
        let err = bind_tcp_exclusive((Ipv4Addr::UNSPECIFIED, port).into()).unwrap_err();
        assert!(
            is_port_unavailable(&err),
            "loopback->wildcard unexpected err: {err}"
        );
        drop(raw_loop);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn bind_tcp_exclusive_wildcard_blocks_later_raw_loopback() {
        let port = free_exclusive_port();
        let excl_wild = bind_tcp_exclusive((Ipv4Addr::UNSPECIFIED, port).into()).unwrap();
        let err = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap_err();
        assert!(
            is_port_unavailable(&err),
            "excl wildcard->raw loopback unexpected err: {err}"
        );
        drop(excl_wild);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn bind_tcp_exclusive_loopback_keeps_loopback_traffic_if_later_wildcard_binds() {
        use std::{
            io::{Read, Write},
            net::TcpStream,
            sync::{
                atomic::{AtomicBool, AtomicUsize, Ordering},
                Arc,
            },
            thread,
            time::Duration,
        };

        let port = free_exclusive_port();
        let excl_loop = bind_tcp_exclusive((Ipv4Addr::LOCALHOST, port).into()).unwrap();

        // Another bind to the exact same loopback address, or an exclusive
        // wildcard bind on the same port, must always be rejected.
        let same_loop_err = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap_err();
        assert!(
            is_port_unavailable(&same_loop_err),
            "excl loopback->raw loopback unexpected err: {same_loop_err}"
        );
        let excl_wild_err = bind_tcp_exclusive((Ipv4Addr::UNSPECIFIED, port).into()).unwrap_err();
        assert!(
            is_port_unavailable(&excl_wild_err),
            "excl loopback->excl wildcard unexpected err: {excl_wild_err}"
        );

        match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)) {
            Err(err) => {
                assert!(
                    is_port_unavailable(&err),
                    "excl loopback->raw wildcard unexpected err: {err}"
                );
            }
            Ok(later_wild) => {
                // Per Microsoft's SO_EXCLUSIVEADDRUSE table, Winsock allows a
                // same-user non-exclusive wildcard bind after an exclusive
                // specific-IP bind for other interfaces, while routing every
                // connection to 127.0.0.1:P strictly to our exclusive listener.
                if !cfg!(windows) {
                    panic!(
                        "later wildcard bind over exclusive loopback unexpectedly succeeded outside Windows"
                    );
                }
                excl_loop.set_nonblocking(true).unwrap();
                later_wild.set_nonblocking(true).unwrap();
                let stop = Arc::new(AtomicBool::new(false));
                let ours_hits = Arc::new(AtomicUsize::new(0));
                let wild_hits = Arc::new(AtomicUsize::new(0));

                let serve = |listener: TcpListener,
                             tag: &'static [u8],
                             hits: Arc<AtomicUsize>,
                             stop: Arc<AtomicBool>| {
                    thread::spawn(move || {
                        while !stop.load(Ordering::Acquire) {
                            match listener.accept() {
                                Ok((mut stream, _)) => {
                                    hits.fetch_add(1, Ordering::AcqRel);
                                    let _ = stream.write_all(tag);
                                }
                                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                                    thread::sleep(Duration::from_millis(2));
                                }
                                Err(_) => break,
                            }
                        }
                    })
                };

                let ours_thread = serve(
                    excl_loop,
                    b"ours",
                    Arc::clone(&ours_hits),
                    Arc::clone(&stop),
                );
                let wild_thread = serve(
                    later_wild,
                    b"wild",
                    Arc::clone(&wild_hits),
                    Arc::clone(&stop),
                );

                const CONNECTIONS: usize = 32;
                for i in 0..CONNECTIONS {
                    let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                        .unwrap_or_else(|err| {
                            panic!("connection {i} to 127.0.0.1:{port} failed: {err}")
                        });
                    client
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let mut reply = [0u8; 4];
                    client
                        .read_exact(&mut reply)
                        .unwrap_or_else(|err| panic!("connection {i} read failed: {err}"));
                    assert_eq!(
                        &reply, b"ours",
                        "connection {i} to 127.0.0.1:{port} reached later wildcard listener"
                    );
                }

                stop.store(true, Ordering::Release);
                ours_thread.join().unwrap();
                wild_thread.join().unwrap();
                assert_eq!(ours_hits.load(Ordering::Acquire), CONNECTIONS);
                assert_eq!(wild_hits.load(Ordering::Acquire), 0);
            }
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn bind_tcp_exclusive_allows_distinct_specific_loopback_address() {
        let port = free_exclusive_port();
        let Ok(other_specific) = TcpListener::bind((Ipv4Addr::new(127, 0, 0, 2), port)) else {
            return;
        };
        let local = bind_tcp_exclusive((Ipv4Addr::LOCALHOST, port).into()).unwrap_or_else(|err| {
            panic!(
                "unrelated specific address 127.0.0.2:{port} must not block \
                 127.0.0.1:{port}: {err}"
            )
        });
        assert_eq!(
            local.local_addr().unwrap(),
            (Ipv4Addr::LOCALHOST, port).into()
        );
        drop(local);
        drop(other_specific);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn bind_tcp_exclusive_rejects_ipv6_wildcard_and_dual_stack_conflicts() {
        let Ok(v6_probe) = bind_tcp_exclusive((Ipv6Addr::UNSPECIFIED, 0).into()) else {
            return;
        };
        let p6 = v6_probe.local_addr().unwrap().port();
        drop(v6_probe);

        let mut failures = Vec::new();
        if let Ok(raw_v6_wild) = TcpListener::bind((Ipv6Addr::UNSPECIFIED, p6)) {
            match bind_tcp_exclusive((Ipv6Addr::LOCALHOST, p6).into()) {
                Ok(sock) => failures.push(format!(
                    "raw [::]:{p6} -> excl [::1]:{p6} unexpectedly succeeded ({:?})",
                    sock.local_addr()
                )),
                Err(err) if !is_port_unavailable(&err) => failures.push(format!(
                    "raw [::]:{p6} -> excl [::1]:{p6} unexpected err: {err}"
                )),
                Err(_) => {}
            }
            drop(raw_v6_wild);
        }

        if let Ok(excl_v6_wild) = bind_tcp_exclusive((Ipv6Addr::UNSPECIFIED, p6).into()) {
            match TcpListener::bind((Ipv6Addr::LOCALHOST, p6)) {
                Ok(sock) => failures.push(format!(
                    "excl [::]:{p6} -> raw [::1]:{p6} unexpectedly succeeded ({:?})",
                    sock.local_addr()
                )),
                Err(err) if !is_port_unavailable(&err) => failures.push(format!(
                    "excl [::]:{p6} -> raw [::1]:{p6} unexpected err: {err}"
                )),
                Err(_) => {}
            }
            drop(excl_v6_wild);
        }

        #[cfg(windows)]
        let dual_stack = windows_tcp::bind_dual_stack_ipv6_wildcard(0);
        #[cfg(target_os = "linux")]
        let dual_stack = TcpListener::bind((Ipv6Addr::UNSPECIFIED, 0));
        if let Ok(dual) = dual_stack {
            let dp = dual.local_addr().unwrap().port();
            match bind_tcp_exclusive((Ipv4Addr::LOCALHOST, dp).into()) {
                Ok(sock) => failures.push(format!(
                    "dual-stack [::]:{dp} -> excl 127.0.0.1:{dp} unexpectedly succeeded ({:?})",
                    sock.local_addr()
                )),
                Err(err) if !is_port_unavailable(&err) => failures.push(format!(
                    "dual-stack [::]:{dp} -> excl 127.0.0.1:{dp} unexpected err: {err}"
                )),
                Err(_) => {}
            }
            match bind_tcp_exclusive((Ipv4Addr::UNSPECIFIED, dp).into()) {
                Ok(sock) => failures.push(format!(
                    "dual-stack [::]:{dp} -> excl 0.0.0.0:{dp} unexpectedly succeeded ({:?})",
                    sock.local_addr()
                )),
                Err(err) if !is_port_unavailable(&err) => failures.push(format!(
                    "dual-stack [::]:{dp} -> excl 0.0.0.0:{dp} unexpected err: {err}"
                )),
                Err(_) => {}
            }
            drop(dual);
        }

        assert!(
            failures.is_empty(),
            "IPv6 / dual-stack conflict checks failed:\n{}",
            failures.join("\n")
        );
    }
}
