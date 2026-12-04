//! Where the randomness in a jittered delay comes from.
//!
//! [`OsJitter`] is for production and [`FixedJitter`] makes a schedule exact in tests.

use core::fmt;

/// Draws the values a jittered delay is randomised with.
pub trait JitterSource: fmt::Debug + Send + Sync {
    /// Returns a value uniformly distributed over the whole `u32` range.
    fn next_u32(&self) -> u32;
}

/// Draws from the operating system's entropy source.
///
/// If the OS refuses, the value is `u32::MAX`, the longest delay in the band.
#[derive(Clone, Copy, Debug, Default)]
pub struct OsJitter;

impl JitterSource for OsJitter {
    fn next_u32(&self) -> u32 {
        let mut bytes = [0_u8; 4];
        match getrandom::fill(&mut bytes) {
            Ok(()) => u32::from_le_bytes(bytes),
            Err(_) => u32::MAX,
        }
    }
}

/// Returns the same value every time: `0` gives the shortest delay in a band, `u32::MAX` the longest.
///
/// ```
/// use core::time::Duration;
/// use keri_http_client::retry::{FixedJitter, Jitter, JitterSource};
///
/// let shortest = FixedJitter::new(0);
/// let longest = FixedJitter::new(u32::MAX);
/// let delay = Duration::from_millis(800);
///
/// assert_eq!(Jitter::Equal.apply(delay, shortest.next_u32()), Duration::from_millis(400));
/// assert_eq!(Jitter::Equal.apply(delay, longest.next_u32()), delay);
/// ```
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct FixedJitter {
    value: u32,
}

impl FixedJitter {
    /// Creates a source that always returns `value`.
    #[must_use]
    pub const fn new(value: u32) -> Self {
        Self { value }
    }
}

impl JitterSource for FixedJitter {
    fn next_u32(&self) -> u32 {
        self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::assert_send_sync;
    use std::collections::HashSet;
    use std::sync::Arc;

    #[test]
    fn a_fixed_source_is_fixed() {
        for value in [0_u32, 1, u32::MAX / 2, u32::MAX] {
            let source = FixedJitter::new(value);
            assert_eq!(source.next_u32(), value);
            assert_eq!(source.next_u32(), value);
        }
        assert_eq!(FixedJitter::default().next_u32(), 0);
    }

    #[test]
    fn the_os_source_varies() {
        // Catches a stuck source; not a statistical test.
        let source = OsJitter;
        let drawn: HashSet<u32> = (0..64).map(|_| source.next_u32()).collect();
        assert!(drawn.len() > 32, "only {} distinct values in 64 draws", drawn.len());
    }

    #[test]
    fn sources_are_usable_behind_a_trait_object() {
        let sources: [Arc<dyn JitterSource>; 2] = [Arc::new(OsJitter), Arc::new(FixedJitter::new(7))];
        for source in &sources {
            let _ = source.next_u32();
            assert_ne!(format!("{source:?}"), "");
        }
        assert_send_sync::<[Arc<dyn JitterSource>; 2]>();
        assert_eq!(sources.get(1).map(|source| source.next_u32()), Some(7));
    }
}
