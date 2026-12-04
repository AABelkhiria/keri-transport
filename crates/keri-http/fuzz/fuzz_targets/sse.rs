#![no_main]
#![forbid(unsafe_code)]

//! Arbitrary event streams read the same whole, split in two and byte by byte, and the parser
//! never holds more than its limit.

use keri_http::sse::{Event, EventParser, SseError};
use libfuzzer_sys::fuzz_target;

type Outcome = (
    Vec<Event>,
    Option<String>,
    Option<core::time::Duration>,
    Option<SseError>,
);

fn read<'a>(limit: usize, chunks: impl IntoIterator<Item = &'a [u8]>) -> Outcome {
    let mut parser = EventParser::with_limit(limit);
    let mut events = Vec::new();
    let mut error = None;
    for chunk in chunks {
        let result = parser.feed(chunk);
        assert!(parser.buffered() <= limit, "the parser holds more than its limit");
        assert!(
            parser.last_event_id().map_or(0, str::len) <= limit,
            "the last event id passes the limit"
        );
        match result {
            Ok(more) => {
                for event in &more {
                    assert!(!event.data().is_empty(), "an event without data was dispatched");
                    assert!(
                        event.data().len() + event.name().len() <= limit,
                        "an event passes the limit"
                    );
                }
                events.extend(more);
            }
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

fuzz_target!(|data: &[u8]| {
    let Some((&selector, stream)) = data.split_first() else {
        return;
    };
    let limit = usize::from(selector) * 4;
    let Some((head, tail)) = stream.split_at_checked(usize::from(selector) % (stream.len() + 1)) else {
        return;
    };
    let whole = read(limit, [stream]);
    assert_eq!(read(limit, [head, tail]), whole, "a split changed the result");
    assert_eq!(
        read(limit, stream.chunks(1)),
        whole,
        "reading byte by byte changed the result"
    );
    let unlimited = read(usize::MAX, [stream]);
    assert_eq!(
        read(usize::MAX, [head, tail]),
        unlimited,
        "a split changed the unlimited result"
    );
});
