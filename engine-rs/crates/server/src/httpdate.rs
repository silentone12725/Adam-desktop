//! HTTP dates: `http.TimeFormat` for output and `http.ParseTime` (IMF-fixdate, RFC 850 and ANSI C) for input, as whole seconds
//! since the Unix epoch.

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `Mon, 02 Jan 2006 15:04:05 GMT`.
pub fn format(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let wd = (days + 4).rem_euclid(7) as usize; // 1970-01-01 was a Thursday
    format!(
        "{}, {:02} {} {:04} {:02}:{:02}:{:02} GMT",
        DAYS[wd],
        d,
        MONTHS[(m - 1) as usize],
        y,
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn month(s: &str) -> Option<i64> {
    MONTHS.iter().position(|m| *m == s).map(|i| i as i64 + 1)
}

/// A run of ASCII digits (at most `max`), as a number: `parse` would also take a sign.
fn num(s: &str, max: usize) -> Option<i64> {
    if s.is_empty() || s.len() > max || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn hms(s: &str) -> Option<i64> {
    let mut it = s.split(':');
    let (h, m, sec): (i64, i64, i64) = (num(it.next()?, 2)?, num(it.next()?, 2)?, num(it.next()?, 2)?);
    if it.next().is_some() || !(0..24).contains(&h) || !(0..60).contains(&m) || !(0..60).contains(&sec) {
        return None;
    }
    Some(h * 3600 + m * 60 + sec)
}

fn valid_day(y: i64, m: i64, d: i64) -> bool {
    (1..=31).contains(&d) && civil_from_days(days_from_civil(y, m, d)) == (y, m, d)
}

/// `http.ParseTime`.
pub fn parse(s: &str) -> Option<i64> {
    let f: Vec<&str> = s.split(' ').filter(|p| !p.is_empty()).collect();
    let (y, m, d, t) = match f.as_slice() {
        // Mon, 02 Jan 2006 15:04:05 GMT
        [wd, d, m, y, t, "GMT"] if wd.ends_with(',') && wd.len() == 4 => (num(y, 4)?, month(m)?, num(d, 2)?, hms(t)?),
        // Monday, 02-Jan-06 15:04:05 GMT
        [wd, dmy, t, "GMT"] if wd.ends_with(',') => {
            let mut p = dmy.split('-');
            let (d, m, y): (i64, i64, i64) = (num(p.next()?, 2)?, month(p.next()?)?, num(p.next()?, 2)?);
            if p.next().is_some() {
                return None;
            }
            // Two-digit years: 69-99 are 19xx, the rest 20xx (Go's rule).
            (if y >= 69 { 1900 + y } else { 2000 + y }, m, d, hms(t)?)
        }
        // Mon Jan _2 15:04:05 2006
        [_, m, d, t, y] => (num(y, 4)?, month(m)?, num(d, 2)?, hms(t)?),
        _ => return None,
    };
    valid_day(y, m, d).then(|| days_from_civil(y, m, d) * 86_400 + t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_leap_seconds_and_huge_fields_are_refused() {
        for s in [
            "Mon, +2 Jan 2006 15:04:05 GMT",
            "Mon, 02 Jan +2006 15:04:05 GMT",
            "Mon, 02 Jan 2006 15:04:60 GMT",
            "Mon, 02 Jan 99999999999999999 15:04:05 GMT",
            "Mon, 02 Jan 2006 +5:04:05 GMT",
        ] {
            assert_eq!(parse(s), None, "{s}");
        }
        assert!(parse("Mon, 02 Jan 2006 15:04:05 GMT").is_some());
    }

    #[test]
    fn dates_round_trip_in_the_three_formats() {
        let t = 1_136_214_245; // Mon, 02 Jan 2006 15:04:05 GMT
        assert_eq!(format(t), "Mon, 02 Jan 2006 15:04:05 GMT");
        assert_eq!(parse("Mon, 02 Jan 2006 15:04:05 GMT"), Some(t));
        assert_eq!(parse("Monday, 02-Jan-06 15:04:05 GMT"), Some(t));
        assert_eq!(parse("Mon Jan  2 15:04:05 2006"), Some(t));
        assert_eq!(format(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        for bad in [
            "",
            "yesterday",
            "Mon, 32 Jan 2006 15:04:05 GMT",
            "Mon, 02 Foo 2006 15:04:05 GMT",
            "Mon, 30 Feb 2006 15:04:05 GMT",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
