#![no_main]
//! The JSON reader must never panic: the scanner decides validity and the tree builder trusts it.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = bad_apple_core::jsontree::parse(data);
});
