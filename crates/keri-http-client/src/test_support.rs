//! Helpers shared by the unit tests.

use std::error::Error;

/// Fails to compile unless `T` is `Send + Sync`.
pub(crate) const fn assert_send_sync<T: Send + Sync + ?Sized>() {}

/// Polls a future that is ready on its first poll to completion.
pub(crate) fn block_on<F: core::future::Future>(future: F) -> F::Output {
    use core::task::{Context, Poll, Waker};
    let mut future = Box::pin(future);
    let mut context = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
    }
}

/// Asserts an error's text holds every fragment and that it has a source exactly when expected.
pub(crate) fn displays_and_sources(error: &impl Error, fragments: &[&str], has_source: bool) {
    let rendered = error.to_string();
    for fragment in fragments {
        assert!(rendered.contains(fragment), "{rendered} lacks {fragment}");
    }
    assert_eq!(error.source().is_some(), has_source, "{error}");
}
