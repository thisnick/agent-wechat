//! Shared Ctrl-C listener kept alive across wait and streaming loops.

use futures_util::FutureExt;
use std::{
    future::Future,
    io,
    pin::Pin,
    task::{Context, Poll},
};

type BoxedCtrlC = Pin<Box<dyn Future<Output = io::Result<()>> + Send>>;

/// A single Ctrl-C listener registered once before a loop and reused across
/// every `select!` in that loop.
///
/// Once Tokio installs its SIGINT handler, SIGINT no longer ends the process;
/// it only wakes listeners that exist when the signal arrives. Creating a fresh
/// `tokio::signal::ctrl_c()` inside each `select!` drops the listener while the
/// loop body runs and loses any SIGINT that lands there.
pub(crate) struct CtrlC {
    state: State,
}

enum State {
    Listening(BoxedCtrlC),
    Triggered,
    Failed,
}

impl CtrlC {
    /// Create one pinned `tokio::signal::ctrl_c()` listener and register it
    /// with one poll so signals arriving while the loop body runs are retained
    /// until the next `select!`.
    ///
    /// Call this after start-up requests that should still end the process at
    /// once on Ctrl-C. A registration error is returned as `Err`, not treated
    /// as Ctrl-C.
    pub(crate) fn register() -> io::Result<Self> {
        Self::from_future(tokio::signal::ctrl_c())
    }

    /// Pin and immediately poll a Ctrl-C-shaped future once to register it.
    pub(crate) fn from_future<F>(future: F) -> io::Result<Self>
    where
        F: Future<Output = io::Result<()>> + Send + 'static,
    {
        let mut listener: BoxedCtrlC = Box::pin(future);
        match listener.as_mut().now_or_never() {
            None => Ok(Self {
                state: State::Listening(listener),
            }),
            Some(Ok(())) => Ok(Self {
                state: State::Triggered,
            }),
            Some(Err(err)) => Err(err),
        }
    }

    /// Poll once without blocking; returns `Ok(true)` once Ctrl-C has arrived
    /// and propagates a signal error as `Err`.
    pub(crate) fn check(&mut self) -> io::Result<bool> {
        match &mut self.state {
            State::Triggered => Ok(true),
            State::Failed => Ok(false),
            State::Listening(listener) => match listener.as_mut().now_or_never() {
                None => Ok(false),
                Some(Ok(())) => {
                    self.state = State::Triggered;
                    Ok(true)
                }
                Some(Err(err)) => {
                    self.state = State::Failed;
                    Err(err)
                }
            },
        }
    }
}

impl Future for CtrlC {
    type Output = io::Result<()>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match &mut self.state {
            State::Triggered => Poll::Ready(Ok(())),
            State::Failed => Poll::Pending,
            State::Listening(listener) => match listener.as_mut().poll(cx) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(Ok(())) => {
                    self.state = State::Triggered;
                    Poll::Ready(Ok(()))
                }
                Poll::Ready(Err(err)) => {
                    self.state = State::Failed;
                    Poll::Ready(Err(err))
                }
            },
        }
    }
}

/// A signal future with Tokio's `ctrl_c()` subscription semantics: it only
/// registers on its first poll and only receives signals sent while alive.
#[cfg(test)]
pub(crate) async fn simulated_sigint(tx: tokio::sync::broadcast::Sender<()>) -> io::Result<()> {
    let mut rx = tx.subscribe();
    match rx.recv().await {
        Ok(()) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Ok(()),
        Err(tokio::sync::broadcast::error::RecvError::Closed) => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn register_polls_once_and_retains_signal_sent_while_not_polled() {
        let (tx, _) = tokio::sync::broadcast::channel(4);
        assert_eq!(tx.receiver_count(), 0);

        let mut ctrl_c = CtrlC::from_future(simulated_sigint(tx.clone())).unwrap();
        assert_eq!(
            tx.receiver_count(),
            1,
            "first poll must register the listener"
        );
        assert!(!ctrl_c.check().unwrap());

        // Deliver SIGINT while no select! is polling the listener (loop body running).
        assert_eq!(tx.send(()).unwrap(), 1);

        assert!(ctrl_c.check().unwrap());
        // Polling again in select! after triggering resolves immediately without panicking.
        let saw_ctrl_c = tokio::select! {
            biased;
            result = &mut ctrl_c => {
                result.unwrap();
                true
            }
            () = std::future::ready(()) => false,
        };
        assert!(saw_ctrl_c);
    }

    #[tokio::test]
    async fn signal_ready_on_registration_poll_is_remembered() {
        let mut ctrl_c = CtrlC::from_future(std::future::ready(Ok(()))).unwrap();
        assert!(ctrl_c.check().unwrap());
        (&mut ctrl_c).await.unwrap();
    }

    #[tokio::test]
    async fn registration_error_is_returned_not_treated_as_ctrl_c() {
        let err = match CtrlC::from_future(std::future::ready(Err(io::Error::other(
            "handler install failed",
        )))) {
            Ok(_) => panic!("expected registration error"),
            Err(err) => err,
        };
        assert_eq!(err.kind(), io::ErrorKind::Other);
    }

    #[tokio::test]
    async fn deferred_error_is_returned_by_check_and_select() {
        let (tx, rx) = tokio::sync::oneshot::channel::<io::Result<()>>();
        let mut ctrl_c = CtrlC::from_future(async move { rx.await.unwrap() }).unwrap();
        assert!(!ctrl_c.check().unwrap());

        tx.send(Err(io::Error::other("signal stream failed")))
            .unwrap();
        let err = ctrl_c.check().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Other);

        let (tx2, rx2) = tokio::sync::oneshot::channel::<io::Result<()>>();
        let mut ctrl_c2 = CtrlC::from_future(async move { rx2.await.unwrap() }).unwrap();
        tx2.send(Err(io::Error::other("deferred select error")))
            .unwrap();
        let err = tokio::select! {
            biased;
            result = &mut ctrl_c2 => result.unwrap_err(),
            () = std::future::pending() => unreachable!(),
        };
        assert_eq!(err.kind(), io::ErrorKind::Other);
    }
}
