//! Whether the system tells time on a 12-hour clock.

/// A time format with a 12-hour hour: `strftime`'s `%I`, `%l` or `%r` (Linux), or `h` in a Windows picture.
#[cfg_attr(windows, allow(dead_code))]
fn twelve_in(format: &str) -> bool {
    ["%I", "%l", "%r"].iter().any(|f| format.contains(f))
}

#[cfg(unix)]
pub fn twelve_hour() -> bool {
    use std::sync::OnceLock;
    static T: OnceLock<bool> = OnceLock::new();
    *T.get_or_init(|| {
        // SAFETY: a locale of its own is made, read and freed here; the process's locale is not touched.
        unsafe {
            let locale = libc::newlocale(libc::LC_TIME_MASK, c"".as_ptr(), std::ptr::null_mut());
            if locale.is_null() {
                return false;
            }
            let format = libc::nl_langinfo_l(libc::T_FMT, locale);
            let twelve = !format.is_null() && twelve_in(&std::ffi::CStr::from_ptr(format).to_string_lossy());
            libc::freelocale(locale);
            twelve
        }
    })
}

#[cfg(windows)]
pub fn twelve_hour() -> bool {
    use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_STIMEFORMAT};
    let mut buf = [0u16; 80];
    // SAFETY: the buffer is passed with its length; a null name means the user's locale.
    let n = unsafe { GetLocaleInfoEx(None, LOCALE_STIMEFORMAT, Some(&mut buf)) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize]).contains('h')
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_formats_of_both_clocks() {
        assert!(super::twelve_in("%I:%M:%S %p") && super::twelve_in("%r"));
        assert!(!super::twelve_in("%H:%M:%S") && !super::twelve_in("%T"));
    }
}
