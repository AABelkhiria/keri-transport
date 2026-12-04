//! A handler that records what it is handed.

use keri_oobi::error::BoxError;
use keri_oobi::oobiery::{Handler, Ingest, Schema, Served};

/// Accepts every stream but `invalid`, keeps the schema whose body is its expected SAID, fails
/// when a stream is `broken`, and fails contacts while `broken_contacts` is set.
#[derive(Debug, Default)]
pub(crate) struct Recorder {
    pub(crate) streams: Vec<(String, Vec<u8>)>,
    pub(crate) contacts: Vec<(String, String, String)>,
    pub(crate) schemas: Vec<String>,
    pub(crate) broken_contacts: bool,
}

impl Handler for Recorder {
    fn ingest(&mut self, served: &Served<'_>) -> Result<Ingest, BoxError> {
        if served.stream() == b"broken" {
            return Err("the handler broke".into());
        }
        self.streams.push((served.url().to_owned(), served.stream().to_vec()));
        Ok(if served.stream() == b"invalid" {
            Ingest::Refused
        } else {
            Ingest::Accepted
        })
    }

    fn contact(&mut self, cid: &str, alias: &str, oobi: &str) -> Result<(), BoxError> {
        if self.broken_contacts {
            return Err("the contact book broke".into());
        }
        self.contacts.push((cid.to_owned(), alias.to_owned(), oobi.to_owned()));
        Ok(())
    }

    fn schema(&mut self, expected: Option<&str>, raw: &[u8]) -> Result<Schema, BoxError> {
        let Some(said) = raw.strip_prefix(b"schema:") else {
            return Ok(Schema::Invalid);
        };
        if expected.map(str::as_bytes) != Some(said) {
            return Ok(Schema::Mismatch);
        }
        self.schemas.push(String::from_utf8_lossy(said).into_owned());
        Ok(Schema::Kept)
    }
}
