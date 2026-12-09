//! The HTTP client KERI services use to reach witnesses, OOBI endpoints and peers.
//!
//! [`HttpTransport`] sends [`keri_http`] requests over hyper and rustls, [`ScriptedTransport`]
//! answers from a script in tests, and [`retry::RetryingTransport`] retries either.
//! [`cesr::post_stream`] posts a CESR stream and [`EventStream`] reads server-sent events. A
//! non-success status is a response, not an error.

#![forbid(unsafe_code)]

pub mod address;
pub mod cesr;
pub mod error;
pub mod events;
pub mod http_client;
pub mod origin;
pub mod retry;
pub mod scripted;
pub mod stream;
pub mod transport;

/// The request and response types this crate sends and returns.
pub use keri_http;

pub use address::{AddressPolicy, LookupFuture, Resolver};
pub use error::TransportError;
pub use events::EventStream;
pub use http_client::{HttpTransport, HttpTransportBuilder, SingleValuedHeaders};
pub use origin::RequestOrigin;
pub use scripted::{ScriptedStream, ScriptedTransport};
pub use stream::{BodyStream, ChunkFuture, ResponseStream};
pub use transport::{StreamFuture, Transport, TransportFuture};

#[cfg(test)]
pub(crate) mod test_support;

/// Compiles the README example.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
