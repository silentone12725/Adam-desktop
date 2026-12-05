//! Port of `engine/core/drm`, chunk by chunk: so far the device identity string, sign-in failure classification, the
//! wrong-password pause, the session files with durable sign-out, and the session lock.

pub mod bundle;
pub mod deviceid;
pub mod identity;
pub mod session;
pub mod sessionlock;
pub mod signin;
pub mod strictzip;

#[cfg(test)]
mod tests;
