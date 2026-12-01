//! Claude's peak hours: weekdays 5 to 11 AM US Pacific Time, the window
//! Anthropic announced in March 2026, when 5-hour session limits can drain
//! faster. Weekends have no peak. Everything is computed locally: nothing is
//! fetched, so if Anthropic changes the window, update START_HOUR / END_HOUR.
//!
//! Pacific Time is computed here with the US daylight saving rules (second
//! Sunday of March to first Sunday of November, at 2 AM local), so the window
//! moves correctly in every local time zone.

/// Peak starts and ends at these Pacific hours.
pub const START_HOUR: i64 = 5;
pub const END_HOUR: i64 = 11;

/// Is `unix` (seconds) in peak hours, and when does that change (unix seconds)?
pub fn status(unix: i64) -> (bool, i64) {
    let now = is_peak(unix);
    // Peak starts and ends on a Pacific hour, and Pacific is a whole number of
    // hours from UTC, so the next change is on a UTC hour boundary.
    let mut t = (unix.div_euclid(3600) + 1) * 3600;
    // Weekend plus the night before Monday is the longest stretch (~3 days).
    for _ in 0..24 * 8 {
        if is_peak(t) != now {
            return (now, t);
        }
        t += 3600;
    }
    (now, t)
}

pub fn is_peak(unix: i64) -> bool {
    let local = unix + pacific_offset(unix);
    let day = local.div_euclid(86400);
    let hour = local.rem_euclid(86400) / 3600;
    // 1970-01-01 was a Thursday; 0 = Sunday.
    let weekday = (day + 4).rem_euclid(7);
    (1..=5).contains(&weekday) && (START_HOUR..END_HOUR).contains(&hour)
}

/// Pacific Time's offset from UTC in seconds at `unix`: -7 h in daylight
/// saving time, -8 h otherwise.
fn pacific_offset(unix: i64) -> i64 {
    let (year, _, _) = civil_from_days((unix - 8 * 3600).div_euclid(86400));
    // 2 AM PST = 10:00 UTC; 2 AM PDT = 09:00 UTC.
    let start = days_from_civil(year, 3, nth_sunday(year, 3, 2)) * 86400 + 10 * 3600;
    let end = days_from_civil(year, 11, nth_sunday(year, 11, 1)) * 86400 + 9 * 3600;
    if (start..end).contains(&unix) {
        -7 * 3600
    } else {
        -8 * 3600
    }
}

/// Day of the month of the `n`th Sunday.
fn nth_sunday(year: i64, month: i64, n: i64) -> i64 {
    let first = days_from_civil(year, month, 1);
    let weekday = (first + 4).rem_euclid(7);
    1 + (7 - weekday) % 7 + (n - 1) * 7
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(y: i64, mo: i64, d: i64, h: i64, mi: i64) -> i64 {
        days_from_civil(y, mo, d) * 86400 + h * 3600 + mi * 60
    }

    #[test]
    fn dst_dates() {
        assert_eq!(nth_sunday(2026, 3, 2), 8);
        assert_eq!(nth_sunday(2026, 11, 1), 1);
        assert_eq!(nth_sunday(2027, 3, 2), 14);
        assert_eq!(nth_sunday(2027, 11, 1), 7);
        assert_eq!(civil_from_days(days_from_civil(2026, 12, 1)), (2026, 12, 1));
    }

    #[test]
    fn winter() {
        // Tue 2026-12-01, PST (UTC-8): peak is 13:00 to 19:00 UTC.
        assert!(!is_peak(utc(2026, 12, 1, 12, 59)));
        assert!(is_peak(utc(2026, 12, 1, 13, 0)));
        assert!(is_peak(utc(2026, 12, 1, 18, 59)));
        assert!(!is_peak(utc(2026, 12, 1, 19, 0)));
        assert_eq!(status(utc(2026, 12, 1, 10, 30)), (false, utc(2026, 12, 1, 13, 0)));
        assert_eq!(status(utc(2026, 12, 1, 14, 0)), (true, utc(2026, 12, 1, 19, 0)));
    }

    #[test]
    fn summer() {
        // Wed 2026-07-15, PDT (UTC-7): peak is 12:00 to 18:00 UTC.
        assert!(!is_peak(utc(2026, 7, 15, 11, 59)));
        assert!(is_peak(utc(2026, 7, 15, 12, 0)));
        assert!(!is_peak(utc(2026, 7, 15, 18, 0)));
    }

    #[test]
    fn mondays_after_clock_changes() {
        // Mon 2026-03-09, first weekday in PDT: peak is 12:00 to 18:00 UTC.
        assert!(!is_peak(utc(2026, 3, 9, 11, 59)));
        assert!(is_peak(utc(2026, 3, 9, 12, 0)));
        // Mon 2026-11-02, first weekday back in PST: peak is 13:00 to 19:00 UTC.
        assert!(!is_peak(utc(2026, 11, 2, 12, 59)));
        assert!(is_peak(utc(2026, 11, 2, 13, 0)));
    }

    #[test]
    fn weekend() {
        // Sat 2026-12-05 and Sun 2026-12-06: no peak. Next one: Mon 13:00 UTC.
        assert!(!is_peak(utc(2026, 12, 5, 15, 0)));
        assert!(!is_peak(utc(2026, 12, 6, 15, 0)));
        assert_eq!(status(utc(2026, 12, 4, 20, 0)), (false, utc(2026, 12, 7, 13, 0)));
    }
}
