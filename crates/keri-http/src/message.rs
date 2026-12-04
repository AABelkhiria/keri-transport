//! The request and response values a client sends and reads.

use core::fmt;
use core::time::Duration;

use crate::error::HttpError;
use crate::header::{HeaderName, HeaderValue, Headers};
use crate::url::RequestUrl;

/// Largest accepted request body, in bytes.
pub const MAX_REQUEST_BODY_BYTES: usize = 4 << 20;

/// Response-body limit a request carries unless it sets its own, in bytes.
pub const DEFAULT_RESPONSE_BODY_LIMIT: usize = 16 << 20;

/// Largest response-body limit a request may set, in bytes.
pub const MAX_RESPONSE_BODY_LIMIT: usize = 64 << 20;

/// An HTTP method KERI services use.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[non_exhaustive]
pub enum Method {
    /// `GET`, which carries no body.
    Get,
    /// `POST`.
    Post,
    /// `PUT`.
    Put,
    /// `DELETE`.
    Delete,
}

impl Method {
    /// Every method, in the order this table declares them.
    pub const ALL: &'static [Self] = &[Self::Get, Self::Post, Self::Put, Self::Delete];

    /// Returns the exact wire spelling, which is uppercase.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }
}

impl fmt::Display for Method {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// An HTTP status code.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StatusCode {
    code: u16,
}

impl StatusCode {
    /// Validates one status code.
    ///
    /// # Errors
    ///
    /// [`HttpError::InvalidStatus`] outside 100–599.
    pub const fn new(code: u16) -> Result<Self, HttpError> {
        if code < 100 || code > 599 {
            return Err(HttpError::InvalidStatus { status: code });
        }
        Ok(Self { code })
    }

    /// Returns the numeric code.
    #[must_use]
    pub const fn as_u16(self) -> u16 {
        self.code
    }

    /// Returns whether the code is in the 2xx range.
    #[must_use]
    pub const fn is_success(self) -> bool {
        self.code >= 200 && self.code <= 299
    }

    /// Returns whether the code is in the 3xx range.
    #[must_use]
    pub const fn is_redirection(self) -> bool {
        self.code >= 300 && self.code <= 399
    }

    /// Returns whether the code is in the 4xx range.
    #[must_use]
    pub const fn is_client_error(self) -> bool {
        self.code >= 400 && self.code <= 499
    }

    /// Returns whether the code is in the 5xx range.
    #[must_use]
    pub const fn is_server_error(self) -> bool {
        self.code >= 500 && self.code <= 599
    }
}

impl fmt::Display for StatusCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.code)
    }
}

/// Assembles a [`Request`]; setters are infallible and [`RequestBuilder::build`] validates.
#[derive(Clone)]
pub struct RequestBuilder {
    method: Method,
    url: RequestUrl,
    headers: Vec<(HeaderName, HeaderValue)>,
    body: Option<Vec<u8>>,
    response_limit: usize,
    deadline: Option<Duration>,
}

impl fmt::Debug for RequestBuilder {
    /// Names the method, URL and body size; the body and headers can carry secrets.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RequestBuilder")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("body_bytes", &self.body.as_ref().map(Vec::len))
            .finish_non_exhaustive()
    }
}

impl RequestBuilder {
    /// Adds one header.
    #[must_use]
    pub fn header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        self.headers.push((name, value));
        self
    }

    /// Adds every header of a collection, in its order.
    #[must_use]
    pub fn headers(mut self, headers: &Headers) -> Self {
        for (name, value) in headers {
            self.headers.push((name.clone(), value.clone()));
        }
        self
    }

    /// Sets the request body.
    #[must_use]
    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = Some(body.into());
        self
    }

    /// Sets how many response bytes this request will accept.
    #[must_use]
    pub const fn response_limit(mut self, limit: usize) -> Self {
        self.response_limit = limit;
        self
    }

    /// Sets how long the whole exchange may take, in place of the transport's own deadline.
    #[must_use]
    pub const fn deadline(mut self, deadline: Duration) -> Self {
        self.deadline = Some(deadline);
        self
    }

    /// Validates and assembles the request.
    ///
    /// # Errors
    ///
    /// [`HttpError::RequestBodyTooLarge`] above [`MAX_REQUEST_BODY_BYTES`],
    /// [`HttpError::ResponseLimitTooLarge`] above [`MAX_RESPONSE_BODY_LIMIT`], or
    /// [`HttpError::Header`] for a duplicate header or too many headers.
    pub fn build(self) -> Result<Request, HttpError> {
        if let Some(body) = &self.body
            && body.len() > MAX_REQUEST_BODY_BYTES
        {
            return Err(HttpError::RequestBodyTooLarge {
                maximum: MAX_REQUEST_BODY_BYTES,
                actual: body.len(),
            });
        }
        if self.response_limit > MAX_RESPONSE_BODY_LIMIT {
            return Err(HttpError::ResponseLimitTooLarge {
                maximum: MAX_RESPONSE_BODY_LIMIT,
                requested: self.response_limit,
            });
        }
        let headers = Headers::from_pairs(self.headers)?;
        Ok(Request {
            method: self.method,
            url: self.url,
            headers,
            body: self.body,
            response_limit: self.response_limit,
            deadline: self.deadline,
        })
    }
}

/// One request to send.
///
/// ```
/// use keri_http::header::{HeaderName, HeaderValue};
/// use keri_http::message::{Method, Request};
/// use keri_http::url::RequestUrl;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let request = Request::builder(Method::Post, RequestUrl::new("https://agent.example/boot")?)
///     .header(HeaderName::new("Content-Type")?, HeaderValue::new("application/json")?)
///     .body(br#"{"icp":{}}"#.to_vec())
///     .build()?;
///
/// assert_eq!(request.method(), Method::Post);
/// assert_eq!(request.url().path(), "/boot");
/// assert_eq!(request.headers().get("content-type"), Some("application/json"));
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct Request {
    method: Method,
    url: RequestUrl,
    headers: Headers,
    body: Option<Vec<u8>>,
    response_limit: usize,
    deadline: Option<Duration>,
}

impl fmt::Debug for Request {
    /// Names the method, URL and body size; the body and headers can carry secrets.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Request")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("body_bytes", &self.body.as_ref().map(Vec::len))
            .finish_non_exhaustive()
    }
}

impl Request {
    /// Starts building a request.
    #[must_use]
    pub fn builder(method: Method, url: RequestUrl) -> RequestBuilder {
        RequestBuilder {
            method,
            url,
            headers: Vec::new(),
            body: None,
            response_limit: DEFAULT_RESPONSE_BODY_LIMIT,
            deadline: None,
        }
    }

    /// Returns the method.
    #[must_use]
    pub const fn method(&self) -> Method {
        self.method
    }

    /// Returns the URL.
    #[must_use]
    pub const fn url(&self) -> &RequestUrl {
        &self.url
    }

    /// Returns the headers, in the order they were added.
    #[must_use]
    pub const fn headers(&self) -> &Headers {
        &self.headers
    }

    /// Returns the body, if any; a transport must keep absent and empty bodies distinct.
    #[must_use]
    pub fn body(&self) -> Option<&[u8]> {
        self.body.as_deref()
    }

    /// Returns how many response bytes this request accepts.
    #[must_use]
    pub const fn response_limit(&self) -> usize {
        self.response_limit
    }

    /// Returns the deadline this request set, when it set one.
    #[must_use]
    pub const fn deadline(&self) -> Option<Duration> {
        self.deadline
    }
}

/// One response that arrived.
///
/// A non-success status is still a response; what it means is the caller's to decide.
#[derive(Clone, Debug)]
pub struct Response {
    status: StatusCode,
    headers: Headers,
    body: Vec<u8>,
}

impl Response {
    /// Assembles a response.
    ///
    /// # Errors
    ///
    /// [`HttpError::ResponseBodyTooLarge`] if the body exceeds [`MAX_RESPONSE_BODY_LIMIT`].
    pub fn new(status: StatusCode, headers: Headers, body: impl Into<Vec<u8>>) -> Result<Self, HttpError> {
        let body = body.into();
        if body.len() > MAX_RESPONSE_BODY_LIMIT {
            return Err(HttpError::ResponseBodyTooLarge {
                limit: MAX_RESPONSE_BODY_LIMIT,
                actual: body.len(),
            });
        }
        Ok(Self { status, headers, body })
    }

    /// Returns the status.
    #[must_use]
    pub const fn status(&self) -> StatusCode {
        self.status
    }

    /// Returns the headers.
    #[must_use]
    pub const fn headers(&self) -> &Headers {
        &self.headers
    }

    /// Returns the body, which may be empty.
    #[must_use]
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// Consumes the response and returns its body.
    #[must_use]
    pub fn into_body(self) -> Vec<u8> {
        self.body
    }

    /// Checks this response against a request's limit; a buffering transport must call this.
    ///
    /// # Errors
    ///
    /// [`HttpError::ResponseBodyTooLarge`] if the body exceeds `limit`.
    pub fn within_limit(self, limit: usize) -> Result<Self, HttpError> {
        if self.body.len() > limit {
            return Err(HttpError::ResponseBodyTooLarge {
                limit,
                actual: self.body.len(),
            });
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;

    fn url() -> Result<RequestUrl, Box<dyn Error>> {
        Ok(RequestUrl::new("https://agent.example/identifiers")?)
    }

    fn header(name: &str, value: &str) -> Result<(HeaderName, HeaderValue), Box<dyn Error>> {
        Ok((HeaderName::new(name)?, HeaderValue::new(value)?))
    }

    #[test]
    fn debug_hides_body_and_headers() -> Result<(), Box<dyn Error>> {
        let builder = Request::builder(Method::Put, RequestUrl::new("http://localhost/salt")?)
            .header(HeaderName::new("Signature")?, HeaderValue::new("hidden-header")?)
            .body(b"hidden-body".to_vec());

        for rendered in [format!("{builder:?}"), format!("{:?}", builder.clone().build()?)] {
            assert!(rendered.contains("body_bytes: Some(11)"), "{rendered}");
            assert!(!rendered.contains("hidden"), "{rendered}");
        }
        Ok(())
    }

    #[test]
    fn every_method_has_its_wire_spelling() {
        assert_eq!(Method::ALL.len(), 4);
        for (method, text) in [
            (Method::Get, "GET"),
            (Method::Post, "POST"),
            (Method::Put, "PUT"),
            (Method::Delete, "DELETE"),
        ] {
            assert_eq!(method.as_str(), text);
            assert_eq!(method.to_string(), text);
            assert!(Method::ALL.contains(&method));
        }
    }

    #[test]
    fn status_codes_are_ranged_and_classified() -> Result<(), Box<dyn Error>> {
        for code in [100_u16, 200, 299, 300, 400, 499, 500, 599] {
            let status = StatusCode::new(code)?;
            assert_eq!(status.as_u16(), code);
            assert_eq!(status.to_string(), code.to_string());
            assert_eq!(status.is_success(), (200..=299).contains(&code));
            assert_eq!(status.is_redirection(), (300..=399).contains(&code));
            assert_eq!(status.is_client_error(), (400..=499).contains(&code));
            assert_eq!(status.is_server_error(), (500..=599).contains(&code));
        }
        for code in [0_u16, 99, 600, u16::MAX] {
            assert!(matches!(StatusCode::new(code), Err(HttpError::InvalidStatus { .. })));
        }
        Ok(())
    }

    #[test]
    fn headers_are_carried_in_order_and_deduplicated() -> Result<(), Box<dyn Error>> {
        let (first, first_value) = header("Range", "aids=0-24")?;
        let (second, second_value) = header("Content-Type", "application/json")?;
        let mut collection = Headers::new();
        collection.insert(first.clone(), first_value.clone())?;
        collection.insert(second, second_value)?;

        let request = Request::builder(Method::Get, url()?).headers(&collection).build()?;
        let names: Vec<&str> = request.headers().iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["Range", "Content-Type"]);

        let duplicate = Request::builder(Method::Get, url()?)
            .header(first.clone(), first_value.clone())
            .header(first, first_value)
            .build();
        assert!(matches!(duplicate, Err(HttpError::Header { .. })));
        Ok(())
    }

    #[test]
    fn a_response_carries_its_status_headers_and_body() -> Result<(), Box<dyn Error>> {
        let (name, value) = header("Content-Range", "aids 0-1/2")?;
        let headers = Headers::from_pairs([(name, value)])?;
        let response = Response::new(StatusCode::new(206)?, headers, b"{}".to_vec())?;
        assert_eq!(response.status().as_u16(), 206);
        assert_eq!(response.headers().get("content-range"), Some("aids 0-1/2"));
        assert_eq!(response.body(), b"{}");
        assert_eq!(response.clone().into_body(), b"{}".to_vec());

        let failure = Response::new(StatusCode::new(404)?, Headers::new(), Vec::new())?;
        assert!(failure.status().is_client_error());
        assert_eq!(failure.body(), b"");
        Ok(())
    }

    #[test]
    fn a_response_is_checked_against_a_request_limit() -> Result<(), Box<dyn Error>> {
        let response = Response::new(StatusCode::new(200)?, Headers::new(), b"0123456789".to_vec())?;
        assert!(response.clone().within_limit(10).is_ok());
        assert!(matches!(
            response.within_limit(9),
            Err(HttpError::ResponseBodyTooLarge { limit: 9, actual: 10 })
        ));
        Ok(())
    }
}
