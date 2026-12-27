//! `wx serve` started with a low open-file limit, as macOS gives apps and what
//! they start, still answers once more connections are open than that limit.
#![cfg(unix)]

use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// The soft limit the daemon starts with. It needs fewer files than this to
/// start, and the test opens more connections than this.
const LIMIT: usize = 64;
const CONNECTIONS: usize = 100;

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn health(address: SocketAddr, timeout: Duration) -> std::io::Result<String> {
    let mut stream = TcpStream::connect_timeout(&address, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    Ok(response)
}

#[test]
fn serve_answers_with_more_open_connections_than_its_inherited_limit() {
    let root = wechat_platform::private_tempdir("wx-open-files-").unwrap();
    let token = root.path().join("token");
    std::fs::write(&token, "a".repeat(64)).unwrap();
    let address = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap();
    let mut daemon = Daemon(
        Command::new("/bin/sh")
            .args(["-c", r#"ulimit -S -n "$1" && shift && exec "$@""#, "sh"])
            .arg(LIMIT.to_string())
            .arg(env!("CARGO_BIN_EXE_wx"))
            .arg("--data-dir")
            .arg(root.path().join("hub"))
            .args(["serve", "--listen", &address.to_string(), "--token-stdin"])
            .env_remove("AGENT_WECHAT_TOKEN")
            .env_remove("AGENT_WECHAT_TOKEN_FILE")
            .env_remove("AGENT_WECHAT_SERVER_CONFIG")
            .env_remove("AGENT_WECHAT_DATA_DIR")
            .env_remove("AGENT_WECHAT_COMPUTER_NAME")
            .stdin(Stdio::from(std::fs::File::open(&token).unwrap()))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while !health(address, Duration::from_secs(5)).is_ok_and(|r| r.starts_with("HTTP/1.1 200")) {
        assert!(
            daemon.0.try_wait().unwrap().is_none(),
            "the daemon stopped while starting"
        );
        assert!(Instant::now() < deadline, "the daemon did not start");
        std::thread::sleep(Duration::from_millis(100));
    }

    let open: Vec<TcpStream> = (0..CONNECTIONS)
        .map(|_| TcpStream::connect(address).unwrap())
        .collect();
    // Without room for another descriptor the daemon leaves this request
    // waiting on Linux and closes it unanswered on macOS.
    let response = health(address, Duration::from_secs(10))
        .expect("the daemon did not answer /health with many connections open");
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    drop(open);
}
