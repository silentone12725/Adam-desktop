//! The moving background of Now Playing, drawn as the web player draws it: four copies of the cover turning over one
//! another, the two small ones circling, the result twisted about the centre, blurred wide and its colours pushed.
//! The figures are the ones the web player's renderer uses (read from its canvas). It is drawn very small, since
//! everything in it is blurred, and scaled up to the window.

use image::RgbaImage;

/// Width of the picture computed; the height follows the window.
const WIDTH: u32 = 128;
/// How fast each copy turns, in radians a second (positive is clockwise).
const SPEED: [f32; 4] = [0.09, -0.24, 0.18, -0.12];
/// The blur: sample offsets of successive passes, in window pixels.
const BLUR: [f32; 8] = [5.5, 10.5, 20.5, 10.5, 40.5, 20.5, 80.5, 40.5];
/// The twist about the centre: radians at the middle, fading to none at this many window pixels out.
const TWIST_ANGLE: f32 = -3.25;
const TWIST_RADIUS: f32 = 900.;
const SATURATION: f32 = 2.75;
const CONTRAST: f32 = 1.9;
const BRIGHTNESS: f32 = 0.7;
/// The page shows its picture dimmed: this much of it, over a faint grey (measured: the canvas against the screen).
const SHOWN: f32 = 0.53;
const LIFT: f32 = 12.5;

type Colour = [f32; 3];

struct Copy {
    centre: (f32, f32),
    side: f32,
    sin: f32,
    cos: f32,
}

/// The four copies `t` seconds in, in a window `w` by `h`.
fn copies(t: f32, w: f32, h: f32) -> [Copy; 4] {
    let angle = SPEED.map(|s| s * t);
    let orbit = |a: f32| (w / 4. * a.cos(), w / 4. * a.sin());
    let third = orbit(std::f32::consts::FRAC_PI_2 - 0.75 * angle[2]);
    let fourth = orbit(-0.75 * angle[3]);
    let at = [
        ((w / 2., h / 2.), w * 1.25),
        ((w * 0.4, h * 0.4), w * 0.8),
        ((w / 2. + third.0, h / 2. + third.1), w * 0.5),
        ((w * 0.55 + fourth.0, h / 2. + w * 0.05 + fourth.1), w * 0.25),
    ];
    std::array::from_fn(|i| Copy {
        centre: at[i].0,
        side: at[i].1,
        sin: angle[i].sin(),
        cos: angle[i].cos(),
    })
}

/// The colour between pixels of `buf` at (`x`, `y`), the edges held.
fn sample(buf: &[Colour], w: usize, h: usize, x: f32, y: f32) -> Colour {
    let x = x.clamp(0., (w - 1) as f32);
    let y = y.clamp(0., (h - 1) as f32);
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let (a, b, c, d) = (buf[y0 * w + x0], buf[y0 * w + x1], buf[y1 * w + x0], buf[y1 * w + x1]);
    std::array::from_fn(|k| {
        let top = a[k] + (b[k] - a[k]) * fx;
        top + (c[k] + (d[k] - c[k]) * fx - top) * fy
    })
}

/// The cover as the colours the renderer works with.
pub(super) struct Art {
    pixels: Vec<Colour>,
    side: usize,
}

impl Art {
    pub fn new(cover: &[u8]) -> Option<Art> {
        const SIDE: u32 = 96;
        let small = image::load_from_memory(cover)
            .ok()?
            .resize_exact(SIDE, SIDE, image::imageops::FilterType::Triangle)
            .to_rgb8();
        Some(Art {
            pixels: small.pixels().map(|p| p.0.map(|c| f32::from(c) / 255.)).collect(),
            side: SIDE as usize,
        })
    }

    /// The background `t` seconds in for a window `w` by `h`, in blue-green-red order as the renderer wants it.
    pub fn draw(&self, t: f32, w: f32, h: f32) -> RgbaImage {
        let (w, h) = (w.max(1.), h.max(1.));
        let scale = WIDTH as f32 / w;
        let (cw, ch) = (WIDTH as usize, ((h * scale).round() as usize).clamp(1, 4 * WIDTH as usize));
        let copies = copies(t, w, h);
        let side = self.side as f32;
        let mut buf = Vec::with_capacity(cw * ch);
        for py in 0..ch {
            for px in 0..cw {
                // Where the twist takes this point from.
                let (mut x, mut y) = ((px as f32 + 0.5) / scale - w / 2., (py as f32 + 0.5) / scale - h / 2.);
                let far = x.hypot(y);
                if far < TWIST_RADIUS {
                    let ratio = (TWIST_RADIUS - far) / TWIST_RADIUS;
                    let (s, c) = (ratio * ratio * TWIST_ANGLE).sin_cos();
                    (x, y) = (x * c - y * s, x * s + y * c);
                }
                let (x, y) = ((x + w / 2.).clamp(0., w), (y + h / 2.).clamp(0., h));
                // The topmost copy there.
                let colour = copies.iter().rev().find_map(|copy| {
                    let (dx, dy) = (x - copy.centre.0, y - copy.centre.1);
                    let u = (dx * copy.cos + dy * copy.sin) / copy.side + 0.5;
                    let v = (dy * copy.cos - dx * copy.sin) / copy.side + 0.5;
                    ((0. ..=1.).contains(&u) && (0. ..=1.).contains(&v))
                        .then(|| sample(&self.pixels, self.side, self.side, u * side - 0.5, v * side - 0.5))
                });
                buf.push(colour.unwrap_or([0.; 3]));
            }
        }
        let mut next = buf.clone();
        for offset in BLUR {
            let o = offset * scale;
            for y in 0..ch {
                for x in 0..cw {
                    let (x_, y_) = (x as f32, y as f32);
                    let four = [(-o, -o), (o, -o), (-o, o), (o, o)].map(|(dx, dy)| sample(&buf, cw, ch, x_ + dx, y_ + dy));
                    next[y * cw + x] = std::array::from_fn(|k| four.iter().map(|c| c[k]).sum::<f32>() / 4.);
                }
            }
            std::mem::swap(&mut buf, &mut next);
        }
        RgbaImage::from_fn(cw as u32, ch as u32, |x, y| {
            let [r, g, b] = buf[y as usize * cw + x as usize];
            let luma = 0.2125 * r + 0.7154 * g + 0.0721 * b;
            // A fine pattern of half steps, so the dark gradients do not band.
            let dither = ((x % 2 * 2 + y % 2 * 3) % 4) as f32 / 4. - 0.375;
            let [r, g, b] = [r, g, b].map(|c| {
                let c = 0.5 + (luma + (c - luma) * SATURATION - 0.5) * CONTRAST;
                let drawn = (c * BRIGHTNESS * 255.).clamp(0., 255.);
                (drawn * SHOWN + LIFT + dither).round() as u8
            });
            image::Rgba([b, g, r, 255])
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Art;

    fn art() -> Art {
        let cover = image::RgbImage::from_fn(96, 96, |x, y| image::Rgb([200, (x * 2) as u8, (y * 2) as u8]));
        let mut png = std::io::Cursor::new(Vec::new());
        cover.write_to(&mut png, image::ImageFormat::Png).unwrap();
        Art::new(png.get_ref()).unwrap()
    }

    #[test]
    fn it_takes_the_windows_shape_and_keeps_moving() {
        let art = art();
        let first = art.draw(0., 1920., 1080.);
        assert_eq!(first.dimensions(), (128, 72));
        assert_ne!(first.as_raw(), art.draw(8., 1920., 1080.).as_raw(), "it moves");
        // A red cover stays red (the bytes are blue, green, red).
        let [b, _, r, _] = first.get_pixel(64, 36).0;
        assert!(r > b, "red {r} over blue {b}");
        assert_eq!(art.draw(1., 600., 1200.).dimensions(), (128, 256));
    }
}
