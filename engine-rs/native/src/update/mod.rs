//! Updating the app: where releases come from (`feed`), what to do about them (`plan`, `state`) and putting them in
//! place (`install`). `view/update_ui.rs` drives these and draws them.

pub mod clock;
pub mod feed;
pub mod install;
#[cfg(target_os = "linux")]
#[cfg_attr(any(test, windows), allow(dead_code))]
pub mod notify;
pub mod plan;
pub mod state;

/// What was pressed on a notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(any(test, windows), allow(dead_code))]
pub enum Pressed {
    Open,
    NotNow,
}
