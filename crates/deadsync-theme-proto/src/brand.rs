//! Service marks, drawn for Proto rather than scaled down from site art.
//!
//! ArrowCloud's logo is a white cloud whose bottom line turns up into an
//! upload arrow, wrapped in a black keyline and drop shadow so it lifts off
//! a light page. On Proto's dark glass the keyline vanishes and, scaled
//! from 600 px to under 30 with no mip levels, the art aliases. So the mark
//! is traced here as the same strokes (centre lines measured off the site's
//! 1196 px `ac-logo.png`), rendered as a signed distance field at a set of
//! sizes, and drawn from the size at or just above its size on screen, the
//! rule the font and icon tiers follow.

use crate::act;
use crate::design::{self as ds, Rgb};
use deadlib_present::actors::Actor;
use deadlib_image::{Rgba, RgbaImage};

/// Mark heights in device pixels; consecutive sizes differ by at most 1.4x.
const TIERS: [u32; 7] = [16, 22, 30, 40, 54, 74, 100];
const ARROWCLOUD: [&str; 7] = [
    "proto/brand/arrowcloud-16",
    "proto/brand/arrowcloud-22",
    "proto/brand/arrowcloud-30",
    "proto/brand/arrowcloud-40",
    "proto/brand/arrowcloud-54",
    "proto/brand/arrowcloud-74",
    "proto/brand/arrowcloud-100",
];

/// The traced strokes' extent in logo units (x0, y0, x1, y1), padded by
/// the stroke's half width.
const EXTENT: [f32; 4] = [100.0, 258.0, 1104.0, 930.0];
/// Width over height of the mark.
pub const ASPECT: f32 = (EXTENT[2] - EXTENT[0]) / (EXTENT[3] - EXTENT[1]);

type P = [f32; 2];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: P, b: P) -> f32 {
    a[0].mul_add(b[0], a[1] * b[1])
}

fn len(a: P) -> f32 {
    a[0].hypot(a[1])
}

fn circle(p: P, c: P, r: f32) -> f32 {
    len(sub(p, c)) - r
}

/// A round-capped stroke from `a` to `b`, `r` thick either side.
fn capsule(p: P, a: P, b: P, r: f32) -> f32 {
    let (pa, ba) = (sub(p, a), sub(b, a));
    let h = (dot(pa, ba) / dot(ba, ba)).clamp(0.0, 1.0);
    len([ba[0].mul_add(-h, pa[0]), ba[1].mul_add(-h, pa[1])]) - r
}

/// A round-capped arc of radius `r` round `c`, `hw` thick either side,
/// over screen angles (y down, radians) `from` to `to`.
fn arc(p: P, c: P, r: f32, from: f32, to: f32, hw: f32) -> f32 {
    let q = sub(p, c);
    let angle = q[1].atan2(q[0]);
    let within = if from <= to { angle >= from && angle <= to } else { angle >= from || angle <= to };
    if within {
        return (len(q) - r).abs() - hw;
    }
    let end = |a: f32| circle(p, [a.cos().mul_add(r, c[0]), a.sin().mul_add(r, c[1])], hw);
    end(from).min(end(to))
}

/// Distance to the ArrowCloud mark at logo point `q`.
fn arrowcloud_sdf(q: P) -> f32 {
    use std::f32::consts::{FRAC_PI_2, PI};
    const HW: f32 = 40.0;
    // The cloud: a dome over two side lobes, joined at the shoulders.
    let dome = arc(q, [600.0, 555.0], 255.0, -PI, 0.0, HW);
    let left = arc(q, [315.0, 715.0], 173.0, FRAC_PI_2, -FRAC_PI_2, HW);
    let right = arc(q, [896.0, 721.0], 166.0, -FRAC_PI_2, FRAC_PI_2, HW);
    let shoulders = capsule(q, [345.0, 555.0], [315.0, 542.0], HW).min(capsule(q, [855.0, 555.0], [896.0, 555.0], HW));
    // The base: open on the left, and on the right turning up into the arrow.
    let base = capsule(q, [315.0, 888.0], [505.0, 888.0], HW).min(capsule(q, [690.0, 887.0], [896.0, 887.0], HW));
    let bend = arc(q, [690.0, 797.0], 90.0, FRAC_PI_2, PI, HW);
    let stem = capsule(q, [600.0, 797.0], [600.0, 545.0], HW);
    let head = capsule(q, [600.0, 540.0], [497.0, 643.0], HW).min(capsule(q, [600.0, 540.0], [703.0, 643.0], HW));
    dome.min(left).min(right).min(shoulders).min(base).min(bend).min(stem).min(head)
}

fn arrowcloud(height: u32) -> RgbaImage {
    // One texel of clear border, so bilinear taps at the edge see nothing.
    let width = (height as f32 * ASPECT).ceil() as u32 + 2;
    let height_px = height + 2;
    let scale = height as f32 / (EXTENT[3] - EXTENT[1]);
    let ox = (width as f32 - (EXTENT[2] - EXTENT[0]) * scale) * 0.5;
    RgbaImage::from_fn(width, height_px, |x, y| {
        // Box-filter four samples per texel, so the smallest tiers keep
        // their thin strokes even rather than snapping to the grid.
        let mut a = 0.0;
        for (dx, dy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
            let q = [(x as f32 + dx - ox) / scale + EXTENT[0], (y as f32 + dy - 1.0) / scale + EXTENT[1]];
            a += (0.5 - arrowcloud_sdf(q) * scale * 2.0).clamp(0.0, 1.0) * 0.25;
        }
        Rgba([255, 255, 255, (a * 255.0).round() as u8])
    })
}

/// Every mark texture, keyed for the host to create at startup.
pub fn textures() -> Vec<(&'static str, RgbaImage)> {
    TIERS.iter().zip(ARROWCLOUD).map(|(&h, key)| (key, arrowcloud(h))).collect()
}

/// Draw the ArrowCloud mark `h` canvas pixels tall, centred on (`x`, `y`).
#[allow(clippy::too_many_arguments)]
pub fn arrowcloud_mark(actors: &mut Vec<Actor>, x: f32, y: f32, h: f32, color: Rgb, alpha: f32, z: i16) {
    if alpha <= 0.0 {
        return;
    }
    let [_, sy] = ds::device_scale();
    let device = h * sy;
    let tier = TIERS.iter().position(|&t| t as f32 >= device * 0.98).unwrap_or(TIERS.len() - 1);
    // The texture carries a one-texel border; draw it so the mark itself
    // spans `h`.
    let texel = h / TIERS[tier] as f32;
    let w = ((TIERS[tier] as f32 * ASPECT).ceil() + 2.0) * texel;
    let full_h = h + 2.0 * texel;
    let (left, top) = ds::snap(x - w * 0.5, y - full_h * 0.5);
    actors.push(act!(sprite(ARROWCLOUD[tier]):
        align(0.0, 0.0): xy(left, top): zoomto(w, full_h):
        diffuse(color[0], color[1], color[2], alpha): z(z)
    ));
}

#[cfg(test)]
mod tests {
    /// Writes each tier to `PROTO_BRAND_DIR` for inspection. Run with
    /// `cargo test -p deadsync-theme-proto -- --ignored brand`.
    #[test]
    #[ignore = "writes images for visual inspection"]
    fn write_brand_marks_for_inspection() {
        let Ok(dir) = std::env::var("PROTO_BRAND_DIR") else {
            return;
        };
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).expect("create dir");
        for (key, image) in super::textures() {
            let name = key.rsplit('/').next().expect("key has a name");
            deadlib_image_io::save_png(&dir.join(format!("{name}.png")), &image).expect("save mark");
        }
        // A large copy, to compare the trace against the site's art.
        deadlib_image_io::save_png(&dir.join("arrowcloud-600.png"), &super::arrowcloud(600)).expect("save large");
    }
}
