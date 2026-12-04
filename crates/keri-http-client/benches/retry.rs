//! What a retry costs besides its wait. Nothing here sleeps.

use core::time::Duration;
use std::hint::black_box;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use criterion::{Criterion, criterion_group, criterion_main};
use keri_http_client::keri_http::header::{HeaderName, HeaderValue, Headers};
use keri_http_client::keri_http::message::{Method, Request, Response, StatusCode};
use keri_http_client::keri_http::url::RequestUrl;
use keri_http_client::retry::{
    Backoff, Clock, FixedJitter, Jitter, JitterSource, OsJitter, RetryAfter, RetryAfterPolicy, RetryPolicy, RetryScope,
    RetryingTransport, TestClock,
};
use keri_http_client::{ScriptedTransport, Transport};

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

/// 50 ms doubling to 10 s, with jitter off.
fn doubling_policy() -> Option<RetryPolicy> {
    RetryPolicy::builder()
        .base_delay(Duration::from_millis(50))
        .min_delay(Duration::from_millis(10))
        .max_delay(Duration::from_secs(10))
        .jitter(Jitter::None)
        .max_attempts(64)
        .without_deadline()
        .build()
        .ok()
}

fn benchmark_delay(criterion: &mut Criterion) {
    let Some(policy) = doubling_policy() else {
        return;
    };
    // 64 saturates the shift.
    for attempt in [0_u32, 8, 64] {
        criterion.bench_function(&format!("delay_for/attempt_{attempt}"), |bencher| {
            bencher.iter(|| black_box(&policy).delay_for(black_box(attempt)));
        });
    }

    let jittered = RetryPolicy::builder().jitter(Jitter::Equal).build().ok();
    let Some(jittered) = jittered else {
        return;
    };
    criterion.bench_function("delay_with_guidance/computed", |bencher| {
        bencher.iter(|| {
            black_box(&jittered).delay_with_guidance(
                black_box(3),
                black_box(u32::MAX / 2),
                None,
                SystemTime::UNIX_EPOCH,
            )
        });
    });
    let guidance = Some(RetryAfter::Delay(Duration::from_secs(5)));
    criterion.bench_function("delay_with_guidance/server_named", |bencher| {
        bencher.iter(|| {
            black_box(&jittered).delay_with_guidance(
                black_box(3),
                black_box(u32::MAX / 2),
                black_box(guidance),
                SystemTime::UNIX_EPOCH,
            )
        });
    });
}

fn benchmark_jitter(criterion: &mut Criterion) {
    let delay = Duration::from_millis(800);
    for (name, jitter) in [("none", Jitter::None), ("equal", Jitter::Equal), ("full", Jitter::Full)] {
        criterion.bench_function(&format!("jitter/{name}"), |bencher| {
            bencher.iter(|| black_box(jitter).apply(black_box(delay), black_box(u32::MAX / 3)));
        });
    }

    criterion.bench_function("jitter_source/os", |bencher| {
        bencher.iter(|| black_box(&OsJitter).next_u32());
    });
    let fixed = FixedJitter::new(7);
    criterion.bench_function("jitter_source/fixed", |bencher| {
        bencher.iter(|| black_box(&fixed).next_u32());
    });
}

fn benchmark_retry_after(criterion: &mut Criterion) {
    criterion.bench_function("retry_after_parse/delay_seconds", |bencher| {
        bencher.iter(|| RetryAfter::parse(black_box("120")));
    });
    criterion.bench_function("retry_after_parse/imf_fixdate", |bencher| {
        bencher.iter(|| RetryAfter::parse(black_box("Sun, 06 Nov 1994 08:49:37 GMT")));
    });
    criterion.bench_function("retry_after_parse/rejected", |bencher| {
        bencher.iter(|| RetryAfter::parse(black_box("Sunday, 06-Nov-94 08:49:37 GMT")));
    });

    let date = RetryAfter::parse("Sun, 06 Nov 1994 08:49:37 GMT").ok();
    let Some(date) = date else {
        return;
    };
    criterion.bench_function("retry_after_delay_from/date", |bencher| {
        bencher.iter(|| black_box(date).delay_from(black_box(SystemTime::UNIX_EPOCH)));
    });
}

fn benchmark_schedule(criterion: &mut Criterion) {
    let Some(policy) = doubling_policy() else {
        return;
    };
    let now = Instant::now();
    criterion.bench_function("backoff_next/one_decision", |bencher| {
        bencher.iter_batched(
            || Backoff::new(policy, now),
            |mut backoff| backoff.next(now, Method::Get, true, u32::MAX / 2, None, SystemTime::UNIX_EPOCH),
            criterion::BatchSize::SmallInput,
        );
    });

    // Eight attempts, seven waits on a test clock.
    let Ok(url) = RequestUrl::new("https://witness.example/ksn?pre=E1") else {
        return;
    };
    let Ok(request) = Request::builder(Method::Get, url).build() else {
        return;
    };
    criterion.bench_function("retrying_transport/eight_attempts", |bencher| {
        bencher.iter_batched(
            || {
                let mut scripted = ScriptedTransport::new();
                for _ in 0..7 {
                    if let Ok(status) = StatusCode::new(503)
                        && let Ok(response) = Response::new(status, Headers::new(), Vec::new())
                    {
                        scripted = scripted.respond(response);
                    }
                }
                if let Ok(status) = StatusCode::new(200)
                    && let Ok(response) = Response::new(status, Headers::new(), Vec::new())
                {
                    scripted = scripted.respond(response);
                }
                RetryingTransport::new(Arc::new(scripted), Arc::new(TestClock::new()) as Arc<dyn Clock>)
                    .with_policy(policy)
                    .with_jitter_source(Arc::new(FixedJitter::new(0)))
            },
            |transport| block_on(transport.execute(request.clone())),
            criterion::BatchSize::SmallInput,
        );
    });

    // The same sequence when every answer carries `Retry-After`.
    let guided = RetryPolicy::builder()
        .base_delay(Duration::from_millis(50))
        .jitter(Jitter::None)
        .max_attempts(8)
        .scope(RetryScope::RepeatableOnly)
        .retry_after(RetryAfterPolicy::Honor {
            maximum: Duration::from_secs(30),
        })
        .without_deadline()
        .build()
        .ok();
    let Some(guided) = guided else {
        return;
    };
    criterion.bench_function("retrying_transport/eight_attempts_with_guidance", |bencher| {
        bencher.iter_batched(
            || {
                let mut scripted = ScriptedTransport::new();
                for _ in 0..7 {
                    let mut headers = Headers::new();
                    if let (Ok(name), Ok(value)) = (HeaderName::new("Retry-After"), HeaderValue::new("1")) {
                        let _ = headers.insert(name, value);
                    }
                    if let Ok(status) = StatusCode::new(503)
                        && let Ok(response) = Response::new(status, headers, Vec::new())
                    {
                        scripted = scripted.respond(response);
                    }
                }
                if let Ok(status) = StatusCode::new(200)
                    && let Ok(response) = Response::new(status, Headers::new(), Vec::new())
                {
                    scripted = scripted.respond(response);
                }
                RetryingTransport::new(Arc::new(scripted), Arc::new(TestClock::new()) as Arc<dyn Clock>)
                    .with_policy(guided)
                    .with_jitter_source(Arc::new(FixedJitter::new(0)))
            },
            |transport| block_on(transport.execute(request.clone())),
            criterion::BatchSize::SmallInput,
        );
    });
}

criterion_group!(
    benches,
    benchmark_delay,
    benchmark_jitter,
    benchmark_retry_after,
    benchmark_schedule,
);
criterion_main!(benches);
