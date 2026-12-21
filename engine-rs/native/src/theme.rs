//! macOS (dark appearance) design tokens, after Apple's Human Interface Guidelines: label levels, fills, separators,
//! materials and the radii and type sizes the system uses. The views take their colours from here so the whole app
//! reads as one system. Accent stays Apple Music pink for controls; selection in menus is a neutral grey.

use gpui::{Rgba, rgba};

// Label colours (primary, secondary, tertiary, quaternary).
pub const LABEL: u32 = 0xffffffd9;
pub const LABEL_2: u32 = 0xffffff8c;
pub const LABEL_3: u32 = 0xffffff40;
// Fills, from the faintest (row shading) to the strongest (pressed).
pub const FILL_ROW: u32 = 0xffffff14;
pub const FILL_HOVER: u32 = 0xffffff1f;
pub const FILL_CONTROL: u32 = 0xffffff24;
// Hairlines between rows and around grouped content.
pub const SEPARATOR: u32 = 0xffffff1a;
// Materials: menus and popovers, sheets and windows, the field wells inside them.
pub const MENU: u32 = 0x242426f0;
pub const SHEET: u32 = 0x2b2b2df7;
pub const WELL: u32 = 0x00000038;
// The neutral selection a menu row takes on hover.
pub const SELECTION: u32 = 0x5c5c60ff;
pub const ACCENT: u32 = 0xfc3c44ff;
pub const DESTRUCTIVE: u32 = 0xff6961ff;

/// Radii: small controls, grouped lists and fields, menus and popovers, sheets and windows.
pub const R_CONTROL: f32 = 6.;
pub const R_GROUP: f32 = 10.;
pub const R_SHEET: f32 = 12.;

pub fn tok(v: u32) -> Rgba {
    rgba(v)
}
