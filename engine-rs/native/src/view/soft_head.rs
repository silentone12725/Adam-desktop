//! The soft lower edge of an artist's header, as Apple's web player draws it: the picture once more, blurred, showing
//! through a wide radial mask that is clear over the middle and opaque towards the bottom and the lower corners. It is
//! made once, small (it is all blur), rather than blurred live in strips.

use std::path::Path;

/// How the header shows its picture, which is all the soft copy depends on.
#[derive(Clone, PartialEq, Debug)]
pub struct Shape {
    pub path: std::path::PathBuf,
    /// The header's width and height, and how far down the picture's overflow it looks (0 the top, 1 the bottom).
    pub width: u32,
    pub height: u32,
    pub bias: u32,
    /// The part of the picture framed on its faces (x, y, width, height in picture pixels), in place of `bias`, and
    /// how many pixels wide to draw it.
    pub frame: Option<([i32; 4], u32)>,
}

/// The pictures a header is drawn from, both in BGRA as the interface takes it: the framed one (only for a picture
/// framed on its faces; others are drawn as they are) and the soft copy.
pub struct Head {
    pub sharp: Option<image::RgbaImage>,
    pub soft: image::RgbaImage,
}

/// The copy's width: more would only hold the same blur.
const WIDE: u32 = 480;

/// Apple's mask, `radial-gradient(119% 74% at 50% -24%, clear 67%, 10% 69%, opaque 75%)`, in the header's own terms:
/// `x` and `y` run 0 to 1 across and down it.
fn mask(x: f32, y: f32) -> f32 {
    let d = ((x - 0.5) / 1.19).hypot((y - 0.30) / 0.99);
    if d < 0.67 {
        0.
    } else if d < 0.69 {
        (d - 0.67) / 0.02 * 0.1
    } else {
        (0.1 + (d - 0.69) / 0.06 * 0.9).min(1.)
    }
}

fn bgra(pic: image::RgbImage) -> image::RgbaImage {
    let mut out = image::DynamicImage::ImageRgb8(pic).into_rgba8();
    for p in out.pixels_mut() {
        p.0.swap(0, 2);
    }
    out
}

pub fn make(shape: &Shape) -> Option<Head> {
    let pic = super::framing::open(Path::new(&shape.path))?;
    let (w, h) = (shape.width.max(1) as f32, shape.height.max(1) as f32);
    let tall = ((WIDE as f32 * h / w) as u32).max(1);
    let (small, sharp) = match shape.frame {
        Some(([x, y, fw, fh], out)) => {
            let f = super::framing::Frame { x: x as f32, y: y as f32, w: fw as f32, h: fh as f32 };
            let drawn = super::framing::compose(&pic, f, out.max(1), ((out as f32 * h / w) as u32).max(1));
            // The whole picture is not needed past here.
            drop(pic);
            let small = image::imageops::resize(&drawn, WIDE, tall, image::imageops::FilterType::Triangle);
            (small, Some(bgra(drawn)))
        }
        None => {
            // The picture covers a box as wide as the header and at least as tall.
            let (sw, sh) = (pic.width() as f32, pic.height() as f32);
            let cover = (w * sh / sw).max(h);
            let scale = (w / sw).max(cover / sh);
            let x = (sw - w / scale) / 2.;
            let y = (sh - cover / scale) / 2. + (cover - h) * (shape.bias as f32 / 100.) / scale;
            let part = image::imageops::crop_imm(&pic, x.max(0.) as u32, y.max(0.) as u32, (w / scale) as u32, (h / scale) as u32)
                .to_image();
            (image::imageops::resize(&part, WIDE, tall, image::imageops::FilterType::Triangle), None)
        }
    };
    // Twenty pixels of blur on the header as drawn.
    let mut soft = bgra(image::imageops::blur(&small, 20. * WIDE as f32 / w));
    for (px_x, px_y, p) in soft.enumerate_pixels_mut() {
        let alpha = mask((px_x as f32 + 0.5) / WIDE as f32, (px_y as f32 + 0.5) / tall as f32);
        p.0[3] = (alpha * 255.) as u8;
    }
    Some(Head { sharp, soft })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_is_clear_over_the_face_and_opaque_at_the_foot() {
        let dir = std::env::temp_dir().join(format!("soft-head-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("p.png");
        image::RgbImage::from_pixel(64, 32, image::Rgb([200, 10, 10])).save(&path).unwrap();
        let out = make(&Shape { path, width: 1200, height: 500, bias: 10, frame: None }).unwrap().soft;
        assert_eq!(out.width(), WIDE);
        assert_eq!(out.get_pixel(WIDE / 2, out.height() / 3).0[3], 0);
        let foot = out.get_pixel(0, out.height() - 1).0;
        assert_eq!(foot[3], 255);
        assert!(foot[2] > 150 && foot[0] < 60, "blue first, as the interface takes it: {foot:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
