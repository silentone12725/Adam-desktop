//! The Widevine messages, generated at build time from Go's descriptor (see `build.rs`). Field names follow
//! prost's snake_case of the Go names; enums are `i32` fields with typed accessors.
#![allow(clippy::all, clippy::pedantic, missing_docs, unused_qualifications)]

include!(concat!(env!("OUT_DIR"), "/_.rs"));
