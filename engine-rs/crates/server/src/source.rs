//! The bytes of one track, however they arrive (a cache file, a download still running).

use std::io;

/// What a player plays from: engine memory or disk instead of a URL. `read` may block until data is available; `abort` must
/// unblock it so the player can be stopped. All methods take `&self` because `abort` runs while a
/// `read` is blocked on another thread.
pub trait Source: Send + Sync {
    /// Fills `buf`: the byte count, `Ok(0)` at the end of the data.
    fn read(&self, buf: &mut [u8]) -> io::Result<usize>;
    /// Repositions to `offset` from the start.
    fn seek(&self, offset: u64) -> io::Result<()>;
    /// The total size, or -1 when not yet known.
    fn size(&self) -> i64;
    fn abort(&self);
    fn close(&self);
    /// The committed file this source reads, when it is one.
    fn file_path(&self) -> Option<&std::path::Path> {
        None
    }
}
