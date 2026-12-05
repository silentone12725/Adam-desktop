//! The connection the FairPlay CBCS stream decrypts through (`fairplay.CBCSDialer` in Go): the DRM backend opens one per
//! stream attempt, and the Apple provider and the FairPlay sources only dial it.

use std::io::{Read, Write};

use anyhow::Result;

use crate::context::Context;

/// A connection to the in-process DRM backend's CBCS service (`net.Conn`).
pub trait Conn: Read + Write + Send {}

/// `fairplay.CBCSDialer`: opens a FairPlay decryption connection for each stream attempt.
pub trait CbcsDialer: Send + Sync {
    fn dial_cbcs(&self, ctx: &Context) -> Result<Box<dyn Conn>>;
}
