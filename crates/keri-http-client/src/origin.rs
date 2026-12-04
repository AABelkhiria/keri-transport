//! What a response or a retry is about, without the request itself.

use core::fmt;

use keri_http::message::{Method, Request};

/// The method and path of one request, without its query, so logging it cannot leak query values.
///
/// ```
/// use keri_http_client::RequestOrigin;
/// use keri_http_client::keri_http::message::{Method, Request};
/// use keri_http_client::keri_http::url::RequestUrl;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let request = Request::builder(Method::Get, RequestUrl::new("https://witness.example/ksn?pre=E1")?).build()?;
///
/// let origin = RequestOrigin::of(&request);
/// assert_eq!(origin.path(), "/ksn");
/// assert_eq!(origin.to_string(), "GET /ksn");
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RequestOrigin {
    method: Method,
    path: String,
}

impl RequestOrigin {
    /// Captures the method and path of one request.
    #[must_use]
    pub fn of(request: &Request) -> Self {
        Self {
            method: request.method(),
            path: request.url().path().to_owned(),
        }
    }

    /// Returns the method.
    #[must_use]
    pub const fn method(&self) -> Method {
        self.method
    }

    /// Returns the path, without its query.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }
}

impl fmt::Display for RequestOrigin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {}", self.method, self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keri_http::url::RequestUrl;
    use std::error::Error;

    #[test]
    fn an_origin_keeps_the_method_and_path_and_drops_the_query() -> Result<(), Box<dyn Error>> {
        let request = Request::builder(
            Method::Delete,
            RequestUrl::new("https://witness.example/oobi/a%20b?secret=1")?,
        )
        .build()?;
        let origin = RequestOrigin::of(&request);
        assert_eq!(origin.method(), Method::Delete);
        assert_eq!(origin.path(), "/oobi/a%20b");
        assert_eq!(origin.to_string(), "DELETE /oobi/a%20b");
        assert!(!format!("{origin:?}").contains("secret"));
        Ok(())
    }
}
