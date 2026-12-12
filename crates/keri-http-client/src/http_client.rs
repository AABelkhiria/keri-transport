//! [`HttpTransport`]: requests over hyper and rustls.
//!
//! The URL is sent byte for byte, without normalising dot segments or escapes, so the path sent is
//! the path a caller signed.

use core::fmt;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use keri_http::error::HttpError;
use keri_http::header::{HeaderError, HeaderName, HeaderValue, Headers};
use keri_http::message::{Method, Request, Response, StatusCode};

use crate::address::{AddressPolicy, Denied, Guarded, Resolver, System};
use crate::error::TransportError;
use crate::stream::{BodyStream, ChunkFuture, ResponseStream};
use crate::transport::{StreamFuture, Transport, TransportFuture};

/// How long an exchange may take when neither the transport nor the request sets a deadline.
pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(30);

/// The default [`SingleValuedHeaders`].
pub const DEFAULT_SINGLE_VALUED: [&str; 4] = ["content-type", "content-range", "content-length", "retry-after"];

/// Response headers that must arrive at most once, as text.
///
/// A response repeating one of these, or giving one a non-text value, fails. Any other header
/// keeps its first usable value.
///
/// ```
/// use keri_http_client::SingleValuedHeaders;
/// use keri_http_client::keri_http::header::HeaderName;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let rule = SingleValuedHeaders::default().with(HeaderName::new("Signature")?);
/// assert!(rule.contains("content-type"));
/// assert!(rule.contains("SIGNATURE"));
///
/// let headers = rule.collect([("vary", b"a".as_slice()), ("vary", b"b".as_slice())])?;
/// assert_eq!(headers.get("vary"), Some("a"));
/// assert!(rule.collect([("signature", b"a".as_slice()), ("signature", b"b".as_slice())]).is_err());
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct SingleValuedHeaders {
    names: Vec<HeaderName>,
}

impl Default for SingleValuedHeaders {
    /// Holds [`DEFAULT_SINGLE_VALUED`].
    fn default() -> Self {
        Self {
            names: DEFAULT_SINGLE_VALUED
                .iter()
                .filter_map(|name| HeaderName::new(*name).ok())
                .collect(),
        }
    }
}

impl SingleValuedHeaders {
    /// Adds one name.
    #[must_use]
    pub fn with(mut self, name: HeaderName) -> Self {
        if !self.names.contains(&name) {
            self.names.push(name);
        }
        self
    }

    /// Returns whether `name` must be single-valued, ignoring ASCII case.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.names.iter().any(|candidate| candidate.matches(name))
    }

    /// Returns every name, in the order added.
    pub fn names(&self) -> impl Iterator<Item = &HeaderName> {
        self.names.iter()
    }

    /// Collects received header lines into [`Headers`] under this rule.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Http`] when a name in this set repeats or there are too many
    /// headers, and [`TransportError::InvalidResponse`] when a value in this set is not text.
    pub fn collect<'pair>(
        &self,
        pairs: impl IntoIterator<Item = (&'pair str, &'pair [u8])>,
    ) -> Result<Headers, TransportError> {
        let mut headers = Headers::new();
        for (name, value) in pairs {
            let single = self.contains(name);
            if !single && headers.contains(name) {
                continue;
            }
            match convert_header(name, value) {
                Ok((name, value)) => headers.insert(name, value).map_err(HttpError::from)?,
                Err(error) if single => return Err(error),
                Err(_) => {}
            }
        }
        Ok(headers)
    }
}

/// Converts one received header, refusing a value that is not text.
fn convert_header(name: &str, value: &[u8]) -> Result<(HeaderName, HeaderValue), TransportError> {
    if !value.iter().all(|byte| *byte == b'\t' || (b' '..=b'~').contains(byte)) {
        return Err(TransportError::invalid_response("a response header value is not text"));
    }
    let text = core::str::from_utf8(value)
        .map_err(|_| TransportError::invalid_response("a response header value is not text"))?;
    let name = HeaderName::new(name).map_err(HttpError::from)?;
    let value = HeaderValue::new(text).map_err(HttpError::from)?;
    Ok((name, value))
}

/// Where `http://` is allowed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Plaintext {
    Never,
    Loopback,
    Anywhere,
}

impl Plaintext {
    fn admits(self, host: Option<&str>) -> bool {
        match self {
            Self::Never => false,
            Self::Loopback => host.is_some_and(is_loopback),
            Self::Anywhere => true,
        }
    }
}

/// Returns whether a host is `localhost` or a loopback address.
fn is_loopback(host: &str) -> bool {
    let address = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost") || address.parse().is_ok_and(|address: IpAddr| address.is_loopback())
}

/// Builds an [`HttpTransport`].
#[derive(Clone, Debug)]
pub struct HttpTransportBuilder {
    deadline: Duration,
    idle_timeout: Option<Duration>,
    plaintext: Plaintext,
    single_valued: SingleValuedHeaders,
    addresses: AddressPolicy,
    resolver: Arc<dyn Resolver>,
}

impl Default for HttpTransportBuilder {
    fn default() -> Self {
        Self {
            deadline: DEFAULT_DEADLINE,
            idle_timeout: None,
            plaintext: Plaintext::Loopback,
            single_valued: SingleValuedHeaders::default(),
            addresses: AddressPolicy::default(),
            resolver: Arc::new(System),
        }
    }
}

impl HttpTransportBuilder {
    /// Sets the deadline of a request that does not set its own.
    ///
    /// It covers the whole exchange, body included; for a stream, only until the headers arrive.
    #[must_use]
    pub const fn deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// Sets how long a stream may wait for its next chunk; unset, the request's deadline.
    #[must_use]
    pub const fn idle_timeout(mut self, idle: Duration) -> Self {
        self.idle_timeout = Some(idle);
        self
    }

    /// Refuses `http://` everywhere; by default it is allowed only to loopback.
    ///
    /// Overrides [`Self::allow_plaintext`].
    #[must_use]
    pub const fn require_tls(mut self) -> Self {
        self.plaintext = Plaintext::Never;
        self
    }

    /// Allows `http://` to any host; use it only on a trusted network.
    ///
    /// Overrides [`Self::require_tls`].
    #[must_use]
    pub const fn allow_plaintext(mut self) -> Self {
        self.plaintext = Plaintext::Anywhere;
        self
    }

    /// Adds a response header that must arrive at most once and as text.
    #[must_use]
    pub fn single_valued_header(mut self, name: HeaderName) -> Self {
        self.single_valued = self.single_valued.with(name);
        self
    }

    /// Sets which addresses may be connected to; by default all but those always refused.
    #[must_use]
    pub const fn address_policy(mut self, policy: AddressPolicy) -> Self {
        self.addresses = policy;
        self
    }

    /// Looks host names up with `resolver` instead of the system's.
    #[must_use]
    pub fn resolver(mut self, resolver: Arc<dyn Resolver>) -> Self {
        self.resolver = resolver;
        self
    }

    /// Builds the transport, loading the platform's certificate roots.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Connect`] when the platform's trust store cannot be read, or when
    /// the CPU lacks the instructions the TLS provider needs.
    pub fn build(self) -> Result<HttpTransport, TransportError> {
        // Graviola asserts on an unsupported CPU at its first operation; refuse here instead.
        if !graviola::util::is_cpu_supported() {
            return Err(TransportError::connect(
                "this CPU lacks the instructions the TLS provider needs",
            ));
        }
        // An explicit provider: the process default panics when more than one is compiled in.
        let https = hyper_rustls::HttpsConnectorBuilder::new()
            .with_provider_and_native_roots(rustls_graviola::default_provider())
            .map_err(|error| TransportError::connect(format!("cannot read the platform trust store: {error}")))?
            .https_or_http()
            .enable_all_versions();
        // The connector connects only to what the resolver returns.
        let mut connector = HttpConnector::new_with_resolver(Guarded {
            resolver: self.resolver,
            policy: self.addresses,
        });
        connector.enforce_http(false);

        Ok(HttpTransport {
            client: Arc::new(Client::builder(TokioExecutor::new()).build(https.wrap_connector(connector))),
            deadline: self.deadline,
            idle_timeout: self.idle_timeout,
            plaintext: self.plaintext,
            single_valued: Arc::new(self.single_valued),
            addresses: self.addresses,
        })
    }
}

/// Sends requests over the network with hyper and rustls, on tokio.
///
/// Clones share one connection pool. Building reads the certificate roots, so build once and clone.
///
/// ```no_run
/// use keri_http_client::keri_http::message::{Method, Request};
/// use keri_http_client::keri_http::url::RequestUrl;
/// use keri_http_client::{HttpTransport, Transport};
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let transport = HttpTransport::new()?;
/// let request = Request::builder(Method::Get, RequestUrl::new("https://witness.example/ksn?pre=E1")?).build()?;
///
/// let response = transport.execute(request).await?;
/// assert!(response.status().is_success());
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct HttpTransport {
    client: Arc<Client<hyper_rustls::HttpsConnector<HttpConnector<Guarded>>, Full<Bytes>>>,
    deadline: Duration,
    idle_timeout: Option<Duration>,
    plaintext: Plaintext,
    single_valued: Arc<SingleValuedHeaders>,
    addresses: AddressPolicy,
}

impl fmt::Debug for HttpTransport {
    /// Names the configuration and nothing about the connection pool.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HttpTransport")
            .field("deadline", &self.deadline)
            .field("idle_timeout", &self.idle_timeout)
            .field("plaintext", &self.plaintext)
            .field("addresses", &self.addresses)
            .field("single_valued", &self.single_valued.names)
            .finish_non_exhaustive()
    }
}

impl HttpTransport {
    /// Builds a transport with the defaults and the platform's certificate roots.
    ///
    /// # Errors
    ///
    /// Returns what [`HttpTransportBuilder::build`] returns.
    pub fn new() -> Result<Self, TransportError> {
        Self::builder().build()
    }

    /// Starts building a transport.
    #[must_use]
    pub fn builder() -> HttpTransportBuilder {
        HttpTransportBuilder::default()
    }

    /// Returns the deadline of a request that does not set its own.
    #[must_use]
    pub const fn deadline(&self) -> Duration {
        self.deadline
    }

    /// Returns the idle timeout of a stream, `None` when it follows the request's deadline.
    #[must_use]
    pub const fn idle_timeout(&self) -> Option<Duration> {
        self.idle_timeout
    }

    /// Returns the response headers that must be single-valued.
    #[must_use]
    pub fn single_valued(&self) -> &SingleValuedHeaders {
        &self.single_valued
    }

    /// Returns which addresses may be connected to.
    #[must_use]
    pub const fn address_policy(&self) -> AddressPolicy {
        self.addresses
    }

    /// Converts a request and checks it against the plaintext and address policies.
    fn prepare(&self, request: &Request) -> Result<hyper::Request<Full<Bytes>>, TransportError> {
        let outgoing = build_outgoing(request)?;
        if request.url().scheme() != "https" && !self.plaintext.admits(outgoing.uri().host()) {
            return Err(HttpError::InvalidUrl {
                reason: "http is not allowed to this host; use https",
            }
            .into());
        }
        // The connector does not resolve a host that is an address.
        if !outgoing
            .uri()
            .host()
            .is_some_and(|host| self.addresses.admits_literal(host))
        {
            return Err(TransportError::refused(Denied.to_string()));
        }
        Ok(outgoing)
    }

    /// Sends one request and reads its whole response under one deadline.
    async fn send(&self, request: Request) -> Result<Response, TransportError> {
        let deadline = request.deadline().unwrap_or(self.deadline);
        let limit = request.response_limit();
        let outgoing = self.prepare(&request)?;
        let exchange = async {
            let response = self
                .client
                .request(outgoing)
                .await
                .map_err(|error| connect_error(&error))?;
            let (status, headers, body) = self.head(response)?;
            let body = read_body(body, limit).await?;
            Ok(Response::new(status, headers, body)?)
        };
        // Timing out drops the exchange, which cancels it.
        tokio::time::timeout(deadline, exchange)
            .await
            .unwrap_or_else(|_| Err(TransportError::timeout(deadline)))
    }

    /// Sends one request and returns once its headers arrive.
    async fn start(&self, request: Request) -> Result<ResponseStream, TransportError> {
        let deadline = request.deadline().unwrap_or(self.deadline);
        let idle = self.idle_timeout.unwrap_or(deadline);
        let outgoing = self.prepare(&request)?;
        let response = tokio::time::timeout(deadline, self.client.request(outgoing))
            .await
            .map_err(|_| TransportError::timeout(deadline))?
            .map_err(|error| connect_error(&error))?;
        let (status, headers, body) = self.head(response)?;
        Ok(ResponseStream::new(
            status,
            headers,
            Box::new(IncomingBody { body, idle }),
        ))
    }

    /// Splits a response into its validated status and headers, and its body.
    fn head(&self, response: hyper::Response<Incoming>) -> Result<(StatusCode, Headers, Incoming), TransportError> {
        let status = StatusCode::new(response.status().as_u16())?;
        let headers = self.single_valued.collect(
            response
                .headers()
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_bytes())),
        )?;
        Ok((status, headers, response.into_body()))
    }
}

impl Transport for HttpTransport {
    fn execute(&self, request: Request) -> TransportFuture<'_> {
        Box::pin(self.send(request))
    }

    fn open(&self, request: Request) -> StreamFuture<'_> {
        Box::pin(self.start(request))
    }
}

/// A streamed hyper body, each read bounded by the idle timeout.
struct IncomingBody {
    body: Incoming,
    idle: Duration,
}

impl BodyStream for IncomingBody {
    fn next_chunk(&mut self) -> ChunkFuture<'_> {
        Box::pin(async move {
            loop {
                let frame = match tokio::time::timeout(self.idle, self.body.frame()).await {
                    Err(_) => return Err(TransportError::timeout(self.idle)),
                    Ok(None) => return Ok(None),
                    Ok(Some(frame)) => frame.map_err(|error| body_error(&error))?,
                };
                // Trailers carry no body bytes.
                if let Ok(data) = frame.into_data()
                    && !data.is_empty()
                {
                    return Ok(Some(Vec::from(data)));
                }
            }
        })
    }
}

/// Reads a whole body, stopping as soon as it passes `limit`.
async fn read_body(mut body: Incoming, limit: usize) -> Result<Vec<u8>, TransportError> {
    let mut collected: Vec<u8> = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|error| body_error(&error))?;
        let Some(chunk) = frame.data_ref() else {
            continue;
        };
        let actual = collected.len().saturating_add(chunk.len());
        if actual > limit {
            return Err(TransportError::ResponseBodyTooLarge { limit, actual });
        }
        collected.extend_from_slice(chunk);
    }
    Ok(collected)
}

/// Describes a failure to reach the server, with its causes.
fn connect_error(error: &hyper_util::client::legacy::Error) -> TransportError {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(error) = cause {
        if error.is::<Denied>() {
            return TransportError::refused(Denied.to_string());
        }
        cause = error.source();
    }
    TransportError::connect(chain(error))
}

/// Describes a failure while reading a body.
fn body_error(error: &hyper::Error) -> TransportError {
    TransportError::invalid_response(chain(error))
}

/// Joins an error and its sources into one line.
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// Converts a validated request into hyper's message, keeping the URL bytes unchanged.
fn build_outgoing(request: &Request) -> Result<hyper::Request<Full<Bytes>>, TransportError> {
    let method = match request.method() {
        Method::Get => hyper::Method::GET,
        Method::Post => hyper::Method::POST,
        Method::Put => hyper::Method::PUT,
        Method::Delete => hyper::Method::DELETE,
        _ => {
            return Err(HttpError::InvalidUrl {
                reason: "the method is not supported",
            }
            .into());
        }
    };
    let invalid_target = || HttpError::InvalidUrl {
        reason: "the URL is not a valid request target",
    };
    let uri: hyper::Uri = request.url().as_str().parse().map_err(|_| invalid_target())?;

    let mut builder = hyper::Request::builder().method(method).uri(uri);
    for (name, value) in request.headers() {
        let header_name = http::HeaderName::try_from(name.as_str()).map_err(|_| {
            HttpError::from(HeaderError::InvalidName {
                name: name.as_str().chars().take(32).collect(),
                offset: 0,
            })
        })?;
        // The value is not copied into the error: it may be a credential.
        let header_value = http::HeaderValue::from_str(value.as_str()).map_err(|_| {
            HttpError::from(HeaderError::InvalidValue {
                value: String::new(),
                offset: 0,
            })
        })?;
        builder = builder.header(header_name, header_value);
    }

    let body = request.body().map_or_else(Bytes::new, Bytes::copy_from_slice);
    Ok(builder.body(Full::new(body)).map_err(|_| invalid_target())?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;

    use keri_http::url::RequestUrl;

    fn request(method: Method, url: &str) -> Result<Request, Box<dyn Error>> {
        Ok(Request::builder(method, RequestUrl::new(url)?).build()?)
    }

    fn pairs<'a>(lines: &'a [(&'a str, &'a [u8])]) -> impl Iterator<Item = (&'a str, &'a [u8])> {
        lines.iter().copied()
    }

    #[test]
    fn a_transport_reports_its_configuration() -> Result<(), Box<dyn Error>> {
        let transport = HttpTransport::builder()
            .deadline(Duration::from_millis(250))
            .idle_timeout(Duration::from_secs(90))
            .single_valued_header(HeaderName::new("Signature")?)
            .build()?;
        assert_eq!(transport.deadline(), Duration::from_millis(250));
        assert_eq!(transport.idle_timeout(), Some(Duration::from_secs(90)));
        assert!(transport.single_valued().contains("signature"));
        let rendered = format!("{transport:?}");
        assert!(rendered.contains("250ms"), "{rendered}");
        assert!(rendered.contains("plaintext"), "{rendered}");
        assert_eq!(transport.clone().deadline(), transport.deadline());
        Ok(())
    }

    #[test]
    fn the_defaults_are_finite() -> Result<(), Box<dyn Error>> {
        let transport = HttpTransport::new()?;
        assert_eq!(transport.deadline(), DEFAULT_DEADLINE);
        assert_eq!(transport.idle_timeout(), None);
        let names: Vec<&str> = transport.single_valued().names().map(HeaderName::as_str).collect();
        assert_eq!(names, DEFAULT_SINGLE_VALUED);
        Ok(())
    }

    #[test]
    fn every_method_maps_to_its_wire_verb() -> Result<(), Box<dyn Error>> {
        for (method, expected) in [
            (Method::Get, hyper::Method::GET),
            (Method::Post, hyper::Method::POST),
            (Method::Put, hyper::Method::PUT),
            (Method::Delete, hyper::Method::DELETE),
        ] {
            let outgoing = build_outgoing(&request(method, "https://witness.example/a")?)?;
            assert_eq!(outgoing.method(), expected);
        }
        Ok(())
    }

    #[test]
    fn the_url_reaches_hyper_without_being_rewritten() -> Result<(), Box<dyn Error>> {
        for (url, path, query) in [
            ("https://witness.example/oobi/..", "/oobi/..", None),
            ("https://witness.example/a/./b/../c", "/a/./b/../c", None),
            (
                "https://witness.example/oobi/a%20name%20with%20%C3%B1!",
                "/oobi/a%20name%20with%20%C3%B1!",
                None,
            ),
            ("https://witness.example/log?pre=E1&fn=0", "/log", Some("pre=E1&fn=0")),
        ] {
            let outgoing = build_outgoing(&request(Method::Get, url)?)?;
            assert_eq!(outgoing.uri().path(), path, "{url}");
            assert_eq!(outgoing.uri().query(), query, "{url}");
            assert_eq!(RequestUrl::new(url)?.path(), outgoing.uri().path(), "{url}");
        }
        Ok(())
    }

    #[test]
    fn headers_are_carried_as_given() -> Result<(), Box<dyn Error>> {
        let outgoing = build_outgoing(
            &Request::builder(Method::Post, RequestUrl::new("https://witness.example/receipts")?)
                .header(HeaderName::new("CESR-ATTACHMENT")?, HeaderValue::new("-AAB")?)
                .header(
                    HeaderName::new("Content-Type")?,
                    HeaderValue::new("application/cesr+json")?,
                )
                .body(br#"{"v":"KERI10JSON"}"#.to_vec())
                .build()?,
        )?;
        let names: Vec<&str> = outgoing.headers().keys().map(http::HeaderName::as_str).collect();
        assert_eq!(names, ["cesr-attachment", "content-type"]);
        assert_eq!(
            outgoing
                .headers()
                .get("cesr-attachment")
                .map(http::HeaderValue::as_bytes),
            Some(b"-AAB".as_slice())
        );
        Ok(())
    }

    #[test]
    fn plaintext_reaches_only_what_its_policy_admits() -> Result<(), Box<dyn Error>> {
        for host in ["localhost", "LOCALHOST", "127.0.0.1", "127.1.2.3", "[::1]"] {
            assert!(Plaintext::Loopback.admits(Some(host)), "{host}");
        }
        for host in ["witness.example", "localhost.example", "10.0.0.1", "[::2]"] {
            assert!(!Plaintext::Loopback.admits(Some(host)), "{host}");
            assert!(Plaintext::Anywhere.admits(Some(host)), "{host}");
        }
        assert!(!Plaintext::Loopback.admits(None));
        assert!(!Plaintext::Never.admits(Some("localhost")));

        let default = HttpTransport::new()?;
        let strict = HttpTransport::builder().require_tls().build()?;
        let open = HttpTransport::builder().allow_plaintext().build()?;
        let remote = request(Method::Get, "http://witness.example/a")?;
        let local = request(Method::Get, "http://127.0.0.1/a")?;
        assert!(matches!(
            default.prepare(&remote),
            Err(TransportError::Http {
                source: HttpError::InvalidUrl { .. }
            })
        ));
        assert!(default.prepare(&local).is_ok());
        assert!(strict.prepare(&local).is_err());
        assert!(open.prepare(&remote).is_ok());
        assert!(
            strict
                .prepare(&request(Method::Get, "https://witness.example/a")?)
                .is_ok()
        );
        Ok(())
    }

    #[test]
    fn a_repeated_single_valued_header_is_refused() {
        let rule = SingleValuedHeaders::default();
        for name in DEFAULT_SINGLE_VALUED {
            let lines: [(&str, &[u8]); 2] = [(name, b"first"), (name, b"second")];
            assert!(
                matches!(rule.collect(pairs(&lines)), Err(TransportError::Http { .. })),
                "{name}"
            );
        }
    }

    #[test]
    fn a_repeated_other_header_keeps_its_first_usable_value() -> Result<(), Box<dyn Error>> {
        let lines: [(&str, &[u8]); 4] = [
            ("set-cookie", &[0xff]),
            ("set-cookie", b"first"),
            ("set-cookie", b"second"),
            ("content-type", b"text/event-stream"),
        ];
        let headers = SingleValuedHeaders::default().collect(pairs(&lines))?;
        assert_eq!(headers.get("set-cookie"), Some("first"));
        assert_eq!(headers.get("content-type"), Some("text/event-stream"));
        Ok(())
    }

    #[test]
    fn a_non_text_value_is_refused_only_for_a_single_valued_header() -> Result<(), Box<dyn Error>> {
        let rule = SingleValuedHeaders::default();
        let etag: [(&str, &[u8]); 1] = [("etag", &[0xff, 0xfe])];
        assert_eq!(rule.collect(pairs(&etag))?.get("etag"), None);

        let content_type: [(&str, &[u8]); 1] = [("content-type", &[0xff, 0xfe])];
        assert!(matches!(
            rule.collect(pairs(&content_type)),
            Err(TransportError::InvalidResponse { .. })
        ));
        Ok(())
    }

    #[test]
    fn an_added_name_joins_the_rule_once() -> Result<(), Box<dyn Error>> {
        let rule = SingleValuedHeaders::default()
            .with(HeaderName::new("Signature")?)
            .with(HeaderName::new("signature")?);
        assert_eq!(rule.names().count(), DEFAULT_SINGLE_VALUED.len() + 1);
        let lines: [(&str, &[u8]); 2] = [("signature", b"a"), ("Signature", b"b")];
        assert!(rule.collect(pairs(&lines)).is_err());
        assert!(SingleValuedHeaders::default().collect(pairs(&lines)).is_ok());
        Ok(())
    }

    #[test]
    fn an_error_chain_is_joined() {
        let error = std::io::Error::other(TransportError::connect("refused"));
        assert_eq!(chain(&error), "connection failed: refused");
    }
}
