//! A bridge to tokio's blocking pool.

use crate::refusal::Refusal;

/// Runs blocking work, such as a database transaction, on tokio's blocking pool.
///
/// # Errors
///
/// The work's own refusal, or [`Refusal::internal`] if the work panicked or was cancelled.
pub async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Refusal> + Send + 'static,
) -> Result<T, Refusal> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| Refusal::internal())?
}
