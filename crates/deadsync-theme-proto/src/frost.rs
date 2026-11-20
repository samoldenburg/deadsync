//! Scene art prepared for Proto's backdrop and its frosted glass.
//!
//! The engine has no blur shader and no render-to-texture for themes, but
//! everything behind Proto's panels is the scene art, which is still for as
//! long as a song stays selected. So the blur is done once per song on the
//! CPU, off the main thread, into two small images:
//!
//! - `calm`, shown full-bleed: softened enough that busy art (huge logo
//!   text, faces) stops competing with the interface, still plainly the
//!   song's art;
//! - `glass`, sampled by [`crate::design::glass`] through each panel at the
//!   matching screen position, so a panel looks like frosted glass over
//!   exactly what is behind it.
//!
//! Both keep the scene's framing, so one UV mapping fits both. Blurred art
//! has no fine detail, so both are small: bilinear magnification of a
//! blurred image is indistinguishable from blurring at full size.

use image::RgbaImage;

/// Widest the softened backdrop is kept; 640 px is plenty for a blur this
/// wide even at 4K.
const CALM_W: u32 = 640;
/// Widest the glass image is kept.
const GLASS_W: u32 = 160;
/// Blur radii (gaussian sigma) as a share of the image width, so the look
/// does not depend on the source resolution. At 1080p the backdrop softens
/// by about 10 screen pixels and the glass by about 40.
const CALM_SIGMA: f32 = 1.0 / 190.0;
const GLASS_SIGMA: f32 = 1.0 / 46.0;
/// Frosted glass looks more saturated and a little milky.
const GLASS_SATURATION: f32 = 1.3;
const GLASS_LIFT: f32 = 0.05;
/// Highlights are pulled down (dark art is left alone) so white or pale art
/// cannot wash out the text over it: brightness is divided by
/// `1 + knee * luma`. The glass has text on it, so it is held down harder.
const CALM_KNEE: f32 = 0.35;
const GLASS_KNEE: f32 = 0.7;

pub struct Frosted {
    pub calm: RgbaImage,
    pub glass: RgbaImage,
}

/// Prepare `scene` (the art already cropped to the screen's shape). Pure
/// CPU work of a few milliseconds: call it off the main thread.
#[must_use]
pub fn frost(scene: &RgbaImage) -> Frosted {
    let (w, h) = scene.dimensions();
    let fit = |max_w: u32| {
        let tw = w.min(max_w).max(1);
        (tw, (u64::from(h) * u64::from(tw) / u64::from(w.max(1))).max(1) as u32)
    };
    let (cw, ch) = fit(CALM_W);
    // `thumbnail` averages whole areas, so downscaling cannot alias.
    let small = if (cw, ch) == (w, h) { scene.clone() } else { image::imageops::thumbnail(scene, cw, ch) };
    let (gw, gh) = fit(GLASS_W);
    let mut glass = if (gw, gh) == (cw, ch) { small.clone() } else { image::imageops::thumbnail(&small, gw, gh) };
    let mut calm = small;
    blur(&mut calm, cw as f32 * CALM_SIGMA);
    blur(&mut glass, gw as f32 * GLASS_SIGMA);
    grade(&mut calm, 1.0, CALM_KNEE, 0.0);
    grade(&mut glass, GLASS_SATURATION, GLASS_KNEE, GLASS_LIFT);
    Frosted { calm, glass }
}

/// Scale saturation by `saturation`, compress highlights by `knee` and lift
/// the floor by `lift`, in place.
fn grade(image: &mut RgbaImage, saturation: f32, knee: f32, lift: f32) {
    for pixel in image.pixels_mut() {
        let rgb = [0, 1, 2].map(|i| f32::from(pixel.0[i]) / 255.0);
        let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
        let dim = 1.0 / knee.mul_add(luma, 1.0);
        for (dst, c) in pixel.0.iter_mut().zip(rgb) {
            let c = (c - luma).mul_add(saturation, luma) * dim;
            let c = c.mul_add(1.0 - lift, lift);
            *dst = (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
}

/// Gaussian blur of `sigma` pixels in place, approximated by three box
/// blurs per axis (running sums: cost does not grow with the radius).
/// Edges repeat the border pixels, so the art does not darken toward them.
pub fn blur(image: &mut RgbaImage, sigma: f32) {
    let (w, h) = (image.width() as usize, image.height() as usize);
    if sigma < 0.3 || w == 0 || h == 0 {
        return;
    }
    let radii = box_radii(sigma);
    let mut plane: Vec<f32> = image.as_raw().iter().map(|&v| f32::from(v)).collect();
    let mut line = Vec::new();
    let mut out = Vec::new();
    let mut source = Vec::new();
    for r in radii {
        // Rows, then columns.
        for y in 0..h {
            line.clear();
            line.extend_from_slice(&plane[y * w * 4..(y + 1) * w * 4]);
            box_line(&line, &mut out, w, r);
            plane[y * w * 4..(y + 1) * w * 4].copy_from_slice(&out);
        }
        box_columns(&mut plane, &mut source, &mut out, w, h, r);
    }
    for (dst, src) in image.iter_mut().zip(&plane) {
        *dst = src.round().clamp(0.0, 255.0) as u8;
    }
}

/// One box blur of radius `r` down every column of a `w` x `h` RGBA plane,
/// a whole row at a time so memory is read in order.
fn box_columns(plane: &mut [f32], source: &mut Vec<f32>, sum: &mut Vec<f32>, w: usize, h: usize, r: usize) {
    if r == 0 {
        return;
    }
    let stride = w * 4;
    let row = |y: isize| y.clamp(0, h as isize - 1) as usize * stride;
    source.clear();
    source.extend_from_slice(plane);
    sum.clear();
    sum.resize(stride, 0.0);
    let ri = r as isize;
    for y in -ri..=ri {
        let at = row(y);
        for (s, v) in sum.iter_mut().zip(&source[at..at + stride]) {
            *s += v;
        }
    }
    let scale = 1.0 / (2 * r + 1) as f32;
    for y in 0..h as isize {
        let out = &mut plane[y as usize * stride..(y as usize + 1) * stride];
        for (o, s) in out.iter_mut().zip(sum.iter()) {
            *o = s * scale;
        }
        let (add, sub) = (row(y + ri + 1), row(y - ri));
        for ((s, a), b) in sum.iter_mut().zip(&source[add..add + stride]).zip(&source[sub..sub + stride]) {
            *s += a - b;
        }
    }
}

/// Radii of three successive box blurs whose sum approximates a gaussian
/// of `sigma` (Kovesi, "Fast Almost-Gaussian Filtering").
fn box_radii(sigma: f32) -> [usize; 3] {
    let n = 3.0;
    let ideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
    let mut lower = ideal.floor() as i32;
    if lower % 2 == 0 {
        lower -= 1;
    }
    let lower = lower.max(1);
    let upper = lower + 2;
    let wl = lower as f32;
    let m = ((12.0 * sigma * sigma - n * wl * wl - 4.0 * n * wl - 3.0 * n) / (-4.0 * wl - 4.0)).round() as i32;
    std::array::from_fn(|i| (if (i as i32) < m { lower } else { upper } as usize - 1) / 2)
}

/// One box blur of radius `r` along a line of `len` RGBA pixels. The line
/// is padded with copies of its end pixels, so the running sum needs no
/// bounds checks.
fn box_line(line: &[f32], out: &mut Vec<f32>, len: usize, r: usize) {
    out.clear();
    if r == 0 {
        out.extend_from_slice(line);
        return;
    }
    let px = |i: usize| -> [f32; 4] { [line[i * 4], line[i * 4 + 1], line[i * 4 + 2], line[i * 4 + 3]] };
    let mut padded: Vec<[f32; 4]> = Vec::with_capacity(len + 2 * r + 1);
    padded.extend(std::iter::repeat_n(px(0), r));
    padded.extend((0..len).map(px));
    padded.extend(std::iter::repeat_n(px(len - 1), r + 1));
    let scale = 1.0 / (2 * r + 1) as f32;
    let mut sum = [0.0_f32; 4];
    for p in &padded[..2 * r + 1] {
        for c in 0..4 {
            sum[c] += p[c];
        }
    }
    out.reserve(len * 4);
    for i in 0..len {
        out.extend(sum.map(|s| s * scale));
        let (add, sub) = (padded[i + 2 * r + 1], padded[i]);
        for c in 0..4 {
            sum[c] += add[c] - sub[c];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn busy(w: u32, h: u32) -> RgbaImage {
        // Hard-edged stripes and noise: the worst case for a blur.
        RgbaImage::from_fn(w, h, |x, y| {
            let n = (x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) >> 7;
            let v = if (x / 7 + y / 11) % 2 == 0 { 230 } else { 20 };
            image::Rgba([v, (n & 0xff) as u8, 255 - v, 255])
        })
    }

    #[test]
    fn keeps_the_scene_shape_and_sizes() {
        let out = frost(&busy(1280, 720));
        assert_eq!(out.calm.dimensions(), (640, 360));
        assert_eq!(out.glass.dimensions(), (160, 90));
        // Small art is never scaled up.
        let out = frost(&busy(96, 54));
        assert_eq!(out.calm.dimensions(), (96, 54));
        assert_eq!(out.glass.dimensions(), (96, 54));
    }

    #[test]
    fn blur_preserves_flat_colour_and_smooths_edges() {
        let mut flat = RgbaImage::from_pixel(40, 30, image::Rgba([10, 120, 240, 255]));
        blur(&mut flat, 4.0);
        assert!(flat.pixels().all(|p| p.0 == [10, 120, 240, 255]));
        let mut edge = RgbaImage::from_fn(64, 8, |x, _| image::Rgba(if x < 32 { [0; 4] } else { [255; 4] }));
        blur(&mut edge, 4.0);
        let row: Vec<u8> = (0..64).map(|x| edge.get_pixel(x, 4).0[0]).collect();
        assert!(row.windows(2).all(|p| p[0] <= p[1]), "monotonic: {row:?}");
        assert!(row[28] > 0 && row[35] < 255, "softened: {row:?}");
    }

    /// `cargo test --release -p deadsync-theme-proto frost_cost -- --ignored --nocapture`
    #[test]
    #[ignore = "timing; run in release"]
    fn frost_cost() {
        let scene = busy(1280, 720);
        let runs = 20;
        let start = std::time::Instant::now();
        for _ in 0..runs {
            std::hint::black_box(frost(std::hint::black_box(&scene)));
        }
        println!("frost 1280x720: {:.2} ms per song", start.elapsed().as_secs_f64() * 1000.0 / f64::from(runs));
        let start = std::time::Instant::now();
        for _ in 0..runs {
            std::hint::black_box(image::imageops::thumbnail(std::hint::black_box(&scene), 640, 360));
        }
        println!("  of which the 640x360 downscale: {:.2} ms", start.elapsed().as_secs_f64() * 1000.0 / f64::from(runs));
        let small = image::imageops::thumbnail(&scene, 640, 360);
        let start = std::time::Instant::now();
        for _ in 0..runs {
            let mut copy = small.clone();
            blur(&mut copy, 640.0 * CALM_SIGMA);
            std::hint::black_box(copy);
        }
        println!("  and the 640x360 blur: {:.2} ms", start.elapsed().as_secs_f64() * 1000.0 / f64::from(runs));
    }
}
