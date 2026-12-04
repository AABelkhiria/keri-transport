//! What is known about one OOBI.

use serde::{Deserialize, Serialize};

use crate::moment::Moment;

/// How an OOBI's resolution ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// It was fetched and what it served was accepted.
    Resolved,
    /// It could not be resolved.
    Failed,
}

impl State {
    /// The state as keripy names it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Resolved => "resolved",
            Self::Failed => "failed",
        }
    }
}

/// The record kept for an OOBI URL, with keripy's `OobiRecord` field names when serialized.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OobiRecord {
    /// The alias to record for the identifier once resolved.
    #[serde(rename = "oobialias", default)]
    pub alias: Option<String>,
    /// The SAID a data OOBI names.
    #[serde(default)]
    pub said: Option<String>,
    /// The identifier introduced.
    #[serde(default)]
    pub cid: Option<String>,
    /// The endpoint identifier.
    #[serde(default)]
    pub eid: Option<String>,
    /// The role.
    #[serde(default)]
    pub role: Option<String>,
    /// When the OOBI was queued or last asked for again.
    #[serde(default)]
    pub date: Option<Moment>,
    /// How resolution ended, absent until it has.
    #[serde(default)]
    pub state: Option<State>,
    /// The OOBIs a multi-OOBI answer listed.
    #[serde(default)]
    pub urls: Option<Vec<String>>,
    /// How many times the OOBI was asked for again.
    #[serde(default)]
    pub retries: u32,
}

impl OobiRecord {
    /// A record for an OOBI queued at `date`, with an optional alias.
    #[must_use]
    pub fn queued(date: Moment, alias: Option<&str>) -> Self {
        Self {
            alias: alias.map(str::to_owned),
            date: Some(date),
            ..Self::default()
        }
    }
}

/// What became of an OOBI, reported once per outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cue {
    /// How resolution ended.
    pub state: State,
    /// The OOBI URL.
    pub url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_serializes_with_keripy_field_names() -> Result<(), serde_json::Error> {
        let record = OobiRecord {
            alias: Some("Bob".to_owned()),
            cid: Some("EA".to_owned()),
            date: Some(Moment::from_unix_micros(1_609_459_200_000_000)),
            state: Some(State::Resolved),
            retries: 2,
            ..OobiRecord::default()
        };
        let text = serde_json::to_string(&record)?;
        assert_eq!(
            text,
            r#"{"oobialias":"Bob","said":null,"cid":"EA","eid":null,"role":null,"date":"2021-01-01T00:00:00.000000+00:00","state":"resolved","urls":null,"retries":2}"#
        );
        assert_eq!(serde_json::from_str::<OobiRecord>(&text)?, record);
        assert_eq!(serde_json::from_str::<OobiRecord>("{}")?, OobiRecord::default());
        Ok(())
    }
}
