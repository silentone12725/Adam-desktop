//! The machine's local UTC offset, as Go's `time.Now()` sees it.
//!
//! The Go engine marshals `time.Now()` in the local zone (`2026-12-08T19:54:37+05:30`), so timestamps the engine writes
//! (and clients read) carry the local offset. `time` refuses to find it in a multi-threaded process, so it is asked of the
//! C library (`localtime_r`, which honours `TZ` and `/etc/localtime`) or of Windows (`GetTimeZoneInformation`).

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
fn offset_seconds(_secs: i64) -> i32 {
    use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    // The return values of GetTimeZoneInformation (windows-sys keeps them out of this module).
    const TIME_ZONE_ID_STANDARD: u32 = 1;
    const TIME_ZONE_ID_DAYLIGHT: u32 = 2;
    // SAFETY: a plain-data struct that the call fills in.
    unsafe {
        let mut tzi: TIME_ZONE_INFORMATION = std::mem::zeroed();
        let id = GetTimeZoneInformation(&mut tzi);
        // UTC = local + bias, in minutes
        let bias = tzi.Bias
            + match id {
                TIME_ZONE_ID_STANDARD => tzi.StandardBias,
                TIME_ZONE_ID_DAYLIGHT => tzi.DaylightBias,
                _ => 0,
            };
        -bias * 60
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
