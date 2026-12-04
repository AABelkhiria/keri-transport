//! The routes, one request at a time.

mod support;

use std::error::Error;
use std::future::{Future, pending, ready};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderValue, Method, Request, StatusCode};
use axum::response::Response;
use keri_http_server::ingest::{Destinations, Reply, Sink};
use keri_http_server::keri_http::media;
use keri_http_server::oobi::{OobiAnswer, OobiAnswerer, OobiRequest};
use keri_http_server::{Refusal, blocking, ingest, oobi};
use support::Recorder;
use tower::ServiceExt;

type Outcome = Result<(), Box<dyn Error>>;
type Pairs<'pairs> = &'pairs [(&'pairs str, &'pairs str)];

const MESSAGE: &[u8] = br#"{"v":"KERI10JSON000023_","t":"icp"}"#;
const ATTACHMENT: &str = "-AABAA";

async fn send(
    router: Router,
    method: Method,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Result<Response, Box<dyn Error>> {
    let mut request = Request::builder().method(method).uri("/");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    Ok(router.oneshot(request.body(Body::from(body.to_vec()))?).await?)
}

async fn post(recorder: &Recorder, headers: &[(&str, &str)], body: &[u8]) -> Result<Response, Box<dyn Error>> {
    send(ingest::router(Arc::new(recorder.clone())), Method::POST, headers, body).await
}

#[tokio::test]
async fn a_posted_message_is_delivered_with_its_attachments() -> Outcome {
    let recorder = Recorder::default();
    let headers = [
        ("content-type", media::CESR_JSON),
        (media::CESR_ATTACHMENT, ATTACHMENT),
        (media::CESR_DESTINATION, "EDestination"),
    ];
    let response = post(&recorder, &headers, MESSAGE).await?;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        response.headers().get("cache-control").map(HeaderValue::as_bytes),
        Some(&b"no-cache"[..])
    );
    assert_eq!(recorder.streams(), [[MESSAGE, ATTACHMENT.as_bytes()].concat()]);
    assert_eq!(recorder.destinations(), [Some("EDestination".to_owned())]);
    Ok(())
}

#[tokio::test]
async fn a_post_is_refused_as_keripy_refuses_it() -> Outcome {
    let cesr = ("content-type", media::CESR_JSON);
    let attachment = (media::CESR_ATTACHMENT, ATTACHMENT);
    let cases: [(Pairs<'_>, &[u8], StatusCode); 7] = [
        (&[attachment], MESSAGE, StatusCode::NOT_ACCEPTABLE),
        (
            &[("content-type", media::JSON), attachment],
            MESSAGE,
            StatusCode::NOT_ACCEPTABLE,
        ),
        (
            &[("content-type", "application/cesr+json; charset=utf-8"), attachment],
            MESSAGE,
            StatusCode::NOT_ACCEPTABLE,
        ),
        (&[cesr], MESSAGE, StatusCode::PRECONDITION_FAILED),
        (&[cesr, attachment], b"not json", StatusCode::BAD_REQUEST),
        (&[cesr], b"not json", StatusCode::BAD_REQUEST),
        (&[cesr, attachment, attachment], MESSAGE, StatusCode::BAD_REQUEST),
    ];
    for (headers, body, status) in cases {
        let recorder = Recorder::default();
        let response = post(&recorder, headers, body).await?;
        assert_eq!(response.status(), status, "{headers:?}");
        assert!(recorder.streams().is_empty(), "{headers:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_refusal_is_answered_as_json() -> Outcome {
    let response = post(&Recorder::default(), &[], MESSAGE).await?;
    assert_eq!(
        response.headers().get("content-type").map(HeaderValue::as_bytes),
        Some(media::JSON.as_bytes())
    );
    let body: serde_json::Value = serde_json::from_slice(&to_bytes(response.into_body(), 1024).await?)?;
    assert!(body.get("title").is_some_and(serde_json::Value::is_string));
    Ok(())
}

#[tokio::test]
async fn the_destination_is_resolved_before_anything_else() -> Outcome {
    let recorder = Recorder::default();
    let response = post(&recorder, &[(media::CESR_DESTINATION, "unknown")], b"not json").await?;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let repeated = [(media::CESR_DESTINATION, "a"), (media::CESR_DESTINATION, "b")];
    assert_eq!(
        post(&recorder, &repeated, MESSAGE).await?.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(recorder.destinations(), Vec::<Option<String>>::new());
    Ok(())
}

#[tokio::test]
async fn a_put_stream_is_delivered_as_received() -> Outcome {
    let recorder = Recorder::default();
    let router = ingest::router(Arc::new(recorder.clone()));
    let stream = [MESSAGE, ATTACHMENT.as_bytes(), MESSAGE].concat();
    let response = send(
        router.clone(),
        Method::PUT,
        &[(media::CESR_DESTINATION, "EDestination")],
        &stream,
    )
    .await?;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(recorder.streams(), [stream]);
    assert_eq!(recorder.destinations(), [Some("EDestination".to_owned())]);

    let unknown = send(
        router.clone(),
        Method::PUT,
        &[(media::CESR_DESTINATION, "unknown")],
        MESSAGE,
    )
    .await?;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    let refused = send(router, Method::PUT, &[], b"refused by the sink").await?;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    assert_eq!(recorder.streams().len(), 1);
    Ok(())
}

#[tokio::test]
async fn an_empty_put_is_refused_after_the_destination() -> Outcome {
    let recorder = Recorder::default();
    let router = ingest::router(Arc::new(recorder.clone()));
    let unknown = [(media::CESR_DESTINATION, "unknown")];
    assert_eq!(
        send(router.clone(), Method::PUT, &unknown, b"").await?.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(router, Method::PUT, &[], b"").await?.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(recorder.destinations(), [None]);
    assert_eq!(recorder.streams(), Vec::<Vec<u8>>::new());
    Ok(())
}

/// Waits `resolving` before resolving and `delivering` before accepting; `None` waits forever.
#[derive(Clone)]
struct Slow {
    resolving: Option<Duration>,
    delivering: Option<Duration>,
    held: Arc<()>,
}

impl Slow {
    fn new(resolving: Option<Duration>, delivering: Option<Duration>) -> Self {
        Self {
            resolving,
            delivering,
            held: Arc::default(),
        }
    }
}

async fn wait(delay: Option<Duration>) {
    match delay {
        Some(delay) => tokio::time::sleep(delay).await,
        None => pending().await,
    }
}

impl Destinations for Slow {
    type Sink = Self;

    async fn resolve(&self, _destination: Option<&str>) -> Result<Self, Refusal> {
        wait(self.resolving).await;
        Ok(self.clone())
    }
}

impl Sink for Slow {
    async fn deliver(self, _stream: Vec<u8>) -> Result<Reply, Refusal> {
        wait(self.delivering).await;
        Ok(Reply::Accepted)
    }
}

async fn send_both(router: &Router) -> Result<[StatusCode; 2], Box<dyn Error>> {
    let headers = [("content-type", media::CESR_JSON), (media::CESR_ATTACHMENT, ATTACHMENT)];
    Ok([
        send(router.clone(), Method::POST, &headers, MESSAGE).await?.status(),
        send(router.clone(), Method::PUT, &[], MESSAGE).await?.status(),
    ])
}

#[tokio::test(start_paused = true)]
async fn work_past_the_deadline_is_dropped_and_answered_503() -> Outcome {
    let unavailable = [StatusCode::SERVICE_UNAVAILABLE; 2];
    for slow in [
        Slow::new(Some(Duration::ZERO), None),
        Slow::new(None, Some(Duration::ZERO)),
        Slow::new(Some(Duration::from_secs(20)), Some(Duration::from_secs(20))),
    ] {
        let held = Arc::clone(&slow.held);
        let router = ingest::router(Arc::new(slow));
        let before = Arc::strong_count(&held);
        let start = tokio::time::Instant::now();
        assert_eq!(send_both(&router).await?, unavailable);
        assert!(start.elapsed() >= ingest::DEFAULT_DEADLINE * 2);
        assert_eq!(Arc::strong_count(&held), before);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn work_just_inside_the_deadline_is_answered() -> Outcome {
    let deadline = Duration::from_secs(5);
    let half = Duration::from_millis(2499);
    let slow = Slow::new(Some(half), Some(half));
    let router = ingest::router_with_limits(Arc::new(slow), ingest::DEFAULT_MAX_BODY_BYTES, deadline);
    assert_eq!(send_both(&router).await?, [StatusCode::NO_CONTENT; 2]);
    Ok(())
}

#[tokio::test]
async fn a_body_above_the_limit_is_refused() -> Outcome {
    let recorder = Recorder::default();
    let router = ingest::router_with_limits(Arc::new(recorder.clone()), MESSAGE.len(), ingest::DEFAULT_DEADLINE);
    let headers = [("content-type", media::CESR_JSON), (media::CESR_ATTACHMENT, ATTACHMENT)];
    assert_eq!(
        send(router.clone(), Method::POST, &headers, MESSAGE).await?.status(),
        StatusCode::NO_CONTENT
    );
    let longer = [MESSAGE, b" "].concat();
    for method in [Method::POST, Method::PUT] {
        let response = send(router.clone(), method, &headers, &longer).await?;
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }
    assert_eq!(recorder.streams().len(), 1);
    Ok(())
}

#[tokio::test]
async fn other_methods_are_not_allowed() -> Outcome {
    let router = ingest::router(Arc::new(Recorder::default()));
    for method in [Method::GET, Method::DELETE, Method::PATCH] {
        assert_eq!(
            send(router.clone(), method, &[], b"").await?.status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
    }
    Ok(())
}

/// Answers for `EKnown`, refuses `EOther`, and echoes what it was asked as the stream.
struct Answerer;

impl OobiAnswerer for Answerer {
    fn answer(&self, request: OobiRequest) -> impl Future<Output = Result<OobiAnswer, Refusal>> + Send {
        ready(match request.aid() {
            None | Some("EKnown") => Ok(OobiAnswer::Stream {
                aid: "EKnown".to_owned(),
                stream: format!("{:?}/{:?}", request.role(), request.eid()).into_bytes(),
            }),
            Some("EOther") => Ok(OobiAnswer::NotAllowed),
            Some("EBroken") => Err(Refusal::internal()),
            Some("ENewline") => Ok(OobiAnswer::Stream {
                aid: "E\n".to_owned(),
                stream: Vec::new(),
            }),
            Some(_) => Ok(OobiAnswer::NotFound),
        })
    }
}

async fn get(path: &str) -> Result<Response, Box<dyn Error>> {
    let request = Request::builder().uri(path).body(Body::empty())?;
    Ok(oobi::router(Arc::new(Answerer)).oneshot(request).await?)
}

#[tokio::test]
async fn an_oobi_is_answered_as_a_cesr_stream_naming_its_identifier() -> Outcome {
    let cases = [
        ("/oobi", "None/None"),
        ("/oobi/EKnown", "None/None"),
        ("/oobi/EKnown/witness", "Some(\"witness\")/None"),
        ("/oobi/EKnown/witness/BWitness", "Some(\"witness\")/Some(\"BWitness\")"),
    ];
    for (path, stream) in cases {
        let response = get(path).await?;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let headers = response.headers();
        assert_eq!(
            headers.get("content-type").map(HeaderValue::as_bytes),
            Some(media::JSON_CESR.as_bytes())
        );
        assert_eq!(
            headers.get(media::KERI_AID).map(HeaderValue::as_bytes),
            Some(&b"EKnown"[..])
        );
        assert_eq!(to_bytes(response.into_body(), 1024).await?, stream.as_bytes(), "{path}");
    }
    Ok(())
}

#[tokio::test]
async fn an_oobi_that_cannot_be_answered_is_refused() -> Outcome {
    let cases = [
        ("/oobi/EUnknown", StatusCode::NOT_FOUND),
        ("/oobi/EOther/controller", StatusCode::NOT_ACCEPTABLE),
        ("/oobi/EBroken", StatusCode::INTERNAL_SERVER_ERROR),
        ("/oobi/ENewline", StatusCode::INTERNAL_SERVER_ERROR),
        ("/oobi/EKnown/witness/BWitness/more", StatusCode::NOT_FOUND),
    ];
    for (path, status) in cases {
        assert_eq!(get(path).await?.status(), status, "{path}");
    }
    Ok(())
}

#[tokio::test]
async fn blocking_work_returns_its_outcome() -> Outcome {
    assert_eq!(blocking(|| Ok(7)).await?, 7);
    let refused = blocking(|| Err::<(), _>(Refusal::bad_request("no"))).await;
    assert_eq!(
        refused.map_err(|refusal| refusal.status()),
        Err(StatusCode::BAD_REQUEST)
    );
    Ok(())
}
