//! The OOBI routes: `GET /oobi`, `/oobi/{aid}`, `/oobi/{aid}/{role}` and
//! `/oobi/{aid}/{role}/{eid}`.
//!
//! The application's [`OobiAnswerer`] decides what each one answers. A stream is served as
//! `application/json+cesr` with the identifier it answers for in `KERI-AID`, as keripy does.

use core::future::Future;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use keri_http::media;

use crate::refusal::Refusal;

/// What an OOBI URL asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OobiRequest {
    aid: Option<String>,
    role: Option<String>,
    eid: Option<String>,
}

impl OobiRequest {
    /// A request for `aid` in `role`, naming endpoint `eid`; each part is absent when the URL
    /// has no such segment.
    #[must_use]
    pub const fn new(aid: Option<String>, role: Option<String>, eid: Option<String>) -> Self {
        Self { aid, role, eid }
    }

    /// The identifier asked about, absent for a bare `/oobi`.
    #[must_use]
    pub fn aid(&self) -> Option<&str> {
        self.aid.as_deref()
    }

    /// The role asked about.
    #[must_use]
    pub fn role(&self) -> Option<&str> {
        self.role.as_deref()
    }

    /// The endpoint identifier asked about.
    #[must_use]
    pub fn eid(&self) -> Option<&str> {
        self.eid.as_deref()
    }
}

/// What an [`OobiAnswerer`] answers.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OobiAnswer {
    /// `200` with the CESR stream that introduces `aid`.
    Stream {
        /// The identifier answered for, sent in `KERI-AID`.
        aid: String,
        /// The stream.
        stream: Vec<u8>,
    },
    /// `404`: nothing is known, or nothing can be said yet.
    NotFound,
    /// `406`: the identifier is known but this service does not answer for it.
    NotAllowed,
}

/// Answers OOBI requests.
pub trait OobiAnswerer: Send + Sync + 'static {
    /// Answers `request`.
    fn answer(&self, request: OobiRequest) -> impl Future<Output = Result<OobiAnswer, Refusal>> + Send;
}

/// Returns a router serving the OOBI routes from `answerer`.
pub fn router<A: OobiAnswerer>(answerer: Arc<A>) -> Router {
    Router::new()
        .route("/oobi", get(blind::<A>))
        .route("/oobi/{aid}", get(identifier::<A>))
        .route("/oobi/{aid}/{role}", get(role::<A>))
        .route("/oobi/{aid}/{role}/{eid}", get(endpoint::<A>))
        .with_state(answerer)
}

async fn blind<A: OobiAnswerer>(State(answerer): State<Arc<A>>) -> Response {
    respond(&*answerer, OobiRequest::new(None, None, None)).await
}

async fn identifier<A: OobiAnswerer>(State(answerer): State<Arc<A>>, Path(aid): Path<String>) -> Response {
    respond(&*answerer, OobiRequest::new(Some(aid), None, None)).await
}

async fn role<A: OobiAnswerer>(State(answerer): State<Arc<A>>, Path((aid, role)): Path<(String, String)>) -> Response {
    respond(&*answerer, OobiRequest::new(Some(aid), Some(role), None)).await
}

async fn endpoint<A: OobiAnswerer>(
    State(answerer): State<Arc<A>>,
    Path((aid, role, eid)): Path<(String, String, String)>,
) -> Response {
    respond(&*answerer, OobiRequest::new(Some(aid), Some(role), Some(eid))).await
}

async fn respond<A: OobiAnswerer>(answerer: &A, request: OobiRequest) -> Response {
    match answerer.answer(request).await {
        Ok(OobiAnswer::Stream { aid, stream }) => match HeaderValue::from_str(&aid) {
            Ok(aid) => (
                [
                    (header::CONTENT_TYPE, HeaderValue::from_static(media::JSON_CESR)),
                    (header::HeaderName::from_static("keri-aid"), aid),
                ],
                stream,
            )
                .into_response(),
            Err(_) => Refusal::internal().into_response(),
        },
        Ok(OobiAnswer::NotFound) => StatusCode::NOT_FOUND.into_response(),
        Ok(OobiAnswer::NotAllowed) => StatusCode::NOT_ACCEPTABLE.into_response(),
        Err(refusal) => refusal.into_response(),
    }
}
