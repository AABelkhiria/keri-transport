//! HTTP messages for KERI services, with no I/O.
//!
//! [`header`], [`url`] and [`message`] hold a request and a response as validated values that keep
//! their bytes. [`media`] names the content types and headers KERI uses over HTTP. [`cesr`] splits
//! a CESR stream into one request per message and puts a request back together. [`sse`] reads a
//! server-sent event stream.

#![forbid(unsafe_code)]

pub mod cesr;
pub mod error;
pub mod header;
pub mod media;
pub mod message;
pub mod sse;
pub mod url;
