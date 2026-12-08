#![no_main]
#![forbid(unsafe_code)]

use keri_oobi::error::{BoxError, OobiError};
use keri_oobi::moment::Moment;
use keri_oobi::oobiery::{Fetched, Handler, Ingest, Oobiery, Schema, Served};
use keri_oobi::store::{MemoryOobiStore, OobiStore, Table};
use libfuzzer_sys::fuzz_target;

const CONTENT_TYPES: [&str; 5] = [
    "application/json+cesr",
    "application/schema+json",
    "application/json",
    "application/json; charset=utf-8",
    "text/plain",
];

const PASSES: usize = 96;

/// Accepts streams and schemas by their first byte, and fails by it or by the alias's length.
struct ByFirstByte;

impl Handler for ByFirstByte {
    fn ingest(&mut self, served: &Served<'_>) -> Result<Ingest, BoxError> {
        match served.stream().first() {
            Some(byte) if byte % 8 == 6 => Err("ingest failed".into()),
            Some(byte) if byte % 2 == 0 => Ok(Ingest::Accepted),
            _ => Ok(Ingest::Refused),
        }
    }

    fn contact(&mut self, _: &str, alias: &str, _: &str) -> Result<(), BoxError> {
        if alias.len() % 4 == 3 {
            return Err("contact failed".into());
        }
        Ok(())
    }

    fn schema(&mut self, _: Option<&str>, raw: &[u8]) -> Result<Schema, BoxError> {
        match raw.first() {
            Some(byte) if byte % 7 == 6 => Err("schema failed".into()),
            Some(byte) if byte % 3 == 0 => Ok(Schema::Kept),
            Some(byte) if byte % 3 == 1 => Ok(Schema::Mismatch),
            _ => Ok(Schema::Invalid),
        }
    }
}

fn held<T, E: core::fmt::Debug>(result: Result<T, E>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("the memory store failed: {error:?}"),
    }
}

fuzz_target!(|data: &[u8]| {
    // Queued URLs and fetched bodies taken from the input, lines apart: nothing panics, every
    // cue names a settled record in its state, only settled records carry a state, a handler
    // failure leaves the record requested as it was, and once the input is spent with no handler
    // failure in the last passes everything queued settles.
    let mut lines = data.split(|byte| *byte == b'\n');
    let mut oobiery = Oobiery::new(MemoryOobiStore::new());
    let mut handler = ByFirstByte;
    for _ in 0..3 {
        let Some(Ok(url)) = lines.next().map(core::str::from_utf8) else {
            return;
        };
        held(oobiery.queue(url, None, Moment::default()));
    }
    let mut seconds = 0;
    let mut last_failure = None;
    for pass in 0..PASSES {
        seconds += 31;
        let now = Moment::from_unix_micros(seconds * 1_000_000);
        let mut cues = held(oobiery.begin());
        for url in held(oobiery.requested()) {
            let fetched = match lines.next().and_then(|line| line.split_first()) {
                Some((&choice, body)) if choice % 16 == 0 => {
                    let _ = body;
                    Fetched::Unreachable
                }
                Some((&choice, body)) => Fetched::Response {
                    status: [200, 200, 200, 404, 500]
                        .get(usize::from(choice % 5))
                        .copied()
                        .unwrap_or(200),
                    content_type: CONTENT_TYPES
                        .get(usize::from(choice / 5 % 6))
                        .map(|text| (*text).to_owned()),
                    aid: (choice > 127).then(|| "EHeader".to_owned()),
                    body: body.to_vec(),
                },
                None => Fetched::Response {
                    status: 500,
                    content_type: None,
                    aid: None,
                    body: Vec::new(),
                },
            };
            let before = held(oobiery.store().get(Table::Requested, &url));
            match oobiery.complete(&url, fetched, &mut handler, now) {
                Ok(cue) => cues.extend(cue),
                Err(error) => {
                    last_failure = Some(pass);
                    assert!(matches!(error, OobiError::Handler { .. }), "{error:?}");
                    assert!(
                        Table::ALL
                            .iter()
                            .any(|table| held(oobiery.store().get(*table, &url)).is_some())
                    );
                    assert_eq!(held(oobiery.store().get(Table::Requested, &url)), before);
                }
            }
        }
        cues.extend(held(oobiery.retry(now)));
        cues.extend(held(oobiery.aggregate()));
        for cue in cues {
            let settled = held(oobiery.settled(&cue.url));
            assert_eq!(settled.and_then(|record| record.state), Some(cue.state));
        }
    }
    for table in Table::ALL {
        let records = held(oobiery.store().list(table));
        assert!(
            records
                .iter()
                .all(|(_, record)| record.state.is_some() == (table == Table::Settled))
        );
        assert!(
            records.iter().all(|(_, record)| record.cid.as_deref() != Some("")),
            "a record names an empty identifier"
        );
        if lines.next().is_none() && last_failure.is_none_or(|failed| failed + 16 < PASSES) {
            assert!(
                table == Table::Settled || records.is_empty(),
                "{table:?} still holds records"
            );
        }
    }
});
