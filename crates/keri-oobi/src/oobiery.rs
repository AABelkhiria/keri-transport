//! The resolution state machine, with no I/O.
//!
//! One pass is [`Oobiery::begin`], a fetch of every URL [`Oobiery::requested`] lists with each
//! answer given to [`Oobiery::complete`], then [`Oobiery::retry`] and [`Oobiery::aggregate`].
//! [`Resolver`](crate::resolver::Resolver) does exactly that over a transport.
//!
//! An OOBI moves through the tables of [`Table`]: queued, requested, then settled as resolved
//! or failed. One answered `404`, or not answered at all, waits in [`Table::Retrying`] and is
//! queued again after a delay, a bounded number of times. A multi-OOBI answer queues the OOBIs
//! it lists and settles once they all have.
//!
//! # Differences from keripy
//!
//! - A queued URL that is not an `http` or `https` OOBI fails; keripy may leave it queued or fetch it anyway.
//! - An OOBI that is still not found after the last retry fails with a cue; keripy drops it.
//! - A request that cannot be sent is retried like a `404`; keripy waits forever.
//! - A response with no content type, or JSON that is neither a schema nor a reply, fails; keripy raises.
//! - A multi-OOBI answer fails if it names another identifier, could loop, or lists too many URLs.
//! - A settled multi-OOBI leaves [`Table::Multi`] and raises a cue; keripy does neither.
//! - Every settled OOBI raises a cue; keripy raises none for a schema served as plain JSON.
//! - A settled record replaces an earlier one for the same URL; keripy keeps the first.
//! - A stream answered for an identifier other than the one the OOBI names fails; keripy resolves it.
//! - A multi-OOBI answer is read as JSON and its SAID is not checked, since it is unsigned.
//! - The handler says whether a CESR stream was acceptable; keripy resolves whatever it parsed.

use core::time::Duration;

use keri_http::media;
use serde::Deserialize;

use crate::error::{BoxError, OobiError};
use crate::moment::Moment;
use crate::record::{Cue, OobiRecord, State};
use crate::store::{OobiStore, Table};
use crate::url::{OobiKind, OobiUrl};

/// How long an OOBI that was not found waits before it is asked for again: 30 seconds.
pub const RETRY_DELAY: Duration = Duration::from_secs(30);

/// How many times an OOBI that was not found is asked for again.
pub const MAX_RETRIES: u32 = 3;

/// The most OOBIs one multi-OOBI answer may list.
pub const MAX_MULTI_URLS: usize = 64;

/// What fetching an OOBI URL gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fetched {
    /// A response.
    Response {
        /// Its status code.
        status: u16,
        /// Its `Content-Type` header.
        content_type: Option<String>,
        /// Its `KERI-AID` header.
        aid: Option<String>,
        /// Its body.
        body: Vec<u8>,
    },
    /// No response: the request could not be sent or timed out.
    Unreachable,
}

/// What a handler made of a JSON body offered as a schema.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Schema {
    /// A valid schema whose SAID is the expected one; the handler kept it.
    Kept,
    /// A valid schema with another SAID, or none was expected.
    Mismatch,
    /// Not a valid schema.
    Invalid,
}

/// What an OOBI served as a CESR stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Served<'a> {
    url: &'a str,
    cid: Option<&'a str>,
    role: Option<&'a str>,
    eid: Option<&'a str>,
    aid: Option<&'a str>,
    stream: &'a [u8],
}

impl Served<'_> {
    /// The OOBI URL.
    #[must_use]
    pub const fn url(&self) -> &str {
        self.url
    }

    /// The identifier the OOBI names; absent for a blind OOBI.
    #[must_use]
    pub const fn cid(&self) -> Option<&str> {
        self.cid
    }

    /// The role the OOBI names.
    #[must_use]
    pub const fn role(&self) -> Option<&str> {
        self.role
    }

    /// The endpoint identifier the OOBI names.
    #[must_use]
    pub const fn eid(&self) -> Option<&str> {
        self.eid
    }

    /// The response's `KERI-AID` header.
    #[must_use]
    pub const fn aid(&self) -> Option<&str> {
        self.aid
    }

    /// The stream, untrusted.
    #[must_use]
    pub const fn stream(&self) -> &[u8] {
        self.stream
    }
}

/// What a handler made of a CESR stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ingest {
    /// The stream was complete and valid: the OOBI resolves.
    Accepted,
    /// The stream was not acceptable: the OOBI fails.
    Refused,
}

/// What the application does with what OOBIs serve.
pub trait Handler {
    /// Parses and verifies the CESR stream an OOBI served.
    ///
    /// Answers [`Ingest::Accepted`] only if the whole stream parsed and the identifier the OOBI
    /// names (for a blind OOBI, the one in `KERI-AID`) is known afterwards; otherwise
    /// [`Ingest::Refused`]. A stream cut between two messages still parses, so parsing without
    /// error does not prove it was complete.
    ///
    /// # Errors
    ///
    /// A failure of the application, not of the stream.
    fn ingest(&mut self, served: &Served<'_>) -> Result<Ingest, BoxError>;

    /// Records `alias` and the `oobi` URL for identifier `cid`.
    ///
    /// # Errors
    ///
    /// A failure of the application.
    fn contact(&mut self, cid: &str, alias: &str, oobi: &str) -> Result<(), BoxError> {
        let _ = (cid, alias, oobi);
        Ok(())
    }

    /// Verifies `raw` as a schema, and keeps it if its SAID is `expected`.
    ///
    /// # Errors
    ///
    /// A failure of the application.
    fn schema(&mut self, expected: Option<&str>, raw: &[u8]) -> Result<Schema, BoxError> {
        let _ = (expected, raw);
        Ok(Schema::Invalid)
    }
}

/// The OOBI resolution state machine over a store.
#[derive(Clone, Debug)]
pub struct Oobiery<S> {
    store: S,
    retry_delay: Duration,
    max_retries: u32,
}

impl<S: OobiStore> Oobiery<S> {
    /// A state machine over `store`, with [`RETRY_DELAY`] and [`MAX_RETRIES`].
    #[must_use]
    pub const fn new(store: S) -> Self {
        Self {
            store,
            retry_delay: RETRY_DELAY,
            max_retries: MAX_RETRIES,
        }
    }

    /// Sets how long a not-found OOBI waits and how many times it is asked for again.
    #[must_use]
    pub const fn with_retries(mut self, delay: Duration, max_retries: u32) -> Self {
        self.retry_delay = delay;
        self.max_retries = max_retries;
        self
    }

    /// The store.
    #[must_use]
    pub const fn store(&self) -> &S {
        &self.store
    }

    /// Returns the store.
    #[must_use]
    pub fn into_store(self) -> S {
        self.store
    }

    /// Queues `url` for resolution at `now`, unless it is queued already.
    ///
    /// # Errors
    ///
    /// [`OobiError::Store`].
    pub fn queue(&mut self, url: &str, alias: Option<&str>, now: Moment) -> Result<(), OobiError> {
        self.put_new(Table::Queued, url, &OobiRecord::queued(now, alias))
    }

    /// How `url` settled, if it has.
    ///
    /// # Errors
    ///
    /// [`OobiError::Store`].
    pub fn settled(&self, url: &str) -> Result<Option<OobiRecord>, OobiError> {
        self.store.get(Table::Settled, url).map_err(OobiError::store)
    }

    /// Moves every queued OOBI to requested, failing those whose URL is not an OOBI.
    ///
    /// # Errors
    ///
    /// [`OobiError::Store`].
    pub fn begin(&mut self) -> Result<Vec<Cue>, OobiError> {
        let mut cues = Vec::new();
        for (url, mut record) in self.list(Table::Queued)? {
            let Ok(parsed) = OobiUrl::parse(&url) else {
                let cue = self.settle(&url, record, State::Failed)?;
                self.remove(Table::Queued, &url)?;
                cues.push(cue);
                continue;
            };
            match parsed.kind() {
                OobiKind::Blind => {}
                OobiKind::Role { cid, role, eid } => {
                    record.cid = Some(cid.clone());
                    record.role = Some(role.clone());
                    record.eid.clone_from(eid);
                }
                OobiKind::Data { said } => record.said = Some(said.clone()),
                OobiKind::WellKnown { cid } => record.cid = Some(cid.clone()),
            }
            if record.alias.is_none() {
                record.alias = parsed.alias().map(str::to_owned);
            }
            self.put(Table::Requested, &url, &record)?;
            self.remove(Table::Queued, &url)?;
        }
        Ok(cues)
    }

    /// The URLs to fetch: every requested OOBI.
    ///
    /// # Errors
    ///
    /// [`OobiError::Store`].
    pub fn requested(&self) -> Result<Vec<String>, OobiError> {
        Ok(self.list(Table::Requested)?.into_iter().map(|(url, _)| url).collect())
    }

    /// Takes what fetching the requested `url` gave, at `now`. Returns a cue once the OOBI
    /// settles, and nothing if it will be retried, fanned out, or was not requested.
    ///
    /// # Errors
    ///
    /// [`OobiError::Store`] or [`OobiError::Handler`]. The OOBI then stays requested.
    pub fn complete<H: Handler>(
        &mut self,
        url: &str,
        fetched: Fetched,
        handler: &mut H,
        now: Moment,
    ) -> Result<Option<Cue>, OobiError> {
        let Some(mut record) = self.store.get(Table::Requested, url).map_err(OobiError::store)? else {
            return Ok(None);
        };
        let (status, content_type, aid, body) = match fetched {
            Fetched::Unreachable => (404, None, None, Vec::new()),
            Fetched::Response {
                status,
                content_type,
                aid,
                body,
            } => (status, content_type, aid, body),
        };
        // The record leaves `Requested` only once its next table holds it.
        if status == 404 {
            self.put(Table::Retrying, url, &record)?;
            self.remove(Table::Requested, url)?;
            return Ok(None);
        }
        let content_type = content_type.unwrap_or_default();
        let state = if status != 200 || (content_type == media::JSON_CESR && names_another(&record, aid.as_deref())) {
            State::Failed
        } else if content_type == media::JSON_CESR {
            let served = Served {
                url,
                cid: record.cid.as_deref(),
                role: record.role.as_deref(),
                eid: record.eid.as_deref(),
                aid: aid.as_deref(),
                stream: &body,
            };
            match handler.ingest(&served).map_err(OobiError::handler)? {
                Ingest::Accepted => {
                    if aid.is_some() {
                        record.cid = aid;
                    }
                    if let (Some(alias), Some(cid)) = (&record.alias, &record.cid)
                        && !cid.is_empty()
                    {
                        handler.contact(cid, alias, url).map_err(OobiError::handler)?;
                    }
                    State::Resolved
                }
                Ingest::Refused => State::Failed,
            }
        } else if content_type == media::SCHEMA_JSON {
            match handler
                .schema(record.said.as_deref(), &body)
                .map_err(OobiError::handler)?
            {
                Schema::Kept => State::Resolved,
                Schema::Mismatch | Schema::Invalid => State::Failed,
            }
        } else if content_type.starts_with(media::JSON) {
            match handler
                .schema(record.said.as_deref(), &body)
                .map_err(OobiError::handler)?
            {
                Schema::Kept => State::Resolved,
                Schema::Mismatch => State::Failed,
                Schema::Invalid => match listed(url, &record, &body) {
                    Some(urls) if !self.waits_on_any(&urls)? => {
                        self.fan_out(url, record, urls, now)?;
                        self.remove(Table::Requested, url)?;
                        return Ok(None);
                    }
                    _ => State::Failed,
                },
            }
        } else {
            State::Failed
        };
        let cue = self.settle(url, record, state)?;
        self.remove(Table::Requested, url)?;
        Ok(Some(cue))
    }

    /// Queues again every not-found OOBI that has waited long enough at `now`, failing those
    /// already asked for the most times.
    ///
    /// # Errors
    ///
    /// [`OobiError::Store`].
    pub fn retry(&mut self, now: Moment) -> Result<Vec<Cue>, OobiError> {
        let mut cues = Vec::new();
        for (url, mut record) in self.list(Table::Retrying)? {
            if now.since(record.date.unwrap_or_default()) <= self.retry_delay {
                continue;
            }
            record.date = Some(now);
            if record.retries < self.max_retries {
                record.retries += 1;
                self.put(Table::Queued, &url, &record)?;
                self.remove(Table::Retrying, &url)?;
            } else {
                let cue = self.settle(&url, record, State::Failed)?;
                self.remove(Table::Retrying, &url)?;
                cues.push(cue);
            }
        }
        Ok(cues)
    }

    /// Settles every multi-OOBI whose listed OOBIs have all settled: failed if any failed.
    ///
    /// # Errors
    ///
    /// [`OobiError::Store`].
    pub fn aggregate(&mut self) -> Result<Vec<Cue>, OobiError> {
        let mut cues = Vec::new();
        for (url, record) in self.list(Table::Multi)? {
            let mut state = State::Resolved;
            let mut complete = true;
            for listed in record.urls.iter().flatten() {
                match self.settled(listed)?.and_then(|settled| settled.state) {
                    Some(State::Resolved) => {}
                    Some(State::Failed) => state = State::Failed,
                    None => {
                        complete = false;
                        break;
                    }
                }
            }
            if complete {
                let cue = self.settle(&url, record, state)?;
                self.remove(Table::Multi, &url)?;
                cues.push(cue);
            }
        }
        Ok(cues)
    }

    /// Whether any of `urls` is a multi-OOBI still waiting, which listing it again would loop.
    fn waits_on_any(&self, urls: &[String]) -> Result<bool, OobiError> {
        for url in urls {
            if self.store.get(Table::Multi, url).map_err(OobiError::store)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn fan_out(&mut self, url: &str, mut record: OobiRecord, urls: Vec<String>, now: Moment) -> Result<(), OobiError> {
        for listed in &urls {
            let mut queued = OobiRecord::queued(now, record.alias.as_deref());
            queued.cid.clone_from(&record.cid);
            self.put_new(Table::Queued, listed, &queued)?;
        }
        record.urls = Some(urls);
        self.put(Table::Multi, url, &record)
    }

    fn settle(&mut self, url: &str, mut record: OobiRecord, state: State) -> Result<Cue, OobiError> {
        record.state = Some(state);
        self.put(Table::Settled, url, &record)?;
        Ok(Cue {
            state,
            url: url.to_owned(),
        })
    }

    fn list(&self, table: Table) -> Result<Vec<(String, OobiRecord)>, OobiError> {
        self.store.list(table).map_err(OobiError::store)
    }

    fn put(&mut self, table: Table, url: &str, record: &OobiRecord) -> Result<(), OobiError> {
        self.store.put(table, url, record).map_err(OobiError::store)
    }

    fn put_new(&mut self, table: Table, url: &str, record: &OobiRecord) -> Result<(), OobiError> {
        if self.store.get(table, url).map_err(OobiError::store)?.is_none() {
            self.put(table, url, record)?;
        }
        Ok(())
    }

    fn remove(&mut self, table: Table, url: &str) -> Result<(), OobiError> {
        self.store.remove(table, url).map_err(OobiError::store)
    }
}

/// An unsigned `rpy` listing OOBIs for an identifier.
#[derive(Deserialize)]
struct Reply {
    t: String,
    r: String,
    a: Listing,
}

#[derive(Deserialize)]
struct Listing {
    aid: String,
    urls: Vec<String>,
}

/// Whether the answer's `KERI-AID` names another identifier than the one the OOBI names.
fn names_another(record: &OobiRecord, aid: Option<&str>) -> bool {
    match (record.cid.as_deref(), aid) {
        (Some(cid), Some(aid)) => !aid.is_empty() && aid != cid,
        _ => false,
    }
}

/// The OOBIs `body` lists, if it is a multi-OOBI answer for the identifier `record` names.
fn listed(url: &str, record: &OobiRecord, body: &[u8]) -> Option<Vec<String>> {
    let reply: Reply = serde_json::from_slice(body).ok()?;
    let acceptable = reply.t == "rpy"
        && matches!(reply.r.as_str(), "/oobi/witness" | "/oobi/controller")
        && record.cid.as_deref() == Some(reply.a.aid.as_str())
        && reply.a.urls.len() <= MAX_MULTI_URLS
        && !reply.a.urls.iter().any(|listed| listed == url);
    acceptable.then_some(reply.a.urls)
}
