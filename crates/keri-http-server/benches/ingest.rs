//! One posted message through the router.

use std::future::{Future, ready};
use std::hint::black_box;
use std::sync::Arc;

use axum::body::Body;
use axum::http::Request;
use criterion::{Criterion, criterion_group, criterion_main};
use keri_http_server::Refusal;
use keri_http_server::ingest::{self, Destinations, Reply, Sink};
use keri_http_server::keri_http::media;
use tower::ServiceExt;

struct Discard;

impl Destinations for Discard {
    type Sink = Self;

    fn resolve(&self, _: Option<&str>) -> impl Future<Output = Result<Self, Refusal>> + Send {
        ready(Ok(Self))
    }
}

impl Sink for Discard {
    fn deliver(self, stream: Vec<u8>) -> impl Future<Output = Result<Reply, Refusal>> + Send {
        black_box(stream);
        ready(Ok(Reply::Accepted))
    }
}

fn post(criterion: &mut Criterion) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_time().build() else {
        return;
    };
    let router = ingest::router(Arc::new(Discard));
    let body = format!(r#"{{"v":"KERI10JSON00012b_","t":"icp","d":"{}"}}"#, "E".repeat(256));
    let attachment = format!("-AAB{}", "A".repeat(88));
    criterion.bench_function("post_one_message", |bencher| {
        bencher.iter(|| {
            let request = Request::post("/")
                .header("content-type", media::CESR_JSON)
                .header(media::CESR_ATTACHMENT, &attachment)
                .body(Body::from(body.clone()));
            let Ok(request) = request else { return };
            black_box(runtime.block_on(router.clone().oneshot(request)).is_ok());
        });
    });
}

criterion_group!(benches, post);
criterion_main!(benches);
