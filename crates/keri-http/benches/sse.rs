//! Reading a keripy mailbox stream recorded in `fixtures/sse-keripy/v1.json`.

use std::error::Error;
use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use keri_http::sse::EventParser;
use serde::Deserialize;

const FIXTURE: &str = include_str!("../fixtures/sse-keripy/v1.json");

#[derive(Deserialize)]
struct Fixture {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    stream: Option<String>,
}

fn mailbox() -> Result<Vec<u8>, Box<dyn Error>> {
    let fixture: Fixture = serde_json::from_str(FIXTURE)?;
    let case = fixture
        .cases
        .into_iter()
        .find(|case| case.name == "mailbox_from_start")
        .ok_or("no mailbox case")?;
    Ok(case.stream.ok_or("the mailbox stream is not text")?.into_bytes())
}

fn read(stream: &[u8], size: usize) -> usize {
    let mut parser = EventParser::new();
    let mut count = 0;
    for chunk in stream.chunks(size) {
        count += parser.feed(chunk).map_or(0, |events| events.len());
    }
    count
}

fn bench(criterion: &mut Criterion) {
    let Ok(stream) = mailbox() else { return };
    let mut group = criterion.benchmark_group("sse_mailbox");
    group.throughput(Throughput::Bytes(u64::try_from(stream.len()).unwrap_or(u64::MAX)));
    group.bench_function("whole", |bencher| {
        bencher.iter(|| read(black_box(&stream), stream.len().max(1)));
    });
    group.bench_function("chunks_of_64", |bencher| bencher.iter(|| read(black_box(&stream), 64)));
    group.bench_function("byte_by_byte", |bencher| bencher.iter(|| read(black_box(&stream), 1)));
    group.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
