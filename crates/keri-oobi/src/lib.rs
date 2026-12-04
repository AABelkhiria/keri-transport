//! KERI OOBI resolution, as keripy's `Oobiery` does it.
//!
//! [`url`] reads an OOBI URL. [`record`] and [`store`] hold what is known about each OOBI.
//! [`oobiery`] is the resolution state machine, with no I/O: it says which URLs to fetch and
//! takes what each one answered. [`resolver`] drives it over a
//! [`Transport`](keri_http_client::Transport). [`moment`] is the clock value records carry.

#![forbid(unsafe_code)]

pub mod error;
pub mod moment;
pub mod oobiery;
pub mod record;
pub mod resolver;
pub mod store;
pub mod url;

pub use keri_http;
pub use keri_http_client;

/// Compiles the README example.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
