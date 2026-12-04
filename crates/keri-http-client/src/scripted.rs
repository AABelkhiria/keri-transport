//! A deterministic in-memory transport for tests.

use core::fmt;
use std::collections::VecDeque;
use std::sync::Mutex;

use keri_http::header::Headers;
use keri_http::message::{Request, Response, StatusCode};

use crate::error::TransportError;
use crate::stream::{BodyStream, ChunkFuture, ResponseStream};
use crate::transport::{StreamFuture, Transport, TransportFuture};

/// A streamed answer for a [`ScriptedTransport`]: a status, headers and a list of chunks.
///
/// ```
/// use keri_http_client::ScriptedStream;
/// use keri_http_client::TransportError;
/// use keri_http_client::keri_http::header::Headers;
/// use keri_http_client::keri_http::message::StatusCode;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let stream = ScriptedStream::new(StatusCode::new(200)?, Headers::new())
///     .chunk(b"data: one\n\n".to_vec())
///     .fail(TransportError::connect("reset mid-stream"));
/// # let _ = stream;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct ScriptedStream {
    status: StatusCode,
    headers: Headers,
    chunks: VecDeque<Result<Vec<u8>, TransportError>>,
    hold_open: bool,
}

impl ScriptedStream {
    /// Starts a stream with no chunks, which ends as soon as it is read.
    #[must_use]
    pub fn new(status: StatusCode, headers: Headers) -> Self {
        Self {
            status,
            headers,
            chunks: VecDeque::new(),
            hold_open: false,
        }
    }

    /// Adds one chunk.
    #[must_use]
    pub fn chunk(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.chunks.push_back(Ok(bytes.into()));
        self
    }

    /// Adds a failure, which ends the stream when it is read.
    #[must_use]
    pub fn fail(mut self, error: TransportError) -> Self {
        self.chunks.push_back(Err(error));
        self
    }

    /// Keeps the stream open after its last chunk: the next read never completes.
    #[must_use]
    pub const fn hold_open(mut self) -> Self {
        self.hold_open = true;
        self
    }
}

/// The body of a scripted stream.
struct ScriptedBody {
    chunks: VecDeque<Result<Vec<u8>, TransportError>>,
    hold_open: bool,
}

impl BodyStream for ScriptedBody {
    fn next_chunk(&mut self) -> ChunkFuture<'_> {
        match self.chunks.pop_front() {
            Some(item) => Box::pin(core::future::ready(item.map(Some))),
            None if self.hold_open => Box::pin(core::future::pending()),
            None => Box::pin(core::future::ready(Ok(None))),
        }
    }
}

#[derive(Debug)]
enum Outcome {
    Response(Box<Response>),
    Stream(ScriptedStream),
    Failure(TransportError),
}

#[derive(Debug, Default)]
struct Script {
    outcomes: VecDeque<Outcome>,
    recorded: Vec<Request>,
}

/// A transport that answers from a script and records what it was asked.
///
/// Answers are served in order to both `execute` and `open`, a stream executing as one body under
/// the request's limit; running out is [`TransportError::ScriptExhausted`]. A future dropped before
/// its first poll consumes nothing.
///
/// ```
/// use keri_http_client::keri_http::header::Headers;
/// use keri_http_client::keri_http::message::{Method, Request, Response, StatusCode};
/// use keri_http_client::keri_http::url::RequestUrl;
/// use keri_http_client::{ScriptedTransport, Transport};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let transport = ScriptedTransport::new()
///     .respond(Response::new(StatusCode::new(202)?, Headers::new(), b"{}".to_vec())?);
///
/// let request = Request::builder(Method::Post, RequestUrl::new("https://witness.example/receipts")?)
///     .body(b"{}".to_vec())
///     .build()?;
///
/// let response = block_on(transport.execute(request))?;
/// assert_eq!(response.status().as_u16(), 202);
/// assert_eq!(transport.last_request().map(|request| request.url().path().to_owned()), Some("/receipts".to_owned()));
/// # Ok(())
/// # }
/// #
/// # fn block_on<F: core::future::Future>(future: F) -> F::Output {
/// #     use core::task::{Context, Poll, Waker};
/// #     let mut future = Box::pin(future);
/// #     let mut context = Context::from_waker(Waker::noop());
/// #     loop {
/// #         if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
/// #             return value;
/// #         }
/// #     }
/// # }
/// ```
#[derive(Debug, Default)]
pub struct ScriptedTransport {
    script: Mutex<Script>,
}

impl ScriptedTransport {
    /// Creates a transport with an empty script.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Scripts one response.
    #[must_use]
    pub fn respond(self, response: Response) -> Self {
        self.push_response(response);
        self
    }

    /// Scripts one streamed response.
    #[must_use]
    pub fn stream(self, stream: ScriptedStream) -> Self {
        self.push_stream(stream);
        self
    }

    /// Scripts one failure.
    #[must_use]
    pub fn fail(self, error: TransportError) -> Self {
        self.push_failure(error);
        self
    }

    /// Scripts one more response after construction.
    pub fn push_response(&self, response: Response) {
        self.push(Outcome::Response(Box::new(response)));
    }

    /// Scripts one more streamed response after construction.
    pub fn push_stream(&self, stream: ScriptedStream) {
        self.push(Outcome::Stream(stream));
    }

    /// Scripts one more failure after construction.
    pub fn push_failure(&self, error: TransportError) {
        self.push(Outcome::Failure(error));
    }

    /// Returns every request this transport answered, in order.
    #[must_use]
    pub fn recorded(&self) -> Vec<Request> {
        self.with_script(|script| script.recorded.clone())
    }

    /// Returns the most recent request.
    #[must_use]
    pub fn last_request(&self) -> Option<Request> {
        self.with_script(|script| script.recorded.last().cloned())
    }

    /// Returns how many requests this transport has answered.
    #[must_use]
    pub fn answered(&self) -> usize {
        self.with_script(|script| script.recorded.len())
    }

    /// Returns how many scripted answers remain unused.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.with_script(|script| script.outcomes.len())
    }

    /// Records one request and takes the next answer.
    fn take(&self, request: Request) -> Result<Outcome, TransportError> {
        let (outcome, answered) = self.with_script(|script| {
            script.recorded.push(request);
            (script.outcomes.pop_front(), script.recorded.len())
        });
        outcome.ok_or(TransportError::ScriptExhausted { answered })
    }

    fn push(&self, outcome: Outcome) {
        self.with_script(|script| script.outcomes.push_back(outcome));
    }

    fn with_script<T>(&self, action: impl FnOnce(&mut Script) -> T) -> T {
        let mut guard = self.script.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        action(&mut guard)
    }
}

const fn check_limit(limit: usize, actual: usize) -> Result<(), TransportError> {
    if actual > limit {
        return Err(TransportError::ResponseBodyTooLarge { limit, actual });
    }
    Ok(())
}

/// Collects a scripted stream into one response under `limit`.
fn collect(stream: ScriptedStream, limit: usize) -> Result<Response, TransportError> {
    let mut body = Vec::new();
    for chunk in stream.chunks {
        let chunk = chunk?;
        check_limit(limit, body.len().saturating_add(chunk.len()))?;
        body.extend_from_slice(&chunk);
    }
    Ok(Response::new(stream.status, stream.headers, body)?)
}

impl Transport for ScriptedTransport {
    fn execute(&self, request: Request) -> TransportFuture<'_> {
        Box::pin(async move {
            let limit = request.response_limit();
            match self.take(request)? {
                Outcome::Response(response) => {
                    check_limit(limit, response.body().len())?;
                    Ok(*response)
                }
                // A body that never ends never completes a buffered read.
                Outcome::Stream(stream) if stream.hold_open => core::future::pending().await,
                Outcome::Stream(stream) => collect(stream, limit),
                Outcome::Failure(error) => Err(error),
            }
        })
    }

    fn open(&self, request: Request) -> StreamFuture<'_> {
        Box::pin(async move {
            match self.take(request)? {
                Outcome::Response(response) => {
                    let status = response.status();
                    let headers = response.headers().clone();
                    let body = response.into_body();
                    let chunks = if body.is_empty() {
                        VecDeque::new()
                    } else {
                        VecDeque::from([Ok(body)])
                    };
                    Ok(ResponseStream::new(
                        status,
                        headers,
                        Box::new(ScriptedBody {
                            chunks,
                            hold_open: false,
                        }),
                    ))
                }
                Outcome::Stream(stream) => Ok(ResponseStream::new(
                    stream.status,
                    stream.headers,
                    Box::new(ScriptedBody {
                        chunks: stream.chunks,
                        hold_open: stream.hold_open,
                    }),
                )),
                Outcome::Failure(error) => Err(error),
            }
        })
    }
}

impl fmt::Display for ScriptedTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "scripted transport: {} answered, {} remaining",
            self.answered(),
            self.remaining()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;
    use std::sync::Arc;

    use crate::test_support::{assert_send_sync, block_on};
    use keri_http::message::Method;
    use keri_http::url::RequestUrl;

    fn request(method: Method, path: &str) -> Result<Request, Box<dyn Error>> {
        Ok(Request::builder(method, RequestUrl::new(format!("https://witness.example{path}"))?).build()?)
    }

    fn response(code: u16, body: &[u8]) -> Result<Response, Box<dyn Error>> {
        Ok(Response::new(StatusCode::new(code)?, Headers::new(), body.to_vec())?)
    }

    fn events() -> Result<ScriptedStream, Box<dyn Error>> {
        Ok(ScriptedStream::new(StatusCode::new(200)?, Headers::new())
            .chunk(b"data: one\n\n".to_vec())
            .chunk(b"data: two\n\n".to_vec()))
    }

    #[test]
    fn answers_are_served_in_order_and_requests_recorded() -> Result<(), Box<dyn Error>> {
        let transport = ScriptedTransport::new()
            .respond(response(200, b"first")?)
            .respond(response(202, b"second")?);
        assert_eq!(transport.remaining(), 2);
        assert_eq!(transport.answered(), 0);

        let first = block_on(transport.execute(request(Method::Get, "/one")?))?;
        assert_eq!(first.status().as_u16(), 200);
        assert_eq!(first.body(), b"first");
        let second = block_on(transport.execute(request(Method::Post, "/two")?))?;
        assert_eq!(second.status().as_u16(), 202);

        assert_eq!(transport.answered(), 2);
        assert_eq!(transport.remaining(), 0);
        let recorded = transport.recorded();
        let paths: Vec<&str> = recorded.iter().map(|request| request.url().path()).collect();
        assert_eq!(paths, ["/one", "/two"]);
        assert_eq!(
            transport.last_request().map(|request| request.method()),
            Some(Method::Post)
        );
        Ok(())
    }

    #[test]
    fn a_scripted_failure_is_returned_and_the_request_still_recorded() -> Result<(), Box<dyn Error>> {
        let transport = ScriptedTransport::new().fail(TransportError::Timeout { milliseconds: 250 });
        let outcome = block_on(transport.execute(request(Method::Get, "/slow")?));
        assert!(matches!(outcome, Err(TransportError::Timeout { milliseconds: 250 })));
        assert_eq!(transport.answered(), 1);
        Ok(())
    }

    #[test]
    fn running_out_of_answers_is_a_typed_failure() -> Result<(), Box<dyn Error>> {
        let transport = ScriptedTransport::new().respond(response(200, b"")?);
        block_on(transport.execute(request(Method::Get, "/one")?))?;
        let outcome = block_on(transport.execute(request(Method::Get, "/two")?));
        assert!(matches!(outcome, Err(TransportError::ScriptExhausted { answered: 2 })));
        let opened = block_on(transport.open(request(Method::Get, "/three")?));
        assert!(matches!(opened, Err(TransportError::ScriptExhausted { answered: 3 })));
        Ok(())
    }

    #[test]
    fn a_response_over_the_limit_is_refused() -> Result<(), Box<dyn Error>> {
        let transport = ScriptedTransport::new().respond(response(200, b"0123456789")?);
        let limited = Request::builder(Method::Get, RequestUrl::new("https://witness.example/a")?)
            .response_limit(9)
            .build()?;
        assert!(matches!(
            block_on(transport.execute(limited)),
            Err(TransportError::ResponseBodyTooLarge { limit: 9, actual: 10 })
        ));
        Ok(())
    }

    #[test]
    fn a_script_can_grow_after_construction() -> Result<(), Box<dyn Error>> {
        let transport = ScriptedTransport::new();
        transport.push_response(response(200, b"later")?);
        transport.push_failure(TransportError::connect("refused"));
        transport.push_stream(events()?);
        assert_eq!(transport.remaining(), 3);

        assert_eq!(
            block_on(transport.execute(request(Method::Get, "/a")?))?.body(),
            b"later"
        );
        assert!(matches!(
            block_on(transport.execute(request(Method::Get, "/b")?)),
            Err(TransportError::Connect { .. })
        ));
        assert!(block_on(transport.open(request(Method::Get, "/c")?)).is_ok());
        assert_eq!(transport.to_string(), "scripted transport: 3 answered, 0 remaining");
        Ok(())
    }

    #[test]
    fn a_scripted_stream_delivers_its_chunks_in_order() -> Result<(), Box<dyn Error>> {
        let transport = ScriptedTransport::new().stream(events()?);
        let mut stream = block_on(transport.open(request(Method::Get, "/events")?))?;
        assert_eq!(stream.status().as_u16(), 200);
        assert_eq!(block_on(stream.next_chunk())?, Some(b"data: one\n\n".to_vec()));
        assert_eq!(block_on(stream.next_chunk())?, Some(b"data: two\n\n".to_vec()));
        assert_eq!(block_on(stream.next_chunk())?, None);
        Ok(())
    }

    #[test]
    fn a_scripted_stream_can_fail_mid_stream() -> Result<(), Box<dyn Error>> {
        let transport = ScriptedTransport::new().stream(events()?.fail(TransportError::connect("reset")));
        let mut stream = block_on(transport.open(request(Method::Get, "/events")?))?;
        assert!(block_on(stream.next_chunk())?.is_some());
        assert!(block_on(stream.next_chunk())?.is_some());
        assert!(matches!(
            block_on(stream.next_chunk()),
            Err(TransportError::Connect { .. })
        ));
        assert_eq!(block_on(stream.next_chunk())?, None);
        Ok(())
    }

    #[test]
    fn a_held_stream_never_ends() -> Result<(), Box<dyn Error>> {
        use core::task::{Context, Waker};

        let transport = ScriptedTransport::new().stream(events()?.hold_open());
        let mut stream = block_on(transport.open(request(Method::Get, "/events")?))?;
        assert!(block_on(stream.next_chunk())?.is_some());
        assert!(block_on(stream.next_chunk())?.is_some());
        let mut context = Context::from_waker(Waker::noop());
        let mut next = Box::pin(stream.next_chunk());
        for _ in 0..3 {
            assert!(next.as_mut().poll(&mut context).is_pending());
        }

        let transport = ScriptedTransport::new().stream(events()?.hold_open());
        let mut pending = transport.execute(request(Method::Get, "/events")?);
        assert!(pending.as_mut().poll(&mut context).is_pending());
        Ok(())
    }

    #[test]
    fn a_response_opens_as_one_chunk_and_a_stream_executes_as_one_body() -> Result<(), Box<dyn Error>> {
        let transport = ScriptedTransport::new()
            .respond(response(200, b"whole")?)
            .respond(response(204, b"")?)
            .stream(events()?)
            .stream(events()?.fail(TransportError::connect("reset")));

        let mut opened = block_on(transport.open(request(Method::Get, "/a")?))?;
        assert_eq!(block_on(opened.next_chunk())?, Some(b"whole".to_vec()));
        assert_eq!(block_on(opened.next_chunk())?, None);

        let mut empty = block_on(transport.open(request(Method::Get, "/b")?))?;
        assert_eq!(empty.status().as_u16(), 204);
        assert_eq!(block_on(empty.next_chunk())?, None);

        let collected = block_on(transport.execute(request(Method::Get, "/c")?))?;
        assert_eq!(collected.body(), b"data: one\n\ndata: two\n\n");

        assert!(matches!(
            block_on(transport.execute(request(Method::Get, "/d")?)),
            Err(TransportError::Connect { .. })
        ));
        Ok(())
    }

    #[test]
    fn a_collected_stream_is_bounded_by_the_request_limit() -> Result<(), Box<dyn Error>> {
        let transport = ScriptedTransport::new().stream(events()?);
        let limited = Request::builder(Method::Get, RequestUrl::new("https://witness.example/events")?)
            .response_limit(15)
            .build()?;
        assert!(matches!(
            block_on(transport.execute(limited)),
            Err(TransportError::ResponseBodyTooLarge { limit: 15, actual: 22 })
        ));
        Ok(())
    }

    #[test]
    fn a_dropped_future_consumes_nothing() -> Result<(), Box<dyn Error>> {
        let transport = ScriptedTransport::new().stream(events()?);
        drop(transport.open(request(Method::Get, "/events")?));
        drop(transport.execute(request(Method::Get, "/events")?));
        assert_eq!(transport.answered(), 0);
        assert_eq!(transport.remaining(), 1);
        Ok(())
    }

    #[test]
    fn the_transport_works_behind_a_trait_object_and_crosses_threads() -> Result<(), Box<dyn Error>> {
        let transport: Arc<dyn Transport> = Arc::new(ScriptedTransport::new().respond(response(200, b"dyn")?));
        let response = block_on(transport.execute(request(Method::Get, "/dyn")?))?;
        assert_eq!(response.body(), b"dyn");
        assert_send_sync::<ScriptedTransport>();
        assert_send_sync::<TransportError>();
        Ok(())
    }
}
