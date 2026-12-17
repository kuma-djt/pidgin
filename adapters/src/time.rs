//! UTC calendar arithmetic for formats that write times as text. Exact integer arithmetic
//! only: no floating point, no clock, no locale.

use pidgin_core::Instant;

/// Days since 1970-01-01 for a proleptic Gregorian date (H. Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date for days since 1970-01-01.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `YYYY-MM-DDThh:mm:ss[.f{1,9}]Z`, UTC only. Anything else, including a numeric offset or
/// a leap second, is `None`: an offset would be a time base the declaration must state.
pub fn parse_rfc3339_utc(s: &str) -> Option<Instant> {
    let b = s.as_bytes();
    if b.len() < 20 || *b.last()? != b'Z' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let t = b.get(r)?;
        t.iter().all(u8::is_ascii_digit).then(|| t.iter().fold(0u32, |a, c| a * 10 + u32::from(c - b'0')))
    };
    let seps = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
    if seps.iter().any(|&(i, c)| b[i] != c) {
        return None;
    }
    let (y, mo, d, h, mi, sec) = (num(0..4)?, num(5..7)?, num(8..10)?, num(11..13)?, num(14..16)?, num(17..19)?);
    let y = i64::from(y);
    if y < 1970 || !(1..=12).contains(&mo) || d == 0 || d > days_in_month(y, mo) || h > 23 || mi > 59 || sec > 59 {
        return None;
    }
    let frac = &b[19..b.len() - 1];
    let ns = match frac {
        [] => 0,
        [b'.', digits @ ..] if (1..=9).contains(&digits.len()) && digits.iter().all(u8::is_ascii_digit) => {
            let v = digits.iter().fold(0u32, |a, c| a * 10 + u32::from(c - b'0'));
            v * 10u32.pow(9 - digits.len() as u32)
        }
        _ => return None,
    };
    let days = days_from_civil(y, mo, d);
    let secs = days * 86_400 + i64::from(h) * 3600 + i64::from(mi) * 60 + i64::from(sec);
    Instant::new(u64::try_from(secs).ok()?, ns)
}

/// `YYYY-MM-DDThh:mm:ss.fffZ` with exactly `digits` fraction digits (0 for none). `None`
/// when the instant has more precision than `digits` can show, so a value is never rounded.
pub fn format_rfc3339_utc(t: Instant, digits: u32) -> Option<String> {
    if digits > 9 || t.ns % 10u32.pow(9 - digits) != 0 {
        return None;
    }
    let days = i64::try_from(t.s / 86_400).ok()?;
    let rem = t.s % 86_400;
    let (y, m, d) = civil_from_days(days);
    if y > 9999 {
        return None;
    }
    let mut out = format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60);
    if digits > 0 {
        out.push_str(&format!(".{:0w$}", t.ns / 10u32.pow(9 - digits), w = digits as usize));
    }
    out.push('Z');
    Some(out)
}

/// The number of fraction digits a source wrote in an RFC 3339 time: the precision the
/// source chose. 0 when there is no fraction.
pub fn rfc3339_fraction_digits(s: &str) -> u32 {
    s.split_once('.').map_or(0, |(_, f)| f.trim_end_matches('Z').len() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trips() {
        for z in [-1, 0, 1, 59, 60, 365, 10_957, 20_804, 2_932_896] {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
    }

    #[test]
    fn rfc3339() {
        let t = parse_rfc3339_utc("2026-12-16T12:34:56.789Z").unwrap();
        assert_eq!(t, Instant::new(1_797_424_496, 789_000_000).unwrap());
        assert_eq!(format_rfc3339_utc(t, 3).as_deref(), Some("2026-12-16T12:34:56.789Z"));
        assert_eq!(format_rfc3339_utc(t, 0), None, "never rounds");
        assert_eq!(parse_rfc3339_utc("2026-02-29T00:00:00Z"), None);
        assert_eq!(parse_rfc3339_utc("2026-12-16T12:34:56+01:00"), None);
        assert_eq!(parse_rfc3339_utc("2026-12-16T12:34:60Z"), None);
        assert_eq!(rfc3339_fraction_digits("2026-12-16T12:34:56.780Z"), 3);
    }
}
