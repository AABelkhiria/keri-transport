//! Replays how keripy's `Oobiery` resolves OOBIs through [`Oobiery`], pass by pass.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::Path;

use keri_oobi::error::BoxError;
use keri_oobi::moment::Moment;
use keri_oobi::oobiery::{Fetched, Handler, Ingest, MAX_RETRIES, Oobiery, RETRY_DELAY, Schema, Served};
use keri_oobi::store::{MemoryOobiStore, OobiStore, Table};
use serde::Deserialize;
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn Error>>;

/// Records keyed by URL, by keripy table name.
type Tables = BTreeMap<String, BTreeMap<String, Value>>;

#[derive(Deserialize)]
struct Fixture {
    schema_version: u32,
    reference_version: String,
    retry_delay_seconds: u64,
    max_retries: u32,
    scenarios: Vec<Scenario>,
}

#[derive(Deserialize)]
struct Scenario {
    name: String,
    queued: Vec<Queued>,
    schemas: Vec<SchemaCheck>,
    passes: Vec<Pass>,
}

/// An OOBI queued for resolution.
#[derive(Deserialize)]
struct Queued {
    url: String,
    alias: Option<String>,
    date: String,
}

/// What keripy's `Schemer` made of a body.
#[derive(Deserialize)]
struct SchemaCheck {
    body_hex: String,
    valid: bool,
    said: Option<String>,
}

/// One `processFlows` call and what keripy held after it.
#[derive(Deserialize)]
struct Pass {
    now: String,
    queued: Vec<Queued>,
    responses: Vec<Offered>,
    error: Option<String>,
    tables: Tables,
    cues: Vec<KeripyCue>,
    parsed_hex: Vec<String>,
    contacts: Vec<Contact>,
    schemas_pinned: Vec<String>,
}

/// A canned answer to a fetch.
#[derive(Deserialize)]
struct Offered {
    url: String,
    #[serde(default)]
    unreachable: bool,
    #[serde(default)]
    status: u16,
    #[serde(default)]
    content_type: Option<String>,
    #[serde(default)]
    aid: Option<String>,
    #[serde(default)]
    body_hex: String,
}

#[derive(Deserialize)]
struct KeripyCue {
    kin: Option<String>,
    oobi: String,
}

/// A contact recorded for an identifier.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct Contact {
    pre: String,
    alias: String,
    oobi: String,
}

/// Everything compared after a pass.
#[derive(Clone, Debug, PartialEq)]
struct Observed {
    tables: Tables,
    cues: Vec<(Option<String>, String)>,
    parsed: Vec<Vec<u8>>,
    contacts: Vec<Contact>,
    pinned: Vec<String>,
}

impl Observed {
    fn keripy(pass: &Pass) -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            tables: pass.tables.clone(),
            cues: pass
                .cues
                .iter()
                .map(|cue| (cue.kin.clone(), cue.oobi.clone()))
                .collect(),
            parsed: pass.parsed_hex.iter().map(|text| hex(text)).collect::<Result<_, _>>()?,
            contacts: pass.contacts.clone(),
            pinned: pass.schemas_pinned.clone(),
        })
    }

    fn table(&mut self, name: &str) -> Result<&mut BTreeMap<String, Value>, Box<dyn Error>> {
        Ok(self.tables.get_mut(name).ok_or("no such table")?)
    }

    fn take(&mut self, name: &str, url: &str) -> Result<Value, Box<dyn Error>> {
        Ok(self.table(name)?.remove(url).ok_or("no such record")?)
    }

    fn put(&mut self, name: &str, url: &str, record: Value) -> Result<(), Box<dyn Error>> {
        self.table(name)?.insert(url.to_owned(), record);
        Ok(())
    }

    /// Moves `url` from table `from` to `roobi` with `state`, cueing it.
    fn settle(&mut self, from: &str, url: &str, state: &str) -> Result<(), Box<dyn Error>> {
        let mut record = self.take(from, url)?;
        set(&mut record, "state", json!(state))?;
        self.put("roobi", url, record)?;
        self.cues.push((Some(state.to_owned()), url.to_owned()));
        Ok(())
    }

    /// Fails each of `queued` as it was queued, as [`Oobiery::begin`] fails a URL that is not an OOBI.
    fn refuse(&mut self, queued: &[Queued]) -> Result<(), Box<dyn Error>> {
        for table in self.tables.values_mut() {
            table.clear();
        }
        self.cues.clear();
        self.parsed.clear();
        self.contacts.clear();
        let mut urls = Vec::new();
        for item in queued {
            let record = json!({
                "oobialias": item.alias, "said": null, "cid": null, "eid": null, "role": null,
                "date": item.date, "state": "failed", "urls": null, "retries": 0,
            });
            self.put("roobi", &item.url, record)?;
            urls.push(item.url.clone());
        }
        urls.sort();
        self.cues = urls.into_iter().map(|url| (Some("failed".to_owned()), url)).collect();
        Ok(())
    }
}

fn set(record: &mut Value, field: &str, value: Value) -> Result<(), Box<dyn Error>> {
    record
        .as_object_mut()
        .ok_or("not a record")?
        .insert(field.to_owned(), value);
    Ok(())
}

/// A handler that accepts every stream, as keripy does, and judges schemas as keripy's `Schemer` did.
struct Recorder<'fixture> {
    schemas: &'fixture [SchemaCheck],
    parsed: Vec<Vec<u8>>,
    contacts: Vec<Contact>,
    pinned: Vec<String>,
}

impl Handler for Recorder<'_> {
    fn ingest(&mut self, served: &Served<'_>) -> Result<Ingest, BoxError> {
        self.parsed.push(served.stream().to_vec());
        Ok(Ingest::Accepted)
    }

    fn contact(&mut self, cid: &str, alias: &str, oobi: &str) -> Result<(), BoxError> {
        self.contacts.push(Contact {
            pre: cid.to_owned(),
            alias: alias.to_owned(),
            oobi: oobi.to_owned(),
        });
        Ok(())
    }

    fn schema(&mut self, expected: Option<&str>, raw: &[u8]) -> Result<Schema, BoxError> {
        let check = self
            .schemas
            .iter()
            .find(|check| hex(&check.body_hex).is_ok_and(|body| body == raw))
            .ok_or("a body keripy never offered as a schema")?;
        Ok(match (&check.said, expected) {
            _ if !check.valid => Schema::Invalid,
            (Some(said), Some(expected)) if said == expected => {
                self.pinned.push(said.clone());
                Schema::Kept
            }
            _ => Schema::Mismatch,
        })
    }
}

fn fixture() -> Result<Fixture, Box<dyn Error>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/oobiery-keripy/v1.json");
    let fixture: Fixture = serde_json::from_str(&fs::read_to_string(path)?)?;
    if fixture.schema_version != 1 || fixture.reference_version != "1.3.6" {
        return Err("unexpected fixture version".into());
    }
    Ok(fixture)
}

fn hex(text: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    text.as_bytes()
        .chunks(2)
        .map(|pair| Ok(u8::from_str_radix(std::str::from_utf8(pair)?, 16)?))
        .collect()
}

fn fetched(pass: &Pass, url: &str) -> Result<Fetched, Box<dyn Error>> {
    let offered = pass
        .responses
        .iter()
        .find(|offered| offered.url == url)
        .ok_or("no response for a requested URL")?;
    if offered.unreachable {
        return Ok(Fetched::Unreachable);
    }
    Ok(Fetched::Response {
        status: offered.status,
        content_type: offered.content_type.clone(),
        aid: offered.aid.clone(),
        body: hex(&offered.body_hex)?,
    })
}

fn tables(store: &MemoryOobiStore) -> Result<Tables, Box<dyn Error>> {
    let mut tables = Tables::new();
    for table in Table::ALL {
        let mut records = BTreeMap::new();
        for (url, record) in store.list(table).map_err(|error| -> Box<dyn Error> { error })? {
            records.insert(url, serde_json::to_value(record)?);
        }
        tables.insert(table.keripy_name().to_owned(), records);
    }
    Ok(tables)
}

/// Turns what keripy held after `index` into what this crate holds, where they differ. Returns
/// whether they do.
fn differs(
    scenario: &Scenario,
    index: usize,
    pass: &Pass,
    previous: &Observed,
    expected: &mut Observed,
) -> Result<bool, Box<dyn Error>> {
    let url = scenario.queued.first().ok_or("nothing queued")?.url.as_str();
    let now = json!(pass.now);
    match (scenario.name.as_str(), index) {
        // A queued URL that is not an OOBI fails; keripy leaves it queued, or fetches it when its
        // well-known pattern leaves the dot unescaped or the scheme is not HTTP.
        ("blind_uppercase_path" | "not_an_oobi" | "well_known_dot_wildcard" | "non_http_scheme", 0) => {
            expected.refuse(&scenario.queued)?;
        }
        // Not found after the last retry fails with a cue; keripy drops it.
        ("not_found_until_retries_exhausted", 4) => {
            let mut record = previous.tables.get("oobis").and_then(|table| table.get(url)).cloned();
            let record = record.as_mut().ok_or("not queued")?;
            set(record, "date", now)?;
            expected.put("oobis", url, record.clone())?;
            expected.settle("oobis", url, "failed")?;
        }
        // An unreachable OOBI is retried like a 404; keripy waits forever.
        ("unreachable", 0) => {
            let record = expected.take("coobi", url)?;
            expected.put("eoobi", url, record)?;
        }
        ("unreachable", 1) => {
            expected.tables.clone_from(&previous.tables);
            let mut record = expected.take("eoobi", url)?;
            set(&mut record, "date", now)?;
            set(&mut record, "retries", json!(1))?;
            expected.put("oobis", url, record)?;
        }
        // A response with no content type, or a JSON body that is not one KERI message, fails; keripy raises.
        ("missing_content_type" | "json_cesr_with_parameter" | "json_not_keri", 0) => {
            expected.settle("coobi", url, "failed")?;
        }
        // A stream answered for another identifier fails; keripy resolves it under that identifier.
        ("role_aid_header_differs", 0) => {
            let named = url.split("/oobi/").nth(1).and_then(|rest| rest.split('/').next());
            let mut record = expected.take("roobi", url)?;
            set(&mut record, "cid", json!(named))?;
            set(&mut record, "state", json!("failed"))?;
            expected.put("roobi", url, record)?;
            expected.cues = vec![(Some("failed".to_owned()), url.to_owned())];
            expected.contacts.clear();
            expected.parsed.clear();
        }
        // An empty `KERI-AID` names nobody; keripy takes it as the identifier and records no contact.
        ("role_aid_header_empty", 0) => {
            let named = url.split("/oobi/").nth(1).and_then(|rest| rest.split('/').next());
            let mut record = expected.take("roobi", url)?;
            set(&mut record, "cid", json!(named))?;
            let alias = record
                .get("oobialias")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            expected.put("roobi", url, record)?;
            expected.contacts = vec![Contact {
                pre: named.unwrap_or_default().to_owned(),
                alias,
                oobi: url.to_owned(),
            }];
        }
        // keripy's parser loops forever on an incomplete stream; this test's handler accepts it.
        ("cesr_truncated" | "cesr_plain_json", 0) => expected.settle("coobi", url, "resolved")?,
        // A JSON body read as a schema settles with a cue; keripy raises none.
        ("schema_as_json", 0) => expected.cues.push((Some("resolved".to_owned()), url.to_owned())),
        ("schema_mismatch_as_json" | "schema_on_role_oobi", 0) => {
            expected.cues.push((Some("failed".to_owned()), url.to_owned()));
        }
        // A multi-OOBI answer raises no cue; keripy raises one with no state.
        ("multi_witness_resolved" | "multi_controller_resolved" | "multi_child_fails", 0) => expected.cues.clear(),
        // A settled multi-OOBI leaves moobi and raises a cue; keripy does neither.
        ("multi_witness_resolved" | "multi_controller_resolved" | "multi_child_fails", 1) => {
            expected.take("moobi", url)?;
            let settled = expected.tables.get("roobi").and_then(|table| table.get(url));
            let state = settled.and_then(|record| record.get("state")).and_then(Value::as_str);
            expected.cues.push((state.map(str::to_owned), url.to_owned()));
        }
        ("multi_empty_urls", 0) => {
            expected.take("moobi", url)?;
            expected.cues = vec![(Some("resolved".to_owned()), url.to_owned())];
        }
        ("multi_empty_urls", 1) => {
            expected.take("moobi", url)?;
        }
        // A multi-OOBI answer for another identifier fails; keripy leaves it requested.
        ("multi_aid_mismatch" | "multi_on_blind_oobi", 0) => {
            expected.cues.clear();
            expected.settle("coobi", url, "failed")?;
        }
        // A multi-OOBI answer that lists itself fails; keripy asks for it again forever.
        ("multi_lists_itself", 0) => {
            expected.cues.clear();
            expected.take("oobis", url)?;
            let mut record = expected.take("moobi", url)?;
            set(&mut record, "urls", Value::Null)?;
            expected.put("coobi", url, record)?;
            expected.settle("coobi", url, "failed")?;
        }
        ("multi_lists_itself", 1) => {
            expected.tables.clone_from(&previous.tables);
            expected.cues.clear();
        }
        // A settled record replaces an earlier one; keripy keeps the first.
        ("requeued_after_resolved" | "requeued_after_failed", 1) => {
            let alias = pass.queued.first().ok_or("nothing queued again")?.alias.clone();
            let mut record = expected.take("roobi", url)?;
            set(&mut record, "oobialias", json!(alias))?;
            set(&mut record, "date", now)?;
            set(&mut record, "state", json!("resolved"))?;
            expected.put("roobi", url, record)?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

#[test]
fn the_oobiery_resolves_as_keripy_does() -> TestResult {
    let fixture = fixture()?;
    assert_eq!(RETRY_DELAY.as_secs(), fixture.retry_delay_seconds);
    assert_eq!(MAX_RETRIES, fixture.max_retries);
    assert!(!fixture.scenarios.is_empty());
    for scenario in &fixture.scenarios {
        let mut oobiery = Oobiery::new(MemoryOobiStore::new());
        for item in &scenario.queued {
            oobiery.queue(&item.url, item.alias.as_deref(), Moment::parse(&item.date)?)?;
        }
        let mut previous: Option<Observed> = None;
        for (index, pass) in scenario.passes.iter().enumerate() {
            let now = Moment::parse(&pass.now)?;
            for item in &pass.queued {
                oobiery.queue(&item.url, item.alias.as_deref(), Moment::parse(&item.date)?)?;
            }
            let mut handler = Recorder {
                schemas: &scenario.schemas,
                parsed: Vec::new(),
                contacts: Vec::new(),
                pinned: Vec::new(),
            };
            let mut cues = oobiery.begin()?;
            for url in oobiery.requested()? {
                cues.extend(oobiery.complete(&url, fetched(pass, &url)?, &mut handler, now)?);
            }
            cues.extend(oobiery.retry(now)?);
            cues.extend(oobiery.aggregate()?);
            let actual = Observed {
                tables: tables(oobiery.store())?,
                cues: cues
                    .into_iter()
                    .map(|cue| (Some(cue.state.as_str().to_owned()), cue.url))
                    .collect(),
                parsed: handler.parsed,
                contacts: handler.contacts,
                pinned: handler.pinned,
            };
            let mut expected = Observed::keripy(pass)?;
            let before = previous.as_ref().unwrap_or(&expected).clone();
            let differs = differs(scenario, index, pass, &before, &mut expected)?;
            assert!(
                pass.error.is_none() || differs,
                "{} pass {index}: keripy raised",
                scenario.name
            );
            assert_eq!(actual, expected, "{} pass {index}", scenario.name);
            previous = Some(actual);
        }
    }
    Ok(())
}
