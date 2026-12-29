//! CPU mip chains for straight-alpha RGBA8 textures, and level selection.
//!
//! Every backend that accepts engine-built levels samples the same filtered
//! images, so a chain looks identical on OpenGL and the software renderer
//! (and on wgpu, Vulkan and Metal once they upload levels).
//!
//! Textures use straight (non-premultiplied) alpha, and font sheets and icon
//! atlases keep arbitrary colour (usually white or black) in transparent
//! texels. A plain average would mix that colour into the edge of every
//! glyph (dark or light fringes once minified), so colour is averaged
//! weighted by alpha. Where a footprint is fully transparent the plain
//! colour average is kept, which leaves a uniform transparent colour as it
//! was and keeps bilinear and trilinear filtering against such texels clean.
//!
//! Level `k` is `max(1, floor(w / 2^k))` by `max(1, floor(h / 2^k))`, as GL
//! and Vulkan size them. Each level is a box filter of the one above it;
//! for an odd side the footprint of one texel spans 2 + 1/n source texels
//! with fractional edge weights, so no source texel is skipped or doubled.

/// Upper bound on a chain's level count, base included (a 32768 px side).
pub const MAX_MIP_LEVELS: u8 = 16;

/// One level of a mip chain below the base image: tightly packed RGBA8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MipLevel {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Size of level `level` of a `width` x `height` texture.
#[must_use]
pub const fn mip_level_size(width: u32, height: u32, level: u32) -> (u32, u32) {
    let w = width >> level;
    let h = height >> level;
    (if w == 0 { 1 } else { w }, if h == 0 { 1 } else { h })
}

/// Levels (base included) of a full chain for `width` x `height`, capped at
/// `max_levels`. A cap of 0 or 1 means the base level only.
#[must_use]
pub const fn mip_level_count(width: u32, height: u32, max_levels: u8) -> u8 {
    let side = if width > height { width } else { height };
    if side == 0 || max_levels <= 1 {
        return 1;
    }
    let full = (u32::BITS - side.leading_zeros()) as u8;
    let full = if full > MAX_MIP_LEVELS { MAX_MIP_LEVELS } else { full };
    if full < max_levels { full } else { max_levels }
}

/// The levels below `base` (`width` x `height`, RGBA8) of a chain with
/// `levels` levels in all, base included; empty for 0 or 1.
///
/// # Panics
/// Panics if `base` is not `width * height * 4` bytes.
#[must_use]
pub fn build_mip_chain_rgba8(base: &[u8], width: u32, height: u32, levels: u8) -> Vec<MipLevel> {
    assert_eq!(base.len(), width as usize * height as usize * 4, "RGBA8 base size");
    let levels = mip_level_count(width, height, levels);
    let mut chain: Vec<MipLevel> = Vec::with_capacity(usize::from(levels.saturating_sub(1)));
    for _ in 1..levels {
        let (src, sw, sh) = chain
            .last()
            .map_or((base, width, height), |level| (level.pixels.as_slice(), level.width, level.height));
        chain.push(downsample_rgba8(src, sw, sh));
    }
    chain
}

/// One level down from `src` (`sw` x `sh`, RGBA8), alpha weighted.
///
/// # Panics
/// Panics if `src` is not `sw * sh * 4` bytes.
#[must_use]
pub fn downsample_rgba8(src: &[u8], sw: u32, sh: u32) -> MipLevel {
    assert_eq!(src.len(), sw as usize * sh as usize * 4, "RGBA8 source size");
    let (dw, dh) = mip_level_size(sw, sh, 1);
    let mut pixels = vec![0u8; dw as usize * dh as usize * 4];
    if sw == dw * 2 && sh == dh * 2 {
        downsample_even(src, sw as usize, &mut pixels, dw as usize, dh as usize);
    } else {
        downsample_general(src, sw, sh, &mut pixels, dw, dh);
    }
    MipLevel { width: dw, height: dh, pixels }
}

/// Exact 2x2 boxes in integer arithmetic (both sides even).
fn downsample_even(src: &[u8], sw: usize, dst: &mut [u8], dw: usize, dh: usize) {
    let stride = sw * 4;
    for y in 0..dh {
        let row0 = &src[2 * y * stride..][..stride];
        let row1 = &src[(2 * y + 1) * stride..][..stride];
        let out = &mut dst[y * dw * 4..][..dw * 4];
        for x in 0..dw {
            let o = 8 * x;
            let texels = [&row0[o..o + 4], &row0[o + 4..o + 8], &row1[o..o + 4], &row1[o + 4..o + 8]];
            let alpha: u32 = texels.iter().map(|t| u32::from(t[3])).sum();
            let px = &mut out[4 * x..4 * x + 4];
            for c in 0..3 {
                let weighted: u32 = texels.iter().map(|t| u32::from(t[c]) * u32::from(t[3])).sum();
                px[c] = (weighted + alpha / 2).checked_div(alpha).map_or_else(
                    || ((texels.iter().map(|t| u32::from(t[c])).sum::<u32>() + 2) / 4) as u8,
                    |value| value as u8,
                );
            }
            px[3] = ((alpha + 2) / 4) as u8;
        }
    }
}

/// Source texels and weights (summing to 1) under destination texel `i` of
/// `d` along an axis of `s` source texels, `s` in `[2d, 2d + 1]` or `d = s = 1`.
fn footprint(i: u32, s: u32, d: u32) -> ([u32; 3], [f32; 3], usize) {
    let scale = f64::from(s) / f64::from(d);
    let start = f64::from(i) * scale;
    let end = f64::from(i + 1) * scale;
    let mut texels = [0; 3];
    let mut weights = [0.0; 3];
    let mut n = 0;
    let mut j = start.floor() as u32;
    while f64::from(j) < end && j < s && n < 3 {
        let w = end.min(f64::from(j + 1)) - start.max(f64::from(j));
        if w > 1e-9 {
            texels[n] = j;
            weights[n] = (w / scale) as f32;
            n += 1;
        }
        j += 1;
    }
    (texels, weights, n)
}

fn downsample_general(src: &[u8], sw: u32, sh: u32, dst: &mut [u8], dw: u32, dh: u32) {
    let columns: Vec<_> = (0..dw).map(|x| footprint(x, sw, dw)).collect();
    for y in 0..dh {
        let (rows, row_weights, nrows) = footprint(y, sh, dh);
        for (x, (cols, col_weights, ncols)) in columns.iter().enumerate() {
            let (mut alpha, mut weighted, mut plain) = (0.0f32, [0.0f32; 3], [0.0f32; 3]);
            for r in 0..nrows {
                for c in 0..*ncols {
                    let w = row_weights[r] * col_weights[c];
                    let t = &src[(rows[r] as usize * sw as usize + cols[c] as usize) * 4..][..4];
                    let a = f32::from(t[3]);
                    alpha += w * a;
                    for k in 0..3 {
                        weighted[k] += w * a * f32::from(t[k]);
                        plain[k] += w * f32::from(t[k]);
                    }
                }
            }
            let px = &mut dst[(y as usize * dw as usize + x) * 4..][..4];
            for k in 0..3 {
                let value = if alpha > 0.0 { weighted[k] / alpha } else { plain[k] };
                px[k] = (value + 0.5).clamp(0.0, 255.0) as u8;
            }
            px[3] = (alpha + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
}

/// `log2` of the texel footprint of one screen pixel for an affinely mapped
/// triangle (the GL `lambda` before bias): `p` holds screen `x, y` and
/// normalised `u, v` per vertex, for a `tex_w` x `tex_h` base level.
/// Degenerate triangles report 0 (base level).
#[must_use]
pub fn triangle_lod(p: [[f32; 4]; 3], tex_w: u32, tex_h: u32) -> f32 {
    let [x0, y0, u0, v0] = p[0];
    let (e1x, e1y, du1, dv1) = (p[1][0] - x0, p[1][1] - y0, p[1][2] - u0, p[1][3] - v0);
    let (e2x, e2y, du2, dv2) = (p[2][0] - x0, p[2][1] - y0, p[2][2] - u0, p[2][3] - v0);
    let det = e1x.mul_add(e2y, -(e2x * e1y));
    if !det.is_finite() || det.abs() < 1e-12 {
        return 0.0;
    }
    let inv = 1.0 / det;
    let (w, h) = (tex_w as f32, tex_h as f32);
    let dudx = du1.mul_add(e2y, -(du2 * e1y)) * inv * w;
    let dvdx = dv1.mul_add(e2y, -(dv2 * e1y)) * inv * h;
    let dudy = du2.mul_add(e1x, -(du1 * e2x)) * inv * w;
    let dvdy = dv2.mul_add(e1x, -(dv1 * e2x)) * inv * h;
    let rho = dudx.hypot(dvdx).max(dudy.hypot(dvdy));
    if rho.is_finite() && rho > 0.0 { rho.log2() } else { 0.0 }
}

/// The level pair a trilinear (`linear`) or nearest-level lookup reads for
/// `lambda + bias` on a chain of `levels` levels: `(level, weight of
/// level + 1)`. Magnification (`<= 0`) reads the base level only, as GL does
/// for a linear magnification filter.
#[must_use]
pub fn select_mip(lambda: f32, bias: f32, levels: u8, linear: bool) -> (usize, f32) {
    let last = usize::from(levels.max(1) - 1);
    let lod = lambda + bias;
    if lod.is_nan() || lod <= 0.0 || last == 0 {
        return (0, 0.0);
    }
    if lod >= last as f32 {
        return (last, 0.0);
    }
    if linear {
        let level = lod.floor();
        (level as usize, lod - level)
    } else {
        // GL NEAREST_MIPMAP_*: the level nearest lod, ties toward the base.
        ((lod + 0.5).ceil() as usize - 1, 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let f = &f;
        (0..h).flat_map(|y| (0..w).flat_map(move |x| f(x, y))).collect::<Vec<_>>()
    }

    #[test]
    fn level_counts_follow_the_larger_side_and_cap() {
        assert_eq!(mip_level_count(512, 512, MAX_MIP_LEVELS), 10);
        assert_eq!(mip_level_count(1334, 290, MAX_MIP_LEVELS), 11);
        assert_eq!(mip_level_count(512, 512, 3), 3);
        assert_eq!(mip_level_count(512, 512, 0), 1);
        assert_eq!(mip_level_count(1, 1, 8), 1);
        assert_eq!(mip_level_size(1334, 290, 3), (166, 36));
        assert_eq!(mip_level_size(5, 3, 4), (1, 1));
    }

    #[test]
    fn transparent_colour_never_darkens_edges() {
        // White ink next to transparent black: a plain average would give grey.
        let base = rgba(4, 2, |x, _| if x < 1 { [255, 255, 255, 255] } else { [0, 0, 0, 0] });
        let level = downsample_rgba8(&base, 4, 2);
        assert_eq!((level.width, level.height), (2, 1));
        assert_eq!(&level.pixels[..4], &[255, 255, 255, 128]);
        // Fully transparent footprints keep their plain colour average.
        assert_eq!(&level.pixels[4..], &[0, 0, 0, 0]);
    }

    #[test]
    fn odd_sides_weight_every_texel_once() {
        let base = rgba(3, 1, |x, _| [[30, 60, 90][x as usize], 0, 0, 255]);
        let level = downsample_rgba8(&base, 3, 1);
        assert_eq!((level.width, level.height), (1, 1));
        assert_eq!(level.pixels, vec![60, 0, 0, 255]);
        let base = rgba(5, 5, |x, y| [((x + y) * 20) as u8, 0, 0, 255]);
        let level = downsample_rgba8(&base, 5, 5);
        assert_eq!((level.width, level.height), (2, 2));
        // Symmetric weights: the two halves average to the overall mean (80).
        let mean: u32 = level.pixels.chunks(4).map(|p| u32::from(p[0])).sum::<u32>() / 4;
        assert!((79..=81).contains(&mean), "{mean}");
    }

    #[test]
    fn chain_reaches_one_texel_with_preserved_coverage() {
        let base = rgba(64, 16, |x, y| [255, 255, 255, if (x + y) % 2 == 0 { 255 } else { 0 }]);
        let chain = build_mip_chain_rgba8(&base, 64, 16, MAX_MIP_LEVELS);
        assert_eq!(chain.len(), 6);
        let last = chain.last().unwrap();
        assert_eq!((last.width, last.height), (1, 1));
        assert_eq!(&last.pixels, &[255, 255, 255, 128]);
        assert!(build_mip_chain_rgba8(&base, 64, 16, 1).is_empty());
    }

    #[test]
    fn lod_matches_screen_scale() {
        // A 256-texel quad drawn 64 px wide: 4x minification, lambda 2.
        let tri = [[0.0, 0.0, 0.0, 0.0], [64.0, 0.0, 1.0, 0.0], [0.0, 64.0, 0.0, 1.0]];
        assert!((triangle_lod(tri, 256, 256) - 2.0).abs() < 1e-5);
        // Rotation and winding do not matter.
        let rot = [[0.0, 0.0, 0.0, 0.0], [0.0, 64.0, 1.0, 0.0], [-64.0, 0.0, 0.0, 1.0]];
        assert!((triangle_lod(rot, 256, 256) - 2.0).abs() < 1e-5);
        // Anisotropic: the longer footprint wins.
        assert!((triangle_lod(tri, 1024, 256) - 4.0).abs() < 1e-5);
        assert_eq!(triangle_lod([[0.0; 4]; 3], 256, 256), 0.0);
    }

    #[test]
    fn selection_matches_gl_rules() {
        assert_eq!(select_mip(-1.0, 0.0, 8, true), (0, 0.0));
        assert_eq!(select_mip(0.4, -0.5, 8, true), (0, 0.0));
        assert_eq!(select_mip(2.25, 0.0, 8, true), (2, 0.25));
        assert_eq!(select_mip(9.0, 0.0, 4, true), (3, 0.0));
        assert_eq!(select_mip(5.0, 0.0, 1, true), (0, 0.0));
        assert_eq!(select_mip(1.4, 0.0, 8, false), (1, 0.0));
        assert_eq!(select_mip(1.6, 0.0, 8, false), (2, 0.0));
    }
}
