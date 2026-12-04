//! CESR over HTTP as keripy sends it: one `POST` per message, attachments in `CESR-ATTACHMENT`.
//!
//! [`split`] cuts a stream into messages, [`CesrMessage::to_request`] builds the request, and
//! [`assemble`] rebuilds a stream from a received request. Message length comes from the version
//! string; the message itself is not parsed or validated.
//!
//! ```
//! use keri_http::cesr;
//! use keri_http::header::Headers;
//! use keri_http::media::CESR_JSON;
//! use keri_http::url::RequestUrl;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let stream = br#"{"v":"KERI10JSON00002b_","t":"ixn","d":"E"}-AAB"#;
//! let messages = cesr::split(stream)?;
//! let [message] = messages.as_slice() else { return Err("one message".into()) };
//! let request = message.to_request(RequestUrl::new("http://witness.example/")?, None, &Headers::new())?;
//! assert_eq!(request.headers().get("cesr-attachment"), Some("-AAB"));
//!
//! let attachment = request.headers().get("cesr-attachment");
//! let body = request.body().unwrap_or_default();
//! assert_eq!(cesr::assemble(Some(CESR_JSON), attachment, body)?, stream);
//! # Ok(())
//! # }
//! ```

use core::fmt;
use std::error::Error;

use crate::error::HttpError;
use crate::header::{HeaderName, HeaderValue, Headers, MAX_HEADER_VALUE_BYTES};
use crate::media::{CESR_ATTACHMENT, CESR_DESTINATION, CESR_JSON};
use crate::message::{Method, Request, StatusCode};
use crate::url::RequestUrl;

/// Furthest offset at which keripy looks for a version string.
const MAX_VERSION_OFFSET: usize = 12;

/// Bytes keripy needs before it looks for a version string.
const SMELL_SIZE: usize = MAX_VERSION_OFFSET + 17;

/// One message of a CESR stream and the attachments that follow it, borrowed from the stream.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CesrMessage<'stream> {
    body: &'stream [u8],
    attachments: &'stream [u8],
}

impl<'stream> CesrMessage<'stream> {
    /// Returns the message bytes, sent as the request body.
    #[must_use]
    pub const fn body(&self) -> &'stream [u8] {
        self.body
    }

    /// Returns the bytes after the message up to the next `{`, sent as the attachment header.
    #[must_use]
    pub const fn attachments(&self) -> &'stream [u8] {
        self.attachments
    }

    /// Builds the `POST` keripy sends for this message.
    ///
    /// Headers of `extra` replace same-named ones in place (ignoring case) or are appended, as
    /// keripy's `Hict.update` does.
    ///
    /// # Errors
    ///
    /// [`CesrError::AttachmentTooLarge`] above [`MAX_HEADER_VALUE_BYTES`],
    /// [`CesrError::AttachmentNotText`] if attachments are not visible ASCII,
    /// [`CesrError::ReservedHeader`] if `extra` sets `Content-Length`, or [`CesrError::Request`]
    /// for an invalid destination or oversized body.
    pub fn to_request(
        &self,
        url: RequestUrl,
        destination: Option<&str>,
        extra: &Headers,
    ) -> Result<Request, CesrError> {
        let attachments = attachment_text(self.attachments)?;
        let mut headers = vec![
            (HeaderName::new("Content-Type")?, HeaderValue::new(CESR_JSON)?),
            (HeaderName::new(CESR_ATTACHMENT)?, HeaderValue::new(attachments)?),
        ];
        if let Some(destination) = destination {
            headers.push((HeaderName::new(CESR_DESTINATION)?, HeaderValue::new(destination)?));
        }
        for (name, value) in extra {
            if name.matches("Content-Length") {
                return Err(CesrError::ReservedHeader { name: "Content-Length" });
            }
            let entry = (name.clone(), value.clone());
            match headers.iter_mut().find(|(existing, _)| existing == name) {
                Some(existing) => *existing = entry,
                None => headers.push(entry),
            }
        }
        let mut builder = Request::builder(Method::Post, url).body(self.body.to_vec());
        for (name, value) in headers {
            builder = builder.header(name, value);
        }
        builder.build().map_err(CesrError::from)
    }
}

/// Checks that attachments can be one header value without being altered.
fn attachment_text(attachments: &[u8]) -> Result<&str, CesrError> {
    if attachments.len() > MAX_HEADER_VALUE_BYTES {
        return Err(CesrError::AttachmentTooLarge {
            length: attachments.len(),
            maximum: MAX_HEADER_VALUE_BYTES,
        });
    }
    // A header value is trimmed and cannot carry binary CESR.
    if let Some(offset) = attachments.iter().position(|byte| !byte.is_ascii_graphic()) {
        return Err(CesrError::AttachmentNotText { offset });
    }
    core::str::from_utf8(attachments).map_err(|error| CesrError::AttachmentNotText {
        offset: error.valid_up_to(),
    })
}

/// Splits a stream into one [`CesrMessage`] per message; attachments run to the next `{`.
///
/// # Errors
///
/// [`CesrError::EmptyStream`], [`CesrError::ColdStart`] if the stream does not begin with a
/// message, [`CesrError::Shortage`] if too few bytes remain to find a version string,
/// [`CesrError::VersionString`] for a missing or unusable one, or [`CesrError::Truncated`] if a
/// message is longer than what remains.
pub fn split(stream: &[u8]) -> Result<Vec<CesrMessage<'_>>, CesrError> {
    let first = *stream.first().ok_or(CesrError::EmptyStream)?;
    // Counter tritets 1, 2, 7 as keripy; also annotation tritet 0, which keripy lets through.
    if matches!(first >> 5, 0 | 1 | 2 | 7) {
        return Err(CesrError::ColdStart { byte: first });
    }
    let mut messages = Vec::new();
    let mut offset = 0_usize;
    let mut rest = stream;
    while !rest.is_empty() {
        let size = message_size(rest, offset)?;
        let (body, after) = rest.split_at_checked(size).ok_or(CesrError::Truncated {
            offset,
            size,
            available: rest.len(),
        })?;
        let length = after.iter().position(|byte| *byte == b'{').unwrap_or(after.len());
        let (attachments, next) = after.split_at_checked(length).unwrap_or((after, &[]));
        messages.push(CesrMessage { body, attachments });
        offset = offset.saturating_add(size).saturating_add(length);
        rest = next;
    }
    Ok(messages)
}

/// Reads a message's size from its version string, as keripy's `smell` and `Sadder` do.
fn message_size(raw: &[u8], offset: usize) -> Result<usize, CesrError> {
    if raw.len() < SMELL_SIZE {
        return Err(CesrError::Shortage {
            offset,
            available: raw.len(),
        });
    }
    let invalid = |reason: &'static str| CesrError::VersionString { offset, reason };
    let (start, version) = (0..=MAX_VERSION_OFFSET)
        .find_map(|start| version_string(raw.get(start..)?).map(|version| (start, version)))
        .ok_or_else(|| invalid("no version string within the first 12 bytes"))?;
    if !matches!(version.proto, b"KERI" | b"ACDC") {
        return Err(invalid("an unknown protocol"));
    }
    let (major, minor, size, length) = match version.format {
        Format::V1 { major, minor, size } if major <= 1 => (major, minor, size, 17),
        Format::V1 { .. } => return Err(invalid("a version 1 string naming a version above 1")),
        Format::V2 { major } if major >= 2 => (major, 0, 0, 16),
        Format::V2 { .. } => return Err(invalid("a version 2 string naming a version below 2")),
    };
    if !matches!(version.kind, b"JSON" | b"MGPK" | b"CBOR" | b"CESR") {
        return Err(invalid("an unknown serialization kind"));
    }
    // keripy's `Sadder` reads only version 1.0.
    if (major, minor) != (1, 0) {
        return Err(invalid("a version other than 1.0"));
    }
    if version.kind == b"CESR" {
        return Err(invalid("a CESR serialization, which is not a field map"));
    }
    if size < start.saturating_add(length) {
        return Err(invalid("a size that ends inside its version string"));
    }
    Ok(size)
}

/// The fields of a version string that decide whether keripy reads the message.
struct Version<'raw> {
    proto: &'raw [u8],
    kind: &'raw [u8],
    format: Format,
}

/// What the two version string formats carry.
enum Format {
    /// `PPPPvvKKKKssssss_`: hexadecimal version and size.
    V1 { major: u8, minor: u8, size: usize },
    /// `PPPPVvvKKKKssss.`: Base64 version and size; only the major version matters here.
    V2 { major: u8 },
}

/// Matches a version string at the start of `raw`, trying version 2 first as keripy's regex does.
fn version_string(raw: &[u8]) -> Option<Version<'_>> {
    version_two(raw).or_else(|| version_one(raw))
}

fn version_one(raw: &[u8]) -> Option<Version<'_>> {
    let (proto, rest) = raw.split_at_checked(4)?;
    let (versions, rest) = rest.split_at_checked(2)?;
    let (kind, rest) = rest.split_at_checked(4)?;
    let (size, rest) = rest.split_at_checked(6)?;
    if !(upper(proto) && upper(kind) && rest.first() == Some(&b'_')) {
        return None;
    }
    let mut digits = versions.iter().map(|byte| hex(*byte));
    let (major, minor) = (digits.next()??, digits.next()??);
    let size = size.iter().try_fold(0_usize, |total, byte| {
        total.checked_mul(16)?.checked_add(usize::from(hex(*byte)?))
    })?;
    Some(Version {
        proto,
        kind,
        format: Format::V1 { major, minor, size },
    })
}

fn version_two(raw: &[u8]) -> Option<Version<'_>> {
    let (proto, rest) = raw.split_at_checked(4)?;
    let (versions, rest) = rest.split_at_checked(3)?;
    let (kind, rest) = rest.split_at_checked(4)?;
    let (size, rest) = rest.split_at_checked(4)?;
    let base64 = |bytes: &[u8]| {
        bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    };
    if !(upper(proto) && upper(kind) && base64(versions) && base64(size) && rest.first() == Some(&b'.')) {
        return None;
    }
    let major = versions.first().and_then(|byte| base64_value(*byte))?;
    Some(Version {
        proto,
        kind,
        format: Format::V2 { major },
    })
}

fn upper(bytes: &[u8]) -> bool {
    bytes.iter().all(u8::is_ascii_uppercase)
}

/// keripy's version 1 strings use lowercase hexadecimal only.
const fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

const fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

/// Rebuilds a stream from a received request: the body, then the `CESR-ATTACHMENT` value.
///
/// Differs from keripy: the body is not checked as JSON (keripy answers 400; that is the
/// caller's job) and is kept as received rather than re-serialized.
///
/// # Errors
///
/// [`CesrError::UnacceptableContentType`] (406) unless the content type is exactly
/// [`CESR_JSON`], or [`CesrError::MissingAttachment`] (412) without an attachment.
pub fn assemble(content_type: Option<&str>, attachment: Option<&str>, body: &[u8]) -> Result<Vec<u8>, CesrError> {
    if content_type != Some(CESR_JSON) {
        return Err(CesrError::UnacceptableContentType);
    }
    let attachment = attachment.ok_or(CesrError::MissingAttachment)?;
    let mut stream = Vec::with_capacity(body.len().saturating_add(attachment.len()));
    stream.extend_from_slice(body);
    stream.extend_from_slice(attachment.as_bytes());
    Ok(stream)
}

/// Failures splitting a stream, building a request, or assembling one.
#[derive(Debug)]
#[non_exhaustive]
pub enum CesrError {
    /// The stream holds no bytes.
    EmptyStream,
    /// The stream begins with a counter or annotation byte instead of a message.
    ColdStart {
        /// The first byte.
        byte: u8,
    },
    /// Fewer bytes remain than keripy needs to look for a version string.
    Shortage {
        /// Offset of the message in the stream.
        offset: usize,
        /// Bytes that remain.
        available: usize,
    },
    /// A message has no version string keripy would read.
    VersionString {
        /// Offset of the message in the stream.
        offset: usize,
        /// Why the version string was refused.
        reason: &'static str,
    },
    /// A message is longer than the bytes that remain.
    Truncated {
        /// Offset of the message in the stream.
        offset: usize,
        /// Size from the version string.
        size: usize,
        /// Bytes that remain.
        available: usize,
    },
    /// Attachments exceed what one header value may hold.
    AttachmentTooLarge {
        /// Length of the attachments in bytes.
        length: usize,
        /// Largest header value accepted.
        maximum: usize,
    },
    /// Attachments hold a byte a header value cannot carry unchanged.
    AttachmentNotText {
        /// Offset of the first such byte in the attachments.
        offset: usize,
    },
    /// Caller headers set a header the transport owns.
    ReservedHeader {
        /// The header's name.
        name: &'static str,
    },
    /// A received request's content type is not [`CESR_JSON`]; keripy answers 406.
    UnacceptableContentType,
    /// A received request has no attachment header; keripy answers 412.
    MissingAttachment,
    /// The request could not be built.
    Request {
        /// Underlying failure.
        source: Box<HttpError>,
    },
}

impl CesrError {
    /// Returns the status keripy answers a received request with for this failure, if any.
    #[must_use]
    pub fn status(&self) -> Option<StatusCode> {
        match self {
            Self::UnacceptableContentType => StatusCode::new(406).ok(),
            Self::MissingAttachment => StatusCode::new(412).ok(),
            _ => None,
        }
    }
}

impl fmt::Display for CesrError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyStream => formatter.write_str("a CESR stream is empty"),
            Self::ColdStart { byte } => {
                write!(
                    formatter,
                    "a CESR stream begins with byte {byte:#04x} instead of a message"
                )
            }
            Self::Shortage { offset, available } => write!(
                formatter,
                "{available} bytes at offset {offset} are too few to hold a version string"
            ),
            Self::VersionString { offset, reason } => {
                write!(formatter, "the message at offset {offset} has {reason}")
            }
            Self::Truncated {
                offset,
                size,
                available,
            } => write!(
                formatter,
                "the message at offset {offset} is {size} bytes but only {available} remain"
            ),
            Self::AttachmentTooLarge { length, maximum } => write!(
                formatter,
                "attachments of {length} bytes exceed the {maximum}-byte header limit"
            ),
            Self::AttachmentNotText { offset } => {
                write!(
                    formatter,
                    "attachments hold a byte a header cannot carry at offset {offset}"
                )
            }
            Self::ReservedHeader { name } => write!(formatter, "the transport sets {name}"),
            Self::UnacceptableContentType => write!(formatter, "a CESR request must have content type {CESR_JSON}"),
            Self::MissingAttachment => write!(formatter, "a CESR request lacks its {CESR_ATTACHMENT} header"),
            Self::Request { source } => write!(formatter, "the request could not be built: {source}"),
        }
    }
}

impl Error for CesrError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Request { source } => Some(source),
            _ => None,
        }
    }
}

impl From<HttpError> for CesrError {
    fn from(source: HttpError) -> Self {
        Self::Request {
            source: Box::new(source),
        }
    }
}

impl From<crate::header::HeaderError> for CesrError {
    fn from(source: crate::header::HeaderError) -> Self {
        Self::from(HttpError::from(source))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(version: &str, rest: &str) -> Vec<u8> {
        format!(r#"{{"v":"{version}","t":"ixn","x":"0123456789"}}{rest}"#).into_bytes()
    }

    fn reason(stream: &[u8]) -> Option<&'static str> {
        match split(stream) {
            Err(CesrError::VersionString { reason, .. }) => Some(reason),
            _ => None,
        }
    }

    #[test]
    fn version_strings_are_read_as_keripy_reads_them() -> Result<(), CesrError> {
        assert_eq!(split(&message("KERI10JSON000034_", "-AAB"))?.len(), 1);
        assert_eq!(split(&message("ACDC10JSON000034_", ""))?.len(), 1);
        assert_eq!(
            reason(&message("KERI20JSON000034_", "")),
            Some("a version 1 string naming a version above 1")
        );
        assert_eq!(
            reason(&message("KERIBAAJSONAAA6.", " ")),
            Some("a version 2 string naming a version below 2")
        );
        assert_eq!(
            reason(&message("KERICAAJSONAAA6.", " ")),
            Some("a version other than 1.0")
        );
        assert_eq!(
            reason(&message("KERI10JSON000010_", "")),
            Some("a size that ends inside its version string")
        );
        assert_eq!(
            reason(&message("KERI10JSON00003C_", "")),
            Some("no version string within the first 12 bytes")
        );
        assert!(matches!(
            split(&message("KERI10JSON0000ff_", "")),
            Err(CesrError::Truncated {
                size: 255,
                available: 52,
                ..
            })
        ));
        let mut stream = message("KERI10JSON000034_", "-AAB");
        stream.extend(b"{\"v\":\"KERI10JSON");
        assert!(matches!(
            split(&stream),
            Err(CesrError::Shortage {
                offset: 56,
                available: 16
            })
        ));
        Ok(())
    }

    #[test]
    fn requests_refuse_what_a_header_cannot_carry() -> Result<(), CesrError> {
        let url = RequestUrl::new("http://witness.example/")?;
        let binary = CesrMessage {
            body: b"{}",
            attachments: b"-A\xff",
        };
        assert!(matches!(
            binary.to_request(url.clone(), None, &Headers::new()),
            Err(CesrError::AttachmentNotText { offset: 2 })
        ));
        let plain = CesrMessage {
            body: b"{}",
            attachments: b"",
        };
        let length = Headers::from_pairs([(HeaderName::new("content-length")?, HeaderValue::new("2")?)])?;
        assert!(matches!(
            plain.to_request(url.clone(), None, &length),
            Err(CesrError::ReservedHeader { .. })
        ));
        assert!(matches!(
            plain.to_request(url, Some("a\nb"), &Headers::new()),
            Err(CesrError::Request { .. })
        ));
        Ok(())
    }

    #[test]
    fn every_error_reads_and_only_received_requests_carry_a_status() {
        let cases = [
            (CesrError::EmptyStream, None),
            (CesrError::ColdStart { byte: 0x2d }, None),
            (
                CesrError::Shortage {
                    offset: 1,
                    available: 2,
                },
                None,
            ),
            (
                CesrError::VersionString {
                    offset: 1,
                    reason: "an unknown protocol",
                },
                None,
            ),
            (
                CesrError::Truncated {
                    offset: 1,
                    size: 2,
                    available: 3,
                },
                None,
            ),
            (CesrError::AttachmentTooLarge { length: 1, maximum: 2 }, None),
            (CesrError::AttachmentNotText { offset: 1 }, None),
            (CesrError::ReservedHeader { name: "Content-Length" }, None),
            (CesrError::UnacceptableContentType, Some(406)),
            (CesrError::MissingAttachment, Some(412)),
            (CesrError::from(HttpError::InvalidStatus { status: 1 }), None),
        ];
        for (error, status) in cases {
            assert_ne!(error.to_string(), "");
            assert_eq!(error.status().map(StatusCode::as_u16), status, "{error}");
            assert_eq!(error.source().is_some(), matches!(error, CesrError::Request { .. }));
        }
    }
}
