//! Splitting keripy's three-message stream and building its requests.

use std::error::Error;
use std::fs;
use std::hint::black_box;
use std::path::Path;

use criterion::{Criterion, criterion_group, criterion_main};
use keri_http::cesr;
use keri_http::header::Headers;
use keri_http::url::RequestUrl;

const DESTINATION: &str = "BFUOWBaJz-sB_6b-_u_P9W8hgBQ8Su9mAtN9cY2sVGiY";

/// The `three_messages` stream of the keripy fixture.
fn stream() -> Result<Vec<u8>, Box<dyn Error>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/cesr-requests-keripy/v1.json");
    let fixture: serde_json::Value = serde_json::from_str(&fs::read_to_string(path)?)?;
    let hex = fixture
        .get("client")
        .and_then(serde_json::Value::as_array)
        .and_then(|cases| {
            cases
                .iter()
                .find(|case| case.get("name") == Some(&"three_messages".into()))
        })
        .and_then(|case| case.get("stream_hex"))
        .and_then(serde_json::Value::as_str)
        .ok_or("the fixture lacks the three_messages stream")?;
    hex.as_bytes()
        .chunks(2)
        .map(|pair| Ok(u8::from_str_radix(std::str::from_utf8(pair)?, 16)?))
        .collect()
}

fn benches(criterion: &mut Criterion) {
    let (Ok(stream), Ok(url)) = (stream(), RequestUrl::new("http://witness.example/")) else {
        return;
    };
    let extra = Headers::new();
    criterion.bench_function("cesr/split_three_messages", |bencher| {
        bencher.iter(|| cesr::split(black_box(&stream)));
    });
    criterion.bench_function("cesr/split_and_build_three_requests", |bencher| {
        bencher.iter(|| {
            cesr::split(black_box(&stream)).map(|messages| {
                messages
                    .iter()
                    .map(|message| message.to_request(url.clone(), Some(DESTINATION), &extra))
                    .collect::<Vec<_>>()
            })
        });
    });
}

criterion_group!(cesr_benches, benches);
criterion_main!(cesr_benches);
