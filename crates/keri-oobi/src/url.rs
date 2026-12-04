//! The OOBI URL grammar.
//!
//! | Path | Kind |
//! |---|---|
//! | `/oobi` | [`OobiKind::Blind`] |
//! | `/oobi/{cid}/{role}` and `/oobi/{cid}/{role}/{eid}` | [`OobiKind::Role`] |
//! | `/oobi/{said}` | [`OobiKind::Data`] |
//! | `/.well-known/keri/oobi/{cid}` | [`OobiKind::WellKnown`] |
//!
//! As in keripy, `/oobi` is matched ignoring case except for the blind form, and a `name` query
//! parameter suggests an alias.

use core::fmt;
use std::error::Error;

use keri_http::error::HttpError;
use keri_http::url::RequestUrl;

/// What an OOBI URL points at.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OobiKind {
    /// Whoever answers at the URL introduces itself.
    Blind,
    /// An identifier in a role, optionally at one endpoint.
    Role {
        /// The identifier introduced.
        cid: String,
        /// Its role, such as `witness` or `controller`.
        role: String,
        /// The endpoint identifier.
        eid: Option<String>,
    },
    /// Data named by its SAID, such as a schema.
    Data {
        /// The SAID.
        said: String,
    },
    /// An identifier's well-known location.
    WellKnown {
        /// The identifier.
        cid: String,
    },
}

/// A parsed OOBI URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OobiUrl {
    url: RequestUrl,
    kind: OobiKind,
    alias: Option<String>,
}

impl OobiUrl {
    /// Parses an absolute `http` or `https` OOBI URL.
    ///
    /// # Errors
    ///
    /// [`OobiUrlError::Url`] if it is not such a URL, or [`OobiUrlError::NotAnOobi`] if its path
    /// is none of the OOBI forms.
    pub fn parse(text: &str) -> Result<Self, OobiUrlError> {
        let url = RequestUrl::new(text).map_err(|source| OobiUrlError::Url { source })?;
        let kind = kind(url.path()).ok_or(OobiUrlError::NotAnOobi)?;
        let alias = match kind {
            OobiKind::Data { .. } => None,
            _ => url.query().and_then(name),
        };
        Ok(Self { url, kind, alias })
    }

    /// The URL to fetch.
    #[must_use]
    pub const fn url(&self) -> &RequestUrl {
        &self.url
    }

    /// The URL as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.url.as_str()
    }

    /// What the URL points at.
    #[must_use]
    pub const fn kind(&self) -> &OobiKind {
        &self.kind
    }

    /// The alias the `name` query parameter suggests.
    #[must_use]
    pub fn alias(&self) -> Option<&str> {
        self.alias.as_deref()
    }
}

fn kind(path: &str) -> Option<OobiKind> {
    if path == "/oobi" {
        return Some(OobiKind::Blind);
    }
    let segment = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    let mut parts = path.split('/');
    if parts.next() != Some("") {
        return None;
    }
    let first = parts.next()?;
    if first.eq_ignore_ascii_case("oobi") {
        let cid = segment(parts.next()?)?;
        let Some(role) = parts.next() else {
            return Some(OobiKind::Data { said: cid });
        };
        let role = segment(role)?;
        let eid = match parts.next() {
            Some(eid) => Some(segment(eid)?),
            None => None,
        };
        return parts.next().is_none().then_some(OobiKind::Role { cid, role, eid });
    }
    let well_known = [first, parts.next()?, parts.next()?] == [".well-known", "keri", "oobi"];
    let cid = segment(parts.next()?)?;
    (well_known && parts.next().is_none()).then_some(OobiKind::WellKnown { cid })
}

/// The first non-empty `name` parameter of a query, form-decoded.
fn name(query: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (decode(key) == "name" && !value.is_empty()).then(|| decode(value))
    })
}

/// Form-decodes `text`: `+` is a space, `%XX` a byte, and invalid UTF-8 is replaced.
fn decode(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        match byte {
            b'+' => bytes.push(b' '),
            b'%' => match tail.split_first_chunk::<2>() {
                Some((pair, after)) if pair.iter().all(u8::is_ascii_hexdigit) => {
                    let text = core::str::from_utf8(pair).unwrap_or_default();
                    bytes.push(u8::from_str_radix(text, 16).unwrap_or(b'%'));
                    rest = after;
                }
                _ => bytes.push(b'%'),
            },
            other => bytes.push(other),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Why text is not an OOBI URL.
#[derive(Debug)]
#[non_exhaustive]
pub enum OobiUrlError {
    /// Not an absolute `http` or `https` URL.
    Url {
        /// What is wrong with it.
        source: HttpError,
    },
    /// The path is none of the OOBI forms.
    NotAnOobi,
}

impl fmt::Display for OobiUrlError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Url { .. } => formatter.write_str("an OOBI is not an http or https URL"),
            Self::NotAnOobi => formatter.write_str("a URL's path is not an OOBI path"),
        }
    }
}

impl Error for OobiUrlError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Url { source } => Some(source),
            Self::NotAnOobi => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> Option<(OobiKind, Option<String>)> {
        OobiUrl::parse(text).ok().map(|url| (url.kind, url.alias))
    }

    fn role(cid: &str, role: &str, eid: Option<&str>) -> OobiKind {
        OobiKind::Role {
            cid: cid.to_owned(),
            role: role.to_owned(),
            eid: eid.map(str::to_owned),
        }
    }

    #[test]
    fn each_form_is_read() {
        let cases = [
            ("http://a.example/oobi", OobiKind::Blind, None),
            ("http://a.example/oobi?name=Bob", OobiKind::Blind, Some("Bob")),
            ("http://a.example/oobi/EA/witness", role("EA", "witness", None), None),
            (
                "https://a.example:5642/OOBI/EA/witness/BW?x=1&name=A+B%21",
                role("EA", "witness", Some("BW")),
                Some("A B!"),
            ),
            (
                "http://a.example/oobi/ESchema",
                OobiKind::Data {
                    said: "ESchema".to_owned(),
                },
                None,
            ),
            (
                "http://a.example/oobi/ESchema?name=ignored",
                OobiKind::Data {
                    said: "ESchema".to_owned(),
                },
                None,
            ),
            (
                "http://a.example/.well-known/keri/oobi/EA?name=&name=Al",
                OobiKind::WellKnown { cid: "EA".to_owned() },
                Some("Al"),
            ),
        ];
        for (text, kind, alias) in cases {
            assert_eq!(parsed(text), Some((kind, alias.map(str::to_owned))), "{text}");
        }
    }

    #[test]
    fn other_urls_are_refused() {
        for text in [
            "http://a.example/",
            "http://a.example/OOBI",
            "http://a.example/oobi/",
            "http://a.example/oobi/EA/",
            "http://a.example/oobi/EA//BW",
            "http://a.example/oobi/EA/witness/BW/more",
            "http://a.example/.Well-Known/keri/oobi/EA",
            "http://a.example/.well-known/keri/oobi/EA/witness",
            "http://a.example/x/oobi/EA",
        ] {
            assert!(matches!(OobiUrl::parse(text), Err(OobiUrlError::NotAnOobi)), "{text}");
        }
        for text in ["", "ftp://a.example/oobi", "/oobi/EA/witness"] {
            assert!(matches!(OobiUrl::parse(text), Err(OobiUrlError::Url { .. })), "{text}");
        }
    }

    #[test]
    fn a_name_is_form_decoded() {
        assert_eq!(decode("a%2Fb+c%zz%4"), "a/b c%zz%4");
        assert_eq!(decode("%ff"), "\u{fffd}");
        assert_eq!(name("n%61me=x"), Some("x".to_owned()));
        assert_eq!(name("name"), None);
    }
}
