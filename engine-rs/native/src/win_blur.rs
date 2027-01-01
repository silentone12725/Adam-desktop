//! Windows: the compositor's blur behind the window, from the Electron app's `composition-backdrop.dll` (a Windows
//! Composition Gaussian over the host backdrop, with a radius of our choosing; the system's acrylic has none). The
//! DLL ships beside the program; without it the window keeps the system's acrylic.

#![cfg(windows)]

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{PCWSTR, s};

type SetBackdrop = unsafe extern "system" fn(usize, f32, f32, u32, f32, u32, f32) -> i32;
type RemoveBackdrop = unsafe extern "system" fn(usize);

/// The Electron app's defaults: its slider at 0.679 gives this radius, with saturation 1.25 and no tint.
const SATURATION: f32 = 1.25;
const RADIUS: f32 = 18.5;

fn library() -> Option<(SetBackdrop, RemoveBackdrop)> {
    static MADE: std::sync::OnceLock<Option<(SetBackdrop, RemoveBackdrop)>> = std::sync::OnceLock::new();
    *MADE.get_or_init(|| {
        let path = std::env::current_exe().ok()?.with_file_name("composition-backdrop.dll");
        let wide: Vec<u16> = path.to_string_lossy().encode_utf16().chain([0]).collect();
        // SAFETY: a full path to the DLL shipped with the program, and the exports' signatures as declared there.
        unsafe {
            let module: HMODULE = LoadLibraryW(PCWSTR(wide.as_ptr())).ok()?;
            type Any = unsafe extern "system" fn() -> isize;
            let set = GetProcAddress(module, s!("AdamCompositionSetBackdrop"))?;
            let remove = GetProcAddress(module, s!("AdamCompositionRemoveBackdrop"))?;
            Some((std::mem::transmute::<Any, SetBackdrop>(set), std::mem::transmute::<Any, RemoveBackdrop>(remove)))
        }
    })
}

pub fn available() -> bool {
    library().is_some()
}

/// Asks Windows 11 for its rounded corners (older Windows refuses, which is fine). Call on the window's own thread.
pub fn round(window: &gpui::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
    let Ok(RawWindowHandle::Win32(h)) = HasWindowHandle::window_handle(window).map(|h| h.as_raw()) else { return };
    let preference = DWMWCP_ROUND;
    // SAFETY: the handle of a live window of this thread, and a value of the size given.
    unsafe {
        let _ = DwmSetWindowAttribute(
            HWND(h.hwnd.get() as *mut _),
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const preference).cast(),
            std::mem::size_of_val(&preference) as u32,
        );
    }
}

/// Rounds `window` and puts the blur behind it. Call on the window's own thread.
pub fn attach(window: &gpui::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    round(window);
    let Some((set, remove)) = library() else {
        log::warn!("composition-backdrop.dll not found: keeping the system acrylic");
        return;
    };
    let Ok(RawWindowHandle::Win32(h)) = HasWindowHandle::window_handle(window).map(|h| h.as_raw()) else { return };
    // SAFETY: the handle of a live window of this thread.
    let status = unsafe {
        let hwnd = h.hwnd.get() as usize;
        // A closed window's handle can come back: drop what the DLL still holds under it.
        remove(hwnd);
        set(hwnd, RADIUS, SATURATION, 0, 0., 0x202020, 0.)
    };
    if status != 0 {
        log::warn!("the compositor blur failed: {status:#x}");
    }
}
