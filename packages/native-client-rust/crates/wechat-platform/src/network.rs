//! Local interface enumeration and exclusive TCP listener binding.
use std::{
    io,
    net::{Ipv4Addr, SocketAddr, TcpListener},
};

/// Bind a TCP listener exclusively to `addr`.
///
/// On Windows, sets `SO_EXCLUSIVEADDRUSE` before binding so another socket
/// cannot co-bind an overlapping wildcard (`0.0.0.0` / `[::]`) and loopback
/// address on the same port. On Unix, delegates directly to
/// [`std::net::TcpListener::bind`] so Linux and macOS keep existing socket and
/// quick-restart behavior unchanged.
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

    #[repr(C, align(8))]
    struct WsaData([u8; 512]);

    #[repr(C, align(4))]
    struct SockAddrIn {
        sin_family: u16,
        sin_port: u16,
        sin_addr: [u8; 4],
        sin_zero: [u8; 8],
    }

    #[repr(C)]
    struct SockAddrIn6 {
        sin6_family: u16,
        sin6_port: u16,
        sin6_flowinfo: u32,
        sin6_addr: [u8; 16],
        sin6_scope_id: u32,
    }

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
        fn listen(s: Socket, backlog: i32) -> i32;
        fn closesocket(s: Socket) -> i32;
        fn WSAGetLastError() -> i32;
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

    pub(super) fn bind_exclusive(addr: SocketAddr) -> io::Result<TcpListener> {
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
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn bind_tcp_exclusive_rejects_cross_address_conflicts_in_both_orders() {
        fn is_conflict(err: &io::Error) -> bool {
            #[cfg(windows)]
            {
                matches!(err.raw_os_error(), Some(10048 | 10013))
            }
            #[cfg(target_os = "linux")]
            {
                err.kind() == io::ErrorKind::AddrInUse
            }
        }
        fn free_port() -> u16 {
            let probe = bind_tcp_exclusive((Ipv4Addr::UNSPECIFIED, 0).into()).unwrap();
            probe.local_addr().unwrap().port()
        }

        // 1. Raw wildcard -> exclusive loopback
        let p1 = free_port();
        let raw_wild = TcpListener::bind((Ipv4Addr::UNSPECIFIED, p1)).unwrap();
        let err = bind_tcp_exclusive((Ipv4Addr::LOCALHOST, p1).into()).unwrap_err();
        assert!(
            is_conflict(&err),
            "wildcard->loopback unexpected err: {err}"
        );
        drop(raw_wild);

        // 2. Raw loopback -> exclusive wildcard
        let p2 = free_port();
        let raw_loop = TcpListener::bind((Ipv4Addr::LOCALHOST, p2)).unwrap();
        let err = bind_tcp_exclusive((Ipv4Addr::UNSPECIFIED, p2).into()).unwrap_err();
        assert!(
            is_conflict(&err),
            "loopback->wildcard unexpected err: {err}"
        );
        drop(raw_loop);

        // 3. Exclusive wildcard -> raw loopback
        let p3 = free_port();
        let excl_wild = bind_tcp_exclusive((Ipv4Addr::UNSPECIFIED, p3).into()).unwrap();
        let err = TcpListener::bind((Ipv4Addr::LOCALHOST, p3)).unwrap_err();
        assert!(
            is_conflict(&err),
            "excl wildcard->raw loopback unexpected err: {err}"
        );
        drop(excl_wild);

        // 4. Exclusive loopback -> raw wildcard
        let p4 = free_port();
        let excl_loop = bind_tcp_exclusive((Ipv4Addr::LOCALHOST, p4).into()).unwrap();
        let err = TcpListener::bind((Ipv4Addr::UNSPECIFIED, p4)).unwrap_err();
        assert!(
            is_conflict(&err),
            "excl loopback->raw wildcard unexpected err: {err}"
        );
        drop(excl_loop);

        // 5. IPv6 wildcard <-> loopback when the host supports IPv6.
        if let Ok(v6_probe) = bind_tcp_exclusive((Ipv6Addr::UNSPECIFIED, 0).into()) {
            let p6 = v6_probe.local_addr().unwrap().port();
            drop(v6_probe);
            if let Ok(raw_v6_wild) = TcpListener::bind((Ipv6Addr::UNSPECIFIED, p6)) {
                let err = bind_tcp_exclusive((Ipv6Addr::LOCALHOST, p6).into()).unwrap_err();
                assert!(
                    is_conflict(&err),
                    "ipv6 wildcard->loopback unexpected err: {err}"
                );
                drop(raw_v6_wild);
            }
            if let Ok(excl_v6_wild) = bind_tcp_exclusive((Ipv6Addr::UNSPECIFIED, p6).into()) {
                let err = TcpListener::bind((Ipv6Addr::LOCALHOST, p6)).unwrap_err();
                assert!(
                    is_conflict(&err),
                    "ipv6 excl wildcard->raw loopback unexpected err: {err}"
                );
                drop(excl_v6_wild);
            }
        }
    }
}
