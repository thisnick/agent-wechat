//! Keeps this crate's tests off the network. `Core::new` uses the real network
//! client, so a test whose worker, send or download gets further than expected
//! would reach a WeChat server with synthetic credentials. In test builds that
//! client gets the transports below instead, which end the test.
//!
//! They end the whole process: an error or a panic would often stay inside a
//! background task, and the test would pass. A test that needs an answer from
//! the network gives `Core::with_upstream` a stand-in; [`Offline`] is one that
//! refuses every request.
use std::{sync::Arc, time::Duration};
use wechat_protocol::transport::{
    AsyncByteStream, HttpRequest, HttpResponse, HttpTransport, StreamTransport, TransportFuture,
};

/// Refuses every connection. Holds the name of the test that made the client.
struct Refused(String);

impl Refused {
    fn stop(&self, host: &str) -> ! {
        use std::io::Write;
        // Not `eprintln!`: the test harness would hold that text back.
        let _ = writeln!(
            std::io::stderr(),
            "\ntest {} tried to connect to {host}. Tests must not use the network: \
             give `Core::with_upstream` a stand-in such as `Offline`, or stop \
             the work that connects.\n{}",
            self.0,
            std::backtrace::Backtrace::force_capture()
        );
        std::process::exit(101)
    }
}

impl StreamTransport for Refused {
    fn connect<'a>(
        &'a self,
        host: &'a str,
        _port: u16,
        _timeout: Duration,
    ) -> TransportFuture<'a, anyhow::Result<Box<dyn AsyncByteStream>>> {
        Box::pin(async move { self.stop(host) })
    }

    fn connect_tls<'a>(
        &'a self,
        host: &'a str,
        _port: u16,
        _server_name: &'a str,
        _timeout: Duration,
    ) -> TransportFuture<'a, anyhow::Result<Box<dyn AsyncByteStream>>> {
        Box::pin(async move { self.stop(host) })
    }
}

impl HttpTransport for Refused {
    fn send<'a>(
        &'a self,
        request: HttpRequest,
    ) -> TransportFuture<'a, anyhow::Result<HttpResponse>> {
        Box::pin(async move { self.stop(request.url.host_str().unwrap_or("an address")) })
    }
}

/// Stands in for WeChat where a test only needs its requests to fail.
pub(crate) struct Offline;

impl crate::upstream::Upstream for Offline {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
}

/// The transports of a network client that a test made.
pub(crate) fn refused() -> (Arc<dyn StreamTransport>, Arc<dyn HttpTransport>) {
    let thread = std::thread::current();
    let refused = Arc::new(Refused(thread.name().unwrap_or("(unnamed)").to_owned()));
    (refused.clone(), refused)
}

#[cfg(test)]
mod tests {
    use crate::upstream::{NativeUpstream, Upstream};
    use std::process::Command;
    use std::time::Duration;

    const CHILD: &str = "WX_TEST_NETWORK_GUARD";

    /// Runs itself again as the test that connects, from a background task
    /// whose result nobody reads.
    #[test]
    fn a_background_connection_ends_the_test_and_names_it() {
        let name = std::thread::current().name().unwrap().to_owned();
        if let Ok(transport) = std::env::var(CHILD) {
            let upstream = NativeUpstream::new().unwrap();
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.spawn(async move {
                let native = upstream.protocol_transport().unwrap();
                let wait = Duration::from_secs(5);
                let host = "guard.invalid";
                let request = wechat_protocol::transport::HttpRequest {
                    method: wechat_protocol::transport::HttpMethod::Get,
                    url: "http://guard.invalid/".parse().unwrap(),
                    headers: Vec::new(),
                    body: Vec::new(),
                    timeout: wait,
                    max_response_bytes: 1,
                };
                match transport.as_str() {
                    "stream" => drop(native.streams.connect(host, 80, wait).await),
                    "tls" => drop(native.streams.connect_tls(host, 443, host, wait).await),
                    "http" => drop(native.http.send(request).await),
                    _ => drop(upstream.public_media_http().unwrap().send(request).await),
                }
            });
            std::thread::sleep(Duration::from_secs(10));
            return;
        }
        for transport in ["stream", "tls", "http", "media"] {
            let child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &name])
                .env(CHILD, transport)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&child.stderr);
            assert!(!child.status.success(), "{transport}: {text}");
            let expected = format!("test {name} tried to connect to guard.invalid");
            assert!(text.contains(&expected), "{transport}: {text}");
        }
    }
}
