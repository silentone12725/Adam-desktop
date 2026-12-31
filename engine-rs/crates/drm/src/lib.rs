//! Port of `engine/core/drm`, chunk by chunk: so far the device identity string, sign-in failure classification, the
//! wrong-password pause, the session files with durable sign-out, and the session lock.

pub mod adamplay;
pub mod auth;
pub mod backend;
pub mod bundle;
pub mod cbcs_serve;
pub mod deviceid;
pub mod events;
pub mod identity;
pub mod manager;
pub mod notice;
pub mod session;
pub mod sessionlock;
pub mod shim;
pub mod signin;
pub mod state;
pub mod strictzip;

#[cfg(test)]
mod cbcs_serve_tests;
#[cfg(test)]
mod manager_tests;
#[cfg(test)]
mod shim_tests;
#[cfg(test)]
mod tests;
