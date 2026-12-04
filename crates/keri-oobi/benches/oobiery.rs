//! Parsing an OOBI URL, and one OOBI through the state machine.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use keri_oobi::error::BoxError;
use keri_oobi::moment::Moment;
use keri_oobi::oobiery::{Fetched, Handler, Ingest, Oobiery, Served};
use keri_oobi::store::MemoryOobiStore;
use keri_oobi::url::OobiUrl;

const URL: &str = "https://witness.example:5642/oobi/EBfdlu8R27Fbx-ehrqwImnK-8Cm79sqbAQ4MmvEAYqao/witness/BBilc4-L3tFUnfM_wJr4S4OJanAv_VmF_dJNN6vkf2Ha?name=Alice";

struct Accept;

impl Handler for Accept {
    fn ingest(&mut self, served: &Served<'_>) -> Result<Ingest, BoxError> {
        black_box(served.stream());
        Ok(Ingest::Accepted)
    }
}

fn url(criterion: &mut Criterion) {
    criterion.bench_function("parse_oobi_url", |bencher| {
        bencher.iter(|| black_box(OobiUrl::parse(black_box(URL)).is_ok()));
    });
}

fn resolve(criterion: &mut Criterion) {
    let fetched = Fetched::Response {
        status: 200,
        content_type: Some("application/json+cesr".to_owned()),
        aid: None,
        body: vec![b'-'; 1024],
    };
    criterion.bench_function("resolve_one_oobi", |bencher| {
        bencher.iter(|| {
            let mut oobiery = Oobiery::new(MemoryOobiStore::new());
            let queued = oobiery.queue(URL, None, Moment::default()).is_ok() && oobiery.begin().is_ok();
            black_box(
                queued
                    && oobiery
                        .complete(URL, fetched.clone(), &mut Accept, Moment::default())
                        .is_ok(),
            );
        });
    });
}

criterion_group!(benches, url, resolve);
criterion_main!(benches);
