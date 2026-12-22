//! macOS (dark appearance) design tokens, after Apple's Human Interface Guidelines: label levels, fills, separators,
//! materials and the radii and type sizes the system uses. The views take their colours from here so the whole app
//! reads as one system. Accent stays Apple Music pink for controls; selection in menus is a neutral grey.

use gpui::{Pixels, Rgba, rgba};
use std::sync::atomic::{AtomicU32, Ordering};

static SCALE: AtomicU32 = AtomicU32::new(0x3f800000); // 1.0

/// The interface scale (1.0 = 100%). Every length in the views goes through `px`, which multiplies by this.
pub fn scale() -> f32 {
    f32::from_bits(SCALE.load(Ordering::Relaxed))
}

pub fn set_scale(v: f32) {
    SCALE.store(v.clamp(0.5, 2.).to_bits(), Ordering::Relaxed);
}

/// A length in interface points, scaled with the interface.
pub fn px(v: f32) -> Pixels {
    gpui::px(v * scale())
}

fn scale_file() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("adam-native").join("scale")
}

/// Reads the saved scale (called once at start).
pub fn load_scale() {
    if let Some(v) = std::fs::read_to_string(scale_file())
        .ok()
        .and_then(|t| t.trim().parse::<f32>().ok())
    {
        set_scale(v);
    }
}

/// Sets and saves the scale.
pub fn save_scale(v: f32) {
    set_scale(v);
    let f = scale_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(f, scale().to_string());
}

/// The next 10% step up (`up`) or down from the current scale, as a browser's zoom does (50% to 200%).
pub fn step_scale(up: bool) -> f32 {
    let tenths = (scale() * 10.).round() + if up { 1. } else { -1. };
    (tenths / 10.).clamp(0.5, 2.)
}

// Label colours (primary, secondary, tertiary, quaternary).
pub const LABEL: u32 = 0xffffffd9;
pub const LABEL_2: u32 = 0xffffff8c;
pub const LABEL_3: u32 = 0xffffff40;
// Fills, from the faintest (row shading) to the strongest (pressed).
pub const FILL_ROW: u32 = 0xffffff14;
pub const FILL_HOVER: u32 = 0xffffff1f;
#[allow(dead_code)]
pub const FILL_CONTROL: u32 = 0xffffff24;
// Hairlines between rows and around grouped content.
pub const SEPARATOR: u32 = 0xffffff1a;
// Materials: menus and popovers, sheets and windows, the field wells inside them.
pub const MENU: u32 = 0x242426f0;
/// A menu drawn over a live blur of the page: translucent enough for the blur to show.
pub const MENU_GLASS: u32 = 0x2424269a;
pub const SHEET: u32 = 0x2b2b2df7;
pub const WELL: u32 = 0x00000038;
/// The row under the pointer in a menu: Apple Music pink as frosted glass, clearly brighter than the menu.
pub const MENU_HOVER: u32 = 0xfc3c44b8;
#[allow(dead_code)]
pub const ACCENT: u32 = 0xfc3c44ff;
pub const DESTRUCTIVE: u32 = 0xff6961ff;

/// Radii: small controls, grouped lists and fields, menus and popovers, sheets and windows.
pub const R_CONTROL: f32 = 6.;
pub const R_GROUP: f32 = 10.;
pub const R_SHEET: f32 = 12.;

pub fn tok(v: u32) -> Rgba {
    rgba(v)
}
