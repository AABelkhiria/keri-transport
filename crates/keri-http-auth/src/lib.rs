//! KERI HTTP message signatures and request authentication.
//!
//! [`fields`] formats and parses the `Signature` header, which carries the signature material.
//! [`input`] formats and parses the `Signature-Input` header and derives the exact bytes a signature
//! covers. [`authentication`] composes both with a key, to sign a request and to verify a response.
//! [`server`] verifies a request and signs a response. [`timestamp`] formats the `Signify-Timestamp`
//! header. Header names, values and collections are [`keri_http::header`]'s.

#![forbid(unsafe_code)]

pub mod authentication;
pub mod fields;
pub mod input;
pub mod server;
pub mod timestamp;

pub use keri_http;
