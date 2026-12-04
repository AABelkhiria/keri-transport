//! Invariants of the scripted transport and of streamed responses.

#[path = "support/cases.rs"]
mod cases;
#[path = "support/executor.rs"]
mod executor;

use keri_http_client::keri_http::header::Headers;
use keri_http_client::keri_http::message::{Method, Request, Response, StatusCode};
use keri_http_client::keri_http::url::RequestUrl;
use keri_http_client::{ScriptedStream, ScriptedTransport, Transport, TransportError};
use proptest::prelude::*;

use crate::cases::{fail, method_of};
use crate::executor::block_on;

fn request(method: Method, path: &str, limit: Option<usize>) -> Result<Request, TestCaseError> {
    let mut builder = Request::builder(
        method,
        RequestUrl::new(format!("https://witness.example{path}")).map_err(fail)?,
    );
    if let Some(limit) = limit {
        builder = builder.response_limit(limit);
    }
    builder.build().map_err(fail)
}

proptest! {
    #[test]
    fn the_response_limit_is_enforced_exactly(size in 0_usize..512, limit in 0_usize..512) {
        let transport = ScriptedTransport::new().respond(
            Response::new(StatusCode::new(200).map_err(fail)?, Headers::new(), vec![7_u8; size]).map_err(fail)?,
        );
        match block_on(transport.execute(request(Method::Get, "/a", Some(limit))?)) {
            Ok(response) => {
                prop_assert!(size <= limit);
                prop_assert_eq!(response.body().len(), size);
            }
            Err(error) => {
                prop_assert!(size > limit);
                let is_too_large = matches!(error, TransportError::ResponseBodyTooLarge { .. });
                prop_assert!(is_too_large);
            }
        }
    }

    /// Every request is recorded, and running out is an error rather than a hang.
    #[test]
    fn the_script_is_served_in_order(scripted in 0_usize..6, issued in 0_usize..8) {
        let transport = ScriptedTransport::new();
        for index in 0..scripted {
            let marker = u8::try_from(index).map_err(fail)?;
            transport.push_response(
                Response::new(StatusCode::new(200).map_err(fail)?, Headers::new(), vec![marker]).map_err(fail)?,
            );
        }
        prop_assert_eq!(transport.remaining(), scripted);

        for index in 0..issued {
            match block_on(transport.execute(request(method_of(index), &format!("/{index}"), None)?)) {
                Ok(response) => {
                    prop_assert!(index < scripted);
                    prop_assert_eq!(response.body(), &[u8::try_from(index).map_err(fail)?]);
                }
                Err(error) => {
                    prop_assert!(index >= scripted);
                    let is_exhausted = matches!(error, TransportError::ScriptExhausted { .. });
                    prop_assert!(is_exhausted);
                }
            }
        }

        prop_assert_eq!(transport.answered(), issued);
        prop_assert_eq!(transport.remaining(), scripted.saturating_sub(issued));
        for (index, recorded) in transport.recorded().iter().enumerate() {
            prop_assert_eq!(recorded.url().path(), format!("/{index}"));
            prop_assert_eq!(recorded.method(), method_of(index));
        }
    }

    #[test]
    fn dropped_futures_do_nothing(dropped in 0_usize..5) {
        let transport = ScriptedTransport::new().respond(
            Response::new(StatusCode::new(200).map_err(fail)?, Headers::new(), b"kept".to_vec()).map_err(fail)?,
        );
        for index in 0..dropped {
            drop(transport.execute(request(Method::Get, &format!("/dropped-{index}"), None)?));
            drop(transport.open(request(Method::Get, &format!("/dropped-{index}"), None)?));
        }
        prop_assert_eq!(transport.answered(), 0);
        prop_assert_eq!(transport.remaining(), 1);
        let response = block_on(transport.execute(request(Method::Get, "/kept", None)?)).map_err(fail)?;
        prop_assert_eq!(response.body(), b"kept");
    }

    #[test]
    fn a_stream_yields_its_chunks_and_collects_to_their_concatenation(
        chunks in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..64), 0..12),
        failing in any::<bool>(),
        limit in 0_usize..800,
    ) {
        let script = || -> Result<ScriptedStream, TestCaseError> {
            let mut stream = ScriptedStream::new(StatusCode::new(200).map_err(fail)?, Headers::new());
            for chunk in &chunks {
                stream = stream.chunk(chunk.clone());
            }
            if failing {
                stream = stream.fail(TransportError::connect("reset"));
            }
            Ok(stream)
        };
        let transport = ScriptedTransport::new().stream(script()?).stream(script()?);

        let mut opened = block_on(transport.open(request(Method::Get, "/events", Some(0))?)).map_err(fail)?;
        let mut delivered = Vec::new();
        let end = loop {
            match block_on(opened.next_chunk()) {
                Ok(Some(chunk)) => {
                    prop_assert!(!chunk.is_empty());
                    delivered.push(chunk);
                }
                other => break other,
            }
        };
        let expected: Vec<Vec<u8>> = chunks.iter().filter(|chunk| !chunk.is_empty()).cloned().collect();
        prop_assert_eq!(&delivered, &expected);
        if failing {
            let is_connect = matches!(end, Err(TransportError::Connect { .. }));
            prop_assert!(is_connect);
        } else {
            prop_assert!(matches!(end, Ok(None)));
        }

        let whole: Vec<u8> = chunks.concat();
        match block_on(transport.execute(request(Method::Get, "/events", Some(limit))?)) {
            Ok(response) => {
                prop_assert!(!failing);
                prop_assert!(whole.len() <= limit);
                prop_assert_eq!(response.body(), whole.as_slice());
            }
            Err(TransportError::ResponseBodyTooLarge { limit: reported, actual }) => {
                prop_assert_eq!(reported, limit);
                prop_assert!(actual > limit && actual <= whole.len());
            }
            Err(TransportError::Connect { .. }) => {
                prop_assert!(failing);
                prop_assert!(whole.len() <= limit);
            }
            Err(other) => return Err(fail(other)),
        }
    }
}
