//! `errors.go`.

use anyhow::Error;

/// `ErrNoSencBox`: a fragment with no `senc` box, i.e. one that is not encrypted. The MP4 layer reports it as a plain
/// message, so [`is_no_senc_box`] also compares by text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoSencBox;

impl std::fmt::Display for NoSencBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no senc box in traf")
    }
}

impl std::error::Error for NoSencBox {}

/// `isNoSencBox`.
pub fn is_no_senc_box(err: &Error) -> bool {
    bad_apple_core::is::<NoSencBox>(err) || err.to_string() == NoSencBox.to_string()
}
