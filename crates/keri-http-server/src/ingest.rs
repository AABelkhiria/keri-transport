//! CESR streams received on `POST /` and `PUT /`.
//!
//! A `POST` carries one message as its body and the message's attachments in `CESR-ATTACHMENT`;
//! a `PUT` carries a whole stream as its body. Either way the stream goes to the [`Sink`] that
//! [`Destinations`] resolves from the `CESR-DESTINATION` header, and the answer is `204`.
//!
//! | Status | When |
//! |---|---|
//! | `204` | the sink took the stream |
//! | `400` | a header this module reads is repeated or not text, a `POST` body is not JSON, or a `PUT` body is empty |
//! | `406` | a `POST` whose content type is not `application/cesr+json` |
//! | `412` | a `POST` without `CESR-ATTACHMENT` |
//! | `413` | a body above the limit |
//! | `503` | resolving and delivering took longer than the deadline |
//!
//! The destination is resolved first, so its refusal wins over the others. Statuses follow
//! keripy's `HttpEnd`; unlike keripy, a `POST` body is passed on as received, not re-serialized.

use core::future::Future;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use keri_http::{cesr, media};
use serde::de::IgnoredAny;

use crate::refusal::Refusal;

/// Largest request body accepted unless the router is built with another limit: 16 MiB.
pub const DEFAULT_MAX_BODY_BYTES: usize = 16 * 1024 * 1024;

/// Longest time resolving a destination and delivering a stream may take unless the router is
/// built with another deadline: 30 seconds.
pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(30);

/// Resolves the `CESR-DESTINATION` header to whatever takes the stream.
///
/// A service with one recipient may ignore the header; a service hosting many typically refuses
/// a missing one with `400` and an unknown one with `404`.
pub trait Destinations: Send + Sync + 'static {
    /// What takes a stream for a resolved destination.
    type Sink: Sink;

    /// Resolves `destination`, the header's value, absent when the request has none.
    fn resolve(&self, destination: Option<&str>) -> impl Future<Output = Result<Self::Sink, Refusal>> + Send;
}

/// Takes one received stream.
pub trait Sink: Send + 'static {
    /// Takes `stream`, which this crate has not parsed.
    ///
    /// Parse the whole stream and refuse one that does not parse with [`Refusal::bad_request`].
    /// Otherwise answer [`Reply::Accepted`] whatever becomes of each message: as in keripy, `204`
    /// means received, not accepted. A stream cut between two messages still parses, so a sink
    /// cannot tell it from a complete one.
    fn deliver(self, stream: Vec<u8>) -> impl Future<Output = Result<Reply, Refusal>> + Send;
}

/// What a [`Sink`] answers a delivered stream with.
#[derive(Debug)]
#[non_exhaustive]
pub enum Reply {
    /// `204 No Content`.
    Accepted,
    /// A response of the sink's own, such as an event stream answering a mailbox query.
    Answer(Response),
}

impl IntoResponse for Reply {
    fn into_response(self) -> Response {
        match self {
            Self::Accepted => (StatusCode::NO_CONTENT, [(header::CACHE_CONTROL, "no-cache")]).into_response(),
            Self::Answer(response) => response,
        }
    }
}

/// Returns a router serving `POST /` and `PUT /`, with [`DEFAULT_MAX_BODY_BYTES`] and
/// [`DEFAULT_DEADLINE`].
pub fn router<D: Destinations>(destinations: Arc<D>) -> Router {
    router_with_limits(destinations, DEFAULT_MAX_BODY_BYTES, DEFAULT_DEADLINE)
}

/// Returns a router serving `POST /` and `PUT /`, with bodies up to `max_body_bytes` and `503`
/// once resolving and delivering take longer than `deadline`.
///
/// The deadline does not cover reading the body; the HTTP server's own timeouts do. The routes
/// need a tokio runtime with its time driver enabled.
pub fn router_with_limits<D: Destinations>(destinations: Arc<D>, max_body_bytes: usize, deadline: Duration) -> Router {
    Router::new()
        .route("/", post(message::<D>).put(stream::<D>))
        .layer(DefaultBodyLimit::max(max_body_bytes))
        .with_state(Routes { destinations, deadline })
}

struct Routes<D> {
    destinations: Arc<D>,
    deadline: Duration,
}

impl<D> Clone for Routes<D> {
    fn clone(&self) -> Self {
        Self {
            destinations: Arc::clone(&self.destinations),
            deadline: self.deadline,
        }
    }
}

impl<D> Routes<D> {
    /// `work`'s outcome, or `503` once it runs past the deadline, dropping it.
    async fn within(&self, work: impl Future<Output = Result<Reply, Refusal>>) -> Result<Reply, Refusal> {
        tokio::time::timeout(self.deadline, work).await.unwrap_or_else(|_| {
            Err(Refusal::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "the request took too long",
            ))
        })
    }
}

async fn message<D: Destinations>(State(routes): State<Routes<D>>, headers: HeaderMap, body: Bytes) -> Response {
    answer(
        routes
            .within(receive_message(&*routes.destinations, &headers, &body))
            .await,
    )
}

async fn stream<D: Destinations>(State(routes): State<Routes<D>>, headers: HeaderMap, body: Bytes) -> Response {
    answer(
        routes
            .within(receive_stream(&*routes.destinations, &headers, body))
            .await,
    )
}

fn answer(outcome: Result<Reply, Refusal>) -> Response {
    match outcome {
        Ok(reply) => reply.into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

async fn receive_message<D: Destinations>(
    destinations: &D,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Reply, Refusal> {
    let sink = destinations.resolve(single(headers, media::CESR_DESTINATION)?).await?;
    let content_type = single(headers, header::CONTENT_TYPE.as_str())?;
    if content_type != Some(media::CESR_JSON) {
        return Err(refused(&cesr::CesrError::UnacceptableContentType));
    }
    if serde_json::from_slice::<IgnoredAny>(body).is_err() {
        return Err(Refusal::bad_request("Malformed JSON"));
    }
    let attachment = single(headers, media::CESR_ATTACHMENT)?;
    let stream = cesr::assemble(content_type, attachment, body).map_err(|error| refused(&error))?;
    sink.deliver(stream).await
}

async fn receive_stream<D: Destinations>(destinations: &D, headers: &HeaderMap, body: Bytes) -> Result<Reply, Refusal> {
    let sink = destinations.resolve(single(headers, media::CESR_DESTINATION)?).await?;
    if body.is_empty() {
        return Err(Refusal::bad_request("the stream is empty"));
    }
    sink.deliver(body.into()).await
}

/// The one text value of header `name`, if the request carries it.
fn single<'headers>(headers: &'headers HeaderMap, name: &str) -> Result<Option<&'headers str>, Refusal> {
    let mut values = headers.get_all(name).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(Refusal::bad_request(format!("header {name} is repeated")));
    }
    value
        .to_str()
        .map(Some)
        .map_err(|_| Refusal::bad_request(format!("header {name} is not text")))
}

fn refused(error: &cesr::CesrError) -> Refusal {
    let status = error
        .status()
        .and_then(|status| StatusCode::from_u16(status.as_u16()).ok())
        .unwrap_or(StatusCode::BAD_REQUEST);
    Refusal::new(status, error.to_string())
}
