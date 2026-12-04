//! A point in time, written as keripy writes its timestamps.

use core::fmt;
use core::time::Duration;
use std::error::Error;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

const MICROS_PER_SECOND: u64 = 1_000_000;
const SECONDS_PER_DAY: u64 = 86_400;
/// The last moment of year 9999, the last one the text form can hold.
const MAX_MICROS: u64 = 253_402_300_800 * MICROS_PER_SECOND - 1;

/// Microseconds since the Unix epoch, in UTC, up to year 9999.
///
/// Its text form is `2021-01-01T00:00:00.000000+00:00`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Moment(u64);

impl Moment {
    /// The moment `micros` microseconds after the Unix epoch, capped at the end of year 9999.
    #[must_use]
    pub const fn from_unix_micros(micros: u64) -> Self {
        Self(if micros > MAX_MICROS { MAX_MICROS } else { micros })
    }

    /// The system clock's current time; the epoch if the clock is set before it.
    #[must_use]
    pub fn now() -> Self {
        let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        Self::from_unix_micros(u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX))
    }

    /// Microseconds since the Unix epoch.
    #[must_use]
    pub const fn unix_micros(self) -> u64 {
        self.0
    }

    /// The time elapsed since `earlier`, zero if `earlier` is later.
    #[must_use]
    pub const fn since(self, earlier: Self) -> Duration {
        Duration::from_micros(self.0.saturating_sub(earlier.0))
    }

    /// Reads an ISO 8601 date and time with a `Z` or `±HH:MM` offset and up to six fraction
    /// digits.
    ///
    /// # Errors
    ///
    /// [`MomentError`] for any other text, or a time before the epoch or after year 9999.
    pub fn parse(text: &str) -> Result<Self, MomentError> {
        parse(text).ok_or(MomentError)
    }
}

impl fmt::Display for Moment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let seconds = self.0 / MICROS_PER_SECOND;
        let (year, month, day) = civil(seconds / SECONDS_PER_DAY);
        let of_day = seconds % SECONDS_PER_DAY;
        write!(
            formatter,
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:06}+00:00",
            of_day / 3600,
            of_day % 3600 / 60,
            of_day % 60,
            self.0 % MICROS_PER_SECOND
        )
    }
}

impl Serialize for Moment {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Moment {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// Text that is not a date and time [`Moment::parse`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MomentError;

impl fmt::Display for MomentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("not an ISO 8601 date and time with an offset")
    }
}

impl Error for MomentError {}

/// The year, month and day of the day `days` after the epoch.
const fn civil(days: u64) -> (u64, u64, u64) {
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted % 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

/// The days from the epoch to a date, for a year from 1970.
const fn days_before(year: u64, month: u64, day: u64) -> u64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year / 400;
    let year_of_era = year % 400;
    let shifted_month = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

const fn days_in(year: u64, month: u64) -> u64 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => 29,
        2 => 28,
        _ => 31,
    }
}

/// Reads exactly `digits` ASCII digits from the front of `text`.
fn number<'text>(text: &mut &'text [u8], digits: usize) -> Option<u64> {
    let (head, tail): (&'text [u8], &'text [u8]) = text.split_at_checked(digits)?;
    let mut value = 0_u64;
    for byte in head {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value * 10 + u64::from(byte - b'0');
    }
    *text = tail;
    Some(value)
}

/// Consumes `byte` from the front of `text`.
fn literal(text: &mut &[u8], byte: u8) -> Option<()> {
    let (first, tail) = text.split_first()?;
    (*first == byte).then(|| *text = tail)
}

fn parse(text: &str) -> Option<Moment> {
    let mut rest = text.as_bytes();
    let year = number(&mut rest, 4)?;
    literal(&mut rest, b'-')?;
    let month = number(&mut rest, 2)?;
    literal(&mut rest, b'-')?;
    let day = number(&mut rest, 2)?;
    literal(&mut rest, b'T')?;
    let hour = number(&mut rest, 2)?;
    literal(&mut rest, b':')?;
    let minute = number(&mut rest, 2)?;
    literal(&mut rest, b':')?;
    let second = number(&mut rest, 2)?;
    let mut micros = 0;
    if literal(&mut rest, b'.').is_some() {
        let digits = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
        if digits == 0 || digits > 6 {
            return None;
        }
        micros = number(&mut rest, digits)? * 10_u64.pow(u32::try_from(6 - digits).ok()?);
    }
    let (sign, tail) = rest.split_first()?;
    rest = tail;
    let offset_seconds = match sign {
        b'Z' => 0,
        b'+' | b'-' => {
            let hours = number(&mut rest, 2)?;
            literal(&mut rest, b':')?;
            let minutes = number(&mut rest, 2)?;
            if hours > 23 || minutes > 59 {
                return None;
            }
            hours * 3600 + minutes * 60
        }
        _ => return None,
    };
    let valid = rest.is_empty()
        && year >= 1970
        && (1..=12).contains(&month)
        && (1..=days_in(year, month)).contains(&day)
        && hour < 24
        && minute < 60
        && second < 60;
    if !valid {
        return None;
    }
    let local = days_before(year, month, day) * SECONDS_PER_DAY + hour * 3600 + minute * 60 + second;
    let seconds = if *sign == b'-' {
        local.checked_add(offset_seconds)?
    } else {
        local.checked_sub(offset_seconds)?
    };
    let total = seconds.checked_mul(MICROS_PER_SECOND)?.checked_add(micros)?;
    (total <= MAX_MICROS).then_some(Moment(total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_is_written_as_keripy_writes_it() {
        assert_eq!(Moment::default().to_string(), "1970-01-01T00:00:00.000000+00:00");
        let moment = Moment::from_unix_micros(1_609_459_200_000_001);
        assert_eq!(moment.to_string(), "2021-01-01T00:00:00.000001+00:00");
        assert_eq!(Moment::parse(&moment.to_string()), Ok(moment));
        assert_eq!(
            Moment::from_unix_micros(u64::MAX).to_string(),
            "9999-12-31T23:59:59.999999+00:00"
        );
    }

    #[test]
    fn offsets_and_short_fractions_are_read() {
        let noon = Moment::parse("2024-02-29T12:00:00Z");
        assert_eq!(noon, Moment::parse("2024-02-29T14:00:00.0+02:00"));
        assert_eq!(noon, Moment::parse("2024-02-29T06:30:00.000000-05:30"));
        assert_eq!(
            Moment::parse("2024-02-29T12:00:00.5Z").map(|half| noon.map(|noon| half.since(noon))),
            Ok(Ok(Duration::from_millis(500)))
        );
    }

    #[test]
    fn other_text_is_refused() {
        for text in [
            "",
            "2021-01-01",
            "2021-01-01T00:00:00",
            "2021-02-29T00:00:00Z",
            "2021-13-01T00:00:00Z",
            "2021-01-01T24:00:00Z",
            "2021-01-01T00:00:00.Z",
            "2021-01-01T00:00:00.0000000Z",
            "2021-01-01T00:00:00+0000",
            "1969-12-31T23:59:59Z",
            "1970-01-01T00:00:00+01:00",
            "2021-01-01T00:00:00Z ",
            "2021-01-01t00:00:00Z",
        ] {
            assert_eq!(Moment::parse(text), Err(MomentError), "{text}");
        }
    }

    #[test]
    fn since_never_goes_negative() {
        let earlier = Moment::from_unix_micros(5);
        let later = Moment::from_unix_micros(7);
        assert_eq!(later.since(earlier), Duration::from_micros(2));
        assert_eq!(earlier.since(later), Duration::ZERO);
    }
}
