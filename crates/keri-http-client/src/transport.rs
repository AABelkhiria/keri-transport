//! The [`Transport`] trait, object-safe so a caller can hold `Arc<dyn Transport>`.

use core::future::Future;
use core::pin::Pin;

use keri_http::message::{Request, Response};

use crate::error::TransportError;
use crate::stream::ResponseStream;

/// The future [`Transport::execute`] returns.
pub type TransportFuture<'transport> =
    Pin<Box<dyn Future<Output = Result<Response, TransportError>> + Send + 'transport>>;

/// The future [`Transport::open`] returns.
pub type StreamFuture<'transport> =
    Pin<Box<dyn Future<Output = Result<ResponseStream, TransportError>> + Send + 'transport>>;

/// Sends requests and returns responses.
///
/// An implementation must:
///
/// - send the request's method, URL bytes, header order and body exactly as given;
/// - in [`execute`](Transport::execute), stop reading a body at
///   [`Request::response_limit`] and report [`TransportError::ResponseBodyTooLarge`];
/// - return a response for any status the server sent, 4xx and 5xx included;
/// - do nothing observable when a future is dropped before it is polled, and stop the exchange
///   when it is dropped later.
pub trait Transport: core::fmt::Debug + Send + Sync {
    /// Sends one request and reads its whole response.
    fn execute(&self, request: Request) -> TransportFuture<'_>;

    /// Sends one request and returns once the status and headers arrive.
    ///
    /// The body has no total-size limit; dropping the stream releases the connection.
    fn open(&self, request: Request) -> StreamFuture<'_>;
}
