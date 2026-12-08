//! The state machine, one answer at a time.

mod support;

use core::time::Duration;

use keri_oobi::error::{BoxError, OobiError};
use keri_oobi::keri_http::media;
use keri_oobi::moment::Moment;
use keri_oobi::oobiery::{Fetched, Handler, Ingest, MAX_MULTI_URLS, Oobiery, Served};
use keri_oobi::record::{Cue, OobiRecord, State};
use keri_oobi::store::{MemoryOobiStore, OobiStore, Table};
use support::Recorder;

type Outcome = Result<(), OobiError>;

const WITNESS: &str = "http://a.example/oobi/EA/witness/BW";
const SCHEMA: &str = "http://a.example/oobi/ESchema";

fn at(seconds: u64) -> Moment {
    Moment::from_unix_micros(seconds * 1_000_000)
}

fn answer(status: u16, content_type: &str, aid: Option<&str>, body: &[u8]) -> Fetched {
    Fetched::Response {
        status,
        content_type: (!content_type.is_empty()).then(|| content_type.to_owned()),
        aid: aid.map(str::to_owned),
        body: body.to_vec(),
    }
}

fn cue(state: State, url: &str) -> Cue {
    Cue {
        state,
        url: url.to_owned(),
    }
}

fn listing(aid: &str, urls: &[&str]) -> Vec<u8> {
    serde_json::json!({"v": "KERI10JSON000000_", "t": "rpy", "r": "/oobi/witness", "a": {"aid": aid, "urls": urls}})
        .to_string()
        .into_bytes()
}

fn counts(oobiery: &Oobiery<MemoryOobiStore>) -> Result<[usize; 5], OobiError> {
    let mut counts = [0; 5];
    for (count, table) in counts.iter_mut().zip(Table::ALL) {
        *count = oobiery
            .store()
            .list(table)
            .map_err(|source| OobiError::Store { source })?
            .len();
    }
    Ok(counts)
}

/// Queues `url`, begins, and completes it with `fetched`.
fn resolve(
    url: &str,
    alias: Option<&str>,
    fetched: Fetched,
) -> Result<(Oobiery<MemoryOobiStore>, Recorder, Option<Cue>), OobiError> {
    let mut oobiery = Oobiery::new(MemoryOobiStore::new());
    let mut recorder = Recorder::default();
    oobiery.queue(url, alias, at(0))?;
    assert_eq!(oobiery.begin()?, []);
    assert_eq!(oobiery.requested()?, [url]);
    let cue = oobiery.complete(url, fetched, &mut recorder, at(1))?;
    Ok((oobiery, recorder, cue))
}

#[test]
fn a_cesr_answer_resolves_and_records_the_contact() -> Outcome {
    let (oobiery, recorder, settled) = resolve(
        WITNESS,
        Some("Alice"),
        answer(200, media::JSON_CESR, Some("EA"), b"stream"),
    )?;
    assert_eq!(settled, Some(cue(State::Resolved, WITNESS)));
    assert_eq!(recorder.streams, [(WITNESS.to_owned(), b"stream".to_vec())]);
    assert_eq!(
        recorder.contacts,
        [("EA".to_owned(), "Alice".to_owned(), WITNESS.to_owned())]
    );
    let expected = OobiRecord {
        alias: Some("Alice".to_owned()),
        cid: Some("EA".to_owned()),
        eid: Some("BW".to_owned()),
        role: Some("witness".to_owned()),
        date: Some(at(0)),
        state: Some(State::Resolved),
        ..OobiRecord::default()
    };
    assert_eq!(oobiery.settled(WITNESS)?, Some(expected));
    assert_eq!(counts(&oobiery)?, [0, 0, 0, 1, 0]);
    Ok(())
}

#[test]
fn the_alias_comes_from_the_record_before_the_url() -> Outcome {
    let named = "http://a.example/oobi/EA/controller?name=Bob";
    let (_, recorder, _) = resolve(named, None, answer(200, media::JSON_CESR, None, b"stream"))?;
    assert_eq!(
        recorder.contacts,
        [("EA".to_owned(), "Bob".to_owned(), named.to_owned())]
    );
    let (_, recorder, _) = resolve(named, Some("Carol"), answer(200, media::JSON_CESR, None, b"stream"))?;
    assert_eq!(
        recorder.contacts,
        [("EA".to_owned(), "Carol".to_owned(), named.to_owned())]
    );
    let (_, recorder, settled) = resolve(
        "http://a.example/oobi?name=Bob",
        None,
        answer(200, media::JSON_CESR, None, b"s"),
    )?;
    assert_eq!(settled.map(|cue| cue.state), Some(State::Resolved));
    assert_eq!(recorder.contacts, []);
    Ok(())
}

#[test]
fn other_answers_fail() -> Outcome {
    let cases = [
        answer(500, media::JSON_CESR, None, b"stream"),
        answer(200, "text/html", None, b"stream"),
        answer(200, "", None, b"stream"),
        answer(200, "application/json+cesr; charset=utf-8", None, b"stream"),
        answer(200, media::JSON_CESR, None, b"invalid"),
        answer(200, media::JSON, None, b"{}"),
        answer(200, media::JSON, None, &listing("EOther", &[SCHEMA])),
        answer(200, media::JSON, None, &listing("EA", &[WITNESS])),
        answer(200, media::JSON, None, &listing("EA", &[SCHEMA; MAX_MULTI_URLS + 1])),
    ];
    for fetched in cases {
        let (oobiery, recorder, settled) = resolve(WITNESS, Some("Alice"), fetched.clone())?;
        assert_eq!(settled, Some(cue(State::Failed, WITNESS)), "{fetched:?}");
        assert_eq!(recorder.contacts, [], "{fetched:?}");
        assert_eq!(counts(&oobiery)?, [0, 0, 0, 1, 0], "{fetched:?}");
    }
    Ok(())
}

#[test]
fn a_schema_is_kept_when_its_said_is_the_one_asked_for() -> Outcome {
    for content_type in [media::SCHEMA_JSON, media::JSON, "application/json; charset=utf-8"] {
        let (_, recorder, settled) = resolve(SCHEMA, None, answer(200, content_type, None, b"schema:ESchema"))?;
        assert_eq!(settled, Some(cue(State::Resolved, SCHEMA)), "{content_type}");
        assert_eq!(recorder.schemas, ["ESchema"]);
        let (_, recorder, settled) = resolve(SCHEMA, None, answer(200, content_type, None, b"schema:EOther"))?;
        assert_eq!(settled, Some(cue(State::Failed, SCHEMA)), "{content_type}");
        assert_eq!(recorder.schemas, [""; 0]);
    }
    let (_, _, settled) = resolve(SCHEMA, None, answer(200, media::SCHEMA_JSON, None, b"{}"))?;
    assert_eq!(settled, Some(cue(State::Failed, SCHEMA)));
    Ok(())
}

#[test]
fn a_url_that_is_not_an_oobi_fails_at_once() -> Outcome {
    let mut oobiery = Oobiery::new(MemoryOobiStore::new());
    for url in ["http://a.example/", "ftp://a.example/oobi/EA/witness", "not a url"] {
        oobiery.queue(url, None, at(0))?;
    }
    let cues = oobiery.begin()?;
    assert_eq!(cues.len(), 3);
    assert!(cues.iter().all(|cue| cue.state == State::Failed));
    assert_eq!(counts(&oobiery)?, [0, 0, 0, 3, 0]);
    Ok(())
}

#[test]
fn a_not_found_oobi_is_asked_for_again_then_fails() -> Outcome {
    let mut oobiery = Oobiery::new(MemoryOobiStore::new());
    let mut recorder = Recorder::default();
    oobiery.queue(WITNESS, None, at(0))?;
    let mut now = 0;
    for retries in 0..=3 {
        assert_eq!(oobiery.begin()?, []);
        let fetched = if retries % 2 == 0 {
            Fetched::Unreachable
        } else {
            answer(404, "", None, b"")
        };
        assert_eq!(oobiery.complete(WITNESS, fetched, &mut recorder, at(now))?, None);
        assert_eq!(counts(&oobiery)?, [0, 0, 1, 0, 0]);
        now += 30;
        assert_eq!(oobiery.retry(at(now))?, [], "exactly the delay is not long enough");
        assert_eq!(counts(&oobiery)?, [0, 0, 1, 0, 0]);
        now += 1;
        let cues = oobiery.retry(at(now))?;
        if retries < 3 {
            assert_eq!(cues, []);
            assert_eq!(counts(&oobiery)?, [1, 0, 0, 0, 0]);
        } else {
            assert_eq!(cues, [cue(State::Failed, WITNESS)]);
        }
    }
    let settled = oobiery.settled(WITNESS)?.unwrap_or_default();
    assert_eq!(
        (settled.retries, settled.state, settled.date),
        (3, Some(State::Failed), Some(at(now)))
    );
    assert_eq!(counts(&oobiery)?, [0, 0, 0, 1, 0]);
    Ok(())
}

#[test]
fn the_retry_delay_and_count_can_be_set() -> Outcome {
    let mut oobiery = Oobiery::new(MemoryOobiStore::new()).with_retries(Duration::from_secs(1), 0);
    oobiery.queue(WITNESS, None, at(0))?;
    oobiery.begin()?;
    oobiery.complete(WITNESS, Fetched::Unreachable, &mut Recorder::default(), at(0))?;
    assert_eq!(oobiery.retry(at(1))?, []);
    assert_eq!(oobiery.retry(at(2))?, [cue(State::Failed, WITNESS)]);
    Ok(())
}

#[test]
fn a_multi_oobi_settles_once_everything_it_lists_has() -> Outcome {
    let multi = "http://a.example/oobi/EA/witness";
    let first = "http://b.example/oobi/EA/witness/BX";
    let second = "http://c.example/oobi/EA/witness/BY";
    for (last, state) in [
        (answer(200, media::JSON_CESR, None, b"s"), State::Resolved),
        (answer(500, "", None, b""), State::Failed),
    ] {
        let (mut oobiery, mut recorder, settled) = resolve(
            multi,
            Some("Alice"),
            answer(200, media::JSON, None, &listing("EA", &[first, second])),
        )?;
        assert_eq!(settled, None);
        assert_eq!(counts(&oobiery)?, [2, 0, 0, 0, 1]);
        assert_eq!(oobiery.aggregate()?, []);
        assert_eq!(oobiery.begin()?, []);
        assert_eq!(oobiery.requested()?, [first, second]);
        let resolved = oobiery.complete(first, answer(200, media::JSON_CESR, None, b"s"), &mut recorder, at(2))?;
        assert_eq!(resolved, Some(cue(State::Resolved, first)));
        assert_eq!(oobiery.aggregate()?, []);
        assert_eq!(
            oobiery.complete(second, last, &mut recorder, at(2))?,
            Some(cue(state, second))
        );
        assert_eq!(oobiery.aggregate()?, [cue(state, multi)]);
        assert_eq!(oobiery.aggregate()?, []);
        assert_eq!(counts(&oobiery)?, [0, 0, 0, 3, 0]);
        let settled = oobiery.settled(multi)?.unwrap_or_default();
        assert_eq!(settled.urls, Some(vec![first.to_owned(), second.to_owned()]));
        assert!(
            recorder
                .contacts
                .iter()
                .all(|(cid, alias, _)| cid == "EA" && alias == "Alice")
        );
    }
    Ok(())
}

#[test]
fn multi_oobis_that_list_each_other_fail() -> Outcome {
    let first = "http://a.example/oobi/EA/witness";
    let second = "http://b.example/oobi/EA/witness";
    let (mut oobiery, mut recorder, _) =
        resolve(first, None, answer(200, media::JSON, None, &listing("EA", &[second])))?;
    oobiery.begin()?;
    let looped = oobiery.complete(
        second,
        answer(200, media::JSON, None, &listing("EA", &[first])),
        &mut recorder,
        at(2),
    )?;
    assert_eq!(looped, Some(cue(State::Failed, second)));
    assert_eq!(oobiery.aggregate()?, [cue(State::Failed, first)]);
    assert_eq!(counts(&oobiery)?, [0, 0, 0, 2, 0]);
    Ok(())
}

#[test]
fn an_answer_nobody_asked_for_is_ignored() -> Outcome {
    let mut oobiery = Oobiery::new(MemoryOobiStore::new());
    let mut recorder = Recorder::default();
    let fetched = answer(200, media::JSON_CESR, None, b"stream");
    assert_eq!(oobiery.complete(WITNESS, fetched.clone(), &mut recorder, at(0))?, None);
    oobiery.queue(WITNESS, None, at(0))?;
    assert_eq!(oobiery.complete(WITNESS, fetched, &mut recorder, at(0))?, None);
    assert_eq!(recorder.streams, []);
    assert_eq!(counts(&oobiery)?, [1, 0, 0, 0, 0]);
    Ok(())
}

#[test]
fn queueing_twice_keeps_the_first_record() -> Outcome {
    let mut oobiery = Oobiery::new(MemoryOobiStore::new());
    oobiery.queue(WITNESS, Some("first"), at(0))?;
    oobiery.queue(WITNESS, Some("second"), at(9))?;
    let queued = oobiery
        .into_store()
        .get(Table::Queued, WITNESS)
        .map_err(|source| OobiError::Store { source })?;
    assert_eq!(queued, Some(OobiRecord::queued(at(0), Some("first"))));
    Ok(())
}

fn requested(oobiery: &Oobiery<MemoryOobiStore>, url: &str) -> Result<Option<OobiRecord>, OobiError> {
    oobiery
        .store()
        .get(Table::Requested, url)
        .map_err(|source| OobiError::Store { source })
}

#[test]
fn a_handler_failure_is_an_error_and_leaves_the_oobi_requested() -> Outcome {
    let mut oobiery = Oobiery::new(MemoryOobiStore::new());
    let mut recorder = Recorder::default();
    oobiery.queue(WITNESS, Some("Alice"), at(0))?;
    oobiery.begin()?;
    let before = requested(&oobiery, WITNESS)?;
    let failed = oobiery.complete(
        WITNESS,
        answer(200, media::JSON_CESR, Some("EA"), b"broken"),
        &mut recorder,
        at(1),
    );
    assert!(matches!(&failed, Err(error @ OobiError::Handler { .. }) if std::error::Error::source(error).is_some()));
    assert_eq!(requested(&oobiery, WITNESS)?, before);
    assert_eq!(counts(&oobiery)?, [0, 1, 0, 0, 0]);
    let settled = oobiery.complete(
        WITNESS,
        answer(200, media::JSON_CESR, Some("EA"), b"stream"),
        &mut recorder,
        at(2),
    )?;
    assert_eq!(settled, Some(cue(State::Resolved, WITNESS)));
    assert_eq!(counts(&oobiery)?, [0, 0, 0, 1, 0]);
    Ok(())
}

#[test]
fn a_contact_failure_after_ingest_leaves_the_oobi_requested() -> Outcome {
    let mut oobiery = Oobiery::new(MemoryOobiStore::new());
    let mut recorder = Recorder {
        broken_contacts: true,
        ..Recorder::default()
    };
    oobiery.queue(WITNESS, Some("Alice"), at(0))?;
    oobiery.begin()?;
    let before = requested(&oobiery, WITNESS)?;
    let fetched = answer(200, media::JSON_CESR, Some("EA"), b"stream");
    let failed = oobiery.complete(WITNESS, fetched.clone(), &mut recorder, at(1));
    assert!(matches!(failed, Err(OobiError::Handler { .. })));
    assert_eq!(recorder.streams.len(), 1);
    assert_eq!(requested(&oobiery, WITNESS)?, before, "the record is as it was");
    assert_eq!(counts(&oobiery)?, [0, 1, 0, 0, 0]);
    recorder.broken_contacts = false;
    let settled = oobiery.complete(WITNESS, fetched, &mut recorder, at(2))?;
    assert_eq!(settled, Some(cue(State::Resolved, WITNESS)));
    assert_eq!(
        recorder.contacts,
        [("EA".to_owned(), "Alice".to_owned(), WITNESS.to_owned())]
    );
    Ok(())
}

/// The URL, identifier, role, endpoint, `KERI-AID` and stream a handler was given.
type Fields = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Vec<u8>,
);

/// Keeps what each stream was served with, and accepts it.
#[derive(Default)]
struct Capture(Vec<Fields>);

impl Handler for Capture {
    fn ingest(&mut self, served: &Served<'_>) -> Result<Ingest, BoxError> {
        let owned = |text: Option<&str>| text.map(str::to_owned);
        self.0.push((
            served.url().to_owned(),
            owned(served.cid()),
            owned(served.role()),
            owned(served.eid()),
            owned(served.aid()),
            served.stream().to_vec(),
        ));
        Ok(Ingest::Accepted)
    }
}

#[test]
fn the_handler_is_told_what_was_served() -> Outcome {
    let role = "http://a.example/oobi/EA/witness/BW?name=Alice";
    let blind = "http://a.example/oobi?name=Bob";
    let mut oobiery = Oobiery::new(MemoryOobiStore::new());
    let mut capture = Capture::default();
    oobiery.queue(role, None, at(0))?;
    oobiery.queue(blind, None, at(0))?;
    oobiery.begin()?;
    for (url, aid) in [(role, "EA"), (blind, "EBlind")] {
        let fetched = answer(200, media::JSON_CESR, Some(aid), b"stream");
        assert_eq!(
            oobiery.complete(url, fetched, &mut capture, at(1))?,
            Some(cue(State::Resolved, url))
        );
    }
    let some = |text: &str| Some(text.to_owned());
    assert_eq!(
        capture.0,
        [
            (
                role.to_owned(),
                some("EA"),
                some("witness"),
                some("BW"),
                some("EA"),
                b"stream".to_vec()
            ),
            (blind.to_owned(), None, None, None, some("EBlind"), b"stream".to_vec()),
        ]
    );
    Ok(())
}

/// A store whose writes fail.
struct ReadOnly;

impl OobiStore for ReadOnly {
    fn get(&self, _: Table, _: &str) -> Result<Option<OobiRecord>, BoxError> {
        Ok(None)
    }

    fn put(&mut self, _: Table, _: &str, _: &OobiRecord) -> Result<(), BoxError> {
        Err("read only".into())
    }

    fn remove(&mut self, _: Table, _: &str) -> Result<(), BoxError> {
        Err("read only".into())
    }

    fn list(&self, _: Table) -> Result<Vec<(String, OobiRecord)>, BoxError> {
        Ok(Vec::new())
    }
}

#[test]
fn a_store_failure_is_an_error() {
    let failed = Oobiery::new(ReadOnly).queue(WITNESS, None, at(0));
    assert!(matches!(&failed, Err(error @ OobiError::Store { .. }) if error.to_string().contains("store")));
}

/// A store in memory whose writes fail once `writes` are spent.
struct Budget {
    held: MemoryOobiStore,
    writes: usize,
}

impl Budget {
    fn spend(&mut self) -> Result<(), BoxError> {
        self.writes = self.writes.checked_sub(1).ok_or("out of writes")?;
        Ok(())
    }
}

impl OobiStore for Budget {
    fn get(&self, table: Table, url: &str) -> Result<Option<OobiRecord>, BoxError> {
        self.held.get(table, url)
    }

    fn put(&mut self, table: Table, url: &str, record: &OobiRecord) -> Result<(), BoxError> {
        self.spend()?;
        self.held.put(table, url, record)
    }

    fn remove(&mut self, table: Table, url: &str) -> Result<(), BoxError> {
        self.spend()?;
        self.held.remove(table, url)
    }

    fn list(&self, table: Table) -> Result<Vec<(String, OobiRecord)>, BoxError> {
        self.held.list(table)
    }
}

#[test]
fn a_store_failing_part_way_leaves_the_oobi_in_a_table() -> Outcome {
    let multi = "http://a.example/oobi/EA/witness";
    let cases = [
        answer(200, media::JSON_CESR, None, b"stream"),
        answer(404, "", None, b""),
        answer(200, media::JSON, None, &listing("EA", &[WITNESS, SCHEMA])),
    ];
    for fetched in cases {
        // Settling or retrying takes two writes; fanning out to two OOBIs takes four.
        for writes in 0..5 {
            let mut queued = Oobiery::new(MemoryOobiStore::new());
            queued.queue(multi, None, at(0))?;
            queued.begin()?;
            let mut oobiery = Oobiery::new(Budget {
                held: queued.into_store(),
                writes,
            });
            let completed = oobiery.complete(multi, fetched.clone(), &mut Recorder::default(), at(1));
            let mut tables = Vec::new();
            for table in Table::ALL {
                if oobiery
                    .store()
                    .get(table, multi)
                    .map_err(|source| OobiError::Store { source })?
                    .is_some()
                {
                    tables.push(table);
                }
            }
            assert!(!tables.is_empty(), "{fetched:?} with {writes} writes");
            if completed.is_err() {
                assert!(tables.contains(&Table::Requested), "{fetched:?} with {writes} writes");
            }
            if writes == 4 {
                assert!(completed.is_ok(), "{fetched:?}");
                assert_eq!(tables.len(), 1, "{fetched:?}");
            }
        }
    }
    Ok(())
}

fn tables_holding(oobiery: &Oobiery<Budget>, url: &str) -> Result<usize, OobiError> {
    let mut holding = 0;
    for table in Table::ALL {
        let held = oobiery.store().get(table, url);
        if held.map_err(|source| OobiError::Store { source })?.is_some() {
            holding += 1;
        }
    }
    Ok(holding)
}

#[test]
fn a_store_failing_between_two_steps_leaves_the_oobi_in_a_table() -> Outcome {
    let bad = "not a url";
    for writes in 0..3 {
        // Requesting, and failing a URL that is not an OOBI.
        for url in [WITNESS, bad] {
            let mut queued = Oobiery::new(MemoryOobiStore::new());
            queued.queue(url, None, at(0))?;
            let held = queued.into_store();
            let mut oobiery = Oobiery::new(Budget { held, writes });
            assert_eq!(oobiery.begin().is_ok(), writes == 2, "{url}");
            assert!(tables_holding(&oobiery, url)? >= 1, "{url} with {writes} writes");
        }

        // Asking again, and giving up, after the delay.
        for retries in [3, 0] {
            let mut waiting = Oobiery::new(MemoryOobiStore::new()).with_retries(Duration::from_secs(1), retries);
            waiting.queue(WITNESS, None, at(0))?;
            waiting.begin()?;
            waiting.complete(WITNESS, answer(404, "", None, b""), &mut Recorder::default(), at(1))?;
            let held = waiting.into_store();
            let mut oobiery = Oobiery::new(Budget { held, writes }).with_retries(Duration::from_secs(1), retries);
            assert_eq!(oobiery.retry(at(60)).is_ok(), writes == 2);
            assert!(tables_holding(&oobiery, WITNESS)? >= 1, "{writes} writes");
        }

        // Settling a multi-OOBI.
        let multi = "http://a.example/oobi/EA/witness";
        let mut listed = Oobiery::new(MemoryOobiStore::new());
        let mut recorder = Recorder::default();
        listed.queue(multi, None, at(0))?;
        listed.begin()?;
        listed.complete(
            multi,
            answer(200, media::JSON, None, &listing("EA", &[WITNESS])),
            &mut recorder,
            at(1),
        )?;
        listed.begin()?;
        listed.complete(
            WITNESS,
            answer(200, media::JSON_CESR, None, b"stream"),
            &mut recorder,
            at(2),
        )?;
        let held = listed.into_store();
        let mut oobiery = Oobiery::new(Budget { held, writes });
        assert_eq!(oobiery.aggregate().is_ok(), writes == 2);
        assert!(tables_holding(&oobiery, multi)? >= 1, "{writes} writes");
    }
    Ok(())
}

#[test]
fn a_stream_answered_for_another_identifier_fails_unread() -> Outcome {
    let mut oobiery = Oobiery::new(MemoryOobiStore::new());
    let mut recorder = Recorder::default();
    oobiery.queue(&format!("{WITNESS}?name=Alice"), None, at(0))?;
    oobiery.begin()?;
    let url = oobiery.requested()?.into_iter().next().unwrap_or_default();
    let cued = oobiery.complete(
        &url,
        answer(200, media::JSON_CESR, Some("EOther"), b"stream"),
        &mut recorder,
        at(1),
    )?;
    assert_eq!(cued, Some(cue(State::Failed, &url)));
    assert_eq!((recorder.streams.len(), recorder.contacts.len()), (0, 0));
    assert_eq!(
        oobiery.settled(&url)?.and_then(|record| record.cid),
        Some("EA".to_owned())
    );
    Ok(())
}

#[test]
fn an_empty_keri_aid_names_nobody() -> Outcome {
    let (oobiery, recorder, settled) = resolve(
        WITNESS,
        Some("Alice"),
        answer(200, media::JSON_CESR, Some(""), b"stream"),
    )?;
    assert_eq!(settled, Some(cue(State::Resolved, WITNESS)));
    assert_eq!(
        oobiery.settled(WITNESS)?.and_then(|record| record.cid),
        Some("EA".to_owned())
    );
    assert_eq!(
        recorder.contacts,
        [("EA".to_owned(), "Alice".to_owned(), WITNESS.to_owned())]
    );
    Ok(())
}
