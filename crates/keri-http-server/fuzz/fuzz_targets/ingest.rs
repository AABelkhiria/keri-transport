#![no_main]
#![forbid(unsafe_code)]

use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

use keri_http_server::Refusal;
use keri_http_server::axum::body::Body;
use keri_http_server::axum::http::{Request, StatusCode};
use keri_http_server::ingest::{self, Destinations, Reply, Sink};
use keri_http_server::keri_http::media;
use libfuzzer_sys::fuzz_target;
use tower::ServiceExt;

const LIMIT: usize = 4096;

#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<Vec<u8>>>>);

impl Destinations for Recorder {
    type Sink = Self;

    fn resolve(&self, _: Option<&str>) -> impl Future<Output = Result<Self, Refusal>> + Send {
        ready(Ok(self.clone()))
    }
}

impl Sink for Recorder {
    fn deliver(self, stream: Vec<u8>) -> impl Future<Output = Result<Reply, Refusal>> + Send {
        if let Ok(mut held) = self.0.lock() {
            held.push(stream);
        }
        ready(Ok(Reply::Accepted))
    }
}

/// Splits `data` at its first zero byte.
fn part(data: &[u8]) -> (&[u8], &[u8]) {
    let end = data.iter().position(|byte| *byte == 0).unwrap_or(data.len());
    let (head, tail) = data.split_at(end);
    (head, tail.get(1..).unwrap_or_default())
}

fuzz_target!(|data: &[u8]| {
    // Any method choice, content type, attachment and body: nothing panics, the status is one
    // the routes document, an empty PUT body is refused with 400, and a stream is delivered
    // exactly when the answer is 204: the body for a PUT, the body followed by the attachment
    // for a POST.
    let Some((&choice, data)) = data.split_first() else {
        return;
    };
    let (content_type, data) = part(data);
    let (attachment, body) = part(data);
    let put = choice & 1 == 1;
    let mut request = Request::builder().method(if put { "PUT" } else { "POST" }).uri("/");
    if choice & 2 == 0 {
        request = request.header("content-type", media::CESR_JSON);
    } else if choice & 4 == 0 {
        request = request.header("content-type", content_type);
    }
    if choice & 8 == 0 {
        request = request.header(media::CESR_ATTACHMENT, attachment);
    }
    if choice & 16 != 0 {
        request = request.header(media::CESR_ATTACHMENT, attachment);
    }
    // A header value the HTTP layer itself refuses never reaches the routes.
    let Ok(request) = request.body(Body::from(body.to_vec())) else {
        return;
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_time().build() else {
        return;
    };
    let recorder = Recorder::default();
    let router = ingest::router_with_limits(Arc::new(recorder.clone()), LIMIT, ingest::DEFAULT_DEADLINE);
    let Ok(response) = runtime.block_on(router.oneshot(request));
    let status = response.status();
    let delivered = recorder.0.lock().map(|held| held.clone()).unwrap_or_default();
    let expected: &[StatusCode] = if put {
        &[
            StatusCode::NO_CONTENT,
            StatusCode::BAD_REQUEST,
            StatusCode::PAYLOAD_TOO_LARGE,
        ]
    } else {
        &[
            StatusCode::NO_CONTENT,
            StatusCode::BAD_REQUEST,
            StatusCode::NOT_ACCEPTABLE,
            StatusCode::PRECONDITION_FAILED,
            StatusCode::PAYLOAD_TOO_LARGE,
        ]
    };
    assert!(expected.contains(&status), "unexpected status {status}");
    assert_eq!(body.len() > LIMIT, status == StatusCode::PAYLOAD_TOO_LARGE);
    if put {
        assert_eq!(body.is_empty(), status == StatusCode::BAD_REQUEST);
    }
    if status == StatusCode::NO_CONTENT {
        let stream = if put {
            body.to_vec()
        } else {
            [body, attachment].concat()
        };
        assert_eq!(delivered, [stream]);
    } else {
        assert!(delivered.is_empty(), "a refused request was delivered");
    }
});
