//! A response whose body arrives in chunks.

use core::fmt;
use core::future::Future;
use core::pin::Pin;

use keri_http::header::Headers;
use keri_http::message::StatusCode;

use crate::error::TransportError;

/// The future [`BodyStream::next_chunk`] returns.
pub type ChunkFuture<'body> = Pin<Box<dyn Future<Output = Result<Option<Vec<u8>>, TransportError>> + Send + 'body>>;

/// The source of a streamed body, implemented by a transport for its connection.
pub trait BodyStream: Send {
    /// Reads the next chunk, `None` once the body has ended.
    ///
    /// Empty chunks are allowed. After `None` or an error, the body is not read again.
    fn next_chunk(&mut self) -> ChunkFuture<'_>;
}

/// A response whose body is read chunk by chunk.
///
/// There is no total-size limit. Dropping the stream releases the connection.
pub struct ResponseStream {
    status: StatusCode,
    headers: Headers,
    body: Box<dyn BodyStream>,
    finished: bool,
}

impl fmt::Debug for ResponseStream {
    /// Names the status only; headers can carry secrets.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResponseStream")
            .field("status", &self.status)
            .field("finished", &self.finished)
            .finish_non_exhaustive()
    }
}

impl ResponseStream {
    /// Assembles a stream from a status, headers and a body source.
    #[must_use]
    pub fn new(status: StatusCode, headers: Headers, body: Box<dyn BodyStream>) -> Self {
        Self {
            status,
            headers,
            body,
            finished: false,
        }
    }

    /// Returns the status.
    #[must_use]
    pub const fn status(&self) -> StatusCode {
        self.status
    }

    /// Returns the headers.
    #[must_use]
    pub const fn headers(&self) -> &Headers {
        &self.headers
    }

    /// Reads the next chunk of the body, `None` once it has ended.
    ///
    /// Empty chunks are skipped. After the end or a failure, every later call returns `Ok(None)`.
    ///
    /// # Errors
    ///
    /// Returns what the body source reports, such as [`TransportError::Timeout`] when idle too long.
    pub async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        while !self.finished {
            match self.body.next_chunk().await {
                Ok(Some(chunk)) if chunk.is_empty() => {}
                Ok(Some(chunk)) => return Ok(Some(chunk)),
                Ok(None) => self.finished = true,
                Err(error) => {
                    self.finished = true;
                    return Err(error);
                }
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{assert_send_sync, block_on};
    use std::collections::VecDeque;
    use std::error::Error;

    /// Yields a fixed sequence.
    struct Fixed(VecDeque<Result<Option<Vec<u8>>, TransportError>>);

    impl BodyStream for Fixed {
        fn next_chunk(&mut self) -> ChunkFuture<'_> {
            let next = self.0.pop_front().unwrap_or(Ok(None));
            Box::pin(core::future::ready(next))
        }
    }

    fn stream(items: Vec<Result<Option<Vec<u8>>, TransportError>>) -> Result<ResponseStream, Box<dyn Error>> {
        Ok(ResponseStream::new(
            StatusCode::new(200)?,
            Headers::new(),
            Box::new(Fixed(items.into())),
        ))
    }

    #[test]
    fn empty_chunks_are_skipped_and_the_end_is_sticky() -> Result<(), Box<dyn Error>> {
        let mut body = stream(vec![
            Ok(Some(Vec::new())),
            Ok(Some(b"a".to_vec())),
            Ok(None),
            Ok(Some(b"after the end".to_vec())),
        ])?;
        assert_eq!(body.status().as_u16(), 200);
        assert!(body.headers().is_empty());
        assert_eq!(block_on(body.next_chunk())?, Some(b"a".to_vec()));
        assert_eq!(block_on(body.next_chunk())?, None);
        assert_eq!(block_on(body.next_chunk())?, None);
        Ok(())
    }

    #[test]
    fn a_failure_ends_the_stream() -> Result<(), Box<dyn Error>> {
        let mut body = stream(vec![Err(TransportError::connect("reset")), Ok(Some(b"never".to_vec()))])?;
        assert!(matches!(
            block_on(body.next_chunk()),
            Err(TransportError::Connect { .. })
        ));
        assert_eq!(block_on(body.next_chunk())?, None);
        let rendered = format!("{body:?}");
        assert!(rendered.contains("finished: true"), "{rendered}");
        Ok(())
    }

    #[test]
    fn a_stream_can_cross_threads() {
        fn assert_send<T: Send>() {}
        assert_send::<ResponseStream>();
        assert_send_sync::<StatusCode>();
    }
}
