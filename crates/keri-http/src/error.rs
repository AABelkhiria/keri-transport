//! Failures building a request, a response or a URL.

use core::fmt;
use std::error::Error;

use crate::header::HeaderError;

/// Stable failures of the message types.
#[derive(Debug)]
#[non_exhaustive]
pub enum HttpError {
    /// A URL is empty, oversized, not absolute `http`/`https`, or holds a forbidden byte.
    InvalidUrl {
        /// Why the URL was refused.
        reason: &'static str,
    },
    /// A request body exceeds [`MAX_REQUEST_BODY_BYTES`](crate::message::MAX_REQUEST_BODY_BYTES).
    RequestBodyTooLarge {
        /// Accepted maximum in bytes.
        maximum: usize,
        /// Actual length in bytes.
        actual: usize,
    },
    /// A response body exceeds the limit that applies to it.
    ResponseBodyTooLarge {
        /// The limit that was exceeded, in bytes.
        limit: usize,
        /// Bytes read when the limit was passed.
        actual: usize,
    },
    /// A response-body limit is above
    /// [`MAX_RESPONSE_BODY_LIMIT`](crate::message::MAX_RESPONSE_BODY_LIMIT).
    ResponseLimitTooLarge {
        /// Accepted maximum in bytes.
        maximum: usize,
        /// Requested limit in bytes.
        requested: usize,
    },
    /// A status code is outside the range HTTP defines.
    InvalidStatus {
        /// The code in question.
        status: u16,
    },
    /// A header could not be built.
    Header {
        /// Underlying failure.
        source: Box<HeaderError>,
    },
}

impl fmt::Display for HttpError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl { reason } => write!(formatter, "invalid request URL: {reason}"),
            Self::RequestBodyTooLarge { maximum, actual } => {
                write!(formatter, "a request body of {actual} bytes exceeds maximum {maximum}")
            }
            Self::ResponseBodyTooLarge { limit, actual } => write!(
                formatter,
                "a response body exceeded its {limit}-byte limit after {actual} bytes"
            ),
            Self::ResponseLimitTooLarge { maximum, requested } => write!(
                formatter,
                "a response-body limit of {requested} bytes exceeds maximum {maximum}"
            ),
            Self::InvalidStatus { status } => write!(formatter, "invalid HTTP status {status}"),
            Self::Header { source } => write!(formatter, "header construction failed: {source}"),
        }
    }
}

impl Error for HttpError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Header { source } => Some(source),
            _ => None,
        }
    }
}

impl From<HeaderError> for HttpError {
    fn from(source: HeaderError) -> Self {
        Self::Header {
            source: Box::new(source),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_variant_names_its_values_and_only_a_header_failure_has_a_source() {
        let cases: Vec<(HttpError, &[&str], bool)> = vec![
            (HttpError::InvalidUrl { reason: "empty" }, &["empty"], false),
            (
                HttpError::RequestBodyTooLarge {
                    maximum: 1031,
                    actual: 2047,
                },
                &["1031", "2047"],
                false,
            ),
            (
                HttpError::ResponseBodyTooLarge {
                    limit: 1031,
                    actual: 2047,
                },
                &["1031", "2047"],
                false,
            ),
            (
                HttpError::ResponseLimitTooLarge {
                    maximum: 1031,
                    requested: 2047,
                },
                &["1031", "2047"],
                false,
            ),
            (HttpError::InvalidStatus { status: 42 }, &["42"], false),
            (
                HttpError::from(HeaderError::DuplicateHeader {
                    name: "range".to_owned(),
                }),
                &["range"],
                true,
            ),
        ];
        for (error, fragments, has_source) in cases {
            let rendered = error.to_string();
            for fragment in fragments {
                assert!(rendered.contains(fragment), "{rendered} lacks {fragment}");
            }
            assert_eq!(error.source().is_some(), has_source, "{error}");
        }
    }
}
