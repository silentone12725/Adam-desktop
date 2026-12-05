//! Port of `engine/core/drm`, chunk by chunk: device identity string, sign-in failure classification and the
//! wrong-password pause so far.

pub mod deviceid;
pub mod signin;

#[cfg(test)]
mod tests;
