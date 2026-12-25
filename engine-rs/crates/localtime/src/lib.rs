//! The machine's local UTC offset, as Go's `time.Now()` sees it.
//!
//! The Go engine marshals `time.Now()` in the local zone (`2026-12-08T19:54:37+05:30`), so timestamps the engine writes
//! (and clients read) carry the local offset. `time` refuses to find it in a multi-threaded process, so it is asked of the
//! C library (`localtime_r`, which honours `TZ` and `/etc/localtime`) or of Windows (`SystemTimeToTzSpecificLocalTime`).

use time::{OffsetDateTime, UtcOffset};

/// The local offset in seconds east of UTC at the Unix time `secs`; 0 when the system cannot say.
#[cfg(unix)]
fn offset_seconds(secs: i64) -> i32 {
    let t = secs as libc::time_t;
    // SAFETY: `tm` is a plain-data struct that `localtime_r` fills; both pointers are valid for the call.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return 0;
        }
        i32::try_from(tm.tm_gmtoff).unwrap_or(0)
    }
}

#[cfg(windows)]
fn offset_seconds(secs: i64) -> i32 {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{
        FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
    };
    // A FILETIME counts 100 ns steps from 1601; this is 1970 in seconds since then.
    const EPOCH_1970: i64 = 11_644_473_600;
    let Some(ticks) = secs
        .checked_add(EPOCH_1970)
        .and_then(|s| s.checked_mul(10_000_000))
        .filter(|t| *t >= 0)
    else {
        return 0;
    };
    let utc = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    // SAFETY: plain-data structs filled by the calls, each valid for its call; a null zone means the current one.
    unsafe {
        let mut st: SYSTEMTIME = std::mem::zeroed();
        let mut local_st: SYSTEMTIME = std::mem::zeroed();
        let mut local: FILETIME = std::mem::zeroed();
        // The zone's rule for that date, so a time on the other side of a daylight-saving change is right.
        if FileTimeToSystemTime(&utc, &mut st) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &st, &mut local_st) == 0
            || SystemTimeToFileTime(&local_st, &mut local) == 0
        {
            return 0;
        }
        let there = (i64::from(local.dwHighDateTime) << 32) | i64::from(local.dwLowDateTime);
        // Both without the milliseconds a SYSTEMTIME drops.
        ((there / 10_000_000) - (ticks / 10_000_000)) as i32
    }
}

#[cfg(not(any(unix, windows)))]
fn offset_seconds(_secs: i64) -> i32 {
    0
}

/// `t` in the local zone (`t.Local()`).
pub fn to_local(t: OffsetDateTime) -> OffsetDateTime {
    let off = UtcOffset::from_whole_seconds(offset_seconds(t.unix_timestamp())).unwrap_or(UtcOffset::UTC);
    t.to_offset(off)
}

/// `time.Now()`: the current time in the local zone.
pub fn now_local() -> OffsetDateTime {
    to_local(OffsetDateTime::now_utc())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_local_time_is_the_same_instant() {
        let u = OffsetDateTime::now_utc();
        assert_eq!(to_local(u), u);
        assert_eq!(to_local(u).unix_timestamp(), u.unix_timestamp());
    }

    #[test]
    fn local_offset_is_within_a_day() {
        assert!(now_local().offset().whole_hours().abs() <= 14);
    }
}
