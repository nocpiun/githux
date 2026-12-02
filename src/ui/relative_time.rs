//! Relative display time with no I/O or formatter dependency.
//!
//! Parses the RFC3339 calendar/clock/offset representation (including fractional
//! seconds), rather than comparing timestamp strings. Invalid/missing values do
//! not become successful times. Leap-second spellings are left unavailable.
//!
//! Every relative-time surface uses the boundaries below. Days are not stretched
//! into hundreds: 30 days start a month, 365 days start a year, and the twelfth
//! month is capped at eleven so neither "0 months" nor "12 months" can appear.
use std::time::{SystemTime, UNIX_EPOCH};

const MINUTE: u128 = 60;
const HOUR: u128 = 60 * MINUTE;
const DAY: u128 = 24 * HOUR;
const MONTH: u128 = 30 * DAY;
const YEAR: u128 = 365 * DAY;

pub(crate) fn relative(value: Option<&str>, now: SystemTime) -> String {
    format_relative(value, now, true)
}

/// Inbox copy uses elapsed days; Home retains its accepted Yesterday wording.
/// The product binary does not mount the standalone Notifications view yet
/// (Shell integration is a separate task), so only that developer/example
/// assembly calls this today.
#[allow(dead_code)]
pub(crate) fn relative_days(value: Option<&str>, now: SystemTime) -> String {
    format_relative(value, now, false)
}

/// Compact provenance copy ("synced N ago") for cache labels. The accepted
/// near-time wording stays short; the coarse range shares [`age`], so its
/// month/year boundaries and singular/plural rules cannot drift from [`relative`].
pub(crate) fn compact(seconds: u128) -> String {
    match seconds {
        0..MINUTE => "just now".to_string(),
        MINUTE..HOUR => format!("{} min ago", seconds / MINUTE),
        HOUR..DAY => format!("{} h ago", seconds / HOUR),
        DAY..MONTH => format!("{} d ago", seconds / DAY),
        _ => {
            let (value, unit) = age(seconds);
            quantity(value, unit)
        }
    }
}

pub(crate) fn snapshot_time(stamp_ms: i64, now: SystemTime) -> Option<String> {
    let stamp = chrono::DateTime::from_timestamp_millis(stamp_ms)?;
    let elapsed = now.duration_since(SystemTime::from(stamp)).ok()?;
    Some(elapsed_label(elapsed.as_secs().into(), true))
}

fn format_relative(value: Option<&str>, now: SystemTime, yesterday: bool) -> String {
    let Some(timestamp) = value.and_then(parse) else {
        return "Time unavailable".to_string();
    };
    let now = match now.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_nanos() as i128,
        Err(error) => -(error.duration().as_nanos() as i128),
    };
    if timestamp > now {
        return "In the future".to_string();
    }
    elapsed_label(((now - timestamp) / 1_000_000_000) as u128, yesterday)
}

fn elapsed_label(seconds: u128, yesterday: bool) -> String {
    match seconds {
        0..MINUTE => "Just now".to_string(),
        MINUTE..HOUR => quantity(seconds / MINUTE, Unit::Minute),
        HOUR..DAY => quantity(seconds / HOUR, Unit::Hour),
        DAY.. if yesterday && seconds < 2 * DAY => "Yesterday".to_string(),
        _ => {
            let (value, unit) = age(seconds);
            quantity(value, unit)
        }
    }
}

#[derive(Clone, Copy)]
enum Unit {
    Minute,
    Hour,
    Day,
    Month,
    Year,
}

impl Unit {
    fn singular(self) -> &'static str {
        match self {
            Self::Minute => "minute",
            Self::Hour => "hour",
            Self::Day => "day",
            Self::Month => "month",
            Self::Year => "year",
        }
    }
}

/// The one coarse unit selection for every relative-time consumer. Callers only
/// reach it after one minute, so every returned quantity is at least one.
fn age(seconds: u128) -> (u128, Unit) {
    if seconds < HOUR {
        (seconds / MINUTE, Unit::Minute)
    } else if seconds < DAY {
        (seconds / HOUR, Unit::Hour)
    } else if seconds < MONTH {
        (seconds / DAY, Unit::Day)
    } else if seconds < YEAR {
        // 360..364 days would otherwise read as the over-boundary "12 months".
        ((seconds / MONTH).min(11), Unit::Month)
    } else {
        (seconds / YEAR, Unit::Year)
    }
}

fn quantity(value: u128, unit: Unit) -> String {
    format!(
        "{value} {}{} ago",
        unit.singular(),
        if value == 1 { "" } else { "s" }
    )
}

/// UTC nanoseconds since Unix epoch. Strict fixed-width fields, real calendar
/// validation and explicit timezone handling also work for pre-epoch times.
fn parse(value: &str) -> Option<i128> {
    let bytes = value.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let digits = |start: usize, end: usize| -> Option<i64> {
        let field = bytes.get(start..end)?;
        field.iter().try_fold(0_i64, |value, digit| {
            digit
                .is_ascii_digit()
                .then(|| value * 10 + i64::from(*digit - b'0'))
        })
    };
    let year = digits(0, 4)?;
    let month = digits(5, 7)?;
    let day = digits(8, 10)?;
    let hour = digits(11, 13)?;
    let minute = digits(14, 16)?;
    let second = digits(17, 19)?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    if year < 1 || !(1..=days).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let mut at = 19;
    let mut nanos = 0_i128;
    if bytes.get(at) == Some(&b'.') {
        at += 1;
        let from = at;
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            if at - from < 9 {
                nanos = nanos * 10 + i128::from(bytes[at] - b'0');
            }
            at += 1;
        }
        if at == from {
            return None;
        }
        for _ in (at - from)..9 {
            nanos *= 10;
        }
    }
    let offset = match bytes.get(at)? {
        b'Z' | b'z' if at + 1 == bytes.len() => 0,
        b'+' | b'-' if at + 6 == bytes.len() && bytes[at + 3] == b':' => {
            let hours = digits(at + 1, at + 3)?;
            let minutes = digits(at + 4, at + 6)?;
            if hours > 23 || minutes > 59 {
                return None;
            }
            // RFC3339 -00:00 means unknown local offset, not verified UTC.
            if bytes[at] == b'-' && hours == 0 && minutes == 0 {
                return None;
            }
            (hours * 3600 + minutes * 60) * if bytes[at] == b'-' { -1 } else { 1 }
        }
        _ => return None,
    };
    // Gregorian civil date -> days since 1970-01-01; 400-year eras account for
    // leap years without depending on the machine's local timezone.
    let adjusted_year = year - i64::from(month <= 2);
    let era = adjusted_year.div_euclid(400);
    let year_of_era = adjusted_year - era * 400;
    let shifted_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let day_count = era * 146097 + day_of_era - 719468;
    Some(
        i128::from(day_count * 86400 + hour * 3600 + minute * 60 + second - offset) * 1_000_000_000
            + nanos,
    )
}

#[cfg(test)]
mod tests {
    use super::{compact, parse, relative, relative_days};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn instant(value: &str) -> SystemTime {
        let nanos = parse(value).unwrap();
        UNIX_EPOCH + Duration::from_nanos(nanos as u64)
    }

    #[test]
    fn boundaries_and_plural_forms_are_deterministic() {
        let at = instant("2026-10-28T12:00:00Z");
        let date = Some("2026-10-28T12:00:00Z");
        for (seconds, expected) in [
            (0, "Just now"),
            (59, "Just now"),
            (60, "1 minute ago"),
            (600, "10 minutes ago"),
            (3599, "59 minutes ago"),
            (3600, "1 hour ago"),
            (7200, "2 hours ago"),
            (86399, "23 hours ago"),
            (86400, "Yesterday"),
            (172799, "Yesterday"),
            (172800, "2 days ago"),
        ] {
            assert_eq!(relative(date, at + Duration::from_secs(seconds)), expected);
        }
    }

    #[test]
    fn months_and_years_replace_long_day_counts() {
        let at = instant("2026-10-28T12:00:00Z");
        let date = Some("2026-10-28T12:00:00Z");
        for (seconds, expected) in [
            (29 * 86_400, "29 days ago"),
            (30 * 86_400 - 1, "29 days ago"),
            (30 * 86_400, "1 month ago"),
            (59 * 86_400, "1 month ago"),
            (60 * 86_400, "2 months ago"),
            (102 * 86_400, "3 months ago"),
            (359 * 86_400, "11 months ago"),
            (360 * 86_400, "11 months ago"),
            (364 * 86_400, "11 months ago"),
            (365 * 86_400, "1 year ago"),
            (729 * 86_400, "1 year ago"),
            (730 * 86_400, "2 years ago"),
            (3 * 365 * 86_400, "3 years ago"),
            (5 * 365 * 86_400, "5 years ago"),
        ] {
            assert_eq!(
                relative(date, at + Duration::from_secs(seconds)),
                expected,
                "{seconds}"
            );
        }
        // Inbox copy has no Yesterday tier but uses the same coarse units.
        assert_eq!(
            relative_days(date, at + Duration::from_secs(102 * 86_400)),
            "3 months ago"
        );
    }

    #[test]
    fn compact_provenance_copy_shares_the_long_range_boundaries() {
        for (seconds, expected) in [
            (0, "just now"),
            (59, "just now"),
            (60, "1 min ago"),
            (3_599, "59 min ago"),
            (3_600, "1 h ago"),
            (86_399, "23 h ago"),
            (86_400, "1 d ago"),
            (29 * 86_400, "29 d ago"),
            (30 * 86_400, "1 month ago"),
            (102 * 86_400, "3 months ago"),
            (364 * 86_400, "11 months ago"),
            (365 * 86_400, "1 year ago"),
            (730 * 86_400, "2 years ago"),
        ] {
            assert_eq!(compact(seconds), expected, "{seconds}");
        }
    }

    #[test]
    fn inbox_days_share_the_parser_without_changing_home_copy() {
        let at = instant("2026-11-01T12:00:00Z");
        for (date, expected) in [
            ("2026-11-01T12:55:00+01:00", "5 minutes ago"),
            ("2026-11-01T09:00:00-01:00", "2 hours ago"),
            ("2026-10-31T12:00:00Z", "1 day ago"),
            ("2026-10-29T12:00:00Z", "3 days ago"),
            ("invalid", "Time unavailable"),
            ("2026-11-01T12:00:01Z", "In the future"),
        ] {
            assert_eq!(relative_days(Some(date), at), expected);
        }
        assert_eq!(relative(Some("2026-10-31T12:00:00Z"), at), "Yesterday");
    }

    #[test]
    fn offsets_fractions_leap_days_and_epoch_are_parsed() {
        assert_eq!(parse("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse("1969-12-31T23:59:59Z"), Some(-1_000_000_000));
        assert_eq!(
            parse("2026-10-28T13:00:00+01:00"),
            parse("2026-10-28T12:00:00Z")
        );
        assert_eq!(
            parse("2026-10-28T11:00:00-01:00"),
            parse("2026-10-28t12:00:00z")
        );
        assert!(parse("2024-02-29T23:59:59.123456789123Z").is_some());
        let at = instant("2026-10-28T12:00:00.500Z");
        assert_eq!(relative(Some("2026-10-28T11:59:00.501Z"), at), "Just now");
        assert_eq!(
            relative(Some("2026-10-28T11:59:00.500Z"), at),
            "1 minute ago"
        );
    }

    #[test]
    fn missing_invalid_and_future_remain_honest() {
        let now = instant("2026-10-28T12:00:00Z");
        for date in [
            None,
            Some(""),
            Some("2026-02-29T12:00:00Z"),
            Some("2026-10-28"),
            Some("2026-10-28T24:00:00Z"),
            Some("2026-10-28T12:60:00Z"),
            Some("2026-10-28T12:00:00+24:00"),
            Some("2026-10-28T12:00:00.Z"),
            Some("2026-10-28T12:00:00Zgarbage"),
            Some("2026-10-28T12:00:00-00:00"),
            Some("2026-10-28T12:00:60Z"),
            Some("世界2026-10-28T12:00:00Z"),
        ] {
            assert_eq!(relative(date, now), "Time unavailable", "{date:?}");
        }
        assert_eq!(
            relative(Some("2026-10-28T12:00:00.001Z"), now),
            "In the future"
        );
    }
}
