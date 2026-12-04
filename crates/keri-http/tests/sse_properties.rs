//! Properties of the server-sent event parser.

use std::error::Error;
use std::fmt::Write as _;

use keri_http::sse::{Event, EventParser, SseError};
use proptest::prelude::*;

/// Events, last event id, retry and error after reading `chunks` and ending the stream.
type Outcome = (
    Vec<Event>,
    Option<String>,
    Option<core::time::Duration>,
    Option<SseError>,
);

fn read<'a>(mut parser: EventParser, chunks: impl IntoIterator<Item = &'a [u8]>) -> Outcome {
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
    let retry = parser.retry();
    if error.is_none() {
        error = parser.finish().err();
    }
    (events, last_event_id, retry, error)
}

/// Splits `bytes` at the given offsets, taken modulo its length.
fn split<'a>(bytes: &'a [u8], cuts: &[usize]) -> Vec<&'a [u8]> {
    let mut offsets: Vec<usize> = cuts.iter().map(|cut| cut % (bytes.len() + 1)).collect();
    offsets.sort_unstable();
    let mut chunks = Vec::new();
    let mut start = 0;
    for offset in offsets.into_iter().chain([bytes.len()]) {
        chunks.push(bytes.get(start..offset).unwrap_or_default());
        start = offset;
    }
    chunks
}

/// Bytes drawn mostly from what event streams are made of.
fn stream() -> impl Strategy<Value = Vec<u8>> {
    let token = prop_oneof![
        Just(b"data".to_vec()),
        Just(b"event".to_vec()),
        Just(b"id".to_vec()),
        Just(b"retry".to_vec()),
        Just(b":".to_vec()),
        Just(b" ".to_vec()),
        Just(b"\n".to_vec()),
        Just(b"\r".to_vec()),
        Just(b"\r\n".to_vec()),
        Just("\u{feff}".as_bytes().to_vec()),
        Just("\u{e9}".as_bytes().to_vec()),
        Just(b"12".to_vec()),
        any::<u8>().prop_map(|byte| vec![byte]),
    ];
    prop::collection::vec(token, 0..64).prop_map(|tokens| tokens.concat())
}

/// A field value keripy could write: no CR or LF.
fn value() -> impl Strategy<Value = String> {
    "[^\r\n]{0,24}"
}

proptest! {
    #[test]
    fn chunking_does_not_change_the_result(bytes in stream(), cuts in prop::collection::vec(any::<usize>(), 0..8)) {
        let whole = read(EventParser::new(), [bytes.as_slice()]);
        prop_assert_eq!(&read(EventParser::new(), split(&bytes, &cuts)), &whole);
        prop_assert_eq!(&read(EventParser::new(), bytes.chunks(1)), &whole);
    }

    #[test]
    fn chunking_does_not_change_a_limited_result(
        bytes in stream(),
        cuts in prop::collection::vec(any::<usize>(), 0..8),
        limit in 0_usize..48,
    ) {
        let whole = read(EventParser::with_limit(limit), [bytes.as_slice()]);
        prop_assert_eq!(&read(EventParser::with_limit(limit), split(&bytes, &cuts)), &whole);
        prop_assert_eq!(&read(EventParser::with_limit(limit), bytes.chunks(1)), &whole);
    }

    #[test]
    fn a_mailbox_stream_reads_back(
        messages in prop::collection::vec((value(), value(), "[^\r\n]{1,64}"), 0..8),
        retry in any::<u32>(),
        cuts in prop::collection::vec(any::<usize>(), 0..8),
    ) {
        // The format of keripy's MailboxIterable.
        let mut written = format!("retry: {retry}\n\n");
        for (id, topic, data) in &messages {
            write!(written, "id: {id}\nevent: {topic}\nretry: {retry}\ndata: {data}\n\n").map_err(|error| TestCaseError::fail(error.to_string()))?;
        }
        let (events, last_event_id, read_retry, error) = read(EventParser::new(), split(written.as_bytes(), &cuts));
        let expected: Vec<Event> = messages
            .iter()
            .map(|(id, topic, data)| Event::new(Some(id.clone()), topic.clone(), data.clone()))
            .collect();
        prop_assert_eq!(events, expected);
        prop_assert_eq!(last_event_id, messages.last().map(|(id, _, _)| id.clone()));
        prop_assert_eq!(read_retry, Some(core::time::Duration::from_millis(u64::from(retry))));
        prop_assert_eq!(error, None);
    }

    #[test]
    fn the_limit_holds(bytes in stream(), limit in 0_usize..48, size in 1_usize..9) {
        let mut parser = EventParser::with_limit(limit);
        for chunk in bytes.chunks(size) {
            let Ok(events) = parser.feed(chunk) else { break };
            prop_assert!(parser.buffered() <= limit);
            prop_assert!(parser.last_event_id().map_or(0, str::len) <= limit);
            for event in events {
                prop_assert!(event.data().len() + event.name().len() <= limit);
            }
        }
    }

    #[test]
    fn an_event_over_the_limit_fails(limit in 0_usize..64, extra in 1_usize..16, size in 1_usize..9) {
        let line = format!("data: {}\n\n", "x".repeat(limit + extra));
        let outcome = read(EventParser::with_limit(limit), line.as_bytes().chunks(size));
        prop_assert_eq!(outcome.0, Vec::new());
        prop_assert_eq!(outcome.3, Some(SseError::EventTooLarge { limit }));
    }

    #[test]
    fn arbitrary_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..512), size in 1_usize..17) {
        let _ = read(EventParser::with_limit(64), bytes.chunks(size));
        let _ = read(EventParser::new(), [bytes.as_slice()]);
    }
}

#[test]
fn an_error_stops_the_parser() -> Result<(), Box<dyn Error>> {
    let mut parser = EventParser::with_limit(8);
    assert_eq!(
        parser.feed(
            b"data: 1

"
        )?,
        [Event::new(None, "", "1")]
    );
    assert_eq!(parser.feed(b"data: 123"), Err(SseError::EventTooLarge { limit: 8 }));
    assert_eq!(
        parser.feed(
            b"

"
        ),
        Err(SseError::EventTooLarge { limit: 8 })
    );
    assert_eq!(parser.buffered(), 0);
    assert_eq!(parser.finish(), Err(SseError::EventTooLarge { limit: 8 }));
    Ok(())
}
