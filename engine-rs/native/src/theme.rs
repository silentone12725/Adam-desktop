//! macOS (dark appearance) design tokens, after Apple's Human Interface Guidelines: label levels, fills, separators,
//! materials and the radii and type sizes the system uses. The views take their colours from here so the whole app
//! reads as one system. Accent stays Apple Music pink for controls; selection in menus is a neutral grey.

use gpui::{Hsla, Pixels, Rgba, rgba};
use std::collections::HashMap;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static SCALE: AtomicU32 = AtomicU32::new(0x3f800000); // 1.0

/// The interface scale (1.0 = 100%). Every length in the views goes through `px`, which multiplies by this.
pub fn scale() -> f32 {
    f32::from_bits(SCALE.load(Ordering::Relaxed))
}

pub fn set_scale(v: f32) {
    SCALE.store(v.clamp(0.5, 2.).to_bits(), Ordering::Relaxed);
}

static DENSITY: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0

/// Screen pixels in one interface point: the interface's scale times the screen's. Covers are asked for by it.
pub fn density() -> f32 {
    f32::from_bits(DENSITY.load(Ordering::Relaxed))
}

pub fn set_density(v: f32) {
    DENSITY.store(v.clamp(0.5, 4.).to_bits(), Ordering::Relaxed);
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
/// A menu drawn over a live blur of the page: translucent enough for the blur to show.
pub const MENU_GLASS: u32 = 0x2424269a;

pub const WELL: u32 = 0x00000038;
/// The window's ground: see-through, so the blur behind the window (or the blurred wallpaper) shows.
pub const GROUND: u32 = 0x1717178c;
/// Whether the window lets what is behind it show, blurred. Off, its ground is solid.
pub fn window_blur() -> bool {
    crate::prefs::get_bool("window_blur", true)
}

/// `c` as the window's ground takes it: itself with the blur on, solid with it off.
pub fn grounded(c: Rgba) -> Rgba {
    if window_blur() { c } else { Rgba { a: 1., ..c } }
}

/// The dark look's ground: black, thin enough that the blur behind still shows faintly.
const DARK_GROUND: u32 = 0x000000d9;

/// The ground as the window's glass: black in the dark look, the mirrored pale grey in the light one.
pub fn ground_glass() -> Rgba {
    if light() { surface(GROUND) } else { rgba(DARK_GROUND) }
}

/// The window's ground colour.
pub fn ground() -> Rgba {
    grounded(ground_glass())
}

/// A raised control or panel on the ground.
pub const RAISED: u32 = 0x30303099;
/// The row under the pointer in a menu: a light neutral glass, clearly brighter than the menu.
pub const MENU_HOVER: u32 = 0xffffff3d;
#[allow(dead_code)]
pub const ACCENT: u32 = 0xfc3c44ff;
pub const DESTRUCTIVE: u32 = 0xff6961ff;

/// Radii: small controls, grouped lists and fields, menus and popovers, sheets and windows.
pub const R_CONTROL: f32 = 6.;
pub const R_GROUP: f32 = 10.;
pub const R_SHEET: f32 = 12.;
/// Covers, as the web rounds them: in shelves and grids, large or featured, and the small ones in rows. The picture has
/// to round itself: a parent only clips to its rectangle.
pub const R_ART: f32 = 7.;
pub const R_ART_L: f32 = 10.;
pub const R_THUMB: f32 = 5.;

static LIGHT: AtomicBool = AtomicBool::new(false);

pub fn set_light(on: bool) {
    LIGHT.store(on, Ordering::Relaxed);
}

pub fn light() -> bool {
    // Tests run dark whatever another test is doing with the light look.
    !cfg!(test) && LIGHT.load(Ordering::Relaxed)
}

/// The dark look's colour `c` as the light look has it: a dark surface becomes a pale one, a light ink a dark one.
pub fn mirrored(c: Rgba) -> Rgba {
    let l = (c.r.max(c.g).max(c.b) + c.r.min(c.g).min(c.b)) / 2.;
    let to = if l < 0.5 { 1. - l * 0.45 } else { 1. - l };
    let d = to - l;
    Rgba {
        r: (c.r + d).clamp(0., 1.),
        g: (c.g + d).clamp(0., 1.),
        b: (c.b + d).clamp(0., 1.),
        a: c.a,
    }
}

/// A grey of the interface (written for the dark look).
pub fn surface(v: u32) -> Rgba {
    if light() { mirrored(rgba(v)) } else { rgba(v) }
}

/// Text and marks on the interface at strength `a`: white on the dark look, black on the light one.
pub fn ink(a: f32) -> Rgba {
    let v = if light() { 0. } else { 1. };
    Rgba { r: v, g: v, b: v, a }
}

/// `c` no more opaque than `most`: a page or custom colour that still lets the blur through.
pub fn sheer(c: Rgba, most: f32) -> Rgba {
    Rgba { a: c.a.min(most), ..c }
}

pub fn tok(v: u32) -> Rgba {
    surface(v)
}

// ---- Custom CSS ------------------------------------------------------------------------------------------------------

/// The variables of the imported stylesheet that this app understands. It draws its own views, so selectors and rules
/// do nothing here: only these variables do.
pub const CSS_VARS: [&str; 6] = [
    "--adam-accent",
    "--adam-accent-active",
    "--adam-nav-bg",
    "--adam-nav-border",
    "--adam-fallback-bg",
    "--adam-art-page-bg",
];

static CSS: RwLock<Option<HashMap<&'static str, Rgba>>> = RwLock::new(None);

/// `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb()/rgba()` and `hsl()/hsla()`.
pub fn css_color(s: &str) -> Option<Rgba> {
    let s = s.trim().trim_end_matches("!important").trim();
    if let Some(h) = s.strip_prefix('#') {
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let full = match h.len() {
            3 => h.chars().flat_map(|c| [c, c]).chain("ff".chars()).collect(),
            6 => format!("{h}ff"),
            8 => h.to_owned(),
            _ => return None,
        };
        return u32::from_str_radix(&full, 16).ok().map(rgba);
    }
    let (name, rest) = s.split_once('(')?;
    let parts: Vec<f32> = rest
        .strip_suffix(')')?
        .split([',', ' ', '/'])
        .filter(|p| !p.is_empty())
        .map(|p| match p.strip_suffix('%') {
            Some(n) => n.parse::<f32>().map(|v| v / 100.),
            None => p.trim_end_matches("deg").parse::<f32>(),
        })
        .collect::<Result<_, _>>()
        .ok()?;
    if parts.len() < 3 {
        return None;
    }
    let a = parts.get(3).copied().unwrap_or(1.).clamp(0., 1.);
    match name.trim() {
        "rgb" | "rgba" => Some(Rgba {
            r: parts[0] / 255.,
            g: parts[1] / 255.,
            b: parts[2] / 255.,
            a,
        }),
        "hsl" | "hsla" => Some(
            Hsla {
                h: (parts[0] / 360.).rem_euclid(1.),
                s: parts[1],
                l: parts[2],
                a,
            }
            .into(),
        ),
        _ => None,
    }
}

/// The variables of [`CSS_VARS`] that `css` gives a colour.
pub fn parse_css(css: &str) -> HashMap<&'static str, Rgba> {
    let mut clean = String::new();
    let mut rest = css;
    while let Some((before, after)) = rest.split_once("/*") {
        clean.push_str(before);
        rest = after.split_once("*/").map_or("", |x| x.1);
    }
    clean.push_str(rest);
    let mut out = HashMap::new();
    for decl in clean.split([';', '{', '}']) {
        let Some((name, value)) = decl.split_once(':') else {
            continue;
        };
        if let (Some(var), Some(c)) = (CSS_VARS.iter().find(|v| **v == name.trim()), css_color(value)) {
            out.insert(*var, c);
        }
    }
    out
}

pub fn set_css(css: &str) -> usize {
    let vars = parse_css(css);
    let n = vars.len();
    *CSS.write().unwrap_or_else(|e| e.into_inner()) = Some(vars);
    n
}

pub fn var(name: &str) -> Option<Rgba> {
    CSS.read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()?
        .get(name)
        .copied()
}

/// The accent of selected things outside Settings (whose controls stay Apple Music pink).
pub fn accent() -> Rgba {
    var("--adam-accent").unwrap_or_else(|| rgba(0xfc3c44ff))
}

// ---- Album art shades ------------------------------------------------------------------------------------------------

/// The shades a page takes from its artwork: the page behind the text, and the sidebar a step apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shades {
    pub page: Rgba,
    pub side: Rgba,
}

/// The shades of the artwork colour `hex` ("3a1f5c"): its hue, held to a lightness text reads on.
#[cfg(test)]
pub fn shades(hex: &str) -> Option<Shades> {
    shades_in(hex, light())
}

fn shades_in(hex: &str, light: bool) -> Option<Shades> {
    let h = hex.trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let c = Hsla::from(rgba((u32::from_str_radix(h, 16).ok()? << 8) | 0xff));
    // The pale look needs more of the colour and a little less white for the artwork to show at all.
    let s = c.s.min(if light { 0.75 } else { 0.45 });
    let at = |l: f32| Rgba::from(Hsla { h: c.h, s, l, a: 1. });
    Some(if light {
        Shades {
            page: at(0.85),
            side: at(0.81),
        }
    } else {
        Shades {
            page: at(0.19),
            side: at(0.16),
        }
    })
}

/// The shades of a picture's colour for a page that stands right under the picture, as Apple's web player makes its
/// artist pages: the colour's hue, with lightness held to 0.3 and chroma to 0.125 (OKLCH), so a dark colour is kept as
/// it is and the one runs into the other. The pale look keeps [`shades`].
pub fn deep_shades(hex: &str) -> Option<Shades> {
    deep_shades_in(hex, light())
}

fn deep_shades_in(hex: &str, light: bool) -> Option<Shades> {
    let pale = shades_in(hex, light)?;
    if light {
        return Some(pale);
    }
    let n = u32::from_str_radix(hex.trim_start_matches('#'), 16).ok()?;
    let [r, g, b] = [n >> 16, n >> 8, n].map(|v| {
        let e = (v & 0xff) as f32 / 255.;
        if e <= 0.04045 { e / 12.92 } else { ((e + 0.055) / 1.055).powf(2.4) }
    });
    // Linear sRGB to OKLab and back (Björn Ottosson's matrices).
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let t = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let lightness = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * t;
    let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * t;
    let b = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * t;
    let chroma = a.hypot(b);
    let k = if chroma > 0.125 { 0.125 / chroma } else { 1. };
    let at = |lightness: f32| {
        let (a, b) = (a * k, b * k);
        let l = (lightness + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
        let m = (lightness - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
        let t = (lightness - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
        let [r, g, b] = [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * t,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * t,
            -0.004_196_086 * l - 0.703_418_6 * m + 1.707_614_7 * t,
        ]
        .map(|v| {
            let v = v.clamp(0., 1.);
            if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1. / 2.4) - 0.055 }
        });
        Rgba { r, g, b, a: 1. }
    };
    let l = lightness.min(0.3);
    Some(Shades {
        page: at(l),
        side: at(l * 0.92),
    })
}

/// The colour of the picture at `path`, as `shades` takes it, for artwork Apple names none for (library albums and
/// playlists): its pixels averaged, the colourful ones counting for more. Worked out once per file.
pub fn picture_colour(path: &std::path::Path) -> Option<String> {
    static SEEN: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, String>>> =
        std::sync::LazyLock::new(Default::default);
    if let Some(c) = SEEN.lock().unwrap().get(path) {
        return Some(c.clone());
    }
    let pic = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let (mut sum, mut total) = ([0u64; 3], 0u64);
    for p in pic.thumbnail(24, 24).to_rgb8().pixels() {
        let weight = u64::from(p.0.iter().max()? - p.0.iter().min()?) + 8;
        for (s, v) in sum.iter_mut().zip(p.0) {
            *s += u64::from(v) * weight;
        }
        total += weight;
    }
    let [r, g, b] = sum.map(|s| s / total.max(1));
    let colour = format!("{r:02x}{g:02x}{b:02x}");
    SEEN.lock().unwrap().insert(path.to_owned(), colour.clone());
    Some(colour)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_without_a_named_colour_gives_its_own() {
        let path = std::env::temp_dir().join(format!("adam-tint-{}", std::process::id()));
        // Mostly black with a blue patch: the blue is what the eye takes from it.
        let pic = image::RgbImage::from_fn(24, 24, |x, _| image::Rgb(if x < 8 { [20, 60, 200] } else { [8, 8, 8] }));
        pic.save_with_format(&path, image::ImageFormat::Png).unwrap();
        let c = u32::from_str_radix(&picture_colour(&path).unwrap(), 16).unwrap();
        assert!((c & 0xff) > (c >> 16) * 3, "{c:06x}");
        assert_eq!(picture_colour(&path.with_extension("missing")), None);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn the_light_look_mirrors_greys() {
        assert!(mirrored(rgba(0x171717ff)).r > 0.9);
        let ink = mirrored(rgba(0xffffffd9));
        assert!(ink.r < 0.01 && (ink.a - 0xd9 as f32 / 255.).abs() < 0.01);
    }

    #[test]
    fn a_stylesheet_gives_the_variables_this_app_knows() {
        let css = "/* --adam-accent: #000; */ :root { --adam-accent: #0f0; --adam-nav-bg: rgba(10, 20, 30, 0.5);\n --nope: #fff; --adam-fallback-bg: hsl(0 100% 50%) }";
        let v = parse_css(css);
        assert_eq!(v.len(), 3);
        assert_eq!(v["--adam-accent"].g, 1.);
        assert!((v["--adam-nav-bg"].a - 0.5).abs() < 0.01);
        assert!(v["--adam-fallback-bg"].r > 0.99);
        assert_eq!(css_color("red"), None);
    }

    #[test]
    fn deep_shades_are_apples_artist_colour() {
        let hex = |c: &str| {
            let p = deep_shades_in(c, false).unwrap().page;
            format!("{:02x}{:02x}{:02x}", (p.r * 255.).round() as u8, (p.g * 255.).round() as u8, (p.b * 255.).round() as u8)
        };
        assert_eq!(hex("020c25"), "020c25", "a dark colour is kept, as on Apple's page");
        assert_eq!(hex("040403"), "040403");
        let lum = |c: &str| Hsla::from(deep_shades_in(c, false).unwrap().page).l;
        assert!(lum("f5d000") < 0.25 && lum("f4fbfc") < 0.25, "a light colour is brought down for white text");
    }

    #[test]
    fn shades_keep_the_hue_and_leave_room_for_text() {
        let s = shades("#7a1fd0").unwrap();
        assert!(s.page.b > s.page.g && s.page.b < 0.35 && s.side.b < s.page.b);
        assert_eq!(shades("zz"), None);
        let pale = shades_in("#f5d000", true).unwrap();
        assert!(
            pale.page.r - pale.page.b > 0.15 && pale.page.r > 0.8,
            "the artwork's colour shows, pale enough for black text"
        );
    }
}
