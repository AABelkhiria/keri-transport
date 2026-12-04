//! The error a route answers with.

use core::fmt;
use std::error::Error;

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use keri_http::media;

/// A request refused with a status and a title, answered as `{"title": "..."}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    status: StatusCode,
    title: String,
}

impl Refusal {
    /// A refusal with any status.
    #[must_use]
    pub fn new(status: StatusCode, title: impl Into<String>) -> Self {
        Self {
            status,
            title: title.into(),
        }
    }

    /// `400 Bad Request`.
    #[must_use]
    pub fn bad_request(title: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, title)
    }

    /// `404 Not Found`.
    #[must_use]
    pub fn not_found(title: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, title)
    }

    /// `500 Internal Server Error`, with a title that says nothing about the cause.
    #[must_use]
    pub fn internal() -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
    }

    /// The status answered.
    #[must_use]
    pub const fn status(&self) -> StatusCode {
        self.status
    }

    /// The title answered.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.status.as_u16(), self.title)
    }
}

impl Error for Refusal {}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let body = serde_json::json!({ "title": self.title }).to_string();
        (self.status, [(header::CONTENT_TYPE, media::JSON)], body).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_carries_its_status_and_title() {
        let refusal = Refusal::not_found("unknown destination");
        assert_eq!(refusal.status(), StatusCode::NOT_FOUND);
        assert_eq!(refusal.title(), "unknown destination");
        assert_eq!(refusal.to_string(), "404: unknown destination");
        assert_eq!(Refusal::bad_request("x").status(), StatusCode::BAD_REQUEST);
        assert_eq!(Refusal::internal().status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(refusal.into_response().status(), StatusCode::NOT_FOUND);
    }
}
