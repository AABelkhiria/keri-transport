//! Reading server-sent events from a streamed response.

use core::fmt;
use core::time::Duration;
use std::collections::VecDeque;
use std::error::Error;

use keri_http::header::Headers;
use keri_http::message::{Request, StatusCode};
use keri_http::sse::{Event, EventParser, SseError};

use crate::error::TransportError;
use crate::stream::ResponseStream;
use crate::transport::Transport;

/// The events of a streamed response, such as a KERI mailbox.
///
/// Each event is bounded by the parser's limit; the stream may be endless.
#[derive(Debug)]
pub struct EventStream {
    stream: ResponseStream,
    parser: EventParser,
    ready: VecDeque<Event>,
}

impl EventStream {
    /// Sends `request` and reads its response as events.
    ///
    /// The status is not checked: read it from [`status`](Self::status) before reading events.
    ///
    /// # Errors
    ///
    /// Returns whatever [`Transport::open`] returns.
    pub async fn open(transport: &dyn Transport, request: Request) -> Result<Self, TransportError> {
        Ok(Self::new(transport.open(request).await?))
    }

    /// Reads `stream` as events, each bounded by the default limit.
    #[must_use]
    pub fn new(stream: ResponseStream) -> Self {
        Self::with_parser(stream, EventParser::new())
    }

    /// Reads `stream` as events with `parser`, which sets the limit on one event.
    #[must_use]
    pub const fn with_parser(stream: ResponseStream, parser: EventParser) -> Self {
        Self {
            stream,
            parser,
            ready: VecDeque::new(),
        }
    }

    /// Returns the response status.
    #[must_use]
    pub const fn status(&self) -> StatusCode {
        self.stream.status()
    }

    /// Returns the response headers.
    #[must_use]
    pub const fn headers(&self) -> &Headers {
        self.stream.headers()
    }

    /// Returns the last event id the stream set, to resume from after a reconnection.
    #[must_use]
    pub fn last_event_id(&self) -> Option<&str> {
        self.parser.last_event_id()
    }

    /// Returns the reconnection time the stream set.
    #[must_use]
    pub fn retry(&self) -> Option<Duration> {
        self.parser.retry()
    }

    /// Reads the next event, `None` once the stream has ended.
    ///
    /// An event left incomplete when the stream ends is dropped.
    ///
    /// # Errors
    ///
    /// Returns [`EventStreamError::Transport`] when the body fails, and [`EventStreamError::Events`]
    /// for an oversized event or a line that is not UTF-8.
    pub async fn next_event(&mut self) -> Result<Option<Event>, EventStreamError> {
        loop {
            if let Some(event) = self.ready.pop_front() {
                return Ok(Some(event));
            }
            let Some(chunk) = self.stream.next_chunk().await? else {
                return Ok(None);
            };
            self.ready.extend(self.parser.feed(&chunk)?);
        }
    }
}

/// Failures reading an event stream.
#[derive(Debug)]
#[non_exhaustive]
pub enum EventStreamError {
    /// The body could not be read.
    Transport {
        /// Underlying failure.
        source: TransportError,
    },
    /// The body is not a readable event stream.
    Events {
        /// Underlying failure.
        source: SseError,
    },
}

impl fmt::Display for EventStreamError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport { source } => write!(formatter, "the event stream could not be read: {source}"),
            Self::Events { source } => write!(formatter, "the event stream is malformed: {source}"),
        }
    }
}

impl Error for EventStreamError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Transport { source } => Some(source),
            Self::Events { source } => Some(source),
        }
    }
}

impl From<TransportError> for EventStreamError {
    fn from(source: TransportError) -> Self {
        Self::Transport { source }
    }
}

impl From<SseError> for EventStreamError {
    fn from(source: SseError) -> Self {
        Self::Events { source }
    }
}
