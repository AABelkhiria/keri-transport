//! URL parsing, header collections and request building.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use keri_http::header::{HeaderName, HeaderValue, Headers};
use keri_http::message::{Method, Request};
use keri_http::url::{MAX_URL_BYTES, RequestUrl};

const SHORT_URL: &str = "https://agent.example/identifiers";
const QUERY_URL: &str = "http://agent.example:3901/contacts?group=group&filter_field=field&filter_value=value";

/// Five headers a typical authenticated request carries.
const PAIRS: [(&str, &str); 5] = [
    ("Content-Type", "application/json"),
    ("Signature", "indexed=\"?0\";sig=\"0BAbc\""),
    ("Signature-Input", "sig=(\"@method\" \"@path\");created=1700000000"),
    ("X-Resource", "ELI7pg979AdhmvrjDeam2eAO2SR5niCgnjAJXJHtJose"),
    ("X-Timestamp", "2026-08-22T12:00:00.000000+00:00"),
];

fn headers() -> Option<Headers> {
    let mut pairs = Vec::with_capacity(PAIRS.len());
    for (name, value) in PAIRS {
        pairs.push((HeaderName::new(name).ok()?, HeaderValue::new(value).ok()?));
    }
    Headers::from_pairs(pairs).ok()
}

fn authenticated_request(url: &RequestUrl) -> Option<Request> {
    let mut builder = Request::builder(Method::Put, url.clone());
    for (name, value) in PAIRS {
        builder = builder.header(HeaderName::new(name).ok()?, HeaderValue::new(value).ok()?);
    }
    builder.body(br#"{"name":"renamed"}"#.to_vec()).build().ok()
}

fn benchmark_urls(criterion: &mut Criterion) {
    let longest = format!("https://witness.example/{}", "a".repeat(MAX_URL_BYTES - 24));
    for (label, url) in [
        ("short", SHORT_URL),
        ("query", QUERY_URL),
        ("longest", longest.as_str()),
    ] {
        criterion.bench_function(&format!("url_parse_{label}"), |bencher| {
            bencher.iter(|| RequestUrl::new(black_box(url)).is_ok());
        });
    }
}

fn benchmark_headers(criterion: &mut Criterion) {
    criterion.bench_function("headers_build_five", |bencher| {
        bencher.iter(|| headers().map(|headers| black_box(headers).len()));
    });

    criterion.bench_function("headers_received_five", |bencher| {
        bencher.iter(|| Headers::received(black_box(PAIRS)).len());
    });

    let Some(headers) = headers() else {
        return;
    };
    for (label, name) in [("first", "content-type"), ("last", "X-TIMESTAMP"), ("absent", "range")] {
        criterion.bench_function(&format!("headers_get_{label}"), |bencher| {
            bencher.iter(|| black_box(&headers).get(black_box(name)).is_some());
        });
    }
}

fn benchmark_requests(criterion: &mut Criterion) {
    let Ok(url) = RequestUrl::new(QUERY_URL) else {
        return;
    };
    criterion.bench_function("request_build_bare", |bencher| {
        bencher.iter(|| Request::builder(Method::Get, black_box(&url).clone()).build().is_ok());
    });

    criterion.bench_function("request_build_authenticated", |bencher| {
        bencher.iter(|| authenticated_request(black_box(&url)).is_some());
    });
}

criterion_group!(benches, benchmark_urls, benchmark_headers, benchmark_requests);
criterion_main!(benches);
