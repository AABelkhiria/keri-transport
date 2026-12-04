#![no_main]

//! Fuzzes what a server controls: header lines through `SingleValuedHeaders::collect`, and a
//! chunked body, whose streamed and executed forms must agree with each other and the limit.

use std::collections::HashMap;

use keri_http_client::keri_http::header::{HeaderName, Headers, MAX_HEADERS};
use keri_http_client::keri_http::message::{Method, Request, StatusCode};
use keri_http_client::keri_http::url::RequestUrl;
use keri_http_client::{ScriptedStream, ScriptedTransport, SingleValuedHeaders, Transport, TransportError};
use libfuzzer_sys::fuzz_target;

/// Polls a future that is ready on its first poll to completion.
fn block_on<F: core::future::Future>(future: F) -> F::Output {
    use core::task::{Context, Poll, Waker};
    let mut future = Box::pin(future);
    let mut context = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
    }
}

/// Splits input into `(name, value)` lines: `name:value`, one per `\n`.
fn lines(data: &[u8]) -> Vec<(String, Vec<u8>)> {
    data.split(|byte| *byte == b'\n')
        .filter_map(|line| {
            let colon = line.iter().position(|byte| *byte == b':')?;
            let name = String::from_utf8_lossy(line.get(..colon)?).into_owned();
            let value = line.get(colon + 1..)?.to_vec();
            Some((name, value))
        })
        .collect()
}

fuzz_target!(|data: &[u8]| {
    let [selector, limit_byte, rest @ ..] = data else {
        return;
    };

    // Header lines.
    let mut rule = SingleValuedHeaders::default();
    if selector & 1 == 1
        && let Ok(name) = HeaderName::new("Signature")
    {
        rule = rule.with(name);
    }
    let received = lines(rest);
    match rule.collect(received.iter().map(|(name, value)| (name.as_str(), value.as_slice()))) {
        Ok(headers) => {
            assert!(headers.len() <= MAX_HEADERS);
            let mut counts: HashMap<String, usize> = HashMap::new();
            for (name, _) in &received {
                *counts.entry(name.to_ascii_lowercase()).or_default() += 1;
            }
            for (name, value) in &headers {
                assert!(received.iter().any(|(sent, _)| name.matches(sent)));
                assert!(!value.as_str().contains(['\r', '\n']));
                // A single-valued header was sent once.
                if rule.contains(name.as_str()) {
                    assert_eq!(counts.get(&name.as_str().to_ascii_lowercase()), Some(&1));
                }
            }
        }
        Err(error) => {
            assert!(
                matches!(
                    error,
                    TransportError::Http { .. } | TransportError::InvalidResponse { .. }
                ),
                "{error:?}"
            );
            assert!(!error.to_string().is_empty());
        }
    }

    // A chunked body.
    let chunks: Vec<&[u8]> = rest.split(|byte| *byte == b'\n').collect();
    let limit = usize::from(*limit_byte) * 4;
    let failing = selector & 2 == 2;
    let Ok(status) = StatusCode::new(200) else {
        return;
    };
    let script = || {
        let mut stream = ScriptedStream::new(status, Headers::new());
        for chunk in &chunks {
            stream = stream.chunk(chunk.to_vec());
        }
        if failing {
            stream = stream.fail(TransportError::connect("reset"));
        }
        stream
    };
    let transport = ScriptedTransport::new().stream(script()).stream(script());
    let Ok(url) = RequestUrl::new("https://witness.example/events") else {
        return;
    };
    let Ok(request) = Request::builder(Method::Get, url).response_limit(limit).build() else {
        return;
    };

    let mut streamed = Vec::new();
    let mut stream_failed = false;
    if let Ok(mut opened) = block_on(transport.open(request.clone())) {
        loop {
            match block_on(opened.next_chunk()) {
                Ok(Some(chunk)) => {
                    assert!(!chunk.is_empty());
                    streamed.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(_) => {
                    stream_failed = true;
                    break;
                }
            }
        }
    }
    let whole: Vec<u8> = chunks.concat();
    // A stream has no total limit: everything arrives.
    assert_eq!(streamed, whole);
    assert_eq!(stream_failed, failing);

    match block_on(transport.execute(request)) {
        Ok(response) => {
            assert!(!failing);
            assert!(response.body().len() <= limit);
            assert_eq!(response.body(), whole.as_slice());
        }
        Err(TransportError::ResponseBodyTooLarge {
            limit: reported,
            actual,
        }) => {
            assert_eq!(reported, limit);
            assert!(actual > limit);
        }
        Err(TransportError::Connect { .. }) => assert!(failing && whole.len() <= limit),
        Err(other) => panic!("unexpected error: {other:?}"),
    }
});
