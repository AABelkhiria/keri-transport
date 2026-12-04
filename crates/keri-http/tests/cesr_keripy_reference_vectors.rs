//! Replays keripy's CESR-over-HTTP vectors: the requests its client sends and what its server
//! assembles from them.

use std::error::Error;
use std::fs;
use std::path::Path;

use keri_http::cesr::{self, CesrError};
use keri_http::header::{HeaderName, HeaderValue, Headers, MAX_HEADER_VALUE_BYTES};
use keri_http::media::{CESR_ATTACHMENT, CESR_DESTINATION};
use keri_http::url::RequestUrl;
use serde::Deserialize;

type TestResult = Result<(), Box<dyn Error>>;

#[derive(Deserialize)]
struct Fixture {
    schema_version: u32,
    reference_version: String,
    client: Vec<ClientCase>,
    server: Vec<ServerCase>,
}

#[derive(Deserialize)]
struct ClientCase {
    name: String,
    stream_hex: String,
    destination: String,
    extra_headers: Vec<(String, String)>,
    keripy: ClientOutcome,
}

#[derive(Deserialize)]
struct ClientOutcome {
    requests: Vec<SentRequest>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct SentRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body_hex: String,
}

#[derive(Deserialize)]
struct ServerCase {
    name: String,
    headers: Vec<(String, String)>,
    body_hex: String,
    keripy: ServerOutcome,
}

#[derive(Deserialize)]
struct ServerOutcome {
    status: u16,
    stream_hex: String,
}

/// keripy reads a message that is not JSON as an error; this crate does not parse messages.
const ACCEPTED_THOUGH_NOT_JSON: &[&str] = &["message_not_json"];

fn fixture() -> Result<Fixture, Box<dyn Error>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/cesr-requests-keripy/v1.json");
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

fn headers(pairs: &[(String, String)]) -> Result<Headers, Box<dyn Error>> {
    Ok(Headers::from_pairs(
        pairs
            .iter()
            .map(|(name, value)| Ok((HeaderName::new(name.as_str())?, HeaderValue::new(value)?)))
            .collect::<Result<Vec<_>, Box<dyn Error>>>()?,
    )?)
}

/// Whether a Rust refusal is the one keripy's exception stands for.
fn same_refusal(keripy: &str, error: &CesrError) -> bool {
    match keripy {
        "ShortageError" => matches!(error, CesrError::EmptyStream),
        "ColdStartError" => matches!(error, CesrError::ColdStart { .. }),
        "ExtractionError" => matches!(error, CesrError::Shortage { .. }),
        "VersionError" | "ProtocolError" | "KindError" => matches!(error, CesrError::VersionString { .. }),
        // keripy finds these when it fails to deserialize what the version string delimits.
        "DeserializeError" => matches!(
            error,
            CesrError::Truncated { .. } | CesrError::VersionString { .. } | CesrError::ColdStart { .. }
        ),
        _ => false,
    }
}

#[test]
fn split_and_to_request_send_what_keripy_sends() -> TestResult {
    let fixture = fixture()?;
    let mut sent = 0;
    for case in &fixture.client {
        let stream = hex(&case.stream_hex)?;
        let result = cesr::split(&stream);
        if let Some(error) = &case.keripy.error {
            if ACCEPTED_THOUGH_NOT_JSON.contains(&case.name.as_str()) {
                assert!(result.is_ok(), "{}", case.name);
                continue;
            }
            match result {
                Err(refusal) => assert!(same_refusal(error, &refusal), "{}: {error} vs {refusal}", case.name),
                Ok(_) => return Err(format!("{}: keripy raised {error}, split succeeded", case.name).into()),
            }
            continue;
        }
        let messages = result?;
        assert_eq!(messages.len(), case.keripy.requests.len(), "{}", case.name);
        let extra = headers(&case.extra_headers)?;
        for (message, request) in messages.iter().zip(&case.keripy.requests) {
            sent += 1;
            let body = hex(&request.body_hex)?;
            assert_eq!(message.body(), body.as_slice(), "{}", case.name);
            assert_eq!(request.method, "POST");
            // The transport writes Content-Length; keripy's must be the body's length.
            let expected: Vec<&(String, String)> = request
                .headers
                .iter()
                .filter(|(name, _)| name != "Content-Length")
                .collect();
            let length = request.headers.iter().find(|(name, _)| name == "Content-Length");
            assert_eq!(
                length.map(|(_, value)| value.as_str()),
                Some(body.len().to_string().as_str())
            );
            let attachment = request
                .headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(CESR_ATTACHMENT))
                .map(|(_, value)| value.as_bytes());
            assert_eq!(Some(message.attachments()), attachment, "{}", case.name);

            let url = RequestUrl::new(format!("http://keripy.example{}", request.path))?;
            let built = message.to_request(url, Some(&case.destination), &extra)?;
            assert_eq!(built.body(), Some(body.as_slice()), "{}", case.name);
            assert_eq!(built.url().path(), request.path);
            let rust: Vec<(&str, &str)> = built
                .headers()
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str()))
                .collect();
            let keripy: Vec<(&str, &str)> = expected
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str()))
                .collect();
            assert_eq!(rust, keripy, "{}", case.name);
        }
        assert_eq!(reassembled(&messages)?, stream, "{}", case.name);
    }
    assert!(sent >= 10, "only {sent} requests were compared");
    Ok(())
}

fn reassembled(messages: &[cesr::CesrMessage<'_>]) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut stream = Vec::new();
    for message in messages {
        let attachment = std::str::from_utf8(message.attachments())?;
        stream.extend(cesr::assemble(
            Some("application/cesr+json"),
            Some(attachment),
            message.body(),
        )?);
    }
    Ok(stream)
}

#[test]
fn an_attachment_above_the_header_limit_cannot_be_a_header() -> TestResult {
    let fixture = fixture()?;
    let case = fixture.client.first().ok_or("no case")?;
    let mut stream = hex(&case.stream_hex)?;
    stream.extend(core::iter::repeat_n(b'A', MAX_HEADER_VALUE_BYTES + 4));
    let messages = cesr::split(&stream)?;
    let message = messages.last().ok_or("no message")?;
    let url = RequestUrl::new("http://keripy.example/")?;
    assert!(matches!(
        message.to_request(url, None, &Headers::new()),
        Err(CesrError::AttachmentTooLarge {
            maximum: MAX_HEADER_VALUE_BYTES,
            ..
        })
    ));
    Ok(())
}

#[test]
fn assemble_answers_as_keripy_does() -> TestResult {
    let fixture = fixture()?;
    let mut posted = Vec::new();
    for case in &fixture.server {
        let received = Headers::received(case.headers.iter().map(|(name, value)| (name.as_str(), value.as_str())));
        let body = hex(&case.body_hex)?;
        let result = cesr::assemble(received.get("content-type"), received.get(CESR_ATTACHMENT), &body);
        let keripy = hex(&case.keripy.stream_hex)?;
        match (case.name.as_str(), case.keripy.status) {
            // keripy serializes the parsed body again; this crate keeps the bytes received.
            ("body_with_whitespace", 204) => {
                let stream = result?;
                assert!(stream.starts_with(&body));
                assert_ne!(stream, keripy);
            }
            // keripy refuses a body that is not JSON before it looks for the attachment.
            ("body_not_json", 400) => assert!(result?.starts_with(&body)),
            ("body_not_json_and_missing_attachment", 400) => {
                assert!(matches!(result, Err(CesrError::MissingAttachment)));
            }
            (_, 204) => {
                let stream = result?;
                assert_eq!(stream, keripy, "{}", case.name);
                if case.name.starts_with("three_messages_") {
                    posted.extend(stream);
                }
            }
            (name, status) => {
                let error = result
                    .err()
                    .ok_or_else(|| format!("{name}: keripy answered {status}"))?;
                assert_eq!(
                    error.status().map(keri_http::message::StatusCode::as_u16),
                    Some(status),
                    "{name}"
                );
            }
        }
    }
    let original = fixture
        .client
        .iter()
        .find(|case| case.name == "three_messages")
        .ok_or("case missing")?;
    assert_eq!(posted, hex(&original.stream_hex)?);
    Ok(())
}

#[test]
fn destination_is_optional_and_named_as_keripy_names_it() -> TestResult {
    let fixture = fixture()?;
    let case = fixture.client.first().ok_or("no case")?;
    let stream = hex(&case.stream_hex)?;
    let messages = cesr::split(&stream)?;
    let message = messages.first().ok_or("no message")?;
    let url = RequestUrl::new("http://keripy.example/")?;
    let request = message.to_request(url, None, &Headers::new())?;
    assert!(!request.headers().contains(CESR_DESTINATION));
    assert_eq!(request.headers().len(), 2);
    Ok(())
}
