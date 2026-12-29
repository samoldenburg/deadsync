//! Proto's surfaces drawn by a shader (`shade.wgsl`): slanted plates, chart
//! columns, foil, stars and the judgment tube, each with exact one-pixel
//! edges and glows that fade inside the quad they are drawn on.
//!
//! [`push`] draws a [`Surface`] when the renderer runs theme shaders
//! ([`enabled`]); callers keep their mesh drawing for when it does not.
//! [`cpu`] is the same shader in Rust for the software renderer, function for
//! function; change both together.

use crate::design::{Rect, Rgb};
use deadlib_present::actors::Actor;
use deadlib_render_core::{INVALID_TEXTURE_HANDLE, TextureHandle};
use deadlib_render_core::shader::{CpuFrag, ShaderBlend, ShaderId, ShaderParams, ShaderSource, ShaderVertex};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub const SURFACE: ShaderId = ShaderId::named("proto/surface");
const WGSL: &str = include_str!("shade.wgsl");

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Whether [`push`] draws (the host registered the shader).
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// The shaders to register with the renderer.
pub fn sources() -> Vec<ShaderSource> {
    vec![ShaderSource { id: SURFACE, name: "proto/surface".to_owned(), wgsl: WGSL.to_owned(), cpu: Arc::new(cpu) }]
}

#[derive(Clone, Copy, Debug)]
pub enum Shape {
    /// Top edge shifted `lean` right.
    Slant(f32),
    /// Top cut by this much, rising to the right.
    Cut(f32),
    Round(f32),
    /// Inner radius as a fraction of the outer.
    Star(f32),
}

#[derive(Clone, Copy, Debug)]
pub enum Material {
    Flat([f32; 4]),
    /// The difficulty slab: `lit` across the choice (centre and half-width
    /// across the slab), `base` elsewhere.
    Slab { lit: Rgb, base: Rgb, alpha: f32, centre: f32, reach: f32, open: f32, skew: f32, pointer: f32, film: f32 },
    Column { top: Rgb, body: Rgb, emission: f32, alpha: f32 },
    Foil { colour: Rgb, highlight: Rgb, flash: f32, glow: f32 },
    Rim { rim: [f32; 4], inside: Rgb, gold: bool, flash: f32, glow: f32 },
    Star { top: [f32; 4], bottom: Rgb, glow: f32 },
    /// Segment ends across the tube (the last runs to the end), filled to
    /// `fill` with a light at the filling edge.
    Tube { ends: [f32; 7], fill: f32, glow: f32, lead: f32 },
    /// Thick glass over the live scene ([`crate::live_glass`]), `uv` its
    /// corners there. Its rim, `depth` wide, bends what is behind by up to
    /// `bend` canvas pixels; `water` is light rippling through it.
    Glass { uv: [f32; 4], depth: f32, bend: f32, water: f32, water_colour: Rgb, show: f32, tint: [f32; 4], edge: Rgb, lift: f32 },
    /// Light round the shape that drifts between two colours; adds only.
    EdgeLight { colours: [Rgb; 2], strength: f32 },
    /// The screen carried off by one lens wave from `origin`, `through` 0-1.
    Ripple { origin: [f32; 2], through: f32, bend: f32, colour: Rgb, behind: Rgb },
}

/// Scene-wide inputs every surface sees.
#[derive(Clone, Copy, Debug, Default)]
pub struct Light {
    pub time: f32,
    /// Pointer tilt, -1 to 1 each way.
    pub tilt: [f32; 2],
    /// The music's loudness, 0-1.
    pub level: f32,
}

/// Draw `shape` over `r` with `material`; `margin` is how far past the
/// shape its glow may reach.
#[allow(clippy::too_many_arguments)]
pub fn push(actors: &mut Vec<Actor>, r: Rect, shape: Shape, material: Material, margin: f32, alpha: f32, light: Light, z: i16) {
    if r.w <= 0.0 || r.h <= 0.0 || alpha <= 0.0 {
        return;
    }
    let (shape_id, lean) = match shape {
        Shape::Slant(l) => (0.0, l),
        Shape::Cut(c) => (1.0, c.min(r.h)),
        Shape::Round(radius) => (2.0, radius.min(r.w * 0.5).min(r.h * 0.5)),
        Shape::Star(ratio) => (3.0, ratio),
    };
    let rgba = |c: Rgb, a: f32| [c[0], c[1], c[2], a];
    // The glow's fade runs over the margin, so it cannot be nothing.
    let margin = margin.max(0.01);
    let zero = [0.0; 4];
    let (id, a, b, m0, m1, m2) = match material {
        Material::Flat(c) => (0.0, c, zero, zero, zero, zero),
        Material::Slab { lit, base, alpha, centre, reach, open, skew, pointer, film } => {
            (3.0, rgba(lit, alpha), rgba(base, 1.0), [centre, reach, open, skew], [pointer, film, 0.0, 0.0], zero)
        }
        Material::Column { top, body, emission, alpha } => (4.0, rgba(top, 1.0), rgba(body, 1.0), [emission, alpha, 0.0, 0.0], zero, zero),
        Material::Foil { colour, highlight, flash, glow } => (5.0, rgba(colour, 1.0), rgba(highlight, 1.0), [flash, glow, 0.0, 0.0], zero, zero),
        Material::Rim { rim, inside, gold, flash, glow } => {
            (6.0, rim, rgba(inside, 1.0), [if gold { 1.0 } else { 0.0 }, flash, glow, 0.0], zero, zero)
        }
        Material::Star { top, bottom, glow } => (7.0, top, rgba(bottom, 1.0), [glow, 0.0, 0.0, 0.0], zero, zero),
        Material::Tube { ends, fill, glow, lead } => {
            (8.0, zero, zero, [fill, glow, lead, 0.0], [ends[0], ends[1], ends[2], ends[3]], [ends[4], ends[5], ends[6], 0.0])
        }
        Material::Glass { uv, depth, bend, water, water_colour, show, tint, edge, lift } => {
            (9.0, tint, rgba(edge, lift), [depth, bend, water, show], uv, rgba(water_colour, 0.0))
        }
        Material::EdgeLight { colours, strength } => (10.0, rgba(colours[0], 1.0), rgba(colours[1], 1.0), [strength, 0.0, 0.0, 0.0], zero, zero),
        Material::Ripple { origin, through, bend, colour, behind } => {
            (11.0, rgba(colour, 1.0), rgba(behind, 1.0), [origin[0], origin[1], through, bend], zero, zero)
        }
    };
    let textures = match material {
        Material::Glass { .. } => [crate::live_glass::OUTPUT, crate::live_glass::SCENE],
        Material::Ripple { .. } => [crate::live_glass::FRAME, INVALID_TEXTURE_HANDLE],
        _ => [INVALID_TEXTURE_HANDLE; 2] as [TextureHandle; 2],
    };
    let params: ShaderParams = [
        [r.w, r.h, lean, margin],
        [shape_id, id, crate::design::hairline(), light.time],
        a,
        b,
        m0,
        m1,
        [light.tilt[0], light.tilt[1], light.level, alpha],
        m2,
    ];
    let (x0, y0, x1, y1) = (-margin, -margin, r.w + margin, r.h + margin);
    let v = |x: f32, y: f32| ShaderVertex { pos: [x, y], local: [x, y], tint: [1.0; 4] };
    let quad = [v(x0, y0), v(x1, y0), v(x1, y1), v(x0, y0), v(x1, y1), v(x0, y1)];
    actors.push(Actor::Shaded {
        offset: [r.x, r.y],
        shader: SURFACE,
        vertices: Arc::from(quad.as_slice()),
        params,
        textures,
        blend: ShaderBlend::Over,
        tint: [1.0; 4],
        visible: true,
        z,
    });
}

// ---- the shader in Rust ----------------------------------------------------

type V2 = [f32; 2];
type V3 = [f32; 3];

const JUDGE: [V3; 7] = [
    [0.129, 0.800, 0.910],
    [0.950, 0.960, 0.980],
    [0.886, 0.612, 0.094],
    [0.400, 0.788, 0.333],
    [0.706, 0.361, 1.000],
    [0.788, 0.522, 0.369],
    [1.000, 0.188, 0.188],
];

fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}
fn mix(a: f32, b: f32, t: f32) -> f32 {
    (b - a).mul_add(t, a)
}
fn mix3(a: V3, b: V3, t: f32) -> V3 {
    [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t)]
}
fn add3(a: V3, k: f32) -> V3 {
    [a[0] + k, a[1] + k, a[2] + k]
}
fn scale3(a: V3, k: f32) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp01((x - e0) / (e1 - e0));
    t * t * (3.0 - 2.0 * t)
}
fn gauss(x: f32) -> f32 {
    (-x * x).exp()
}
fn hash2(p: V2) -> f32 {
    let x = (p[0] * 127.1 + p[1] * 311.7).sin() * 43_758.547;
    x - x.floor()
}
fn len2(q: V2) -> f32 {
    q[0].hypot(q[1])
}
fn sdf_box(q: V2) -> f32 {
    len2([q[0].max(0.0), q[1].max(0.0)]) + q[0].max(q[1]).min(0.0)
}
fn sd_para(p: V2, w: f32, h: f32, lean: f32) -> (f32, f32) {
    let xs = p[0] - lean * (h - p[1]) / h;
    let k = h / (h * h + lean * lean).sqrt();
    (sdf_box([(-xs).max(xs - w) * k, (-p[1]).max(p[1] - h)]), xs)
}
fn sd_cut(p: V2, w: f32, h: f32, cut: f32) -> f32 {
    let dt = (cut * (1.0 - p[0] / w) - p[1]) * w / (w * w + cut * cut).sqrt();
    sdf_box([(-p[0]).max(p[0] - w), dt.max(p[1] - h)])
}
fn sd_round(p: V2, w: f32, h: f32, r: f32) -> f32 {
    let q = [(p[0] - w * 0.5).abs() - w * 0.5 + r, (p[1] - h * 0.5).abs() - h * 0.5 + r];
    sdf_box(q) - r
}
fn sd_star(p: V2, r: f32, rf: f32) -> f32 {
    let k1 = [0.809_017_f32, -0.587_785_25];
    let k2 = [-k1[0], k1[1]];
    let dot = |a: V2, b: V2| a[0] * b[0] + a[1] * b[1];
    let mut p = [p[0].abs(), p[1]];
    let t = 2.0 * dot(k1, p).max(0.0);
    p = [p[0] - t * k1[0], p[1] - t * k1[1]];
    let t = 2.0 * dot(k2, p).max(0.0);
    p = [p[0] - t * k2[0], p[1] - t * k2[1]];
    p = [p[0].abs(), p[1] - r];
    let ba = [rf * -k1[1], rf * k1[0] - 1.0];
    let hh = (dot(p, ba) / dot(ba, ba)).clamp(0.0, r);
    let q = [p[0] - ba[0] * hh, p[1] - ba[1] * hh];
    len2(q) * (p[1] * ba[0] - p[0] * ba[1]).signum()
}
fn band(x: f32, a: f32, w: f32, px: f32) -> f32 {
    clamp01((x - a).min(a + w - x) / px + 0.5)
}

fn lorentz(x: f32, w: f32) -> f32 {
    w * w / w.mul_add(w, x * x)
}
fn screen_add(a: V3, b: V3) -> V3 {
    std::array::from_fn(|i| b[i].mul_add(1.0 - a[i].min(1.0), a[i]))
}
fn caustic(p: V2, time: f32) -> f32 {
    let mut k = [p[0] * 0.036, p[1] * 0.036];
    let mut a = 0.0;
    for i in 0..4 {
        let n = i as f32;
        let step = [(k[1] * 1.35 + time * 0.35 + n * 1.7).sin(), (k[0] * 1.2 - time * 0.28 + n * 2.3).cos()];
        k = [step[0].mul_add(0.62, k[0]), step[1].mul_add(0.62, k[1])];
        a += 0.07 / (0.07 + (k[0] * 0.9 + k[1] * 0.8 + n).sin().abs());
    }
    a *= 0.25;
    smoothstep(0.16, 0.62, a).mul_add(1.5, smoothstep(0.45, 0.9, a))
}

/// `shade` from shade.wgsl, for the software renderer.
#[allow(clippy::too_many_lines)]
pub fn cpu(f: &CpuFrag<'_>) -> [f32; 4] {
    let pp = f.params;
    let [w, h, lean, margin] = pp[0];
    let shape = pp[1][0] as i32;
    let material = pp[1][1] as i32;
    let px = pp[1][2];
    let time = pp[1][3];
    let (ca, cb, m0, m1, m2) = (pp[2], pp[3], pp[4], pp[5], pp[7]);
    let tilt = [pp[6][0], pp[6][1]];
    let level = pp[6][2];
    let alpha = pp[6][3];
    let p = f.local;
    let rgb = |c: [f32; 4]| [c[0], c[1], c[2]];
    let tap = |slot: usize, uv: V2| rgb((f.sample)(slot, uv.map(|c| c.clamp(0.003, 0.997))));

    let (d, xs) = match shape {
        0 => sd_para(p, w, h, lean),
        1 => (sd_cut(p, w, h, lean), p[0]),
        2 => (sd_round(p, w, h, lean), p[0]),
        _ => (sd_star([p[0] - w * 0.5, -(p[1] - h * 0.5)], w * 0.5, lean), p[0]),
    };
    let cov = clamp01(0.5 - d / px);
    let v = clamp01(p[1] / h);
    let u = clamp01(xs / w);
    let dout = d.max(0.0);
    let outside = if d >= 0.0 { 1.0 } else { 0.0 };
    let mut col = [0.0; 3];
    let mut a = cov;
    let mut glow = [0.0; 3];

    match material {
        0 => {
            col = rgb(ca);
            a = cov * ca[3];
        }
        3 => {
            let [c, reach, k, skew] = m0;
            let dd = ((xs - c).abs() - reach * 0.75).max(0.0) / reach.mul_add(0.9, 18.0);
            let s = (-dd * dd * 2.2).exp() * k;
            let lit = scale3(rgb(ca), mix(1.2, 0.78, v));
            let base = scale3(rgb(cb), mix(1.3, 0.8, v));
            col = mix3(base, lit, s);
            col = add3(col, gauss((xs - c) / (reach * 0.85)) * (1.0 - v) * k * 0.12);
            col = add3(col, 0.09 * (1.0 - smoothstep(0.44, 0.5, v)));
            col = add3(col, 0.14 * gauss((xs - m1[0]) / 48.0) * (1.0 - smoothstep(0.0, 0.55, v)));
            let film = m1[1] * s;
            let fu = (xs - c) / (reach * 2.0);
            let ph = fu * 0.95 + v * 0.28 + tilt[0] * 0.75 + tilt[1] * 0.4;
            let lum = col[0] * 0.3 + col[1] * 0.6 + col[2] * 0.1;
            let film_col: V3 = std::array::from_fn(|i| {
                let spectrum = 0.5f32.mul_add((std::f32::consts::TAU * (ph + [0.0, 0.33, 0.67][i])).cos(), 0.5);
                mix(col[i], lum, 0.4) * 0.85f32.mul_add(spectrum, 0.6)
            });
            col = mix3(col, film_col, film);
            let hot = [(fu - tilt[0] * 0.45) / 0.16, (v - 0.3 - tilt[1] * 0.2) / 0.6];
            col = add3(col, 0.35 * film * (-(hot[0] * hot[0] + hot[1] * hot[1])).exp());
            let x2 = xs - skew * (h - p[1]) / h;
            let lead = c - reach;
            col = mix3(col, [1.0; 3], band(x2, lead + 6.0, 3.5, px) * 0.8 * k);
            col = mix3(col, [1.0; 3], band(x2, lead + 12.5, 1.8, px) * 0.5 * k);
            col = add3(col, 0.22 * clamp01(1.0 - p[1] / 2.5f32.mul_add(px, 0.5)));
            col = scale3(col, 1.0 - 0.3 * clamp01(1.0 - (h - p[1]) / 1.3));
            col = mix3(col, mix3(rgb(ca), [1.0; 3], 0.55), clamp01(1.0 - (d + 0.45).abs() / 0.55) * 0.5);
            a = cov * ca[3];
            let near = gauss((xs - c) / (reach * 1.5));
            glow = scale3(rgb(ca), (-dout / 9.0).exp() * 0.5 * k * near * 0.5f32.mul_add(level, 0.75) * outside);
        }
        4 => {
            let top = lean * (1.0 - p[0] / w);
            let t = p[1] - top;
            col = mix3(rgb(ca), rgb(cb), smoothstep(0.0, 10.0, t));
            let seam = if t >= -0.25 { 1.0 } else { 0.0 };
            col = mix3(col, [1.0; 3], clamp01(1.0 - t / 1.6f32.mul_add(px, 0.2)) * 0.6 * seam);
            col = scale3(col, 0.1f32.mul_add(smoothstep(0.0, 1.8, p[0]) * smoothstep(0.0, 1.8, w - p[0]), 0.9));
            let e = m0[0];
            col = scale3(col, e.mul_add(0.35, 1.0));
            a = cov * m0[1];
            glow = scale3(rgb(cb), (-dout / 5.0).exp() * e * 0.55 * outside);
        }
        5 => {
            let t = time.mul_add(0.012, tilt[1].mul_add(0.4, tilt[0].mul_add(0.7, u * 0.9 - v * 0.45)));
            let ir: V3 = std::array::from_fn(|i| 0.5f32.mul_add((std::f32::consts::TAU * t.mul_add(1.4, [0.0, 0.33, 0.67][i])).cos(), 0.5));
            let base = scale3(mix3(rgb(cb), rgb(ca), smoothstep(0.0, 0.6, v)), mix(1.0, 0.72, smoothstep(0.5, 1.0, v)));
            col = mix3(base, std::array::from_fn(|i| base[i].mul_add(0.55, ir[i] * 0.6)), 0.3);
            col = scale3(col, 0.09f32.mul_add(hash2([(p[1] * 1.8).floor(), 3.0]), 0.95));
            let sp = [tilt[0].mul_add(0.45, 0.5) * w, tilt[1].mul_add(-0.22, 0.28) * h];
            let sq = [(xs - sp[0]) / (w * 0.24), (p[1] - sp[1]) / (h * 0.55)];
            col = add3(col, 0.42 * (-(sq[0] * sq[0] + sq[1] * sq[1])).exp());
            col = add3(col, 0.15 * (1.0 - smoothstep(0.44, 0.5, v)));
            col = mix3(col, [1.0; 3], band(xs, w * 0.15, w * 0.055, px) * 0.55);
            col = mix3(col, [1.0; 3], band(xs, w * 0.235, w * 0.022, px) * 0.35);
            col = mix3(col, [1.0; 3], clamp01(1.0 - (d + 0.45).abs() / 0.6) * 0.5);
            col = add3(col, m0[0] * 0.55);
            glow = scale3(rgb(ca), (-dout / 4.5f32.mul_add(level, 6.5)).exp() * m0[1].mul_add(0.5f32.mul_add(level, 0.5), m0[0] * 1.6) * outside);
        }
        6 => {
            let rimw = 0.75;
            let rm = clamp01((d + rimw) / px + 0.5);
            let inside = add3(scale3(rgb(cb), mix(1.45, 0.75, v)), 0.045 * (1.0 - smoothstep(0.44, 0.5, v)));
            let mut rc = rgb(ca);
            if m0[0] > 0.5 {
                rc = add3(scale3(rc, mix(1.25, 0.72, v)), 0.45 * gauss((xs - tilt[0].mul_add(0.45, 0.5) * w) / (w * 0.16)));
            }
            col = mix3(inside, rc, rm * ca[3]);
            col = add3(col, m0[1] * 0.4);
            glow = scale3(rgb(ca), (-dout / 4.0).exp() * (m0[1] + m0[2]) * outside);
        }
        7 => {
            col = mix3(rgb(ca), rgb(cb), v);
            col = add3(col, 0.4 * gauss((p[0] / w - tilt[0].mul_add(0.4, 0.5)) / 0.25) * (1.0 - v));
            col = scale3(col, 0.18f32.mul_add(clamp01(-d / 0.9), 0.82));
            a = cov * ca[3];
            glow = scale3(rgb(cb), (-dout / 2.2).exp() * m0[0] * outside);
        }
        8 => {
            let ends = [m1[0], m1[1], m1[2], m1[3], m2[0], m2[1], m2[2]];
            let sc = ends.iter().position(|&e| xs < e).map_or(JUDGE[6], |i| JUDGE[i]);
            let shade_v = 0.5f32.mul_add(gauss((v - 0.36) / 0.24), 0.7);
            let filled = add3(scale3(sc, shade_v), 0.2 * gauss((v - 0.3) / 0.12));
            let fm = clamp01((m0[0] - xs) / px + 0.5);
            col = mix3([0.075; 3], filled, fm);
            a = cov * mix(0.7, 1.0, fm);
            col = add3(col, 0.7 * gauss((xs - m0[0]) / 3.0) * m0[2] * fm);
            glow = scale3(sc, (-dout / 3.5).exp() * m0[1] * fm * outside);
        }
        9 => {
            let [depth, bend, water, show] = m0;
            let round = lean.max(depth);
            let c = [p[0] - w * 0.5, p[1] - h * 0.5];
            let q = [c[0].abs() - w * 0.5 + round, c[1].abs() - h * 0.5 + round];
            let m = [q[0].max(0.0), q[1].max(0.0)];
            let n = if m[0] + m[1] > 0.0 {
                [m[0] / len2(m), m[1] / len2(m)]
            } else if q[0] > q[1] {
                [1.0, 0.0]
            } else {
                [0.0, 1.0]
            };
            let n = [n[0] * c[0].signum(), n[1] * c[1].signum()];
            let t = clamp01(1.0 + sd_round(p, w, h, round) / depth);
            let b = (1.0 - (1.0 - t * t).max(0.0).sqrt()) * bend;
            let per = [(m1[2] - m1[0]) / w, (m1[3] - m1[1]) / h];
            let uv = [p[0].mul_add(per[0], m1[0]), p[1].mul_add(per[1], m1[1])];
            let bent: V3 = std::array::from_fn(|i| {
                let k = b * [0.72, 1.0, 1.32][i];
                tap(1, [(n[0] * k).mul_add(per[0], uv[0]), (n[1] * k).mul_add(per[1], uv[1])])[i]
            });
            col = scale3(mix3(tap(0, uv), bent, smoothstep(0.0, 0.35, t)), show);
            col = mix3(col, rgb(ca), ca[3] * (1.0 - 0.3 * t * t));
            col = mix3(col, [1.0; 3], 0.04f32.mul_add(cb[3], 0.045) * (1.0 - v));
            if water > 0.0 {
                let k = caustic([uv[0] / per[0], uv[1] / per[1]], time) * (-p[1] / 67.0).exp() * water * 0.3f32.mul_add(level, 0.34);
                col = screen_add(col, scale3(rgb(m2), k));
            }
            let face = n[0] * -0.330 + n[1] * -0.944;
            let lit = 0.07 + 0.36 * face.max(0.0) + 0.14 * (-face).max(0.0) + 0.08 * cb[3];
            let k = lorentz(d + 0.55, 0.6) * lit + 0.03 * t * t;
            col = std::array::from_fn(|i| cb[i].mul_add(k, col[i]));
        }
        10 => {
            let s = ((p[1] - h * 0.5) / (h * 1.4)).atan2((p[0] - w * 0.5) / w);
            let tone = mix3(rgb(ca), rgb(cb), 0.5f32.mul_add((s + time * 0.42).sin(), 0.5));
            let amp = 0.38f32.mul_add((s * 2.0 - time * 0.31).sin(), 0.62);
            let (spread, k) = if d > 0.0 { (4.0f32.mul_add(level, 5.8), 1.15) } else { (2.2, 0.5) };
            let near = lorentz(d, spread) * (-d.abs() / 60.0).exp() * k;
            a = 0.0;
            glow = scale3(tone, m0[0] * (near * amp * 0.5f32.mul_add(level, 0.7) + 0.5 * lorentz(d, 0.55)));
        }
        11 => {
            let from = [p[0] - m0[0], p[1] - m0[1]];
            let front = len2(from) - m0[2] * 1060.0;
            let along = [from[0] + 1e-3, from[1] + 1e-3];
            let k = (-front * front / 1780.0).exp() * m0[3] * (front / 42.0).clamp(-1.6, 1.6).cos() * (1.0 - 0.5 * m0[2]) / len2(along);
            col = std::array::from_fn(|i| {
                let k = k * [0.92, 1.0, 1.08][i];
                tap(0, [(p[0] - along[0] * k) / w, (p[1] - along[1] * k) / h])[i]
            });
            col = mix3(col, rgb(cb), 1.0 - smoothstep(-276.0, 18.0, front));
            let k = lorentz(front, 7.0) * (-front.abs() / 98.0).exp() * (1.0 - m0[2]) * 0.6;
            col = std::array::from_fn(|i| ca[i].mul_add(k, col[i]));
            a = 1.0;
        }
        _ => {}
    }

    let fade = 1.0 - smoothstep(0.35 * margin, 0.92 * margin, dout);
    a *= alpha;
    let g = alpha * (1.0 - a) * fade;
    [col[0].mul_add(a, glow[0] * g), col[1].mul_add(a, glow[1] * g), col[2].mul_add(a, glow[2] * g), a]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frag(params: &ShaderParams, local: V2) -> [f32; 4] {
        let sample = |_: usize, _: V2| [1.0; 4];
        cpu(&CpuFrag { local, world: local, params, world_px: 0.5, sample: &sample })
    }

    #[test]
    fn judgment_colours_match_the_design() {
        for (shader, design) in JUDGE.iter().zip(crate::design::JUDGMENTS) {
            for (a, b) in shader.iter().zip(design) {
                assert!((a - b).abs() < 0.002, "{shader:?} vs {design:?}");
            }
        }
        // shade.wgsl carries the same table.
        for c in JUDGE {
            let line = format!("vec3<f32>({:.3}, {:.3}, {:.3})", c[0], c[1], c[2]);
            assert!(WGSL.contains(&line), "shade.wgsl lacks {line}");
        }
    }

    #[test]
    fn module_validates() {
        let source = deadlib_render_core::shader::module_source(WGSL);
        let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    }

    #[test]
    fn flat_slant_covers_inside_and_fades_at_edges() {
        let params: ShaderParams = [[40.0, 20.0, 6.0, 4.0], [0.0, 0.0, 0.5, 0.0], [1.0, 0.0, 0.0, 1.0], [0.0; 4], [0.0; 4], [0.0; 4], [0.0, 0.0, 0.0, 1.0], [0.0; 4]];
        assert_eq!(frag(&params, [20.0, 10.0]), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(frag(&params, [-3.0, 10.0])[3], 0.0);
        // On the slanted left edge at mid height (x = 3), half covered.
        let edge = frag(&params, [3.0, 10.0])[3];
        assert!((edge - 0.5).abs() < 0.05, "{edge}");
    }

    #[test]
    fn every_material_is_finite_without_a_margin() {
        let materials = [
            Material::Flat([1.0; 4]),
            Material::Glass { uv: [0.0, 0.0, 1.0, 1.0], depth: 8.0, bend: 14.0, water: 0.5, water_colour: [0.5; 3], show: 0.6, tint: [0.1, 0.1, 0.1, 0.5], edge: [1.0; 3], lift: 0.0 },
            Material::EdgeLight { colours: [[0.4, 0.5, 1.0], [0.8, 0.4, 1.0]], strength: 0.6 },
            Material::Ripple { origin: [60.0, 20.0], through: 0.0, bend: 20.0, colour: [1.0; 3], behind: [0.0; 3] },
        ];
        for material in materials {
            let mut actors = Vec::new();
            push(&mut actors, Rect::new(0.0, 0.0, 80.0, 40.0), Shape::Round(6.0), material, 0.0, 1.0, Light::default(), 0);
            let Some(Actor::Shaded { params, .. }) = actors.first() else { panic!("nothing drawn") };
            for (x, y) in [(0.0, 0.0), (40.0, 20.0), (60.0, 20.0), (80.0, 40.0), (1.0, 39.0)] {
                let out = frag(params, [x, y]);
                assert!(out.iter().all(|c| c.is_finite()), "{material:?} at {x},{y}: {out:?}");
            }
        }
    }

    #[test]
    fn glows_end_inside_the_quad() {
        let params: ShaderParams = [[40.0, 20.0, 6.0, 10.0], [0.0, 5.0, 0.5, 0.0], [0.2, 0.8, 0.9, 1.0], [0.6, 1.0, 1.0, 1.0], [0.0, 1.0, 0.0, 0.0], [0.0; 4], [0.0, 0.0, 1.0, 1.0], [0.0; 4]];
        let near = frag(&params, [20.0, -2.0]);
        assert!(near[3] == 0.0 && near[0] > 0.0, "{near:?}");
        let edge = frag(&params, [20.0, -9.5]);
        assert!(edge.iter().all(|&c| c < 1e-3), "{edge:?}");
    }
}
