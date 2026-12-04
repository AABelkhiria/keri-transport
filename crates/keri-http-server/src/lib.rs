//! The axum routes KERI services share.
//!
//! [`ingest`] receives CESR streams on `POST /` and `PUT /` and hands them to the application.
//! [`oobi`] serves the `/oobi` routes from an application-provided answerer. [`Refusal`] is the
//! error both answer with, and [`blocking`] runs blocking work off the async threads.

#![forbid(unsafe_code)]

mod blocking;
pub mod ingest;
pub mod oobi;
mod refusal;

pub use axum;
pub use keri_http;

pub use crate::blocking::blocking;
pub use crate::refusal::Refusal;

/// Compiles the README example.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
