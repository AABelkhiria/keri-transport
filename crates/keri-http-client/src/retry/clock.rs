//! Time and waiting, behind a trait a test can control.
//!
//! [`Clock::now`] measures deadlines; [`Clock::wall_clock`] only reads the date form of
//! `Retry-After`.

use core::fmt;
use core::future::Future;
use core::pin::Pin;
use core::time::Duration;
use std::sync::Mutex;
use std::time::{Instant, SystemTime};

/// The future one wait produces.
pub type SleepFuture<'clock> = Pin<Box<dyn Future<Output = ()> + Send + 'clock>>;

/// A monotonic time source that can also wait.
///
/// Dropping a [`SleepFuture`] must cancel the wait and do nothing else observable.
pub trait Clock: fmt::Debug + Send + Sync {
    /// Returns a monotonic reading, used to measure a total deadline.
    fn now(&self) -> Instant;

    /// Waits for `duration`.
    fn sleep(&self, duration: Duration) -> SleepFuture<'_>;

    /// Returns the current wall-clock time; the default reads the system clock.
    fn wall_clock(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// A clock whose time only moves when a wait asks it to.
///
/// Every [`TestClock::sleep`] completes at once, advancing the clock and recording the duration.
///
/// ```
/// use core::time::Duration;
/// use keri_http_client::retry::{Clock, TestClock};
///
/// # fn main() {
/// let clock = TestClock::new();
/// let start = clock.now();
///
/// block_on(clock.sleep(Duration::from_millis(50)));
/// block_on(clock.sleep(Duration::from_millis(100)));
///
/// assert_eq!(clock.recorded_sleeps(), [Duration::from_millis(50), Duration::from_millis(100)]);
/// assert_eq!(clock.now().duration_since(start), Duration::from_millis(150));
/// # }
/// # /// Every future this clock returns is ready on its first poll.
/// # fn block_on<F: core::future::Future>(future: F) -> F::Output {
/// #     use core::task::{Context, Poll, Waker};
/// #     let mut future = Box::pin(future);
/// #     let mut context = Context::from_waker(Waker::noop());
/// #     loop {
/// #         if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
/// #             return value;
/// #         }
/// #     }
/// # }
/// ```
#[derive(Debug)]
pub struct TestClock {
    origin: Instant,
    wall_origin: SystemTime,
    state: Mutex<TestClockState>,
}

#[derive(Debug, Default)]
struct TestClockState {
    elapsed: Duration,
    sleeps: Vec<Duration>,
}

impl TestClock {
    /// Creates a clock at zero simulated elapsed time.
    #[must_use]
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
            wall_origin: SystemTime::now(),
            state: Mutex::new(TestClockState::default()),
        }
    }

    /// Creates a clock whose wall-clock reading starts at a chosen instant.
    #[must_use]
    pub fn with_wall_clock(wall_origin: SystemTime) -> Self {
        Self {
            origin: Instant::now(),
            wall_origin,
            state: Mutex::new(TestClockState::default()),
        }
    }

    /// Moves simulated time forward without recording a sleep.
    pub fn advance(&self, duration: Duration) {
        self.with_state(|state| {
            state.elapsed = state.elapsed.saturating_add(duration);
        });
    }

    /// Returns every duration this clock has been asked to sleep for, in order.
    #[must_use]
    pub fn recorded_sleeps(&self) -> Vec<Duration> {
        self.with_state(|state| state.sleeps.clone())
    }

    /// Returns how much simulated time has passed since the clock was created.
    #[must_use]
    pub fn elapsed(&self) -> Duration {
        self.with_state(|state| state.elapsed)
    }

    fn with_state<T>(&self, action: impl FnOnce(&mut TestClockState) -> T) -> T {
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        action(&mut state)
    }
}

impl Default for TestClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for TestClock {
    fn now(&self) -> Instant {
        self.origin.checked_add(self.elapsed()).unwrap_or(self.origin)
    }

    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        self.with_state(|state| {
            state.sleeps.push(duration);
            state.elapsed = state.elapsed.saturating_add(duration);
        });
        Box::pin(core::future::ready(()))
    }

    fn wall_clock(&self) -> SystemTime {
        self.wall_origin.checked_add(self.elapsed()).unwrap_or(self.wall_origin)
    }
}

/// A clock backed by the tokio timer, for production use.
#[derive(Clone, Copy, Debug, Default)]
pub struct TokioClock;

impl Clock for TokioClock {
    /// Reads tokio's clock, so a paused test runtime controls it too.
    fn now(&self) -> Instant {
        tokio::time::Instant::now().into_std()
    }

    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        Box::pin(tokio::time::sleep(duration))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{assert_send_sync, block_on};

    #[test]
    fn a_test_clock_records_and_advances() {
        let clock = TestClock::new();
        let start = clock.now();
        assert_eq!(clock.elapsed(), Duration::ZERO);
        assert_eq!(clock.recorded_sleeps(), [] as [Duration; 0]);

        block_on(clock.sleep(Duration::from_millis(50)));
        block_on(clock.sleep(Duration::from_millis(100)));
        assert_eq!(
            clock.recorded_sleeps(),
            [Duration::from_millis(50), Duration::from_millis(100)]
        );
        assert_eq!(clock.elapsed(), Duration::from_millis(150));
        assert_eq!(clock.now().duration_since(start), Duration::from_millis(150));
    }

    #[test]
    fn advancing_moves_time_without_recording_a_sleep() {
        let clock = TestClock::default();
        clock.advance(Duration::from_secs(30));
        assert_eq!(clock.elapsed(), Duration::from_secs(30));
        assert_eq!(clock.recorded_sleeps(), [] as [Duration; 0]);
        block_on(clock.sleep(Duration::from_secs(1)));
        assert_eq!(clock.elapsed(), Duration::from_secs(31));
        assert_eq!(clock.recorded_sleeps(), [Duration::from_secs(1)]);
    }

    #[test]
    fn a_zero_sleep_is_still_a_sleep() {
        let clock = TestClock::new();
        block_on(clock.sleep(Duration::ZERO));
        assert_eq!(clock.recorded_sleeps(), [Duration::ZERO]);
        assert_eq!(clock.elapsed(), Duration::ZERO);
    }

    #[test]
    fn the_wall_clock_moves_with_simulated_time() {
        let origin = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let clock = TestClock::with_wall_clock(origin);
        assert_eq!(clock.wall_clock(), origin);
        block_on(clock.sleep(Duration::from_mins(1)));
        assert_eq!(clock.wall_clock(), origin + Duration::from_mins(1));
        assert!(TestClock::new().wall_clock() > SystemTime::UNIX_EPOCH);
    }

    #[test]
    fn an_enormous_sleep_saturates_rather_than_overflowing() {
        let clock = TestClock::new();
        block_on(clock.sleep(Duration::MAX));
        block_on(clock.sleep(Duration::MAX));
        assert_eq!(clock.elapsed(), Duration::MAX);
        assert_eq!(clock.now(), clock.now());
    }

    #[test]
    fn a_dropped_sleep_does_nothing_further() {
        let clock = TestClock::new();
        // Recorded when the future is created.
        let pending = clock.sleep(Duration::from_millis(10));
        drop(pending);
        assert_eq!(clock.recorded_sleeps(), [Duration::from_millis(10)]);
    }

    #[test]
    fn the_clock_is_usable_behind_a_trait_object() {
        let clock: std::sync::Arc<dyn Clock> = std::sync::Arc::new(TestClock::new());
        let before = clock.now();
        block_on(clock.sleep(Duration::from_millis(5)));
        assert_eq!(clock.now().duration_since(before), Duration::from_millis(5));
        assert_send_sync::<std::sync::Arc<dyn Clock>>();
    }
}
