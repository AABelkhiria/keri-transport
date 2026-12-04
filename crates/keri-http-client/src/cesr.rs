//! Sending a CESR stream: one `POST` per message.

use core::fmt;
use std::error::Error;

use keri_http::cesr::{self, CesrError};
use keri_http::header::Headers;
use keri_http::message::Response;
use keri_http::url::RequestUrl;

use crate::error::TransportError;
use crate::transport::Transport;

/// Posts each message of `stream` to `url` and returns the responses in order.
///
/// Attachments go in the `CESR-ATTACHMENT` header and `destination` in `CESR-DESTINATION`. The
/// stream is split before anything is sent, so a malformed stream sends nothing.
///
/// # Errors
///
/// Returns [`PostError::Stream`] when the stream cannot be split, and [`PostError::Transport`]
/// when a request fails.
pub async fn post_stream(
    transport: &dyn Transport,
    url: &RequestUrl,
    stream: &[u8],
    destination: Option<&str>,
    headers: &Headers,
) -> Result<Vec<Response>, PostError> {
    let requests = cesr::split(stream)?
        .iter()
        .map(|message| message.to_request(url.clone(), destination, headers))
        .collect::<Result<Vec<_>, _>>()?;
    let mut responses = Vec::with_capacity(requests.len());
    for request in requests {
        match transport.execute(request).await {
            Ok(response) => responses.push(response),
            Err(source) => {
                return Err(PostError::Transport {
                    answered: responses.len(),
                    source,
                });
            }
        }
    }
    Ok(responses)
}

/// Failures posting a CESR stream.
#[derive(Debug)]
#[non_exhaustive]
pub enum PostError {
    /// The stream could not be turned into requests; nothing was sent.
    Stream {
        /// Underlying failure.
        source: CesrError,
    },
    /// A request failed; the messages after it were not sent.
    Transport {
        /// Requests answered before the failure.
        answered: usize,
        /// Underlying failure.
        source: TransportError,
    },
}

impl fmt::Display for PostError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stream { source } => write!(formatter, "the CESR stream could not be sent: {source}"),
            Self::Transport { answered, source } => {
                write!(
                    formatter,
                    "a CESR request failed after {answered} were answered: {source}"
                )
            }
        }
    }
}

impl Error for PostError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Stream { source } => Some(source),
            Self::Transport { source, .. } => Some(source),
        }
    }
}

impl From<CesrError> for PostError {
    fn from(source: CesrError) -> Self {
        Self::Stream { source }
    }
}
