//! Failures a transport reports. A non-success status is a response, not one of these.

use core::fmt;
use std::error::Error;

use keri_http::error::HttpError;

/// Longest message text kept in an error, in characters.
const MAX_MESSAGE_CHARS: usize = 256;

/// Transport failures. Messages are bounded and never carry a body, a header value or a secret.
#[derive(Debug)]
#[non_exhaustive]
pub enum TransportError {
    /// A request or response could not be built: a refused URL, an invalid status, or a header
    /// that cannot be held.
    Http {
        /// Underlying failure.
        source: HttpError,
    },
    /// A response body passed the request's limit; `actual` is what was read, not the full size.
    ResponseBodyTooLarge {
        /// The limit that was exceeded, in bytes.
        limit: usize,
        /// Bytes read when the transport stopped.
        actual: usize,
    },
    /// The exchange did not finish within its deadline, or a stream went idle for too long.
    Timeout {
        /// The bound that elapsed, in milliseconds.
        milliseconds: u64,
    },
    /// The server could not be reached, or the connection failed mid-exchange.
    Connect {
        /// Bounded description of what failed.
        message: String,
    },
    /// The server's answer could not be read as an HTTP response.
    InvalidResponse {
        /// Bounded description of what was wrong.
        message: String,
    },
    /// A [`ScriptedTransport`](crate::ScriptedTransport) ran out of scripted answers.
    ScriptExhausted {
        /// How many requests it had already answered.
        answered: usize,
    },
    /// The request was not sent: the transport may not connect to its host, or a layer above
    /// refused it. Never retried.
    Refused {
        /// Bounded description of why.
        message: String,
    },
}

impl TransportError {
    /// Builds a [`TransportError::Connect`] with a bounded message.
    #[must_use]
    pub fn connect(message: impl AsRef<str>) -> Self {
        Self::Connect {
            message: bounded(message.as_ref()),
        }
    }

    /// Builds a [`TransportError::InvalidResponse`] with a bounded message.
    #[must_use]
    pub fn invalid_response(message: impl AsRef<str>) -> Self {
        Self::InvalidResponse {
            message: bounded(message.as_ref()),
        }
    }

    /// Builds a [`TransportError::Refused`] with a bounded message.
    #[must_use]
    pub fn refused(message: impl AsRef<str>) -> Self {
        Self::Refused {
            message: bounded(message.as_ref()),
        }
    }

    /// Builds a [`TransportError::Timeout`] from the bound that elapsed.
    #[must_use]
    pub fn timeout(bound: core::time::Duration) -> Self {
        Self::Timeout {
            milliseconds: u64::try_from(bound.as_millis()).unwrap_or(u64::MAX),
        }
    }
}

/// Copies at most [`MAX_MESSAGE_CHARS`] characters into an error.
fn bounded(text: &str) -> String {
    text.chars().take(MAX_MESSAGE_CHARS).collect()
}

impl fmt::Display for TransportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http { source } => write!(formatter, "invalid HTTP message: {source}"),
            Self::ResponseBodyTooLarge { limit, actual } => write!(
                formatter,
                "a response body exceeded its {limit}-byte limit after {actual} bytes"
            ),
            Self::Timeout { milliseconds } => {
                write!(formatter, "the request did not complete within {milliseconds} ms")
            }
            Self::Connect { message } => write!(formatter, "connection failed: {message}"),
            Self::InvalidResponse { message } => write!(formatter, "malformed response: {message}"),
            Self::ScriptExhausted { answered } => write!(
                formatter,
                "the scripted transport has no answer left after {answered} requests"
            ),
            Self::Refused { message } => write!(formatter, "the request was refused before sending: {message}"),
        }
    }
}

impl Error for TransportError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Http { source } => Some(source),
            _ => None,
        }
    }
}

impl From<HttpError> for TransportError {
    fn from(source: HttpError) -> Self {
        Self::Http { source }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::displays_and_sources;
    use core::time::Duration;
    use keri_http::header::HeaderError;

    #[test]
    fn every_variant_displays_and_sources_correctly() {
        let cases: Vec<(TransportError, &[&str], bool)> = vec![
            (
                TransportError::from(HttpError::InvalidUrl { reason: "empty" }),
                &["empty"],
                true,
            ),
            (
                TransportError::from(HttpError::from(HeaderError::DuplicateHeader {
                    name: "range".to_owned(),
                })),
                &["range"],
                true,
            ),
            (
                TransportError::ResponseBodyTooLarge {
                    limit: 1031,
                    actual: 2047,
                },
                &["1031", "2047"],
                false,
            ),
            (TransportError::Timeout { milliseconds: 1031 }, &["1031"], false),
            (TransportError::connect("refused"), &["refused"], false),
            (TransportError::invalid_response("truncated"), &["truncated"], false),
            (TransportError::ScriptExhausted { answered: 1031 }, &["1031"], false),
            (TransportError::refused("no signer"), &["no signer"], false),
        ];
        for (error, fragments, has_source) in cases {
            displays_and_sources(&error, fragments, has_source);
        }
    }

    #[test]
    fn messages_are_bounded() {
        let long = "x".repeat(MAX_MESSAGE_CHARS * 2);
        for error in [
            TransportError::connect(&long),
            TransportError::invalid_response(&long),
            TransportError::refused(&long),
        ] {
            let rendered = error.to_string();
            assert!(rendered.len() < long.len(), "{rendered}");
        }
    }

    #[test]
    fn a_timeout_names_its_bound_and_saturates() {
        assert!(matches!(
            TransportError::timeout(Duration::from_millis(1500)),
            TransportError::Timeout { milliseconds: 1500 }
        ));
        assert!(matches!(
            TransportError::timeout(Duration::MAX),
            TransportError::Timeout { milliseconds: u64::MAX }
        ));
    }
}
