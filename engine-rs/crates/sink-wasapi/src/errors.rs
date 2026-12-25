//! `AUDCLNT_E_*` codes and what the sink makes of them (spec 7.2).

use bad_apple_sink::SinkError;

pub const AUDCLNT_E_DEVICE_INVALIDATED: i32 = 0x8889_0004_u32 as i32;
pub const AUDCLNT_E_UNSUPPORTED_FORMAT: i32 = 0x8889_0008_u32 as i32;
pub const AUDCLNT_E_ENDPOINT_CREATE_FAILED: i32 = 0x8889_0009_u32 as i32;
pub const AUDCLNT_E_DEVICE_IN_USE: i32 = 0x8889_000A_u32 as i32;
pub const AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED: i32 = 0x8889_000E_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_NOT_FOUND)`: there is no such endpoint (no sound card, or the one asked for was removed).
pub const E_ELEMENT_NOT_FOUND: i32 = 0x8007_0490_u32 as i32;
pub const AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED: i32 = 0x8889_0019_u32 as i32;

/// What an error from WASAPI means for the caller.
#[derive(Debug)]
pub enum Outcome {
    /// Ask again once with the device's own buffer size (`GetBufferSize`), then treat a second failure as unsupported.
    Realign,
    /// A sink error to report.
    Fail(SinkError),
}

/// Maps an `HRESULT` of a failed `Initialize` or a failed write.
pub fn map_hresult(code: i32) -> Outcome {
    Outcome::Fail(match code {
        // Another application holds the device in exclusive mode.
        AUDCLNT_E_DEVICE_IN_USE | AUDCLNT_E_ENDPOINT_CREATE_FAILED => SinkError::Busy,
        // Unplugged, disabled, or its format was changed in the Sound settings.
        AUDCLNT_E_DEVICE_INVALIDATED | E_ELEMENT_NOT_FOUND => SinkError::Invalidated,
        // Never retried in shared mode: that would mix and convert.
        AUDCLNT_E_UNSUPPORTED_FORMAT => SinkError::Unsupported,
        AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => return Outcome::Realign,
        AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED => SinkError::Io(std::io::Error::other(
            "exclusive mode is switched off for this device (Sound settings > Properties > Advanced)",
        )),
        other => SinkError::Io(std::io::Error::other(format!("WASAPI error {other:#010x}"))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(code: i32) -> &'static str {
        match map_hresult(code) {
            Outcome::Realign => "realign",
            Outcome::Fail(SinkError::Busy) => "busy",
            Outcome::Fail(SinkError::Invalidated) => "invalidated",
            Outcome::Fail(SinkError::Unsupported) => "unsupported",
            Outcome::Fail(SinkError::Io(_)) => "io",
        }
    }

    #[test]
    fn each_documented_code_maps_as_the_spec_says() {
        assert_eq!(kind(AUDCLNT_E_DEVICE_IN_USE), "busy");
        assert_eq!(kind(AUDCLNT_E_DEVICE_INVALIDATED), "invalidated");
        assert_eq!(kind(E_ELEMENT_NOT_FOUND), "invalidated");
        assert_eq!(kind(AUDCLNT_E_UNSUPPORTED_FORMAT), "unsupported");
        assert_eq!(kind(AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED), "realign");
        assert_eq!(kind(AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED), "io");
        assert_eq!(kind(0x8000_4005_u32 as i32), "io");
    }

    #[test]
    fn the_codes_are_the_values_in_audioclient_h() {
        assert_eq!(AUDCLNT_E_DEVICE_IN_USE as u32, 0x8889000A);
        assert_eq!(AUDCLNT_E_DEVICE_INVALIDATED as u32, 0x88890004);
        assert_eq!(AUDCLNT_E_UNSUPPORTED_FORMAT as u32, 0x88890008);
        assert_eq!(AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED as u32, 0x88890019);
    }
}
