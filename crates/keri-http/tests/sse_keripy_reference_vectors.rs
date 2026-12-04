//! Replays the keripy and hio server-sent event vectors in `fixtures/sse-keripy/v1.json`.

use std::error::Error;

use keri_http::sse::{Event, EventParser, SseError};
use serde::Deserialize;

const FIXTURE: &str = include_str!("../fixtures/sse-keripy/v1.json");

#[derive(Deserialize)]
struct Fixture {
    schema_version: u32,
    hio_version: String,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    stream: Option<String>,
    stream_hex: Option<String>,
    chunks: Option<Vec<usize>>,
    hio: Reading,
    hio_byte_by_byte: Option<Reading>,
}

#[derive(Clone, Deserialize)]
struct Reading {
    events: Vec<HioEvent>,
    last_event_id: Option<String>,
    retry: Option<i128>,
    error: Option<String>,
}

#[derive(Clone, Deserialize)]
struct HioEvent {
    id: Option<String>,
    name: String,
    data: String,
}

/// What the Rust parser read: events, last event id, retry in milliseconds, error.
#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    events: Vec<Event>,
    last_event_id: Option<String>,
    retry: Option<i128>,
    error: Option<SseError>,
}

impl Reading {
    fn outcome(&self) -> Result<Outcome, Box<dyn Error>> {
        let error = match self.error.as_deref() {
            None => None,
            Some("UnicodeDecodeError") => Some(SseError::InvalidUtf8),
            Some(other) => return Err(format!("no Rust error matches hio's {other}").into()),
        };
        Ok(Outcome {
            events: self
                .events
                .iter()
                .map(|event| Event::new(event.id.clone(), event.name.clone(), event.data.clone()))
                .collect(),
            last_event_id: self.last_event_id.clone(),
            retry: self.retry,
            error,
        })
    }
}

impl Case {
    fn bytes(&self) -> Result<Vec<u8>, Box<dyn Error>> {
        match (&self.stream, &self.stream_hex) {
            (Some(text), None) => Ok(text.clone().into_bytes()),
            (None, Some(hex)) => decode_hex(hex),
            _ => Err(format!("{}: needs exactly one of stream and stream_hex", self.name).into()),
        }
    }

    /// hio's reading, adjusted where the parser deliberately differs.
    fn expected(&self) -> Result<Outcome, Box<dyn Error>> {
        if self.name == "line_over_hio_limit" {
            // The default limit is per event and larger than hio's 64 KiB line limit.
            let data = "A".repeat(65_536);
            return Ok(Outcome {
                events: vec![Event::new(None, "", data)],
                last_event_id: None,
                retry: None,
                error: None,
            });
        }
        let mut expected = self.hio.outcome()?;
        match self.name.as_str() {
            // A line ends at the first CR or LF; hio does the same only when bytes arrive one by one.
            "mixed_line_ends" | "cr_inside_lf_stream" => {
                return self
                    .hio_byte_by_byte
                    .as_ref()
                    .ok_or("no byte-by-byte reading")?
                    .outcome();
            }
            // A negative retry and non-ASCII digits are ignored, leaving the earlier 100.
            "retry_negative" | "retry_arabic_indic_digits" => expected.retry = Some(100),
            // A retry beyond u64 milliseconds saturates.
            "retry_over_u64" => expected.retry = Some(i128::from(u64::MAX)),
            _ => {}
        }
        Ok(expected)
    }
}

fn decode_hex(hex: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    hex.as_bytes()
        .chunks(2)
        .map(|pair| Ok(u8::from_str_radix(core::str::from_utf8(pair)?, 16)?))
        .collect()
}

fn read<'a>(parser: EventParser, chunks: impl IntoIterator<Item = &'a [u8]>) -> Outcome {
    let mut parser = parser;
    let mut events = Vec::new();
    let mut error = None;
    for chunk in chunks {
        match parser.feed(chunk) {
            Ok(more) => events.extend(more),
            Err(failure) => {
                error = Some(failure);
                break;
            }
        }
    }
    let last_event_id = parser.last_event_id().map(str::to_owned);
    let retry = parser
        .retry()
        .map(|retry| retry.as_millis().try_into().unwrap_or(i128::MAX));
    if error.is_none() {
        error = parser.finish().err();
    }
    Outcome {
        events,
        last_event_id,
        retry,
        error,
    }
}

fn fixture() -> Result<Fixture, Box<dyn Error>> {
    let fixture: Fixture = serde_json::from_str(FIXTURE)?;
    assert_eq!(fixture.schema_version, 1);
    assert_eq!(fixture.hio_version, "0.6.19");
    Ok(fixture)
}

#[test]
fn every_stream_reads_as_hio_reads_it() -> Result<(), Box<dyn Error>> {
    let fixture = fixture()?;
    assert_eq!(fixture.cases.len(), 63);
    for case in &fixture.cases {
        let bytes = case.bytes()?;
        let expected = case.expected()?;
        assert_eq!(
            read(EventParser::new(), [bytes.as_slice()]),
            expected,
            "{} whole",
            case.name
        );
        for size in [1, 2, 3, 7, 64] {
            assert_eq!(
                read(EventParser::new(), bytes.chunks(size)),
                expected,
                "{} in {size}-byte chunks",
                case.name
            );
        }
    }
    Ok(())
}

#[test]
fn mailbox_streams_read_in_the_chunks_keripy_writes() -> Result<(), Box<dyn Error>> {
    let fixture = fixture()?;
    let mut mailboxes = 0;
    for case in fixture.cases.iter().filter(|case| case.name.starts_with("mailbox_")) {
        let bytes = case.bytes()?;
        let sizes = case.chunks.as_ref().ok_or("a mailbox stream records its chunks")?;
        let mut chunks = Vec::new();
        let mut rest = bytes.as_slice();
        for &size in sizes {
            let (chunk, tail) = rest.split_at_checked(size).ok_or("chunk sizes exceed the stream")?;
            chunks.push(chunk);
            rest = tail;
        }
        if !rest.is_empty() {
            return Err("chunk sizes fall short of the stream".into());
        }
        let outcome = read(EventParser::new(), chunks);
        assert_eq!(outcome, case.expected()?, "{}", case.name);
        assert_eq!(outcome.retry, Some(5000));
        assert!(
            outcome
                .events
                .iter()
                .all(|event| event.name().starts_with('/') && event.id().is_some())
        );
        mailboxes += 1;
    }
    assert_eq!(mailboxes, 2);
    Ok(())
}

#[test]
fn hio_depends_on_chunking_where_the_parser_does_not() -> Result<(), Box<dyn Error>> {
    let fixture = fixture()?;
    let chunked: Vec<&str> = fixture
        .cases
        .iter()
        .filter(|case| case.hio_byte_by_byte.is_some())
        .map(|case| case.name.as_str())
        .collect();
    assert_eq!(chunked, ["crlf", "mixed_line_ends", "cr_inside_lf_stream"]);
    Ok(())
}

#[test]
fn a_line_over_hio_limit_fails_under_a_limit_of_that_size() -> Result<(), Box<dyn Error>> {
    let fixture = fixture()?;
    let case = fixture
        .cases
        .iter()
        .find(|case| case.name == "line_over_hio_limit")
        .ok_or("missing case")?;
    assert_eq!(case.hio.error.as_deref(), Some("LineTooLong"));
    let outcome = read(EventParser::with_limit(65_536), [case.bytes()?.as_slice()]);
    assert_eq!(outcome.error, Some(SseError::EventTooLarge { limit: 65_536 }));
    assert_eq!(outcome.events, []);
    Ok(())
}
