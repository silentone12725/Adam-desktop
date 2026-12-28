//! How an artist's header shows its picture: a small face detector (YuNet, on the processor) finds who is in it, and
//! the part of the picture shown and the header's height are chosen so that the faces are whole, clear of the sidebar
//! and of the name row, and neither tiny nor filling the header. The numbers in `frame` were searched over the faces
//! found in 10,000 artists' pictures, in windows from 700×550 to 3440×1440.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use image::{Rgb, RgbImage, imageops, imageops::FilterType};
use tract_onnx::prelude::*;

/// The detector and its license are in `assets/face/`.
const MODEL: &[u8] = include_bytes!("../../assets/face/yunet_2023mar.onnx");
/// The strip at the header's foot that the name row and the fade into the page cover.
const FOOT: f32 = 170.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The faces of a picture, in its own pixels.
#[derive(Debug, Default, PartialEq)]
pub struct Faces {
    pub width: f32,
    pub height: f32,
    pub faces: Vec<Face>,
}

/// The part of the picture to show, in its pixels, in the header's ratio. It may reach past the sides (the colours
/// there are carried outwards), never past the top or the bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The window the header is in.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub width: f32,
    pub height: f32,
    /// How much of the left edge the sidebar covers.
    pub sidebar: f32,
}

type Model = SimplePlan<TypedFact, Box<dyn TypedOp>, Graph<TypedFact, Box<dyn TypedOp>>>;

/// The detector for an input of this width and height, each a multiple of its coarsest stride. An input cut to the
/// picture's shape finds what a square one padded with black would, in a fraction of the time and memory.
fn model(width: usize, height: usize) -> Option<std::sync::Arc<Model>> {
    type Plans = Mutex<HashMap<(usize, usize), Option<std::sync::Arc<Model>>>>;
    static PLANS: OnceLock<Plans> = OnceLock::new();
    let mut plans = PLANS.get_or_init(Default::default).lock().ok()?;
    plans
        .entry((width, height))
        .or_insert_with(|| {
            let load = || -> TractResult<Model> {
                let onnx = tract_onnx::onnx().with_ignore_output_shapes(true);
                let mut proto = onnx.proto_model_for_read(&mut &MODEL[..])?;
                // The file notes the shapes inside for a 640 square input.
                if let Some(graph) = proto.graph.as_mut() {
                    graph.value_info.clear();
                }
                onnx.model_for_proto_model(&proto)?
                    .with_input_fact(0, f32::fact([1, 3, height, width]).into())?
                    .into_optimized()?
                    .into_runnable()
            };
            load().map_err(|e| log::warn!("face detector: {e}")).ok().map(std::sync::Arc::new)
        })
        .clone()
}

fn overlap(a: &Face, b: &Face) -> f32 {
    let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    let both = w.max(0.) * h.max(0.);
    both / (a.w * a.h + b.w * b.h - both)
}

/// One pass with the picture's longest side at `side` pixels: small finds faces that fill the picture, large finds
/// small ones. Each face comes with its score.
fn pass(pic: &RgbImage, side: f32) -> TractResult<Vec<(f32, Face)>> {
    let k = side / pic.width().max(pic.height()) as f32;
    let small = imageops::resize(
        pic,
        ((pic.width() as f32 * k) as u32).max(1),
        ((pic.height() as f32 * k) as u32).max(1),
        FilterType::Triangle,
    );
    // The small pass keeps a black margin: a face that fills the picture is found more surely with room around it.
    let margin = if side < 640. { 64 } else { 0 };
    let fit = |v: u32| (v as usize + margin).div_ceil(32) * 32;
    let (width, height) = (fit(small.width()), fit(small.height()));
    let model = model(width, height).ok_or_else(|| TractError::msg("no detector"))?;
    let input: Tensor = tract_ndarray::Array4::from_shape_fn((1, 3, height, width), |(_, c, y, x)| {
        if (x as u32) < small.width() && (y as u32) < small.height() {
            small.get_pixel(x as u32, y as u32)[2 - c] as f32 // blue first
        } else {
            0.
        }
    })
    .into();
    let out = model.run(tvec!(input.into()))?;
    // The outputs are class, objectness and box (then landmarks), each for strides 8, 16 and 32.
    let get = |i: usize| -> TractResult<Vec<f32>> { Ok(out[i].to_array_view::<f32>()?.iter().copied().collect()) };
    let mut found = Vec::new();
    for (level, step) in [8usize, 16, 32].into_iter().enumerate() {
        let (cls, obj, boxes) = (get(level)?, get(3 + level)?, get(6 + level)?);
        let n = width / step;
        for (i, (c, o)) in cls.iter().zip(&obj).enumerate() {
            let score = (c.clamp(0., 1.) * o.clamp(0., 1.)).sqrt();
            if score < 0.6 {
                continue;
            }
            let b = &boxes[i * 4..i * 4 + 4];
            let s = step as f32;
            let (cx, cy) = (((i % n) as f32 + b[0]) * s, ((i / n) as f32 + b[1]) * s);
            let (w, h) = (b[2].exp() * s, b[3].exp() * s);
            found.push((
                score,
                Face {
                    x: (cx - w / 2.) / k,
                    y: (cy - h / 2.) / k,
                    w: w / k,
                    h: h / k,
                },
            ));
        }
    }
    Ok(found)
}

/// The faces of the people the picture is of, best first, with the picture upright.
fn upright(pic: &RgbImage) -> TractResult<Vec<(f32, Face)>> {
    let mut all = pass(pic, 640.)?;
    all.extend(pass(pic, 320.)?);
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut kept: Vec<(f32, Face)> = Vec::new();
    for f in all {
        if kept.iter().all(|k| overlap(&k.1, &f.1) < 0.3) {
            kept.push(f);
        }
    }
    let largest = kept.iter().map(|f| f.1.w * f.1.h).fold(0f32, f32::max);
    kept.retain(|f| f.1.w * f.1.h >= largest * 0.3);
    Ok(kept)
}

fn find(pic: &RgbImage) -> Option<Vec<Face>> {
    let found = upright(pic).ok()?;
    if !found.is_empty() {
        return Some(found.into_iter().map(|f| f.1).collect());
    }
    // A head lying on its side: look again with the picture turned a quarter each way, and take the surest.
    let (w, h) = (pic.width() as f32, pic.height() as f32);
    let mut turned: Vec<(f32, Face)> = upright(&imageops::rotate90(pic))
        .ok()?
        .into_iter()
        .map(|(s, f)| (s, Face { x: f.y, y: h - f.x - f.w, w: f.h, h: f.w }))
        .collect();
    turned.extend(
        upright(&imageops::rotate270(pic))
            .ok()?
            .into_iter()
            .map(|(s, f)| (s, Face { x: w - f.y - f.h, y: f.x, w: f.h, h: f.w })),
    );
    turned.sort_by(|a, b| b.0.total_cmp(&a.0));
    Some(turned.into_iter().take(1).map(|f| f.1).collect())
}

pub fn open(path: &Path) -> Option<RgbImage> {
    let pic = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
    Some(pic.to_rgb8())
}

/// Kept beside the picture, so that each is looked at once.
fn sidecar(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".faces");
    name.into()
}

fn read_sidecar(text: &str) -> Option<Faces> {
    let mut numbers = text.split_ascii_whitespace().map(|n| n.parse::<f32>().ok().filter(|n| n.is_finite()));
    let (width, height) = (numbers.next()??, numbers.next()??);
    let rest: Vec<f32> = numbers.collect::<Option<_>>()?;
    (rest.len() % 4 == 0).then(|| Faces {
        width,
        height,
        faces: rest.chunks(4).map(|f| Face { x: f[0], y: f[1], w: f[2], h: f[3] }).collect(),
    })
}

/// The faces in the picture at `path`; none when it cannot be read. Takes some tenths of a second the first time, so
/// it is for a background thread. `picture` is the address the file came from, when others may have looked at it.
pub fn detect(path: &Path, picture: Option<&str>) -> Faces {
    // The service first, every time: its answer may have been set or corrected since this picture was last shown.
    let shared = picture.and_then(|url| Some((super::shared_faces::endpoint()?, url.to_owned())));
    if let Some((base, url)) = &shared
        && let Ok(size) = image::image_dimensions(path)
        && let Some(faces) = super::shared_faces::lookup(base, url, size)
    {
        // Not kept: a wrong answer must go when the service is corrected. The file beside the picture is our own look.
        return faces;
    }
    if let Some(faces) = std::fs::read_to_string(sidecar(path)).ok().and_then(|t| read_sidecar(&t)) {
        return faces;
    }
    let Some(pic) = open(path) else { return Faces::default() };
    let Some(faces) = find(&pic) else { return Faces::default() };
    let faces = Faces { width: pic.width() as f32, height: pic.height() as f32, faces };
    keep(path, &faces);
    if let Some((base, url)) = shared {
        let sent = Faces { faces: faces.faces.clone(), ..faces };
        std::thread::spawn(move || super::shared_faces::publish(&base, &url, &sent));
    }
    faces
}

fn keep(path: &Path, faces: &Faces) {
    let mut text = format!("{} {}", faces.width, faces.height);
    for f in &faces.faces {
        text += &format!(" {:.1} {:.1} {:.1} {:.1}", f.x, f.y, f.w, f.h);
    }
    let _ = std::fs::write(sidecar(path), text);
}

/// The part of the picture a header of this `aspect` shows; `centre` is where across it the faces should sit.
/// `faces` must hold at least one.
fn frame(all: &Faces, aspect: f32, centre: f32) -> Frame {
    let (pw, ph, faces) = (all.width, all.height, &all.faces);
    let cover = (pw / aspect).min(ph);
    let x0 = faces.iter().map(|f| f.x).fold(f32::MAX, f32::min);
    let x1 = faces.iter().map(|f| f.x + f.w).fold(f32::MIN, f32::max);
    let y0 = faces.iter().map(|f| f.y).fold(f32::MAX, f32::min);
    let y1 = faces.iter().map(|f| f.y + f.h).fold(f32::MIN, f32::max);
    let face = faces.iter().map(|f| f.h).sum::<f32>() / faces.len() as f32;
    let group = faces.len() > 1;
    // A face's share of the height; a group's may be smaller.
    let mut h = face / if group { 0.43 * 0.64 } else { 0.43 };
    // Room for everyone above and below, and beside each other (a group may reach behind the see-through sidebar).
    h = h.max((y1 - y0) / 0.60);
    h = h.max((x1 - x0) / (if group { 0.71 } else { 0.60 } * aspect));
    // Not zoomed in far enough to turn soft, not zoomed out until the picture is a stamp.
    let h = h.clamp((cover / 1.3).min(ph), ph.min(pw / (0.4 * aspect)).max(cover));
    let w = h * aspect;
    let centre = if group { 0.5 + (centre - 0.5) * 0.5 } else { centre };
    let x = (x0 + x1) / 2. - centre * w;
    // Wider than the picture, it still stays inside the header.
    let x = if w <= pw { x.clamp(0., pw - w) } else { x.clamp(pw - w, 0.) };
    let y = ((y0 + y1) / 2. - 0.30 * h).min(y0 - 0.30 * face);
    Frame { x, y: y.clamp(0., ph - h), w, h }
}

/// What is wrong with a header this tall showing `f`: nothing is 0.
fn penalty(all: &Faces, f: Frame, win: Window, height: f32, usual: f32) -> f32 {
    let side = win.sidebar / win.width;
    let centre = (win.sidebar + (win.width - win.sidebar) / 2.) / win.width;
    let foot = 1. - FOOT / height;
    let group = all.faces.len() > 1;
    let inside = |a: f32, b: f32, lo: f32, hi: f32| ((b.min(hi) - a.max(lo)).max(0.) / (b - a)).min(1.);
    let (mut cut, mut under, mut behind, mut hair, mut size, mut mid) = (0f32, 0f32, 0f32, f32::MAX, 0f32, 0f32);
    for face in &all.faces {
        let (x0, x1) = ((face.x - f.x) / f.w, (face.x + face.w - f.x) / f.w);
        let (y0, y1) = ((face.y - f.y) / f.h, (face.y + face.h - f.y) / f.h);
        cut = cut.max(1. - inside(x0, x1, 0., 1.) * inside(y0, y1, 0., 1.));
        under = under.max(inside(x0, x1, -10., side));
        behind = behind.max(inside(y0, y1, foot, 10.));
        hair = hair.min((y0 - 0.3 * (y1 - y0)) / (y1 - y0));
        size += y1 - y0;
        mid += (x0 + x1) / 2.;
    }
    let n = all.faces.len() as f32;
    let (size, mid) = (size / n, mid / n);
    let zoom = (all.width * f.h / f.w).min(all.height) / f.h;
    let bare = 1. - ((f.x + f.w).min(all.width) - f.x.max(0.)) / f.w;
    10. * cut
        + if group { 1. } else { 3. } * under
        + 4. * behind
        + 2. * (-hair).clamp(0., 1.)
        + (size / if group { 0.27 } else { 0.36 }).ln().abs()
        + 2. * bare
        + 0.5 * (zoom - 1.3).max(0.)
        + 0.5 * (mid - if group { 0.5 } else { centre }).abs()
        // A taller header pushes the songs down.
        + 1.5 * ((height - usual) / win.height).max(0.)
}

/// The header's height and the part of the picture in it: the usual height, or another one that suits these faces
/// better and still leaves the first songs on screen.
pub fn choose(all: &Faces, win: Window, usual: f32) -> (f32, Frame) {
    let centre = (win.sidebar + (win.width - win.sidebar) / 2.) / win.width;
    let top = (win.height - 210.).min(win.height * 0.75).max(usual);
    let heights = [usual, usual * 0.85, 0.25, 0.5, 0.75, 1.];
    let mut best: Option<(f32, f32, Frame)> = None;
    for (n, h) in heights.into_iter().enumerate() {
        let height = if n < 2 { h } else { usual + (top - usual) * h }.max(300.).round();
        let f = frame(all, win.width / height, centre);
        let p = penalty(all, f, win, height, usual);
        if best.is_none_or(|b| p < b.0) {
            best = Some((p, height, f));
        }
    }
    let (_, height, f) = best.expect("at least one height");
    (height, f)
}

/// The header as drawn: `f` of the picture, `width` by `height` pixels. Where `f` reaches past the picture, each
/// side's outermost colours are carried outwards, settling into one colour further out.
pub fn compose(pic: &RgbImage, f: Frame, width: u32, height: u32) -> RgbImage {
    let k = width as f32 / f.w;
    // Only the part that shows is scaled, with a pixel to spare for the filter.
    let span = |from: f32, len: f32, most: u32| {
        let start = ((from - 1.).floor().max(0.) as u32).min(most - 1);
        (start, ((from + len + 1.).ceil().max(0.) as u32).clamp(start + 1, most) - start)
    };
    let ((left_at, part_w), (top_at, part_h)) = (span(f.x, f.w, pic.width()), span(f.y, f.h, pic.height()));
    let scaled = imageops::resize(
        &*imageops::crop_imm(pic, left_at, top_at, part_w, part_h),
        ((part_w as f32 * k).round() as u32).max(1),
        ((part_h as f32 * k).round() as u32).max(1),
        FilterType::Triangle,
    );
    let (ox, oy) = (((left_at as f32 - f.x) * k).round() as i64, ((top_at as f32 - f.y) * k).round() as i64);
    let (sw, sh) = (scaled.width() as i64, scaled.height() as i64);
    let strip = (scaled.width() / 100).max(1);
    let edge = |from: u32| -> Vec<[f32; 3]> {
        let rows: Vec<[f32; 3]> = (0..height as i64)
            .map(|y| {
                let sy = (y - oy).clamp(0, sh - 1) as u32;
                std::array::from_fn(|c| {
                    (from..from + strip).map(|x| scaled.get_pixel(x, sy)[c] as f32).sum::<f32>() / strip as f32
                })
            })
            .collect();
        let r = height as usize / 4;
        (0..rows.len())
            .map(|y| {
                let span = &rows[y.saturating_sub(r)..(y + r + 1).min(rows.len())];
                std::array::from_fn(|c| span.iter().map(|p| p[c]).sum::<f32>() / span.len() as f32)
            })
            .collect()
    };
    let (left, right) = (edge(0), edge(scaled.width() - strip));
    let mean =
        |v: &[[f32; 3]]| -> [f32; 3] { std::array::from_fn(|c| v.iter().map(|p| p[c]).sum::<f32>() / v.len() as f32) };
    let (mean_left, mean_right) = (mean(&left), mean(&right));
    let soft = width as f32 * 0.12;
    RgbImage::from_fn(width, height, |x, y| {
        let (sx, sy) = (x as i64 - ox, y as i64 - oy);
        // How much of the picture itself shows here: none outside it, fading in from a side that ends in the header.
        let mut own: f32 = if sx < 0 || sx >= sw { 0. } else { 1. };
        if ox > 0 {
            own = own.min(sx as f32 / soft);
        }
        if ox + sw < width as i64 {
            own = own.min((sw - sx) as f32 / soft);
        }
        let own = own.clamp(0., 1.);
        let at = scaled.get_pixel(sx.clamp(0, sw - 1) as u32, sy.clamp(0, sh - 1) as u32);
        if own >= 1. {
            return *at;
        }
        let is_left = (x as i64) < ox + sw / 2;
        let (side, mean) = if is_left { (&left, mean_left) } else { (&right, mean_right) };
        let away = if is_left { ox - x as i64 } else { x as i64 - (ox + sw) };
        let t = (away as f32 / soft + 0.35).clamp(0., 1.);
        Rgb(std::array::from_fn(|c| {
            let ground = side[y as usize][c] * (1. - t) + mean[c] * t;
            (ground * (1. - own) + at[c] as f32 * own) as u8
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: f32, height: f32, faces: &[(f32, f32, f32)]) -> Faces {
        Faces {
            width,
            height,
            faces: faces.iter().map(|&(x, y, h)| Face { x, y, w: h * 0.75, h }).collect(),
        }
    }

    #[test]
    fn a_face_stays_whole_and_above_the_name_row_in_windows_of_any_shape() {
        let cases = [
            picture(1920., 1920., &[(880., 200., 260.)]),
            picture(2880., 1440., &[(1300., 150., 420.)]),
            picture(2880., 1440., &[(700., 300., 180.), (1900., 320., 190.)]),
        ];
        for all in &cases {
            for (w, h) in [(900., 600.), (1280., 800.), (1806., 1016.), (2560., 1440.), (3440., 1440.), (1000., 1200.)] {
                let win = Window { width: w, height: h, sidebar: 213. };
                let usual = ((w - 213.) * 0.46f32).clamp(380., 600.).min((h * 0.7f32).max(300.));
                let (height, f) = choose(all, win, usual);
                assert!(height >= 300. && height <= (h * 0.75f32).max(usual) + 1., "{w}x{h}: {height}");
                assert!((f.w / f.h - w / height).abs() < 0.01 && f.y >= 0. && f.y + f.h <= all.height + 0.5, "{f:?}");
                for face in &all.faces {
                    assert!(face.x >= f.x && face.x + face.w <= f.x + f.w, "{w}x{h}: {face:?} beside {f:?}");
                    assert!(face.y >= f.y && face.y + face.h <= f.y + f.h, "{w}x{h}: {face:?} cut by {f:?}");
                    let foot = (face.y + face.h - f.y) / f.h;
                    assert!(foot < 1. - FOOT / height + 0.25, "{w}x{h}: {face:?} under the name, {f:?}");
                }
            }
        }
    }

    #[test]
    fn past_the_picture_the_side_colour_is_carried_outwards() {
        let pic = RgbImage::from_pixel(100, 100, Rgb([200, 40, 10]));
        let out = compose(&pic, Frame { x: -100., y: 0., w: 300., h: 100. }, 300, 100);
        assert_eq!(out.dimensions(), (300, 100));
        for x in [0, 99, 150, 299] {
            assert_eq!(out.get_pixel(x, 50).0, [200, 40, 10], "at {x}");
        }
    }

    #[test]
    fn what_was_found_is_kept_and_read_back() {
        assert_eq!(read_sidecar("10 20").map(|f| f.faces.len()), Some(0));
        assert_eq!(read_sidecar("10 20 1 2 3 4").map(|f| f.faces[0].h), Some(4.));
        assert_eq!(read_sidecar("10 20 1 2 3"), None);
        assert_eq!(read_sidecar("10 nan"), None);
    }

    #[test]
    fn the_shipped_detector_runs_and_sees_no_one_in_a_blank_picture() {
        assert!(model(640, 320).is_some(), "the model loads");
        assert_eq!(find(&RgbImage::from_pixel(64, 64, Rgb([90, 90, 90]))), Some(Vec::new()));
    }
}
