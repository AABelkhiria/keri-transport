//! A CESR stream posted message by message, and a mailbox read as events, through a scripted
//! transport.

#[path = "support/executor.rs"]
mod executor;

use std::error::Error;

use executor::block_on;
use keri_http_client::cesr::{PostError, post_stream};
use keri_http_client::events::{EventStream, EventStreamError};
use keri_http_client::keri_http::header::{HeaderName, HeaderValue, Headers};
use keri_http_client::keri_http::media::{CESR_JSON, EVENT_STREAM};
use keri_http_client::keri_http::message::{Method, Request, Response, StatusCode};
use keri_http_client::keri_http::sse::{EventParser, SseError};
use keri_http_client::keri_http::url::RequestUrl;
use keri_http_client::{ScriptedStream, ScriptedTransport, Transport, TransportError};

const FIRST: &str = r#"{"v":"KERI10JSON00002b_","t":"icp","d":"E"}"#;
const SECOND: &str = r#"{"v":"KERI10JSON00002b_","t":"ixn","d":"F"}"#;

fn url() -> Result<RequestUrl, Box<dyn Error>> {
    Ok(RequestUrl::new("https://witness.example/receipts")?)
}

fn answer(code: u16) -> Result<Response, Box<dyn Error>> {
    Ok(Response::new(StatusCode::new(code)?, Headers::new(), Vec::new())?)
}

fn mailbox() -> Result<ScriptedStream, Box<dyn Error>> {
    let headers = Headers::from_pairs([(HeaderName::new("Content-Type")?, HeaderValue::new(EVENT_STREAM)?)])?;
    Ok(ScriptedStream::new(StatusCode::new(200)?, headers))
}

fn poll() -> Result<Request, Box<dyn Error>> {
    Ok(Request::builder(Method::Post, RequestUrl::new("https://witness.example/mbx")?).build()?)
}

#[test]
fn each_message_is_posted_with_its_attachments() -> Result<(), Box<dyn Error>> {
    let transport = ScriptedTransport::new().respond(answer(204)?).respond(answer(202)?);
    let stream = format!("{FIRST}-AABAA{SECOND}-AABAB");
    let extra = Headers::from_pairs([(HeaderName::new("Authorization")?, HeaderValue::new("123456")?)])?;

    let responses = block_on(post_stream(
        &transport,
        &url()?,
        stream.as_bytes(),
        Some("EDest"),
        &extra,
    ))?;

    let statuses: Vec<u16> = responses.iter().map(|response| response.status().as_u16()).collect();
    assert_eq!(statuses, [204, 202]);
    let sent = transport.recorded();
    let seen: Vec<(Option<&[u8]>, Option<&str>)> = sent
        .iter()
        .map(|request| (request.body(), request.headers().get("cesr-attachment")))
        .collect();
    assert_eq!(
        seen,
        [
            (Some(FIRST.as_bytes()), Some("-AABAA")),
            (Some(SECOND.as_bytes()), Some("-AABAB"))
        ]
    );
    for request in &sent {
        assert_eq!(request.method(), Method::Post);
        assert_eq!(request.url().path(), "/receipts");
        assert_eq!(request.headers().get("content-type"), Some(CESR_JSON));
        assert_eq!(request.headers().get("cesr-destination"), Some("EDest"));
        assert_eq!(request.headers().get("authorization"), Some("123456"));
    }
    Ok(())
}

#[test]
fn a_malformed_stream_sends_nothing() -> Result<(), Box<dyn Error>> {
    let transport = ScriptedTransport::new().respond(answer(204)?);
    let stream = format!("{FIRST}-AABAA{{\"v\":\"KERI10JSON0000ff_\"}}");

    let outcome = block_on(post_stream(
        &transport,
        &url()?,
        stream.as_bytes(),
        None,
        &Headers::new(),
    ));

    assert!(matches!(outcome, Err(PostError::Stream { .. })));
    assert_eq!(transport.answered(), 0);
    Ok(())
}

#[test]
fn a_failed_request_stops_the_stream_and_says_how_far_it_got() -> Result<(), Box<dyn Error>> {
    let transport = ScriptedTransport::new()
        .respond(answer(204)?)
        .fail(TransportError::connect("reset"))
        .respond(answer(204)?);
    let stream = format!("{FIRST}-AABAA{SECOND}-AABAB{FIRST}-AABAC");

    let outcome = block_on(post_stream(
        &transport,
        &url()?,
        stream.as_bytes(),
        None,
        &Headers::new(),
    ));

    assert!(matches!(outcome, Err(PostError::Transport { answered: 1, .. })));
    assert_eq!(transport.answered(), 2);
    Ok(())
}

#[test]
fn a_mailbox_is_read_event_by_event_across_chunks() -> Result<(), Box<dyn Error>> {
    let transport = ScriptedTransport::new().stream(
        mailbox()?
            .chunk("retry: 5000\n\n")
            .chunk(format!("id: 0\nevent: /receipt\nretry: 5000\ndata: {FIRST}-AAB"))
            .chunk(format!(
                "AA\n\nid: 1\nevent: /replay\nretry: 5000\ndata: {SECOND}\n\nid: 2\nevent: /cut"
            )),
    );

    let mut events = block_on(EventStream::open(&transport, poll()?))?;
    assert_eq!(events.status().as_u16(), 200);
    assert_eq!(events.headers().get("content-type"), Some(EVENT_STREAM));

    let first = block_on(events.next_event())?.ok_or("no first event")?;
    assert_eq!((first.id(), first.name()), (Some("0"), "/receipt"));
    assert_eq!(first.data(), format!("{FIRST}-AABAA"));
    let second = block_on(events.next_event())?.ok_or("no second event")?;
    assert_eq!(
        (second.id(), second.name(), second.data()),
        (Some("1"), "/replay", SECOND)
    );
    // The event cut off by the end of the stream is dropped, though its id was read.
    assert!(block_on(events.next_event())?.is_none());
    assert_eq!(events.last_event_id(), Some("2"));
    assert_eq!(events.retry(), Some(core::time::Duration::from_millis(5000)));
    Ok(())
}

#[test]
fn a_broken_or_oversized_stream_is_a_typed_failure() -> Result<(), Box<dyn Error>> {
    let transport = ScriptedTransport::new()
        .stream(
            mailbox()?
                .chunk("id: 0\nevent: /receipt\ndata: one\n\n")
                .fail(TransportError::connect("reset")),
        )
        .stream(mailbox()?.chunk("data: 0123456789abcdef\n\n"));

    let mut broken = block_on(EventStream::open(&transport, poll()?))?;
    assert!(block_on(broken.next_event())?.is_some());
    assert!(matches!(
        block_on(broken.next_event()),
        Err(EventStreamError::Transport { .. })
    ));

    let stream = block_on(transport.open(poll()?))?;
    let mut bounded = EventStream::with_parser(stream, EventParser::with_limit(8));
    assert!(matches!(
        block_on(bounded.next_event()),
        Err(EventStreamError::Events {
            source: SseError::EventTooLarge { limit: 8 }
        })
    ));
    Ok(())
}
