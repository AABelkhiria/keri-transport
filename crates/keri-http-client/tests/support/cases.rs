//! Helpers for property tests.

use keri_http_client::keri_http::message::Method;
use proptest::test_runner::TestCaseError;

/// Turns any displayable error into a failed property case.
pub(crate) fn fail(error: impl core::fmt::Display) -> TestCaseError {
    TestCaseError::fail(error.to_string())
}

/// Picks a method by index, wrapping around the full set.
pub(crate) fn method_of(index: usize) -> Method {
    Method::ALL
        .get(index % Method::ALL.len())
        .copied()
        .unwrap_or(Method::Get)
}
