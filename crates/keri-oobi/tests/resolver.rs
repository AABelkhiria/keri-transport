//! Resolution over a scripted transport.

mod support;

use core::time::Duration;
use std::error::Error;
use std::sync::Arc;

use keri_oobi::keri_http::header::{HeaderName, HeaderValue, Headers};
use keri_oobi::keri_http::media;
use keri_oobi::keri_http::message::{Method, Response, StatusCode};
use keri_oobi::keri_http_client::{ScriptedTransport, TransportError};
use keri_oobi::moment::Moment;
use keri_oobi::oobiery::Oobiery;
use keri_oobi::record::State;
use keri_oobi::resolver::Resolver;
use keri_oobi::store::MemoryOobiStore;
use support::Recorder;

type Outcome = Result<(), Box<dyn Error>>;

const WITNESS: &str = "http://a.example/oobi/EA/witness/BW";

fn at(seconds: u64) -> Moment {
    Moment::from_unix_micros(seconds * 1_000_000)
}

fn response(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Result<Response, Box<dyn Error>> {
    let mut held = Headers::new();
    for (name, value) in headers {
        held.insert(HeaderName::new(*name)?, HeaderValue::new(value)?)?;
    }
    Ok(Response::new(StatusCode::new(status)?, held, body.to_vec())?)
}

fn resolver(transport: &Arc<ScriptedTransport>) -> Resolver<MemoryOobiStore, Recorder> {
    let transport: Arc<ScriptedTransport> = Arc::clone(transport);
    Resolver::new(Oobiery::new(MemoryOobiStore::new()), Recorder::default(), transport).concurrency(1)
}

#[tokio::test]
async fn an_oobi_is_fetched_and_what_it_serves_is_handled() -> Outcome {
    let cesr = [("Content-Type", media::JSON_CESR), (media::KERI_AID, "EA")];
    let transport = Arc::new(ScriptedTransport::new().respond(response(200, &cesr, b"stream")?));
    let mut resolver = resolver(&transport)
        .deadline(Duration::from_secs(5))
        .response_limit(1024);
    resolver.queue(WITNESS, Some("Alice"), at(0))?;
    let cues = resolver.round(at(1)).await?;
    assert_eq!(
        cues.iter().map(|cue| (cue.state, cue.url.as_str())).collect::<Vec<_>>(),
        [(State::Resolved, WITNESS)]
    );
    assert_eq!(resolver.handler().streams, [(WITNESS.to_owned(), b"stream".to_vec())]);
    assert_eq!(
        resolver.handler().contacts,
        [("EA".to_owned(), "Alice".to_owned(), WITNESS.to_owned())]
    );

    let request = transport.last_request().ok_or("no request")?;
    assert_eq!((request.method(), request.url().as_str()), (Method::Get, WITNESS));
    assert_eq!(
        (request.deadline(), request.response_limit()),
        (Some(Duration::from_secs(5)), 1024)
    );
    assert_eq!(resolver.round(at(2)).await?, []);
    assert_eq!(transport.answered(), 1);
    Ok(())
}

#[tokio::test]
async fn a_failed_request_is_retried_until_it_fails_for_good() -> Outcome {
    let transport = Arc::new(ScriptedTransport::new());
    let mut resolver = resolver(&transport);
    resolver.queue(WITNESS, None, at(0))?;
    let mut settled = Vec::new();
    for round in 0..8 {
        if round % 2 == 0 {
            transport.push_failure(TransportError::connect("no route"));
        } else {
            transport.push_response(response(404, &[], b"")?);
        }
        settled.extend(resolver.round(at(31 * (round + 1))).await?);
    }
    assert_eq!(settled.iter().map(|cue| cue.state).collect::<Vec<_>>(), [State::Failed]);
    assert_eq!(transport.answered(), 4, "one request and three retries");
    assert_eq!(
        resolver.oobiery().settled(WITNESS)?.map(|record| record.retries),
        Some(3)
    );
    Ok(())
}

#[tokio::test]
async fn a_multi_oobi_fans_out_across_rounds() -> Outcome {
    let multi = "http://a.example/oobi/EA/witness";
    let children = [
        "http://b.example/oobi/EA/witness/BX",
        "http://c.example/oobi/EA/witness/BY",
    ];
    let listing =
        serde_json::json!({"t": "rpy", "r": "/oobi/witness", "a": {"aid": "EA", "urls": children}}).to_string();
    let cesr = [("content-type", media::JSON_CESR)];
    let transport = Arc::new(
        ScriptedTransport::new()
            .respond(response(200, &[("content-type", media::JSON)], listing.as_bytes())?)
            .respond(response(200, &cesr, b"first")?)
            .respond(response(200, &cesr, b"second")?),
    );
    let mut resolver = resolver(&transport).concurrency(0);
    resolver.queue(multi, None, at(0))?;
    assert_eq!(resolver.round(at(1)).await?, []);
    let cues = resolver.round(at(2)).await?;
    let urls: Vec<&str> = cues.iter().map(|cue| cue.url.as_str()).collect();
    assert_eq!(urls, [children[0], children[1], multi]);
    assert!(cues.iter().all(|cue| cue.state == State::Resolved));
    assert_eq!(
        resolver.oobiery().settled(multi)?.and_then(|record| record.state),
        Some(State::Resolved)
    );
    Ok(())
}

#[tokio::test]
async fn many_oobis_are_fetched_in_batches() -> Outcome {
    let transport = Arc::new(ScriptedTransport::new());
    let transport_handle: Arc<ScriptedTransport> = Arc::clone(&transport);
    let mut resolver = Resolver::new(
        Oobiery::new(MemoryOobiStore::new()),
        Recorder::default(),
        transport_handle,
    );
    for index in 0..20 {
        transport.push_response(response(200, &[("content-type", media::JSON_CESR)], b"stream")?);
        resolver.queue(&format!("http://a.example/oobi/E{index}/witness"), None, at(0))?;
    }
    let cues = resolver.round(at(1)).await?;
    assert_eq!(cues.len(), 20);
    assert!(cues.iter().all(|cue| cue.state == State::Resolved));
    assert_eq!(transport.remaining(), 0);
    Ok(())
}

#[tokio::test]
async fn a_handler_failure_leaves_every_unhandled_oobi_requested() -> Outcome {
    let cesr = [("content-type", media::JSON_CESR)];
    let transport = Arc::new(
        ScriptedTransport::new()
            .respond(response(200, &cesr, b"broken")?)
            .respond(response(200, &cesr, b"stream")?)
            .respond(response(200, &cesr, b"stream")?),
    );
    let mut resolver = resolver(&transport);
    resolver.queue("http://a.example/oobi/EA/witness", None, at(0))?;
    resolver.queue("http://a.example/oobi/EB/witness", None, at(0))?;
    assert!(resolver.round(at(1)).await.is_err());
    assert_eq!(
        resolver.oobiery().requested()?,
        ["http://a.example/oobi/EA/witness", "http://a.example/oobi/EB/witness"]
    );
    let cues = resolver.round(at(2)).await?;
    assert_eq!(cues.len(), 2);
    assert!(cues.iter().all(|cue| cue.state == State::Resolved));
    assert_eq!((transport.answered(), transport.remaining()), (3, 0));
    Ok(())
}
