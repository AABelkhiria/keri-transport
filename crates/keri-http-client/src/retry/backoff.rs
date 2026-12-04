//! How long to wait before trying again, and when to stop.
//!
//! The delay before retry `n` (zero-based) is
//!
//! ```text
//! max(min_delay, min(max_delay, base_delay * 2^n))
//! ```
//!
//! then jittered, so a floor above the ceiling wins. A [`RetryPolicy`] always has an attempt cap
//! and may have a total deadline.

use core::fmt;
use core::num::NonZeroU32;
use core::time::Duration;
use std::error::Error;
use std::time::Instant;

use keri_http::message::{Method, StatusCode};

use crate::error::TransportError;

use super::retry_after::RetryAfter;

/// Largest accepted delay bound, in seconds: an hour.
pub const MAX_DELAY_BOUND_SECONDS: u64 = 3_600;

/// Largest accepted attempt count.
pub const MAX_ATTEMPTS: u32 = 1_024;

/// How a computed delay is randomised.
///
/// ```
/// use core::time::Duration;
/// use keri_http_client::retry::Jitter;
///
/// let delay = Duration::from_millis(800);
/// assert_eq!(Jitter::None.apply(delay, u32::MAX), delay);
/// assert_eq!(Jitter::Equal.apply(delay, 0), Duration::from_millis(400));
/// assert_eq!(Jitter::Full.apply(delay, 0), Duration::ZERO);
/// ```
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[non_exhaustive]
pub enum Jitter {
    /// The computed delay, unchanged. For deterministic schedules.
    None,
    /// Half the delay plus a random share of the other half: a delay in `[d/2, d]`. The default.
    #[default]
    Equal,
    /// A random share of the whole delay: a delay in `[0, d]`.
    Full,
}

impl Jitter {
    /// Applies this jitter to one delay, given `randomness` uniform over the `u32` range.
    #[must_use]
    pub fn apply(self, delay: Duration, randomness: u32) -> Duration {
        match self {
            Self::None => delay,
            Self::Equal => {
                let half = delay / 2;
                half.saturating_add(scale(delay.saturating_sub(half), randomness))
            }
            Self::Full => scale(delay, randomness),
        }
    }
}

/// Returns `span * randomness / u32::MAX` in integer nanoseconds, identical on every platform.
fn scale(span: Duration, randomness: u32) -> Duration {
    let nanos = span.as_nanos();
    let scaled = nanos
        .saturating_mul(u128::from(randomness))
        .checked_div(u128::from(u32::MAX))
        .unwrap_or(0);
    Duration::from_nanos(u64::try_from(scaled).unwrap_or(u64::MAX))
}

/// Which methods a policy retries.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[non_exhaustive]
pub enum RetryScope {
    /// Only `GET`. The default.
    #[default]
    RepeatableOnly,
    /// Every method; the caller asserts that repeating a request is safe.
    AnyMethod,
}

impl RetryScope {
    /// Returns whether a request using `method` may be retried.
    #[must_use]
    pub const fn admits(self, method: Method) -> bool {
        match self {
            Self::AnyMethod => true,
            Self::RepeatableOnly => matches!(method, Method::Get),
        }
    }
}

/// Whether a status is worth trying again: `408`, `429`, `502`, `503` or `504`.
#[must_use]
pub const fn is_transient_status(status: StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 429 | 502 | 503 | 504)
}

/// Whether a transport failure is worth trying again: a timeout, connection failure or unreadable
/// response.
#[must_use]
pub const fn is_transient_error(error: &TransportError) -> bool {
    matches!(
        error,
        TransportError::Timeout { .. } | TransportError::Connect { .. } | TransportError::InvalidResponse { .. }
    )
}

/// What a policy does with a `Retry-After` header.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[non_exhaustive]
pub enum RetryAfterPolicy {
    /// Ignore the header and use the computed backoff.
    Ignore,
    /// Wait as long as the server asked, up to `maximum`.
    Honor {
        /// Longest delay a server may ask for.
        maximum: Duration,
    },
}

impl Default for RetryAfterPolicy {
    fn default() -> Self {
        Self::Honor {
            maximum: Duration::from_mins(1),
        }
    }
}

/// A bounded exponential-backoff policy.
///
/// ```
/// use core::time::Duration;
/// use keri_http_client::retry::{Jitter, RetryPolicy};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let policy = RetryPolicy::builder()
///     .base_delay(Duration::from_millis(50))
///     .min_delay(Duration::from_millis(10))
///     .max_delay(Duration::from_secs(10))
///     .jitter(Jitter::None)
///     .max_attempts(9)
///     .build()?;
///
/// let delays: Vec<u64> = (0..8).map(|attempt| policy.delay_for(attempt).as_millis() as u64).collect();
/// assert_eq!(delays, [50, 100, 200, 400, 800, 1600, 3200, 6400]);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RetryPolicy {
    max_attempts: NonZeroU32,
    base_delay: Duration,
    min_delay: Duration,
    max_delay: Duration,
    deadline: Option<Duration>,
    jitter: Jitter,
    scope: RetryScope,
    retry_after: RetryAfterPolicy,
}

impl RetryPolicy {
    /// Starts building a policy.
    #[must_use]
    pub fn builder() -> RetryPolicyBuilder {
        RetryPolicyBuilder::default()
    }

    /// Returns how many attempts may be made in total, the first included.
    #[must_use]
    pub const fn max_attempts(&self) -> u32 {
        self.max_attempts.get()
    }

    /// Returns the delay the first retry is computed from.
    #[must_use]
    pub const fn base_delay(&self) -> Duration {
        self.base_delay
    }

    /// Returns the floor, which is applied after the ceiling.
    #[must_use]
    pub const fn min_delay(&self) -> Duration {
        self.min_delay
    }

    /// Returns the ceiling the doubling flattens at.
    #[must_use]
    pub const fn max_delay(&self) -> Duration {
        self.max_delay
    }

    /// Returns the total time budget, when there is one.
    #[must_use]
    pub const fn deadline(&self) -> Option<Duration> {
        self.deadline
    }

    /// Returns how a computed delay is randomised.
    #[must_use]
    pub const fn jitter(&self) -> Jitter {
        self.jitter
    }

    /// Returns which methods may be retried.
    #[must_use]
    pub const fn scope(&self) -> RetryScope {
        self.scope
    }

    /// Returns what happens to a `Retry-After` header.
    #[must_use]
    pub const fn retry_after(&self) -> RetryAfterPolicy {
        self.retry_after
    }

    /// Returns the un-jittered delay before the retry following `attempt`.
    ///
    /// `attempt` is zero-based: `delay_for(0)` is the wait after the first try fails.
    #[must_use]
    pub fn delay_for(&self, attempt: u32) -> Duration {
        let doubled = self
            .base_delay
            .checked_mul(1_u32.checked_shl(attempt).unwrap_or(u32::MAX))
            .unwrap_or(Duration::MAX);
        self.min_delay.max(self.max_delay.min(doubled))
    }

    /// Returns the jittered delay, or the server's `Retry-After` when the policy honours it.
    ///
    /// `now` is used only to read the date form of `Retry-After`.
    #[must_use]
    pub fn delay_with_guidance(
        &self,
        attempt: u32,
        randomness: u32,
        guidance: Option<RetryAfter>,
        now: std::time::SystemTime,
    ) -> Duration {
        if let (RetryAfterPolicy::Honor { maximum }, Some(guidance)) = (self.retry_after, guidance) {
            // Not jittered: the server named a moment.
            return guidance.delay_from(now).min(maximum);
        }
        self.jitter.apply(self.delay_for(attempt), randomness)
    }
}

impl Default for RetryPolicy {
    /// 50 ms doubling to a 10 s ceiling with a 10 ms floor, equal jitter, five attempts, a
    /// thirty-second total budget, `GET` only, and `Retry-After` honoured up to a minute.
    fn default() -> Self {
        Self {
            max_attempts: NonZeroU32::new(5).unwrap_or(NonZeroU32::MIN),
            base_delay: Duration::from_millis(50),
            min_delay: Duration::from_millis(10),
            max_delay: Duration::from_secs(10),
            deadline: Some(Duration::from_secs(30)),
            jitter: Jitter::Equal,
            scope: RetryScope::RepeatableOnly,
            retry_after: RetryAfterPolicy::default(),
        }
    }
}

/// Assembles a [`RetryPolicy`]; [`RetryPolicyBuilder::build`] checks the bounds.
#[derive(Clone, Copy, Debug)]
pub struct RetryPolicyBuilder {
    max_attempts: u32,
    base_delay: Duration,
    min_delay: Duration,
    max_delay: Duration,
    deadline: Option<Duration>,
    jitter: Jitter,
    scope: RetryScope,
    retry_after: RetryAfterPolicy,
}

impl Default for RetryPolicyBuilder {
    /// Starts from [`RetryPolicy::default`].
    fn default() -> Self {
        let policy = RetryPolicy::default();
        Self {
            max_attempts: policy.max_attempts(),
            base_delay: policy.base_delay,
            min_delay: policy.min_delay,
            max_delay: policy.max_delay,
            deadline: policy.deadline,
            jitter: policy.jitter,
            scope: policy.scope,
            retry_after: policy.retry_after,
        }
    }
}

impl RetryPolicyBuilder {
    /// Sets how many attempts may be made in total, the first included.
    #[must_use]
    pub const fn max_attempts(mut self, attempts: u32) -> Self {
        self.max_attempts = attempts;
        self
    }

    /// Sets the delay the first retry is computed from.
    #[must_use]
    pub const fn base_delay(mut self, delay: Duration) -> Self {
        self.base_delay = delay;
        self
    }

    /// Sets the floor, which is applied after the ceiling.
    #[must_use]
    pub const fn min_delay(mut self, delay: Duration) -> Self {
        self.min_delay = delay;
        self
    }

    /// Sets the ceiling the doubling flattens at.
    #[must_use]
    pub const fn max_delay(mut self, delay: Duration) -> Self {
        self.max_delay = delay;
        self
    }

    /// Sets the total time budget, measured from the first attempt.
    #[must_use]
    pub const fn deadline(mut self, deadline: Duration) -> Self {
        self.deadline = Some(deadline);
        self
    }

    /// Removes the total time budget, leaving the attempt count as the only bound.
    #[must_use]
    pub const fn without_deadline(mut self) -> Self {
        self.deadline = None;
        self
    }

    /// Sets how a computed delay is randomised.
    #[must_use]
    pub const fn jitter(mut self, jitter: Jitter) -> Self {
        self.jitter = jitter;
        self
    }

    /// Sets which methods may be retried.
    #[must_use]
    pub const fn scope(mut self, scope: RetryScope) -> Self {
        self.scope = scope;
        self
    }

    /// Sets what happens to a `Retry-After` header.
    #[must_use]
    pub const fn retry_after(mut self, retry_after: RetryAfterPolicy) -> Self {
        self.retry_after = retry_after;
        self
    }

    /// Validates and assembles the policy.
    ///
    /// # Errors
    ///
    /// Returns the [`RetryPolicyError`] variant for a zero or excessive attempt count, a zero or
    /// excessive delay bound, or a zero deadline.
    pub fn build(self) -> Result<RetryPolicy, RetryPolicyError> {
        let Some(max_attempts) = NonZeroU32::new(self.max_attempts) else {
            return Err(RetryPolicyError::NoAttempts);
        };
        if self.max_attempts > MAX_ATTEMPTS {
            return Err(RetryPolicyError::TooManyAttempts {
                maximum: MAX_ATTEMPTS,
                requested: self.max_attempts,
            });
        }
        let ceiling = Duration::from_secs(MAX_DELAY_BOUND_SECONDS);
        for (which, delay) in [
            ("base", self.base_delay),
            ("minimum", self.min_delay),
            ("maximum", self.max_delay),
        ] {
            if delay.is_zero() {
                return Err(RetryPolicyError::ZeroDelay { which });
            }
            if delay > ceiling {
                return Err(RetryPolicyError::DelayTooLong {
                    which,
                    requested: delay,
                });
            }
        }
        if let Some(deadline) = self.deadline
            && deadline.is_zero()
        {
            return Err(RetryPolicyError::ZeroDeadline);
        }
        if let RetryAfterPolicy::Honor { maximum } = self.retry_after
            && maximum > ceiling
        {
            return Err(RetryPolicyError::DelayTooLong {
                which: "Retry-After",
                requested: maximum,
            });
        }
        Ok(RetryPolicy {
            max_attempts,
            base_delay: self.base_delay,
            min_delay: self.min_delay,
            max_delay: self.max_delay,
            deadline: self.deadline,
            jitter: self.jitter,
            scope: self.scope,
            retry_after: self.retry_after,
        })
    }
}

/// Why a retry policy was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RetryPolicyError {
    /// The attempt count is zero.
    NoAttempts,
    /// The attempt count exceeds [`MAX_ATTEMPTS`].
    TooManyAttempts {
        /// Accepted maximum.
        maximum: u32,
        /// Requested count.
        requested: u32,
    },
    /// A delay bound is zero.
    ZeroDelay {
        /// Which bound.
        which: &'static str,
    },
    /// A delay bound exceeds [`MAX_DELAY_BOUND_SECONDS`].
    DelayTooLong {
        /// Which bound.
        which: &'static str,
        /// Requested value.
        requested: Duration,
    },
    /// The total deadline is zero.
    ZeroDeadline,
}

impl fmt::Display for RetryPolicyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAttempts => formatter.write_str("a retry policy must allow at least one attempt"),
            Self::TooManyAttempts { maximum, requested } => {
                write!(formatter, "{requested} attempts exceeds maximum {maximum}")
            }
            Self::ZeroDelay { which } => write!(formatter, "the {which} delay may not be zero"),
            Self::DelayTooLong { which, requested } => write!(
                formatter,
                "the {which} delay of {requested:?} exceeds maximum {MAX_DELAY_BOUND_SECONDS} s"
            ),
            Self::ZeroDeadline => formatter.write_str("a retry deadline may not be zero"),
        }
    }
}

impl Error for RetryPolicyError {}

/// One retry schedule in progress; its deadline runs from the first attempt.
#[derive(Clone, Copy, Debug)]
pub struct Backoff {
    policy: RetryPolicy,
    attempt: u32,
    started: Instant,
}

/// What a schedule says to do next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetryDecision {
    /// Wait this long, then try again.
    Retry {
        /// How long to wait.
        delay: Duration,
        /// Which attempt is about to be made, zero-based.
        attempt: u32,
    },
    /// Stop, for this reason.
    Stop(StopReason),
}

/// Why a schedule stopped.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[non_exhaustive]
pub enum StopReason {
    /// The outcome is not one this policy retries.
    NotRetryable,
    /// The request's method is outside the policy's [`RetryScope`].
    MethodNotRepeatable,
    /// Every allowed attempt has been made.
    AttemptsExhausted,
    /// The total deadline would elapse before, or during, the next wait.
    DeadlineElapsed,
}

impl Backoff {
    /// Starts a schedule at `now`.
    #[must_use]
    pub const fn new(policy: RetryPolicy, now: Instant) -> Self {
        Self {
            policy,
            attempt: 0,
            started: now,
        }
    }

    /// Returns how many attempts have been made.
    #[must_use]
    pub const fn attempts_made(&self) -> u32 {
        self.attempt.saturating_add(1)
    }

    /// Returns the policy this schedule follows.
    #[must_use]
    pub const fn policy(&self) -> &RetryPolicy {
        &self.policy
    }

    /// Decides what to do after a failed attempt, advancing the schedule on a retry.
    ///
    /// `retryable` comes from [`is_transient_status`] or [`is_transient_error`]. A wait that would
    /// end at or past the deadline stops the schedule instead.
    #[must_use]
    pub fn next(
        &mut self,
        now: Instant,
        method: Method,
        retryable: bool,
        randomness: u32,
        guidance: Option<RetryAfter>,
        wall_clock: std::time::SystemTime,
    ) -> RetryDecision {
        if !retryable {
            return RetryDecision::Stop(StopReason::NotRetryable);
        }
        if !self.policy.scope.admits(method) {
            return RetryDecision::Stop(StopReason::MethodNotRepeatable);
        }
        if self.attempts_made() >= self.policy.max_attempts() {
            return RetryDecision::Stop(StopReason::AttemptsExhausted);
        }

        let delay = self
            .policy
            .delay_with_guidance(self.attempt, randomness, guidance, wall_clock);

        if let Some(deadline) = self.policy.deadline {
            let elapsed = now.saturating_duration_since(self.started);
            if elapsed.saturating_add(delay) >= deadline {
                return RetryDecision::Stop(StopReason::DeadlineElapsed);
            }
        }

        self.attempt = self.attempt.saturating_add(1);
        RetryDecision::Retry {
            delay,
            attempt: self.attempt,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::displays_and_sources;
    use std::error::Error;

    fn doubling_policy() -> Result<RetryPolicy, Box<dyn Error>> {
        Ok(RetryPolicy::builder()
            .base_delay(Duration::from_millis(50))
            .min_delay(Duration::from_millis(10))
            .max_delay(Duration::from_secs(10))
            .jitter(Jitter::None)
            .max_attempts(64)
            .without_deadline()
            .build()?)
    }

    fn millis(policy: &RetryPolicy, count: u32) -> Vec<u64> {
        (0..count)
            .map(|attempt| u64::try_from(policy.delay_for(attempt).as_millis()).unwrap_or(u64::MAX))
            .collect()
    }

    #[test]
    fn the_schedule_doubles_and_flattens() -> Result<(), Box<dyn Error>> {
        let policy = doubling_policy()?;
        assert_eq!(
            millis(&policy, 12),
            [50, 100, 200, 400, 800, 1600, 3200, 6400, 10_000, 10_000, 10_000, 10_000]
        );
        Ok(())
    }

    #[test]
    fn a_floor_that_binds_holds_the_early_delays() -> Result<(), Box<dyn Error>> {
        let policy = RetryPolicy::builder()
            .base_delay(Duration::from_millis(50))
            .min_delay(Duration::from_secs(1))
            .max_delay(Duration::from_secs(10))
            .jitter(Jitter::None)
            .max_attempts(64)
            .build()?;
        assert_eq!(millis(&policy, 8), [1000, 1000, 1000, 1000, 1000, 1600, 3200, 6400]);
        Ok(())
    }

    #[test]
    fn an_equal_floor_and_ceiling_flattens_the_curve() -> Result<(), Box<dyn Error>> {
        let policy = RetryPolicy::builder()
            .base_delay(Duration::from_millis(50))
            .min_delay(Duration::from_millis(500))
            .max_delay(Duration::from_millis(500))
            .jitter(Jitter::None)
            .max_attempts(64)
            .build()?;
        assert_eq!(millis(&policy, 5), [500, 500, 500, 500, 500]);
        Ok(())
    }

    #[test]
    fn a_floor_above_the_ceiling_wins() -> Result<(), Box<dyn Error>> {
        let policy = RetryPolicy::builder()
            .base_delay(Duration::from_millis(50))
            .min_delay(Duration::from_secs(2))
            .max_delay(Duration::from_secs(1))
            .jitter(Jitter::None)
            .max_attempts(8)
            .build()?;
        assert_eq!(millis(&policy, 4), [2000, 2000, 2000, 2000]);
        Ok(())
    }

    #[test]
    fn the_doubling_saturates_rather_than_overflowing() -> Result<(), Box<dyn Error>> {
        let policy = doubling_policy()?;
        for attempt in [31_u32, 32, 63, 64, 1_000, u32::MAX] {
            assert_eq!(policy.delay_for(attempt), Duration::from_secs(10), "{attempt}");
        }
        Ok(())
    }

    #[test]
    fn the_jitter_extremes_are_exact() {
        let delay = Duration::from_millis(800);
        assert_eq!(Jitter::Equal.apply(delay, 0), Duration::from_millis(400));
        assert_eq!(Jitter::Full.apply(delay, u32::MAX), delay);
        assert_eq!(Jitter::default(), Jitter::Equal);
        for jitter in [Jitter::None, Jitter::Equal, Jitter::Full] {
            assert_eq!(jitter.apply(Duration::ZERO, u32::MAX), Duration::ZERO);
        }
    }

    #[test]
    fn jitter_does_not_overflow_on_an_enormous_delay() {
        let jittered = Jitter::Full.apply(Duration::MAX, u32::MAX);
        assert!(jittered <= Duration::MAX);
        assert!(Jitter::Equal.apply(Duration::MAX, u32::MAX) <= Duration::MAX);
    }

    #[test]
    fn the_scope_guards_unsafe_methods() {
        assert!(RetryScope::RepeatableOnly.admits(Method::Get));
        assert!(RetryScope::AnyMethod.admits(Method::Get));
        assert!(!RetryScope::RepeatableOnly.admits(Method::Post));
        assert!(!RetryScope::RepeatableOnly.admits(Method::Put));
        assert!(!RetryScope::RepeatableOnly.admits(Method::Delete));
        assert!(RetryScope::AnyMethod.admits(Method::Post));
        assert_eq!(RetryScope::default(), RetryScope::RepeatableOnly);
    }

    #[test]
    fn only_transient_outcomes_are_retried() -> Result<(), Box<dyn Error>> {
        for code in [408_u16, 429, 502, 503, 504] {
            assert!(is_transient_status(StatusCode::new(code)?), "{code}");
        }
        for code in [200_u16, 201, 301, 400, 401, 403, 404, 409, 500, 501, 505] {
            assert!(!is_transient_status(StatusCode::new(code)?), "{code}");
        }

        assert!(is_transient_error(&TransportError::Timeout { milliseconds: 1 }));
        assert!(is_transient_error(&TransportError::connect("refused")));
        assert!(is_transient_error(&TransportError::invalid_response("truncated")));
        for error in [
            TransportError::from(keri_http::error::HttpError::InvalidUrl { reason: "empty" }),
            TransportError::from(keri_http::error::HttpError::InvalidStatus { status: 99 }),
            TransportError::ResponseBodyTooLarge { limit: 1, actual: 2 },
            TransportError::ScriptExhausted { answered: 1 },
            TransportError::refused("no signer"),
        ] {
            assert!(!is_transient_error(&error), "{error}");
        }
        Ok(())
    }

    #[test]
    fn a_schedule_is_bounded_by_its_attempt_count() -> Result<(), Box<dyn Error>> {
        let policy = RetryPolicy::builder()
            .max_attempts(3)
            .jitter(Jitter::None)
            .without_deadline()
            .build()?;
        let now = Instant::now();
        let mut backoff = Backoff::new(policy, now);
        assert_eq!(backoff.attempts_made(), 1);
        assert_eq!(backoff.policy().max_attempts(), 3);

        for expected in 1..3_u32 {
            let decision = backoff.next(now, Method::Get, true, 0, None, std::time::SystemTime::now());
            assert!(
                matches!(decision, RetryDecision::Retry { attempt, .. } if attempt == expected),
                "{decision:?}",
            );
        }
        assert_eq!(
            backoff.next(now, Method::Get, true, 0, None, std::time::SystemTime::now()),
            RetryDecision::Stop(StopReason::AttemptsExhausted),
        );
        Ok(())
    }

    #[test]
    fn a_schedule_stops_rather_than_sleeping_past_its_deadline() -> Result<(), Box<dyn Error>> {
        let policy = RetryPolicy::builder()
            .max_attempts(100)
            .base_delay(Duration::from_secs(1))
            .min_delay(Duration::from_millis(1))
            .max_delay(Duration::from_secs(10))
            .deadline(Duration::from_secs(3))
            .jitter(Jitter::None)
            .build()?;
        let start = Instant::now();
        let mut backoff = Backoff::new(policy, start);

        let first = backoff.next(start, Method::Get, true, 0, None, std::time::SystemTime::now());
        assert!(matches!(first, RetryDecision::Retry { delay, .. } if delay == Duration::from_secs(1)));

        // At 1 s, a 2 s wait would end exactly on the 3 s deadline.
        let second = backoff.next(
            start + Duration::from_secs(1),
            Method::Get,
            true,
            0,
            None,
            std::time::SystemTime::now(),
        );
        assert_eq!(second, RetryDecision::Stop(StopReason::DeadlineElapsed));
        Ok(())
    }

    #[test]
    fn a_non_retryable_outcome_and_an_unsafe_method_stop_immediately() -> Result<(), Box<dyn Error>> {
        let policy = RetryPolicy::builder().max_attempts(5).build()?;
        let now = Instant::now();
        let wall = std::time::SystemTime::now();

        let mut backoff = Backoff::new(policy, now);
        assert_eq!(
            backoff.next(now, Method::Get, false, 0, None, wall),
            RetryDecision::Stop(StopReason::NotRetryable),
        );

        let mut backoff = Backoff::new(policy, now);
        assert_eq!(
            backoff.next(now, Method::Post, true, 0, None, wall),
            RetryDecision::Stop(StopReason::MethodNotRepeatable),
        );
        let wide = RetryPolicy::builder()
            .max_attempts(5)
            .scope(RetryScope::AnyMethod)
            .build()?;
        let mut backoff = Backoff::new(wide, now);
        assert!(matches!(
            backoff.next(now, Method::Post, true, 0, None, wall),
            RetryDecision::Retry { .. }
        ));
        Ok(())
    }

    #[test]
    fn the_default_policy_is_bounded_and_jittered() {
        let policy = RetryPolicy::default();
        assert_eq!(policy.max_attempts(), 5);
        assert_eq!(policy.base_delay(), Duration::from_millis(50));
        assert_eq!(policy.min_delay(), Duration::from_millis(10));
        assert_eq!(policy.max_delay(), Duration::from_secs(10));
        assert_eq!(policy.deadline(), Some(Duration::from_secs(30)));
        assert_eq!(policy.jitter(), Jitter::Equal);
        assert_eq!(policy.scope(), RetryScope::RepeatableOnly);
        assert_eq!(
            policy.retry_after(),
            RetryAfterPolicy::Honor {
                maximum: Duration::from_mins(1)
            },
        );
    }

    #[test]
    fn errors_carry_readable_text() {
        let cases: [(RetryPolicyError, &[&str]); 3] = [
            (
                RetryPolicyError::TooManyAttempts {
                    maximum: 1_031,
                    requested: 9_999,
                },
                &["1031", "9999"],
            ),
            (RetryPolicyError::ZeroDelay { which: "base" }, &["base"]),
            (
                RetryPolicyError::DelayTooLong {
                    which: "max",
                    requested: Duration::from_secs(9_999),
                },
                &["max", "9999s"],
            ),
        ];
        for (error, fragments) in cases {
            displays_and_sources(&error, fragments, false);
        }
        for (error, expected) in [
            (
                RetryPolicyError::NoAttempts,
                "a retry policy must allow at least one attempt",
            ),
            (RetryPolicyError::ZeroDeadline, "a retry deadline may not be zero"),
        ] {
            assert_eq!(error.to_string(), expected);
            assert!(error.source().is_none());
        }
    }
}
