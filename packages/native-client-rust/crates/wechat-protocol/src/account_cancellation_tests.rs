//! A request its caller abandons before the first submission.
use super::*;
use crate::transport::{
    AsyncByteStream, Clock, HttpRequest, HttpResponse, HttpTransport, ProtocolTransport,
    StreamTransport, TransportError, TransportFuture,
};
use std::sync::atomic::AtomicUsize;

struct NoStreams;
impl StreamTransport for NoStreams {
    fn connect<'a>(
        &'a self,
        _host: &'a str,
        _port: u16,
        _timeout: Duration,
    ) -> TransportFuture<'a, Result<Box<dyn AsyncByteStream>>> {
        Box::pin(async { Err(TransportError::Disconnected.into()) })
    }
}

struct FixedClock;
impl Clock for FixedClock {
    fn monotonic_ms(&self) -> u64 {
        100
    }
    fn unix_time_ms(&self) -> Result<u64> {
        Ok(1_700_000_000_100)
    }
}

/// Counts the requests handed to transport and fails each one.
#[derive(Default)]
struct CountingHttp(AtomicUsize);
impl HttpTransport for CountingHttp {
    fn send<'a>(&'a self, _request: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        self.0.fetch_add(1, Ordering::AcqRel);
        Box::pin(async { Err(TransportError::Disconnected.into()) })
    }
}

#[tokio::test]
async fn a_request_dropped_before_its_first_submission_sends_nothing() {
    let initial = super::tests::client().export_account_state().unwrap();
    let http = Arc::new(CountingHttp::default());
    let transport = ProtocolTransport::new(Arc::new(NoStreams), http.clone(), Arc::new(FixedClock));
    let client =
        NativeClient::from_account_with_transport(initial, NativeOptions::default(), transport)
            .unwrap();
    // A cached ticket: the request needs no handshake before it submits.
    client.owned_account().unwrap().short_link.put_at_ms(
        "long.weixin.qq.com",
        super::tests::synthetic_short_session(),
        100,
    );
    // Poll the request once: it is admitted and handed to its detached task,
    // which has not run yet on this single-threaded runtime.
    let mut request = Box::pin(client.heartbeat(&[]));
    let pending = std::future::poll_fn(|context| {
        std::task::Poll::Ready(request.as_mut().poll(context).is_pending())
    })
    .await;
    assert!(pending);
    assert_eq!(client.account_status().unwrap().in_flight, 1);
    // The caller gives up before the task reaches its pre-submission check.
    drop(request);
    while client.account_status().unwrap().in_flight != 0 {
        tokio::task::yield_now().await;
    }
    assert_eq!(http.0.load(Ordering::Acquire), 0);
    let status = client.account_status().unwrap();
    assert_eq!(
        (status.lifecycle, status.revision),
        (AccountLifecycle::Active, 0)
    );
    // The same client still submits a later request.
    assert!(client.heartbeat(&[]).await.is_err());
    assert_eq!(http.0.load(Ordering::Acquire), 1);
}
