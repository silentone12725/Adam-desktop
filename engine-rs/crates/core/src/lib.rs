//! Port of engine/internal/{ring,vlog}, core/{pipeline,media,tracer}, utils/mvlabel.
//! Still to come here: utils/config.
//!
//! Concurrency model for the whole engine: the media pipeline is blocking (`std::io::Read`/`Write`
//! on OS threads, like Go's goroutines over `io.Pipe`), cancelled through [`context::Context`].
//! Only the HTTP server layer is async; it hands work to these threads.

pub mod config;
pub mod context;
pub mod gojson;
pub mod goparse;
pub mod gourl;
pub mod media;
pub mod mvlabel;
pub mod pipe;
pub mod pipeline;
pub mod pq;
pub mod ring;
pub mod safehttp;
pub mod tracer;
pub mod vlog;
pub mod yaml_v2;

/// Whether `err`, or anything in its source chain (this includes errors that travelled through a
/// pipe), is an `E`: Go's `errors.Is` for sentinel types.
pub fn is<E: std::error::Error + Send + Sync + 'static>(err: &anyhow::Error) -> bool {
    err.chain().any(|e| e.is::<E>())
}
