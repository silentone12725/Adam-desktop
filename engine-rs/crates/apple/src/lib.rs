//! Port of `engine/core/apple`: the `media.Provider` for Apple Music.
//!
//! The provider knows the Apple Music catalog API ([`bad_apple_ampapi`]), the webplayback API and Apple's HLS variant
//! selection. It does not know DRM beyond what the [`fairplay::FairPlay`] seam offers; the FairPlay crates implement
//! that seam when they are ported.
//!
//! Differences from Go: the catalog calls go through an [`bad_apple_ampapi::Api`] held by the provider (a test gives it a
//! fake HTTP client) instead of package variables; `log.Printf` lines go to stderr without Go's timestamp prefix.

pub mod fairplay;
mod faststart;
mod provider;
mod spatial;
mod webplayback;

pub use faststart::{DEFAULT_TTL, Entry as FastStartEntry, FastStart};
pub use provider::{
    AccountTokenSource, AppleMusicProvider, AssetFlavor, ProviderOptions, new_provider_with_cbcs,
    new_provider_with_fast_start, new_provider_with_options, new_provider_with_spatial,
};
pub use spatial::{SpatialKind, SpatialRenderer};

#[cfg(test)]
mod tests;
