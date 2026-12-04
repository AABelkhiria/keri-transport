//! Replays what keripy's `HttpEnd` answers through the ingest router.

use core::future::{Future, ready};
use std::error::Error;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use keri_http_server::Refusal;
use keri_http_server::axum::body::Body;
use keri_http_server::axum::http::Request;
use keri_http_server::ingest::{self, Destinations, Reply, Sink};
use serde::Deserialize;
use tower::ServiceExt;

type TestResult = Result<(), Box<dyn Error>>;

/// A status and the stream delivered, if any.
type Outcome = (u16, Option<Vec<u8>>);

#[derive(Deserialize)]
struct Fixture {
    schema_version: u32,
    reference_version: String,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    method: String,
    headers: Vec<(String, String)>,
    body_hex: String,
    status: u16,
    stream_hex: String,
}

/// Holds the stream the last request delivered.
#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Option<Vec<u8>>>>);

impl Recorder {
    fn take(&self) -> Result<Option<Vec<u8>>, Box<dyn Error>> {
        Ok(self.0.lock().map_err(|_| "recorder poisoned")?.take())
    }
}

impl Destinations for Recorder {
    type Sink = Self;

    fn resolve(&self, _destination: Option<&str>) -> impl Future<Output = Result<Self, Refusal>> + Send {
        ready(Ok(self.clone()))
    }
}

impl Sink for Recorder {
    fn deliver(self, stream: Vec<u8>) -> impl Future<Output = Result<Reply, Refusal>> + Send {
        ready(match self.0.lock() {
            Ok(mut delivered) => {
                *delivered = Some(stream);
                Ok(Reply::Accepted)
            }
            Err(_) => Err(Refusal::internal()),
        })
    }
}

fn fixture() -> Result<Fixture, Box<dyn Error>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/http-end-keripy/v1.json");
    let fixture: Fixture = serde_json::from_str(&fs::read_to_string(path)?)?;
    if fixture.schema_version != 1 || fixture.reference_version != "1.3.6" {
        return Err("unexpected fixture version".into());
    }
    Ok(fixture)
}

fn hex(text: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    text.as_bytes()
        .chunks(2)
        .map(|pair| Ok(u8::from_str_radix(std::str::from_utf8(pair)?, 16)?))
        .collect()
}

/// The body followed by the attachment header, as received.
fn as_received(case: &Case) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut stream = hex(&case.body_hex)?;
    let attachment = case
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("CESR-ATTACHMENT"))
        .ok_or("no attachment")?;
    stream.extend(attachment.1.as_bytes());
    Ok(stream)
}

/// The status and delivered stream this crate answers with, where it differs from keripy.
fn differs(case: &Case) -> Result<Option<Outcome>, Box<dyn Error>> {
    Ok(match case.name.as_str() {
        // The body is passed on as received, unparsed: keripy serializes it again, failing on JSON
        // that is not a KERI message.
        "body_with_whitespace" | "json_not_a_message" => Some((204, Some(as_received(case)?))),
        // A body after a byte order mark is not JSON here; keripy's decoder drops the mark.
        // An empty stream is refused; keripy accepts it and parses nothing.
        "body_with_byte_order_mark" | "put_empty" => Some((400, None)),
        // The sink chooses the answer; keripy answers these with 200.
        "mailbox_query" | "receipt" => Some((204, Some(hex(&case.stream_hex)?))),
        _ => None,
    })
}

#[tokio::test]
async fn the_router_answers_as_keripy_does() -> TestResult {
    let fixture = fixture()?;
    let recorder = Recorder::default();
    let router = ingest::router(Arc::new(recorder.clone()));
    let mut posted = Vec::new();
    let mut put = None;
    for case in &fixture.cases {
        let mut request = Request::builder().method(case.method.as_str()).uri("/");
        for (name, value) in &case.headers {
            request = request.header(name, value);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::from(hex(&case.body_hex)?))?)
            .await?;
        let delivered = recorder.take()?;
        let keripy: Outcome = (
            case.status,
            (case.status < 300).then(|| hex(&case.stream_hex)).transpose()?,
        );
        let expected = differs(case)?.unwrap_or(keripy);
        assert_eq!(response.status().as_u16(), expected.0, "{}", case.name);
        assert_eq!(delivered, expected.1, "{}", case.name);
        if case.name.starts_with("three_messages_") {
            posted.extend(delivered.ok_or("nothing delivered")?);
        } else if case.name == "put_three_messages" {
            put = delivered;
        }
    }
    assert_eq!(Some(posted), put);
    Ok(())
}
