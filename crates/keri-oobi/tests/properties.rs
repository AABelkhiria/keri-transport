//! Properties of the grammar, the clock value and the state machine.

mod support;

use keri_oobi::keri_http::media;
use keri_oobi::moment::Moment;
use keri_oobi::oobiery::{Fetched, Oobiery};
use keri_oobi::store::{MemoryOobiStore, OobiStore, Table};
use keri_oobi::url::{OobiKind, OobiUrl};
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use support::Recorder;

const URLS: [&str; 4] = [
    "http://a.example/oobi/EA/witness",
    "http://b.example/oobi/EA/witness/BX",
    "http://c.example/oobi/ESchema",
    "http://d.example/nothing",
];

fn fail<T, E: core::fmt::Display>(result: Result<T, E>) -> Result<T, TestCaseError> {
    result.map_err(|error| TestCaseError::fail(error.to_string()))
}

fn segment() -> impl Strategy<Value = String> {
    "[A-Za-z0-9_-]{1,44}"
}

/// One answer: a status, a content type, and a body.
fn fetched() -> impl Strategy<Value = Fetched> {
    let listing = |urls: Vec<usize>| {
        let urls: Vec<&str> = urls.iter().filter_map(|index| URLS.get(*index).copied()).collect();
        serde_json::json!({"t": "rpy", "r": "/oobi/witness", "a": {"aid": "EA", "urls": urls}}).to_string()
    };
    let body = prop_oneof![
        Just(b"stream".to_vec()),
        Just(b"invalid".to_vec()),
        Just(b"schema:ESchema".to_vec()),
        prop::collection::vec(0_usize..URLS.len(), 0..3).prop_map(move |urls| listing(urls).into_bytes()),
    ];
    let content_type = prop_oneof![
        Just(Some(media::JSON_CESR)),
        Just(Some(media::JSON)),
        Just(Some(media::SCHEMA_JSON)),
        Just(None)
    ];
    let response = (prop_oneof![Just(200_u16), Just(404), Just(500)], content_type, body).prop_map(
        |(status, content_type, body)| Fetched::Response {
            status,
            content_type: content_type.map(str::to_owned),
            aid: None,
            body,
        },
    );
    prop_oneof![4 => response, 1 => Just(Fetched::Unreachable)]
}

proptest! {
    #[test]
    fn a_moment_survives_its_text(micros in 0_u64..=253_402_300_799_999_999, other in 0_u64..=253_402_300_799_999_999) {
        let moment = Moment::from_unix_micros(micros);
        prop_assert_eq!(Moment::parse(&moment.to_string()), Ok(moment));
        let later = Moment::from_unix_micros(other);
        prop_assert_eq!(moment.to_string().cmp(&later.to_string()), moment.cmp(&later));
    }

    #[test]
    fn any_text_is_a_moment_or_refused(text in "\\PC{0,40}") {
        if let Ok(moment) = Moment::parse(&text) {
            prop_assert_eq!(Moment::parse(&moment.to_string()), Ok(moment));
        }
    }

    #[test]
    fn a_role_oobi_gives_back_its_parts(cid in segment(), role in segment(), eid in prop::option::of(segment()), alias in "[A-Za-z0-9]{1,12}") {
        let path = eid.as_ref().map_or_else(|| format!("{cid}/{role}"), |eid| format!("{cid}/{role}/{eid}"));
        let parsed = fail(OobiUrl::parse(&format!("https://w.example:5642/oobi/{path}?name={alias}")))?;
        prop_assert_eq!(parsed.kind(), &OobiKind::Role { cid: cid.clone(), role, eid });
        prop_assert_eq!(parsed.alias(), Some(alias.as_str()));
        let data = fail(OobiUrl::parse(&format!("http://w.example/oobi/{cid}")))?;
        prop_assert_eq!(data.kind(), &OobiKind::Data { said: cid.clone() });
        let well_known = fail(OobiUrl::parse(&format!("http://w.example/.well-known/keri/oobi/{cid}")))?;
        prop_assert_eq!(well_known.kind(), &OobiKind::WellKnown { cid });
    }

    #[test]
    fn any_text_is_an_oobi_or_refused(text in "\\PC{0,80}", path in "[a-zA-Z/.?=&%+-]{0,40}") {
        for candidate in [text, format!("http://a.example/{path}")] {
            if let Ok(parsed) = OobiUrl::parse(&candidate) {
                prop_assert_eq!(parsed.as_str(), candidate.as_str());
            }
        }
    }

    /// Whatever is queued and answered, every cue names a settled record in that state, only
    /// settled records carry a state, and once answers stop being `404` everything settles.
    #[test]
    fn everything_queued_settles(
        queued in prop::collection::vec(0_usize..URLS.len(), 1..4),
        answers in prop::collection::vec(fetched(), 0..24),
    ) {
        let mut oobiery = Oobiery::new(MemoryOobiStore::new());
        let mut recorder = Recorder::default();
        let mut answers = answers.into_iter();
        for index in &queued {
            fail(oobiery.queue(URLS.get(*index).copied().unwrap_or_default(), None, Moment::default()))?;
        }
        let mut seconds = 0;
        for _ in 0..64 {
            seconds += 31;
            let now = Moment::from_unix_micros(seconds * 1_000_000);
            let mut cues = fail(oobiery.begin())?;
            for url in fail(oobiery.requested())? {
                let last = Fetched::Response { status: 500, content_type: None, aid: None, body: Vec::new() };
                cues.extend(fail(oobiery.complete(&url, answers.next().unwrap_or(last), &mut recorder, now))?);
            }
            cues.extend(fail(oobiery.retry(now))?);
            cues.extend(fail(oobiery.aggregate())?);
            for cue in cues {
                let settled = fail(oobiery.settled(&cue.url))?;
                prop_assert_eq!(settled.and_then(|record| record.state), Some(cue.state));
            }
            for table in Table::ALL {
                for (url, record) in fail(oobiery.store().list(table))? {
                    prop_assert_eq!(record.state.is_some(), table == Table::Settled, "{} in {:?}", url, table);
                }
            }
        }
        for table in [Table::Queued, Table::Requested, Table::Retrying, Table::Multi] {
            prop_assert_eq!(fail(oobiery.store().list(table))?.len(), 0, "{:?} still holds records", table);
        }
        for index in queued {
            let url = URLS.get(index).copied().unwrap_or_default();
            prop_assert!(fail(oobiery.settled(url))?.is_some(), "{} never settled", url);
        }
        prop_assert!(recorder.contacts.is_empty());
        prop_assert!(recorder.schemas.iter().all(|said| said == "ESchema"));
    }
}
