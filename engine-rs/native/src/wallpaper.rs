//! The blur behind the window: the desktop's own where there is one, and otherwise (GNOME, X11) a small copy of
//! the wallpaper drawn under everything, as the Electron app does. Scaling it back up is what makes it soft, so it
//! costs nothing per frame.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// `gsettings get … picture-uri` or a Plasma `Image=` value as a file path.
pub fn parse_uri(out: &str) -> Option<PathBuf> {
    let s = out.trim().trim_matches('\'');
    let p = match s.strip_prefix("file://") {
        Some(rest) => percent_decode(rest),
        None => s.to_owned(),
    };
    p.starts_with('/').then(|| PathBuf::from(p))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten();
        match hex.and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether something blurs what is behind the window. Hyprland blurs behind every see-through window itself;
/// Windows, and Wayland compositors with a blur protocol (KWin with its Blur effect on, niri), do it when asked by
/// the window's `Blurred` background. Elsewhere (GNOME, sway, X11) nothing does.
pub fn behind_window(window: &gpui::Window) -> bool {
    !cfg!(target_os = "linux")
        || std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
        || window.is_background_blur_supported()
}

/// Where a desktop keeps its wallpaper.
#[derive(Debug, PartialEq)]
pub enum Store {
    /// A `gsettings` schema and the keys to try in order.
    Settings(&'static str, &'static [&'static str]),
    Plasma,
}

/// By `XDG_CURRENT_DESKTOP` (a `:`-separated list). Other desktops have no known place, and asking GNOME's
/// settings there would draw a wallpaper that is not the one on screen.
pub fn store_of(desktop: &str) -> Option<Store> {
    desktop.to_ascii_lowercase().split(':').find_map(|d| match d {
        "kde" | "plasma" => Some(Store::Plasma),
        "gnome" | "unity" | "budgie" | "pantheon" => {
            Some(Store::Settings("org.gnome.desktop.background", &["picture-uri-dark", "picture-uri"]))
        }
        "x-cinnamon" | "cinnamon" => Some(Store::Settings("org.cinnamon.desktop.background", &["picture-uri"])),
        "mate" => Some(Store::Settings("org.mate.background", &["picture-filename"])),
        _ => None,
    })
}

fn from_settings(schema: &str, keys: &[&str]) -> Option<PathBuf> {
    keys.iter().find_map(|key| {
        let out = std::process::Command::new("gsettings").args(["get", schema, key]).output().ok()?;
        parse_uri(&String::from_utf8_lossy(&out.stdout)).filter(|p| p.is_file())
    })
}

/// A Plasma wallpaper is a picture, or a package folder holding one per screen size: the largest file is taken.
pub fn picture_in(path: PathBuf) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path);
    }
    std::fs::read_dir(path.join("contents/images"))
        .ok()?
        .flatten()
        .filter(|e| e.path().is_file())
        .max_by_key(|e| e.metadata().map_or(0, |m| m.len()))
        .map(|e| e.path())
}

fn plasma() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    let rc = std::fs::read_to_string(config.join("plasma-org.kde.plasma.desktop-appletsrc")).ok()?;
    rc.lines().filter_map(|l| l.strip_prefix("Image=")).filter_map(parse_uri).find_map(picture_in)
}

/// Writes the reduced copy of `source` to `out`. `blur` is the Glass blur strength: more blur, fewer pixels.
pub fn reduce(source: &Path, out: &Path, blur: f32) -> Option<()> {
    if std::fs::metadata(source).ok()?.len() > 60 * 1024 * 1024 {
        return None;
    }
    let img = image::ImageReader::open(source).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let width = ((1920. / (blur.max(1.) * 1.2)) as u32).clamp(48, 960);
    let height = (width * img.height() / img.width().max(1)).max(1);
    std::fs::create_dir_all(out.parent()?).ok()?;
    img.resize_exact(width, height, image::imageops::FilterType::Triangle).to_rgb8().save(out).ok()
}

/// The reduced wallpaper, made once per run; `None` when the desktop's wallpaper is not found or not a JPEG or PNG.
pub fn blurred() -> Option<PathBuf> {
    static MADE: OnceLock<Option<PathBuf>> = OnceLock::new();
    if cfg!(test) {
        return None;
    }
    MADE.get_or_init(|| {
        let source = match store_of(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default())? {
            Store::Plasma => plasma()?,
            Store::Settings(schema, keys) => from_settings(schema, keys)?,
        };
        let out = crate::load::cache_dir().join("wallpaper-blur.jpg");
        reduce(&source, &out, crate::view::steppers::glass_blur())?;
        Some(out)
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wallpaper_setting_becomes_a_path() {
        assert_eq!(parse_uri("'file:///a/My%20Pic.jpg'\n"), Some(PathBuf::from("/a/My Pic.jpg")));
        assert_eq!(parse_uri("/b.png"), Some(PathBuf::from("/b.png")));
        assert_eq!(parse_uri("''"), None);
        assert_eq!(parse_uri("color"), None);
    }

    #[test]
    fn each_desktop_is_read_from_its_own_place() {
        assert_eq!(store_of("KDE"), Some(Store::Plasma));
        assert!(matches!(store_of("ubuntu:GNOME"), Some(Store::Settings("org.gnome.desktop.background", _))));
        assert!(matches!(store_of("X-Cinnamon"), Some(Store::Settings("org.cinnamon.desktop.background", _))));
        assert_eq!(store_of("sway"), None);
        assert_eq!(store_of(""), None);
    }

    #[test]
    fn a_plasma_package_gives_its_largest_picture() {
        let dir = std::env::temp_dir().join(format!("adam-plasma-{}", std::process::id()));
        let images = dir.join("contents/images");
        std::fs::create_dir_all(&images).unwrap();
        std::fs::write(images.join("small.png"), [0]).unwrap();
        std::fs::write(images.join("large.png"), [0; 9]).unwrap();
        assert_eq!(picture_in(dir.clone()), Some(images.join("large.png")));
        assert_eq!(picture_in(dir.join("none")), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_copy_is_small() {
        let dir = std::env::temp_dir().join(format!("adam-wall-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.png"), dir.join("b.jpg"));
        image::RgbImage::new(1920, 1080).save(&a).unwrap();
        reduce(&a, &b, 28.).unwrap();
        assert_eq!(image::image_dimensions(&b).unwrap(), (57, 32));
        assert!(reduce(&dir.join("missing"), &b, 28.).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
