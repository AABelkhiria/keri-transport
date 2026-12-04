//! What the transport boundary costs: scripted round trips and streams, and header conversion.

use std::hint::black_box;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use keri_http_client::keri_http::header::Headers;
use keri_http_client::keri_http::message::{Method, Request, Response, StatusCode};
use keri_http_client::keri_http::url::RequestUrl;
use keri_http_client::{ScriptedStream, ScriptedTransport, SingleValuedHeaders, Transport};

/// Polls a future to completion; every future here is ready on its first poll.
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

fn request() -> Option<Request> {
    Request::builder(
        Method::Get,
        RequestUrl::new("https://witness.example/log?pre=E1&fn=0").ok()?,
    )
    .build()
    .ok()
}

fn benchmark_round_trip(criterion: &mut Criterion) {
    criterion.bench_function("scripted_round_trip", |bencher| {
        bencher.iter_batched(
            || {
                let response = Response::new(
                    StatusCode::new(200).ok()?,
                    Headers::new(),
                    br#"{"v":"KERI10JSON"}"#.to_vec(),
                )
                .ok()?;
                Some((ScriptedTransport::new().respond(response), request()?))
            },
            |setup| setup.map(|(transport, request)| block_on(transport.execute(request)).is_ok()),
            BatchSize::SmallInput,
        );
    });

    criterion.bench_function("scripted_stream/eight_chunks", |bencher| {
        bencher.iter_batched(
            || {
                let mut stream = ScriptedStream::new(StatusCode::new(200).ok()?, Headers::new());
                for _ in 0..8 {
                    stream = stream.chunk(b"data: {\"v\":\"KERI10JSON\"}\n\n".to_vec());
                }
                Some((ScriptedTransport::new().stream(stream), request()?))
            },
            |setup| {
                setup.map(|(transport, request)| {
                    block_on(async {
                        let mut stream = transport.open(request).await.ok()?;
                        let mut total = 0_usize;
                        while let Ok(Some(chunk)) = stream.next_chunk().await {
                            total = total.saturating_add(chunk.len());
                        }
                        Some(total)
                    })
                })
            },
            BatchSize::SmallInput,
        );
    });
}

fn benchmark_headers(criterion: &mut Criterion) {
    let rule = SingleValuedHeaders::default();
    let lines: [(&str, &[u8]); 8] = [
        ("content-type", b"application/json"),
        ("content-length", b"1024"),
        ("date", b"Sun, 06 Nov 1994 08:49:37 GMT"),
        ("server", b"keri"),
        ("vary", b"origin"),
        ("vary", b"accept"),
        ("cache-control", b"no-store"),
        ("retry-after", b"5"),
    ];
    criterion.bench_function("single_valued_headers_collect/eight_lines", |bencher| {
        bencher.iter(|| rule.collect(black_box(lines).iter().copied()).is_ok());
    });
}

criterion_group!(benches, benchmark_round_trip, benchmark_headers);
criterion_main!(benches);
