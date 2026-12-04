//! Failures of resolution that are not an OOBI's own.

use core::fmt;
use std::error::Error;

/// An error of the application's store or handler.
pub type BoxError = Box<dyn Error + Send + Sync + 'static>;

/// A failure of the store or of the handler. An OOBI that cannot be resolved is not an error:
/// it is recorded as failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum OobiError {
    /// The store failed.
    Store {
        /// The store's error.
        source: BoxError,
    },
    /// The handler failed.
    Handler {
        /// The handler's error.
        source: BoxError,
    },
}

impl OobiError {
    pub(crate) fn store(source: BoxError) -> Self {
        Self::Store { source }
    }

    pub(crate) fn handler(source: BoxError) -> Self {
        Self::Handler { source }
    }
}

impl fmt::Display for OobiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store { .. } => formatter.write_str("the OOBI store failed"),
            Self::Handler { .. } => formatter.write_str("the OOBI handler failed"),
        }
    }
}

impl Error for OobiError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store { source } | Self::Handler { source } => Some(source.as_ref()),
        }
    }
}
