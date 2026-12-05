//! Port of `engine/core/drm`, chunk by chunk: so far the device identity string, sign-in failure classification, the
//! wrong-password pause, the session files with durable sign-out, and the session lock.

pub mod auth;
pub mod backend;
pub mod bundle;
pub mod deviceid;
pub mod events;
pub mod identity;
pub mod manager;
pub mod session;
pub mod sessionlock;
pub mod shim;
pub mod signin;
pub mod state;
pub mod strictzip;

#[cfg(test)]
mod manager_tests;
#[cfg(test)]
mod shim_tests;
#[cfg(test)]
mod tests;
