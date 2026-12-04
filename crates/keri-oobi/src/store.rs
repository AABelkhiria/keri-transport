//! Where OOBI records are kept.

use std::collections::BTreeMap;

use crate::error::BoxError;
use crate::record::OobiRecord;

/// The tables an OOBI moves through, each keyed by URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Table {
    /// Waiting to be asked for: keripy's `oobis`.
    Queued,
    /// Asked for, no answer handled yet: keripy's `coobi`.
    Requested,
    /// Not found, waiting to be asked for again: keripy's `eoobi`.
    Retrying,
    /// Resolved or failed: keripy's `roobi`.
    Settled,
    /// A multi-OOBI waiting for the OOBIs it listed: keripy's `moobi`.
    Multi,
}

impl Table {
    /// Every table.
    pub const ALL: [Self; 5] = [
        Self::Queued,
        Self::Requested,
        Self::Retrying,
        Self::Settled,
        Self::Multi,
    ];

    /// The table's name in keripy's database.
    #[must_use]
    pub const fn keripy_name(self) -> &'static str {
        match self {
            Self::Queued => "oobis",
            Self::Requested => "coobi",
            Self::Retrying => "eoobi",
            Self::Settled => "roobi",
            Self::Multi => "moobi",
        }
    }
}

/// A durable store of OOBI records.
pub trait OobiStore {
    /// The record for `url` in `table`.
    ///
    /// # Errors
    ///
    /// The store's own failure.
    fn get(&self, table: Table, url: &str) -> Result<Option<OobiRecord>, BoxError>;

    /// Writes the record for `url` in `table`, replacing any there.
    ///
    /// # Errors
    ///
    /// The store's own failure.
    fn put(&mut self, table: Table, url: &str, record: &OobiRecord) -> Result<(), BoxError>;

    /// Removes the record for `url` from `table`, if any.
    ///
    /// # Errors
    ///
    /// The store's own failure.
    fn remove(&mut self, table: Table, url: &str) -> Result<(), BoxError>;

    /// Every record of `table`, in URL order.
    ///
    /// # Errors
    ///
    /// The store's own failure.
    fn list(&self, table: Table) -> Result<Vec<(String, OobiRecord)>, BoxError>;
}

/// An [`OobiStore`] held in memory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryOobiStore {
    records: BTreeMap<(Table, String), OobiRecord>,
}

impl MemoryOobiStore {
    /// An empty store.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            records: BTreeMap::new(),
        }
    }
}

impl OobiStore for MemoryOobiStore {
    fn get(&self, table: Table, url: &str) -> Result<Option<OobiRecord>, BoxError> {
        Ok(self.records.get(&(table, url.to_owned())).cloned())
    }

    fn put(&mut self, table: Table, url: &str, record: &OobiRecord) -> Result<(), BoxError> {
        self.records.insert((table, url.to_owned()), record.clone());
        Ok(())
    }

    fn remove(&mut self, table: Table, url: &str) -> Result<(), BoxError> {
        self.records.remove(&(table, url.to_owned()));
        Ok(())
    }

    fn list(&self, table: Table) -> Result<Vec<(String, OobiRecord)>, BoxError> {
        Ok(self
            .records
            .iter()
            .filter(|((held, _), _)| *held == table)
            .map(|((_, url), record)| (url.clone(), record.clone()))
            .collect())
    }
}
