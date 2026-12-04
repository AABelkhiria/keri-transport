//! Retrying a request with bounded, jittered exponential backoff.
//!
//! [`RetryingTransport`] repeats a transient outcome under a [`RetryPolicy`], honouring
//! `Retry-After` up to a ceiling. Only `GET` is retried unless the [`RetryScope`] is widened.
//!
//! A layer that stamps or signs requests must sit beneath the retry layer, so each attempt is
//! stamped anew.
//!
//! ```
//! use core::time::Duration;
//! use std::sync::Arc;
//! use keri_http_client::ScriptedTransport;
//! use keri_http_client::retry::{Clock, FixedJitter, Jitter, RetryPolicy, RetryingTransport, TestClock};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let policy = RetryPolicy::builder()
//!     .max_attempts(4)
//!     .base_delay(Duration::from_millis(50))
//!     .jitter(Jitter::None)
//!     .build()?;
//!
//! let clock = Arc::new(TestClock::new());
//! let transport = RetryingTransport::new(Arc::new(ScriptedTransport::new()), Arc::clone(&clock) as Arc<dyn Clock>)
//!     .with_policy(policy)
//!     .with_jitter_source(Arc::new(FixedJitter::new(0)));
//!
//! assert_eq!(transport.policy().max_attempts(), 4);
//! assert!(clock.recorded_sleeps().is_empty());
//! # Ok(())
//! # }
//! ```

pub mod backoff;
pub mod clock;
pub mod jitter_source;
pub mod retry_after;

use core::fmt;
use core::time::Duration;
use std::sync::Arc;

pub use backoff::{
    Backoff, Jitter, MAX_ATTEMPTS, MAX_DELAY_BOUND_SECONDS, RetryAfterPolicy, RetryDecision, RetryPolicy,
    RetryPolicyBuilder, RetryPolicyError, RetryScope, StopReason, is_transient_error, is_transient_status,
};
pub use clock::{Clock, SleepFuture, TestClock, TokioClock};
pub use jitter_source::{FixedJitter, JitterSource, OsJitter};
pub use retry_after::{MAX_DELAY_SECONDS, MAX_RETRY_AFTER_BYTES, RetryAfter, RetryAfterError};

use keri_http::message::{Request, Response, StatusCode};

use crate::origin::RequestOrigin;
use crate::transport::{StreamFuture, Transport, TransportFuture};

/// The header a server names its own timing in.
const RETRY_AFTER_HEADER: &str = "retry-after";

/// One retry about to happen. It carries no query, headers or body, so an observer cannot leak them.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct RetryEvent {
    /// Which call is being retried.
    pub origin: RequestOrigin,
    /// Which attempt is about to be made; the first retry is attempt 1.
    pub attempt: u32,
    /// How long the transport waits first.
    pub delay: Duration,
    /// The status that prompted the retry, when a response arrived.
    pub status: Option<StatusCode>,
    /// Whether the delay came from a `Retry-After` header.
    pub from_server_guidance: bool,
}

/// One retry sequence that ended without a usable outcome.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct GiveUpEvent {
    /// Which call was abandoned.
    pub origin: RequestOrigin,
    /// How many attempts were made in total.
    pub attempts: u32,
    /// Why no further attempt was made.
    pub reason: StopReason,
    /// The status of the last response, when one arrived.
    pub status: Option<StatusCode>,
}

/// Watches what a [`RetryingTransport`] does. Both methods default to doing nothing.
pub trait RetryObserver: fmt::Debug + Send + Sync {
    /// Called before each wait.
    fn on_retry(&self, event: &RetryEvent) {
        let _ = event;
    }

    /// Called when a sequence stops on a transient outcome.
    fn on_give_up(&self, event: &GiveUpEvent) {
        let _ = event;
    }
}

/// An observer that does nothing. The default.
#[derive(Clone, Copy, Debug, Default)]
pub struct IgnoreRetries;

impl RetryObserver for IgnoreRetries {}

/// A [`Transport`] that retries the transport beneath it under a [`RetryPolicy`].
///
/// The last outcome is returned as it came, so a final `503` is a response, not an error. Streams
/// are never retried. Dropping the future cancels the sequence, even mid-wait.
#[derive(Clone, Debug)]
pub struct RetryingTransport {
    inner: Arc<dyn Transport>,
    policy: RetryPolicy,
    clock: Arc<dyn Clock>,
    jitter: Arc<dyn JitterSource>,
    observer: Arc<dyn RetryObserver>,
}

impl RetryingTransport {
    /// Wraps a transport with the default policy; pass [`TokioClock`], or [`TestClock`] in tests.
    #[must_use]
    pub fn new(inner: Arc<dyn Transport>, clock: Arc<dyn Clock>) -> Self {
        Self {
            inner,
            policy: RetryPolicy::default(),
            clock,
            jitter: Arc::new(OsJitter),
            observer: Arc::new(IgnoreRetries),
        }
    }

    /// Sets the policy.
    #[must_use]
    pub fn with_policy(mut self, policy: RetryPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Sets where jitter draws its randomness from.
    #[must_use]
    pub fn with_jitter_source(mut self, jitter: Arc<dyn JitterSource>) -> Self {
        self.jitter = jitter;
        self
    }

    /// Sets the observer told about each retry.
    #[must_use]
    pub fn with_observer(mut self, observer: Arc<dyn RetryObserver>) -> Self {
        self.observer = observer;
        self
    }

    /// Returns the policy in force.
    #[must_use]
    pub const fn policy(&self) -> &RetryPolicy {
        &self.policy
    }
}

/// Reads `Retry-After` when the policy honours it; a malformed value is ignored.
fn guidance_of(policy: &RetryPolicy, response: &Response) -> Option<RetryAfter> {
    if matches!(policy.retry_after(), RetryAfterPolicy::Ignore) {
        return None;
    }
    RetryAfter::parse(response.headers().get(RETRY_AFTER_HEADER)?).ok()
}

impl Transport for RetryingTransport {
    fn execute(&self, request: Request) -> TransportFuture<'_> {
        Box::pin(async move {
            let origin = RequestOrigin::of(&request);
            let method = request.method();
            let mut backoff = Backoff::new(self.policy, self.clock.now());

            loop {
                let outcome = self.inner.execute(request.clone()).await;

                let (retryable, status, guidance) = match &outcome {
                    Ok(response) => (
                        is_transient_status(response.status()),
                        Some(response.status()),
                        guidance_of(&self.policy, response),
                    ),
                    Err(error) => (is_transient_error(error), None, None),
                };
                if !retryable {
                    return outcome;
                }

                let from_server_guidance = guidance.is_some();
                let decision = backoff.next(
                    self.clock.now(),
                    method,
                    true,
                    self.jitter.next_u32(),
                    guidance,
                    self.clock.wall_clock(),
                );

                match decision {
                    RetryDecision::Retry { delay, attempt } => {
                        self.observer.on_retry(&RetryEvent {
                            origin: origin.clone(),
                            attempt,
                            delay,
                            status,
                            from_server_guidance,
                        });
                        self.clock.sleep(delay).await;
                    }
                    RetryDecision::Stop(reason) => {
                        self.observer.on_give_up(&GiveUpEvent {
                            origin,
                            attempts: backoff.attempts_made(),
                            reason,
                            status,
                        });
                        return outcome;
                    }
                }
            }
        })
    }

    /// Opens the stream once, without retrying.
    fn open(&self, request: Request) -> StreamFuture<'_> {
        self.inner.open(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::TransportError;
    use crate::scripted::{ScriptedStream, ScriptedTransport};
    use crate::test_support::{assert_send_sync, block_on};
    use keri_http::header::{HeaderName, HeaderValue, Headers};
    use keri_http::message::Method;
    use keri_http::url::RequestUrl;
    use std::error::Error;
    use std::sync::Mutex;

    #[derive(Debug, Default)]
    struct Recorder {
        retries: Mutex<Vec<RetryEvent>>,
        give_ups: Mutex<Vec<GiveUpEvent>>,
    }

    impl Recorder {
        fn retries(&self) -> Vec<RetryEvent> {
            self.retries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }

        fn give_ups(&self) -> Vec<GiveUpEvent> {
            self.give_ups
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }
    }

    impl RetryObserver for Recorder {
        fn on_retry(&self, event: &RetryEvent) {
            self.retries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(event.clone());
        }

        fn on_give_up(&self, event: &GiveUpEvent) {
            self.give_ups
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(event.clone());
        }
    }

    fn request(method: Method) -> Result<Request, Box<dyn Error>> {
        Ok(Request::builder(method, RequestUrl::new("https://witness.example/log?pre=secret")?).build()?)
    }

    fn response(status: u16, retry_after: Option<&str>) -> Result<Response, Box<dyn Error>> {
        let mut headers = Headers::new();
        if let Some(value) = retry_after {
            headers.insert(HeaderName::new("Retry-After")?, HeaderValue::new(value)?)?;
        }
        Ok(Response::new(StatusCode::new(status)?, headers, Vec::new())?)
    }

    fn fixed_policy(attempts: u32) -> Result<RetryPolicy, Box<dyn Error>> {
        Ok(RetryPolicy::builder()
            .max_attempts(attempts)
            .base_delay(Duration::from_millis(50))
            .min_delay(Duration::from_millis(10))
            .max_delay(Duration::from_secs(10))
            .jitter(Jitter::None)
            .without_deadline()
            .build()?)
    }

    fn retrying(
        scripted: &Arc<ScriptedTransport>,
        clock: &Arc<TestClock>,
        attempts: u32,
    ) -> Result<RetryingTransport, Box<dyn Error>> {
        Ok(RetryingTransport::new(
            Arc::clone(scripted) as Arc<dyn Transport>,
            Arc::clone(clock) as Arc<dyn Clock>,
        )
        .with_policy(fixed_policy(attempts)?))
    }

    #[test]
    fn a_success_is_returned_without_retrying() -> Result<(), Box<dyn Error>> {
        let clock = Arc::new(TestClock::new());
        let scripted = Arc::new(ScriptedTransport::new().respond(response(200, None)?));
        let answer = block_on(retrying(&scripted, &clock, 5)?.execute(request(Method::Get)?));
        assert_eq!(answer.map(|response| response.status().as_u16()).ok(), Some(200));
        assert_eq!(scripted.answered(), 1);
        assert_eq!(clock.recorded_sleeps(), [] as [Duration; 0]);
        Ok(())
    }

    #[test]
    fn a_transient_status_is_retried_on_schedule() -> Result<(), Box<dyn Error>> {
        let clock = Arc::new(TestClock::new());
        let observer = Arc::new(Recorder::default());
        let scripted = Arc::new(
            ScriptedTransport::new()
                .respond(response(503, None)?)
                .respond(response(503, None)?)
                .respond(response(200, None)?),
        );
        let transport = retrying(&scripted, &clock, 5)?.with_observer(Arc::clone(&observer) as Arc<dyn RetryObserver>);

        let answer = block_on(transport.execute(request(Method::Get)?));
        assert_eq!(answer.map(|response| response.status().as_u16()).ok(), Some(200));
        assert_eq!(scripted.answered(), 3);
        assert_eq!(
            clock.recorded_sleeps(),
            [Duration::from_millis(50), Duration::from_millis(100)]
        );

        let retries = observer.retries();
        assert_eq!(retries.len(), 2);
        assert_eq!(retries.first().map(|event| event.attempt), Some(1));
        assert_eq!(
            retries.first().and_then(|event| event.status).map(StatusCode::as_u16),
            Some(503),
        );
        assert_eq!(retries.first().map(|event| event.origin.path()), Some("/log"));
        assert_eq!(observer.give_ups(), [] as [GiveUpEvent; 0]);
        Ok(())
    }

    #[test]
    fn a_permanent_status_is_returned_untouched() -> Result<(), Box<dyn Error>> {
        let clock = Arc::new(TestClock::new());
        for status in [400_u16, 404, 500, 501] {
            let scripted = Arc::new(ScriptedTransport::new().respond(response(status, None)?));
            let answer = block_on(retrying(&scripted, &clock, 5)?.execute(request(Method::Get)?));
            assert_eq!(
                answer.map(|response| response.status().as_u16()).ok(),
                Some(status),
                "{status}"
            );
            assert_eq!(scripted.answered(), 1, "{status}");
        }
        assert_eq!(clock.recorded_sleeps(), [] as [Duration; 0]);
        Ok(())
    }

    #[test]
    fn a_widened_scope_retries_a_post() -> Result<(), Box<dyn Error>> {
        let scripted = Arc::new(
            ScriptedTransport::new()
                .respond(response(503, None)?)
                .respond(response(200, None)?),
        );
        let widened = RetryingTransport::new(Arc::clone(&scripted) as Arc<dyn Transport>, Arc::new(TestClock::new()))
            .with_policy(
                RetryPolicy::builder()
                    .max_attempts(5)
                    .jitter(Jitter::None)
                    .scope(RetryScope::AnyMethod)
                    .build()?,
            );
        let answer = block_on(widened.execute(request(Method::Post)?));
        assert_eq!(answer.map(|response| response.status().as_u16()).ok(), Some(200));
        assert_eq!(scripted.answered(), 2);
        Ok(())
    }

    #[test]
    fn server_guidance_overrides_the_computed_delay() -> Result<(), Box<dyn Error>> {
        let clock = Arc::new(TestClock::new());
        let observer = Arc::new(Recorder::default());
        let scripted = Arc::new(
            ScriptedTransport::new()
                .respond(response(429, Some("5"))?)
                .respond(response(200, None)?),
        );
        let transport = retrying(&scripted, &clock, 5)?.with_observer(Arc::clone(&observer) as Arc<dyn RetryObserver>);

        let _ = block_on(transport.execute(request(Method::Get)?));
        assert_eq!(clock.recorded_sleeps(), [Duration::from_secs(5)]);
        assert_eq!(
            observer.retries().first().map(|event| event.from_server_guidance),
            Some(true)
        );
        Ok(())
    }

    #[test]
    fn ignored_guidance_leaves_the_computed_delay() -> Result<(), Box<dyn Error>> {
        let clock = Arc::new(TestClock::new());
        let scripted = Arc::new(
            ScriptedTransport::new()
                .respond(response(429, Some("5"))?)
                .respond(response(200, None)?),
        );
        let transport = RetryingTransport::new(
            Arc::clone(&scripted) as Arc<dyn Transport>,
            Arc::clone(&clock) as Arc<dyn Clock>,
        )
        .with_policy(
            RetryPolicy::builder()
                .base_delay(Duration::from_millis(50))
                .jitter(Jitter::None)
                .retry_after(RetryAfterPolicy::Ignore)
                .build()?,
        );
        let _ = block_on(transport.execute(request(Method::Get)?));
        assert_eq!(clock.recorded_sleeps(), [Duration::from_millis(50)]);
        Ok(())
    }

    #[test]
    fn a_malformed_retry_after_falls_back_to_the_computed_delay() -> Result<(), Box<dyn Error>> {
        let clock = Arc::new(TestClock::new());
        let scripted = Arc::new(
            ScriptedTransport::new()
                .respond(response(503, Some("soon please"))?)
                .respond(response(200, None)?),
        );
        let _ = block_on(retrying(&scripted, &clock, 5)?.execute(request(Method::Get)?));
        assert_eq!(clock.recorded_sleeps(), [Duration::from_millis(50)]);
        Ok(())
    }

    #[test]
    fn attempts_are_bounded_and_the_last_outcome_is_returned() -> Result<(), Box<dyn Error>> {
        let clock = Arc::new(TestClock::new());
        let observer = Arc::new(Recorder::default());
        let scripted = ScriptedTransport::new();
        for _ in 0..8 {
            scripted.push_response(response(503, None)?);
        }
        let scripted = Arc::new(scripted);
        let transport = retrying(&scripted, &clock, 3)?.with_observer(Arc::clone(&observer) as Arc<dyn RetryObserver>);

        let answer = block_on(transport.execute(request(Method::Get)?));
        assert_eq!(answer.map(|response| response.status().as_u16()).ok(), Some(503));
        assert_eq!(scripted.answered(), 3);
        assert_eq!(
            clock.recorded_sleeps(),
            [Duration::from_millis(50), Duration::from_millis(100)]
        );
        assert_eq!(
            observer.give_ups().first().map(|event| (event.attempts, event.reason)),
            Some((3, StopReason::AttemptsExhausted)),
        );
        Ok(())
    }

    #[test]
    fn a_deadline_stops_the_sequence_before_it_sleeps_past_it() -> Result<(), Box<dyn Error>> {
        let clock = Arc::new(TestClock::new());
        let observer = Arc::new(Recorder::default());
        let scripted = ScriptedTransport::new();
        for _ in 0..20 {
            scripted.push_response(response(503, None)?);
        }
        let transport = RetryingTransport::new(Arc::new(scripted), Arc::clone(&clock) as Arc<dyn Clock>)
            .with_policy(
                RetryPolicy::builder()
                    .max_attempts(100)
                    .base_delay(Duration::from_millis(50))
                    .min_delay(Duration::from_millis(10))
                    .max_delay(Duration::from_secs(10))
                    .deadline(Duration::from_secs(1))
                    .jitter(Jitter::None)
                    .build()?,
            )
            .with_observer(Arc::clone(&observer) as Arc<dyn RetryObserver>);

        let _ = block_on(transport.execute(request(Method::Get)?));
        // 50 + 100 + 200 + 400 = 750; the next wait of 800 ms would pass one second.
        assert_eq!(
            clock.recorded_sleeps(),
            [
                Duration::from_millis(50),
                Duration::from_millis(100),
                Duration::from_millis(200),
                Duration::from_millis(400),
            ],
        );
        assert!(clock.elapsed() < Duration::from_secs(1));
        assert_eq!(
            observer.give_ups().first().map(|event| event.reason),
            Some(StopReason::DeadlineElapsed)
        );
        Ok(())
    }

    #[test]
    fn a_transient_failure_is_retried_and_a_permanent_one_is_not() -> Result<(), Box<dyn Error>> {
        let clock = Arc::new(TestClock::new());
        let scripted = Arc::new(
            ScriptedTransport::new()
                .fail(TransportError::connect("connection refused"))
                .fail(TransportError::Timeout { milliseconds: 30_000 })
                .respond(response(200, None)?),
        );
        let answer = block_on(retrying(&scripted, &clock, 5)?.execute(request(Method::Get)?));
        assert_eq!(answer.map(|response| response.status().as_u16()).ok(), Some(200));
        assert_eq!(
            clock.recorded_sleeps(),
            [Duration::from_millis(50), Duration::from_millis(100)]
        );

        for permanent in [
            TransportError::ResponseBodyTooLarge { limit: 1, actual: 2 },
            TransportError::refused("unsigned"),
        ] {
            let scripted = Arc::new(ScriptedTransport::new().fail(permanent).respond(response(200, None)?));
            assert!(block_on(retrying(&scripted, &clock, 5)?.execute(request(Method::Get)?)).is_err());
            assert_eq!(scripted.answered(), 1);
        }
        Ok(())
    }

    #[test]
    fn dropping_the_future_stops_the_sequence() -> Result<(), Box<dyn Error>> {
        let scripted = Arc::new(
            ScriptedTransport::new()
                .respond(response(503, None)?)
                .respond(response(200, None)?),
        );
        let transport = retrying(&scripted, &Arc::new(TestClock::new()), 5)?;
        drop(transport.execute(request(Method::Get)?));
        assert_eq!(scripted.answered(), 0);
        Ok(())
    }

    #[test]
    fn dropping_the_future_during_a_wait_stops_the_sequence() -> Result<(), Box<dyn Error>> {
        use core::task::{Context, Poll, Waker};

        /// A clock whose waits never finish.
        #[derive(Debug)]
        struct Stalled(TestClock);

        impl Clock for Stalled {
            fn now(&self) -> std::time::Instant {
                self.0.now()
            }

            fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
                drop(self.0.sleep(duration));
                Box::pin(core::future::pending())
            }
        }

        let scripted = Arc::new(
            ScriptedTransport::new()
                .respond(response(503, None)?)
                .respond(response(200, None)?),
        );
        let clock = Arc::new(Stalled(TestClock::new()));
        let transport = RetryingTransport::new(
            Arc::clone(&scripted) as Arc<dyn Transport>,
            Arc::clone(&clock) as Arc<dyn Clock>,
        )
        .with_policy(fixed_policy(5)?);

        let mut pending = transport.execute(request(Method::Get)?);
        let mut context = Context::from_waker(Waker::noop());
        assert!(matches!(pending.as_mut().poll(&mut context), Poll::Pending));
        assert_eq!(clock.0.recorded_sleeps(), [Duration::from_millis(50)]);
        drop(pending);
        assert_eq!(scripted.answered(), 1);
        assert_eq!(scripted.remaining(), 1);
        Ok(())
    }

    #[test]
    fn a_stream_is_opened_once_and_never_retried() -> Result<(), Box<dyn Error>> {
        let scripted = Arc::new(
            ScriptedTransport::new()
                .fail(TransportError::connect("refused"))
                .stream(ScriptedStream::new(StatusCode::new(200)?, Headers::new()).chunk(b"data: x\n\n".to_vec())),
        );
        let clock = Arc::new(TestClock::new());
        let transport = retrying(&scripted, &clock, 5)?;

        assert!(matches!(
            block_on(transport.open(request(Method::Get)?)),
            Err(TransportError::Connect { .. })
        ));
        assert_eq!(scripted.answered(), 1);
        assert_eq!(clock.recorded_sleeps(), [] as [Duration; 0]);

        let mut stream = block_on(transport.open(request(Method::Get)?))?;
        assert_eq!(block_on(stream.next_chunk())?, Some(b"data: x\n\n".to_vec()));
        Ok(())
    }

    #[test]
    fn the_transport_is_usable_behind_a_trait_object() -> Result<(), Box<dyn Error>> {
        let transport: Arc<dyn Transport> = Arc::new(RetryingTransport::new(
            Arc::new(ScriptedTransport::new().respond(response(200, None)?)),
            Arc::new(TestClock::new()),
        ));
        assert!(block_on(transport.execute(request(Method::Get)?)).is_ok());
        assert_ne!(format!("{transport:?}"), "");
        assert_send_sync::<Arc<dyn Transport>>();
        Ok(())
    }

    #[test]
    fn the_default_observer_and_policy_are_usable() -> Result<(), Box<dyn Error>> {
        let transport = RetryingTransport::new(Arc::new(ScriptedTransport::new()), Arc::new(TestClock::new()));
        assert_eq!(transport.policy().max_attempts(), 5);
        let origin = RequestOrigin::of(&request(Method::Get)?);
        IgnoreRetries.on_retry(&RetryEvent {
            origin: origin.clone(),
            attempt: 1,
            delay: Duration::ZERO,
            status: None,
            from_server_guidance: false,
        });
        IgnoreRetries.on_give_up(&GiveUpEvent {
            origin,
            attempts: 1,
            reason: StopReason::NotRetryable,
            status: None,
        });
        Ok(())
    }
}
