//! Server-sent events, as KERI mailboxes deliver them.
//!
//! [`EventParser`] reads a stream incrementally as hio 0.6.19's `EventSource` does. Following hio
//! rather than WHATWG: a byte order mark is not stripped, events with empty data are not
//! dispatched, a missing `event` gives an empty name, an `id` holding NUL is kept, `retry` parses
//! like Python's `int`, and an incomplete final event is dropped.
//!
//! Differing from hio: a line ends at the first CR, LF or CRLF regardless of chunking, the limit
//! applies per event rather than per line, a negative or non-ASCII `retry` is ignored, and invalid
//! UTF-8 is an error.
//!
//! ```
//! use keri_http::sse::EventParser;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut parser = EventParser::new();
//! let mut events = parser.feed(b"retry: 5000\n\nid: 0\nevent: /receipt\nda")?;
//! assert_eq!(events, []);
//! events = parser.feed(b"ta: {\"v\":\"KERI10JSON\"}\n\n")?;
//! assert_eq!(events.len(), 1);
//! assert_eq!(events.first().map(|event| (event.id(), event.name())), Some((Some("0"), "/receipt")));
//! assert_eq!(parser.retry(), Some(core::time::Duration::from_millis(5000)));
//! parser.finish()?;
//! # Ok(())
//! # }
//! ```

use core::fmt;
use core::mem;
use core::time::Duration;
use std::error::Error;

/// Default limit on the size of one event, in bytes.
pub const DEFAULT_MAX_EVENT_BYTES: usize = 4 * 1024 * 1024;

/// One dispatched event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    id: Option<String>,
    name: String,
    data: String,
}

impl Event {
    /// Builds an event from its id, name and data.
    #[must_use]
    pub fn new(id: Option<String>, name: impl Into<String>, data: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            data: data.into(),
        }
    }

    /// The last event id when the event was dispatched; `None` if the stream has set none.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// The `event` field: the mailbox topic. Empty when the event has none.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The `data` fields, joined with LF.
    #[must_use]
    pub fn data(&self) -> &str {
        &self.data
    }

    /// Takes the data.
    #[must_use]
    pub fn into_data(self) -> String {
        self.data
    }
}

/// Failures reading an event stream.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SseError {
    /// The lines of one event exceed the parser's limit.
    EventTooLarge {
        /// The limit, in bytes.
        limit: usize,
    },
    /// A line other than a comment is not UTF-8.
    InvalidUtf8,
}

impl fmt::Display for SseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EventTooLarge { limit } => write!(formatter, "an event exceeds the {limit}-byte limit"),
            Self::InvalidUtf8 => formatter.write_str("an event-stream line is not UTF-8"),
        }
    }
}

impl Error for SseError {}

/// Incremental, bounded reader of a server-sent event stream; chunk boundaries do not matter.
///
/// The limit covers every line of one event, comments included. After an error every later call
/// returns that error.
#[derive(Clone, Debug)]
pub struct EventParser {
    limit: usize,
    line: Vec<u8>,
    after_cr: bool,
    event_bytes: usize,
    has_data: bool,
    data: String,
    name: String,
    last_event_id: Option<String>,
    retry: Option<Duration>,
    error: Option<SseError>,
}

impl Default for EventParser {
    fn default() -> Self {
        Self::new()
    }
}

impl EventParser {
    /// A parser with the [`DEFAULT_MAX_EVENT_BYTES`] limit.
    #[must_use]
    pub fn new() -> Self {
        Self::with_limit(DEFAULT_MAX_EVENT_BYTES)
    }

    /// A parser whose events may hold at most `max_event_bytes` bytes of lines.
    #[must_use]
    pub fn with_limit(max_event_bytes: usize) -> Self {
        Self {
            limit: max_event_bytes,
            line: Vec::new(),
            after_cr: false,
            event_bytes: 0,
            has_data: false,
            data: String::new(),
            name: String::new(),
            last_event_id: None,
            retry: None,
            error: None,
        }
    }

    /// The limit on one event, in bytes.
    #[must_use]
    pub fn limit(&self) -> usize {
        self.limit
    }

    /// The last event id the stream set, kept across events.
    #[must_use]
    pub fn last_event_id(&self) -> Option<&str> {
        self.last_event_id.as_deref()
    }

    /// The reconnection time the stream set.
    #[must_use]
    pub fn retry(&self) -> Option<Duration> {
        self.retry
    }

    /// Bytes held for the event in progress; never more than [`limit`](Self::limit).
    #[must_use]
    pub fn buffered(&self) -> usize {
        self.line.len() + self.data.len() + self.name.len()
    }

    /// Reads the next bytes of the stream and returns the events they complete.
    ///
    /// # Errors
    ///
    /// [`SseError::EventTooLarge`] past the limit or [`SseError::InvalidUtf8`] for a non-UTF-8
    /// line. Events completed earlier in the same bytes are returned and the error comes next call.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Event>, SseError> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        let mut events = Vec::new();
        match self.read(bytes, &mut events) {
            Ok(()) => Ok(events),
            Err(error) => {
                self.stop(error.clone());
                if events.is_empty() { Err(error) } else { Ok(events) }
            }
        }
    }

    /// Ends the stream. An incomplete event is dropped, as hio drops it.
    ///
    /// # Errors
    ///
    /// Returns the error that stopped the parser, if any.
    pub fn finish(self) -> Result<(), SseError> {
        self.error.map_or(Ok(()), Err)
    }

    fn read(&mut self, mut bytes: &[u8], events: &mut Vec<Event>) -> Result<(), SseError> {
        if self.after_cr {
            match bytes.split_first() {
                None => return Ok(()),
                Some((b'\n', rest)) => bytes = rest,
                Some(_) => {}
            }
            self.after_cr = false;
        }
        while let Some(end) = bytes.iter().position(|&byte| byte == b'\n' || byte == b'\r') {
            let Some((body, rest)) = bytes.split_at_checked(end) else {
                break;
            };
            let Some((&eol, mut rest)) = rest.split_first() else {
                break;
            };
            if eol == b'\r' {
                match rest.split_first() {
                    Some((b'\n', tail)) => rest = tail,
                    Some(_) => {}
                    None => self.after_cr = true,
                }
            }
            if self.line.is_empty() {
                self.line_ended(body, events)?;
            } else {
                self.extend_line(body)?;
                let line = mem::take(&mut self.line);
                let result = self.line_ended(&line, events);
                self.line = line;
                self.line.clear();
                result?;
            }
            bytes = rest;
        }
        self.extend_line(bytes)
    }

    fn extend_line(&mut self, bytes: &[u8]) -> Result<(), SseError> {
        if self
            .event_bytes
            .saturating_add(self.line.len())
            .saturating_add(bytes.len())
            > self.limit
        {
            return Err(SseError::EventTooLarge { limit: self.limit });
        }
        self.line.extend_from_slice(bytes);
        Ok(())
    }

    fn line_ended(&mut self, line: &[u8], events: &mut Vec<Event>) -> Result<(), SseError> {
        if line.is_empty() {
            self.event_bytes = 0;
            self.has_data = false;
            let name = mem::take(&mut self.name);
            let data = mem::take(&mut self.data);
            // hio dispatches only an event with data.
            if !data.is_empty() {
                events.push(Event {
                    id: self.last_event_id.clone(),
                    name,
                    data,
                });
            }
            return Ok(());
        }
        self.event_bytes = self.event_bytes.saturating_add(line.len());
        if self.event_bytes > self.limit {
            return Err(SseError::EventTooLarge { limit: self.limit });
        }
        // hio decodes every line but a comment.
        if line.starts_with(b":") {
            return Ok(());
        }
        let text = core::str::from_utf8(line).map_err(|_| SseError::InvalidUtf8)?;
        let (field, value) = text.split_once(':').unwrap_or((text, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => {
                self.name.clear();
                self.name.push_str(value);
            }
            "data" => {
                if self.has_data {
                    self.data.push('\n');
                }
                self.data.push_str(value);
                self.has_data = true;
            }
            "id" => self.last_event_id = Some(value.to_owned()),
            "retry" => {
                if let Some(millis) = parse_retry(value) {
                    self.retry = Some(Duration::from_millis(millis));
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn stop(&mut self, error: SseError) {
        self.error = Some(error);
        self.line = Vec::new();
        self.data = String::new();
        self.name = String::new();
    }
}

/// Parses `retry` like Python's `int`, ASCII digits and non-negative only, saturating.
fn parse_retry(value: &str) -> Option<u64> {
    let text = value.trim_matches(char::is_whitespace);
    let (negative, digits) = match text.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if digits.is_empty() || digits.starts_with('_') || digits.ends_with('_') || digits.contains("__") {
        return None;
    }
    let mut millis: u64 = 0;
    for character in digits.chars().filter(|&character| character != '_') {
        let digit = character.to_digit(10)?;
        millis = millis.saturating_mul(10).saturating_add(u64::from(digit));
    }
    (!negative || millis == 0).then_some(millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_values_follow_python_int() {
        assert_eq!(parse_retry(" 42 "), Some(42));
        assert_eq!(parse_retry("+5_000"), Some(5000));
        assert_eq!(parse_retry("-0"), Some(0));
        assert_eq!(parse_retry("99999999999999999999999"), Some(u64::MAX));
        for refused in [
            "", "-5", "5_", "_5", "5__0", "+ 5", "1.5", "0x10", "\u{0665}", "9\u{1f}",
        ] {
            assert_eq!(parse_retry(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn a_crlf_split_between_chunks_is_one_line_end() -> Result<(), SseError> {
        let mut parser = EventParser::new();
        assert_eq!(parser.feed(b"data: a\r")?, []);
        assert_eq!(parser.feed(b"\n")?, []);
        assert_eq!(parser.feed(b"data: b\r")?, []);
        let events = parser.feed(b"\n\r\n")?;
        assert_eq!(events, [Event::new(None, "", "a\nb")]);
        parser.finish()
    }

    #[test]
    fn an_error_after_events_is_deferred_and_kept() {
        let mut parser = EventParser::new();
        assert_eq!(
            parser.feed(b"data: ok\n\ndata: \xff\n"),
            Ok(vec![Event::new(None, "", "ok")])
        );
        assert_eq!(parser.feed(b"data: more\n\n"), Err(SseError::InvalidUtf8));
        assert_eq!(parser.finish(), Err(SseError::InvalidUtf8));
    }

    #[test]
    fn the_limit_counts_every_line_of_an_event() {
        let mut parser = EventParser::with_limit(16);
        assert_eq!(
            parser.feed(b": twelve\ndata: 12\n\n"),
            Ok(vec![Event::new(None, "", "12")])
        );
        assert_eq!(parser.feed(b"data: 0123456789\n"), Ok(vec![]));
        assert_eq!(parser.feed(b"d"), Err(SseError::EventTooLarge { limit: 16 }));
        assert_eq!(parser.buffered(), 0);
    }

    #[test]
    fn an_incomplete_event_is_dropped_at_the_end() -> Result<(), SseError> {
        let mut parser = EventParser::new();
        assert_eq!(parser.feed(b"id: 1\ndata: x\n")?, []);
        assert_eq!(parser.last_event_id(), Some("1"));
        parser.finish()
    }
}
