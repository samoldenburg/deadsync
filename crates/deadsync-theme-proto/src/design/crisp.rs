//! Antialiased shapes and resolution-matched text for the design system.
//!
//! The engine draws untextured quads with hard edges, has no MSAA on any
//! backend, and (except on Metal) never generates mip levels, so anything
//! drawn by minifying a large texture (font sheets, a 256 px circle cut into
//! corners) aliases. Everything here instead builds geometry whose edges
//! carry a one-device-pixel alpha ramp, sized for the current window, and
//! picks font sheets baked near the size they are shown at.
//!
//! Meshes depend only on shape size, radius and the window scale, never on
//! position or colour (colour is the actor tint), so they are cached and
//! shared between frames; a moving panel costs one `Arc` clone.

use super::{Mesh, Rect, Rgb};
use deadlib_assets::FontAssetSpec;
use deadlib_present::actors::{Actor, MeshEnvironment, MeshTexture, SizeSpec};
use deadlib_present::render::{
    BlendMode, CullMode, MeshSampler, MeshVertex, SamplerFilter, SamplerWrap, TextureHandle, TexturedMeshVertex,
};
use deadlib_present::space;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

// ---- scale ----------------------------------------------------------------

/// Device pixels per canvas pixel for the current window, per axis.
pub fn device_scale() -> [f32; 2] {
    let (pw, ph) = space::current_window_px();
    let (sw, sh) = (space::screen_width(), space::screen_height());
    if pw == 0 || ph == 0 || sw <= 0.0 || sh <= 0.0 {
        // Before a window exists: assume 1080p on the 854 x 480 canvas.
        return [1920.0 / 854.0, 1080.0 / 480.0];
    }
    [pw as f32 / sw, ph as f32 / sh]
}

/// One device pixel in canvas pixels: the width of every antialiased edge.
pub fn hairline() -> f32 {
    let [sx, sy] = device_scale();
    1.0 / sx.min(sy)
}

/// Round a canvas position to the nearest device pixel on each axis.
pub fn snap(x: f32, y: f32) -> (f32, f32) {
    let [sx, sy] = device_scale();
    ((x * sx).round() / sx, (y * sy).round() / sy)
}

// ---- text -----------------------------------------------------------------

/// Sheet ems (in device pixels) each UI face is baked at, besides the 132 px
/// base sheet. Consecutive tiers differ by at most 1.4x, so with bilinear
/// filtering a glyph is never minified past the point where it aliases.
pub const FONT_TIERS: [u16; 7] = [16, 22, 30, 40, 54, 74, 100];
const TEXT_TIERS: [&str; 7] =
    ["ptjp-500-16", "ptjp-500-22", "ptjp-500-30", "ptjp-500-40", "ptjp-500-54", "ptjp-500-74", "ptjp-500-100"];
const BOLD_TIERS: [&str; 7] =
    ["ptjp-700-16", "ptjp-700-22", "ptjp-700-30", "ptjp-700-40", "ptjp-700-54", "ptjp-700-74", "ptjp-700-100"];

// The UI faces' baked metrics (authored px), the same for every sheet of a
// face. Pretendard JP: drawn at 44 px in 58 px square cells with the
// baseline at 42 and cap height 27 (`Top=15`). The engine centres a line on
// its `Baseline - Top` = 27 px height from `lrint(-13.5)` = -14 (ties to
// even), which puts the baseline 13 px below the centre.
const AUTHORED: f32 = 44.0;
/// Texels per authored unit of the 132 px base sheets (`bake_font_pages`
/// without `--em`).
const BASE_SCALE: f32 = 3.0;

/// An outline font behind a UI face, for the run-time glyph cache.
#[derive(Clone, Copy, Debug)]
pub struct RuntimeFace {
    pub path: &'static str,
    pub wght: Option<f32>,
    /// Multiple of the 44 px authored size it is drawn at.
    pub size_scale: f32,
    pub bold: bool,
}

const fn rt(path: &'static str, wght: Option<f32>, size_scale: f32, bold: bool) -> RuntimeFace {
    RuntimeFace { path, wght, size_scale, bold }
}

/// A UI text face: its baked ASCII sheets (`ptjp-500[-em]`, `ptjp-700[-em]`
/// under `dir`; the sheet names stay `ptjp-*` whatever the face) and the
/// outline fonts that fill in everything else, in fallback order.
#[derive(Debug)]
pub struct UiFace {
    /// The `PROTO_FONT` value that selects it.
    pub key: &'static str,
    pub label: &'static str,
    /// Directory holding the `ptjp-*` sheet folders.
    dir: &'static str,
    baseline: f32,
    top: f32,
    cell: f32,
    pub runtime: &'static [RuntimeFace],
}

const DEJAVU: [RuntimeFace; 2] = [
    rt("assets/fonts/proto/runtime/DejaVuSans.ttf", None, 1.0, false),
    rt("assets/fonts/proto/runtime/DejaVuSans-Bold.ttf", None, 1.0, true),
];
/// Noto Sans CJK JP at 1.0, as the default chain has always drawn it.
const NOTO: [RuntimeFace; 2] = [
    rt("assets/fonts/proto/runtime/NotoSansCJKjp-Medium.otf", None, 1.0, false),
    rt("assets/fonts/proto/runtime/NotoSansCJKjp-Bold.otf", None, 1.0, true),
];
// For the candidates, CJK faces are drawn at Pretendard JP's em at 44 px
// (36.9 px), so kana and kanji keep today's size next to any Latin face (the
// candidates' sheets are baked to Pretendard's cap height).
const NOTO_C: [RuntimeFace; 2] = [
    rt("assets/fonts/proto/runtime/NotoSansCJKjp-Medium.otf", None, 1.213, false),
    rt("assets/fonts/proto/runtime/NotoSansCJKjp-Bold.otf", None, 1.213, true),
];
const MPLUS2: [RuntimeFace; 2] = [
    rt("assets/fonts/proto/candidates/cjk/MPLUS2[wght].ttf", Some(500.0), 1.213, false),
    rt("assets/fonts/proto/candidates/cjk/MPLUS2[wght].ttf", Some(700.0), 1.213, true),
];
const MPLUS_ROUNDED: [RuntimeFace; 2] = [
    rt("assets/fonts/proto/candidates/cjk/MPLUSRounded1c-Medium.ttf", None, 1.169, false),
    rt("assets/fonts/proto/candidates/cjk/MPLUSRounded1c-Bold.ttf", None, 1.169, true),
];

/// Pretendard JP (Latin, kana, kanji, Hangul), the default.
const PRETENDARD: UiFace = UiFace {
    key: "pretendard",
    label: "Pretendard JP",
    dir: "assets/fonts/proto/",
    baseline: 42.0,
    top: 15.0,
    cell: 58.0,
    runtime: &[
        rt("assets/fonts/proto/runtime/PretendardJPVariable.ttf", Some(500.0), 1.0, false),
        rt("assets/fonts/proto/runtime/PretendardJPVariable.ttf", Some(700.0), 1.0, true),
        NOTO[0],
        NOTO[1],
        DEJAVU[0],
        DEJAVU[1],
    ],
};

/// A font candidate under evaluation, in `assets/fonts/proto/candidates/`
/// (not committed): the Latin face baked by `bake_font_pages` at `--size
/// 44 * scale` so its cap height matches Pretendard JP's, then a CJK face.
/// `baseline`, `top` and `cell` are the base sheet's (`ptjp 500.ini`).
macro_rules! candidate {
    ($key:literal, $label:literal, $file:literal, $scale:literal, $baseline:literal, $top:literal, $cell:literal, $cjk:expr) => {
        UiFace {
            key: $key,
            label: $label,
            dir: concat!("assets/fonts/proto/candidates/", $key, "/"),
            baseline: $baseline,
            top: $top,
            cell: $cell,
            runtime: &[
                rt(concat!("assets/fonts/proto/candidates/", $key, "/", $file), Some(500.0), $scale, false),
                rt(concat!("assets/fonts/proto/candidates/", $key, "/", $file), Some(700.0), $scale, true),
                $cjk[0],
                $cjk[1],
                DEJAVU[0],
                DEJAVU[1],
            ],
        }
    };
}

/// Every selectable UI face; the first is the default.
pub const UI_FACES: [UiFace; 10] = [
    PRETENDARD,
    candidate!("rubik", "Rubik", "Rubik[wght].ttf", 1.0031, 42.0, 15.0, 58.0, MPLUS_ROUNDED),
    candidate!("lexend", "Lexend", "Lexend[wght].ttf", 1.0580, 44.0, 17.0, 61.0, NOTO_C),
    candidate!("jakarta", "Plus Jakarta Sans", "PlusJakartaSans[wght].ttf", 1.0019, 43.0, 16.0, 58.0, NOTO_C),
    candidate!("urbanist", "Urbanist", "Urbanist[wght].ttf", 1.0156, 43.0, 16.0, 59.0, MPLUS2),
    candidate!("geologica", "Geologica", "Geologica[CRSV,SHRP,slnt,wght].ttf", 1.0580, 44.0, 17.0, 61.0, NOTO_C),
    candidate!("redhat", "Red Hat Display", "RedHatDisplay[wght].ttf", 1.1198, 46.0, 19.0, 65.0, NOTO_C),
    candidate!("exo2", "Exo 2", "Exo2[wght].ttf", 1.0304, 45.0, 18.0, 59.0, MPLUS2),
    candidate!("saira", "Saira", "Saira[wdth,wght].ttf", 1.3557, 52.0, 25.0, 78.0, NOTO_C),
    candidate!("outfit", "Outfit", "Outfit[wght].ttf", 1.1042, 46.0, 19.0, 64.0, NOTO_C),
];

static UI_FACE: std::sync::OnceLock<&'static UiFace> = std::sync::OnceLock::new();

fn face_named(key: &str) -> Option<&'static UiFace> {
    UI_FACES.iter().find(|face| face.key.eq_ignore_ascii_case(key))
}

/// The UI face in use: the one [`select_ui_face`] chose, else the one the
/// `PROTO_FONT` environment variable names, else [`DEFAULT_UI_FACE`].
/// The UI face Sam chose (2026-11-20).
pub const DEFAULT_UI_FACE: &str = "geologica";

pub fn ui_face() -> &'static UiFace {
    UI_FACE.get_or_init(|| {
        let default = face_named(DEFAULT_UI_FACE).unwrap_or(&UI_FACES[0]);
        let Ok(key) = std::env::var("PROTO_FONT") else {
            return default;
        };
        face_named(&key).unwrap_or_else(|| {
            eprintln!("PROTO_FONT={key} is not a UI face; using {}", default.key);
            default
        })
    })
}

/// Choose the UI face by key before anything is drawn or loaded.
///
/// # Errors
/// The key names no face, or a face is already in use.
pub fn select_ui_face(key: &str) -> Result<(), String> {
    let face = face_named(key).ok_or_else(|| {
        let keys: Vec<_> = UI_FACES.iter().map(|face| face.key).collect();
        format!("unknown UI face {key}; one of {}", keys.join(", "))
    })?;
    UI_FACE.set(face).map_err(|_| "a UI face is already in use".to_owned())
}

const fn tier_name(bold: bool, index: usize) -> &'static str {
    if bold { BOLD_TIERS[index] } else { TEXT_TIERS[index] }
}

/// The UI face's sheets (base, then tiers) as font assets. The host must
/// load them with the theme's other fonts (they share metrics exactly).
pub fn ui_fonts() -> Vec<FontAssetSpec> {
    let dir = ui_face().dir;
    let spec = |name: &'static str| {
        // `ptjp-500-16` lives in `ptjp-500-16/ptjp 500 16.ini`.
        let ini: &'static str = Box::leak(format!("{dir}{name}/{}.ini", name.replace('-', " ")).into_boxed_str());
        FontAssetSpec { name, ini_path: ini, fallback_font_name: None }
    };
    let mut fonts = vec![spec(super::FONT_TEXT), spec(super::FONT_BOLD)];
    for bold in [false, true] {
        fonts.extend((0..FONT_TIERS.len()).map(|i| spec(tier_name(bold, i))));
    }
    fonts
}

/// Texels per authored unit of the sheet baked at `em` device pixels, as
/// `bake_font_pages` rounds it (a whole number of texels per cell).
fn tier_scale(em: u16) -> f32 {
    let cell = ui_face().cell;
    (cell * f32::from(em) / AUTHORED).round() / cell
}

/// Every UI face sheet (base and tiers) with its texel scale and whether it
/// is the bold face, for the run-time glyph cache.
pub fn ui_font_sheets() -> impl Iterator<Item = (&'static str, f32, bool)> {
    let base = [(super::FONT_TEXT, BASE_SCALE, false), (super::FONT_BOLD, BASE_SCALE, true)];
    let tiers = TEXT_TIERS.iter().zip(FONT_TIERS).map(|(&name, em)| (name, tier_scale(em), false));
    let bold = BOLD_TIERS.iter().zip(FONT_TIERS).map(|(&name, em)| (name, tier_scale(em), true));
    base.into_iter().chain(tiers).chain(bold)
}

/// The size (`ab_glyph` pixel height) the UI face sheets are drawn against:
/// `Label` zooms them by `size / 44` whatever face they were baked from.
pub const UI_FONT_AUTHORED_PX: f32 = AUTHORED;

// 0: not read yet; 1: size tiers; 2: the largest sheet only.
static SINGLE_TIER: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Whether text and icons draw from their largest sheet only, minified by
/// the renderer's mip chains, instead of the per-size tiers: an experiment
/// for retiring the tiers, set with `PROTO_SINGLE_TIER=1` or
/// [`set_single_tier`]. Off by default.
pub fn single_tier() -> bool {
    use std::sync::atomic::Ordering;
    match SINGLE_TIER.load(Ordering::Relaxed) {
        0 => {
            let on = std::env::var_os("PROTO_SINGLE_TIER").is_some_and(|v| v != "0");
            SINGLE_TIER.store(if on { 2 } else { 1 }, Ordering::Relaxed);
            on
        }
        value => value == 2,
    }
}

/// See [`single_tier`]; for tools such as `render_screen`.
#[doc(hidden)]
pub fn set_single_tier(on: bool) {
    SINGLE_TIER.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}

/// The sheet of `font` to draw `size` canvas pixels from: the smallest
/// whose em is at least the on-screen em, else the base sheet (always the
/// base sheet under [`single_tier`]).
pub fn font_for_size(font: &'static str, size: f32) -> &'static str {
    if single_tier() {
        return font;
    }
    let tiers = match font {
        super::FONT_TEXT => &TEXT_TIERS,
        super::FONT_BOLD => &BOLD_TIERS,
        _ => return font,
    };
    let [sx, sy] = device_scale();
    // A sliver of magnification is invisible; skipping a tier for it is not.
    let em = size * sx.min(sy) * 0.97;
    FONT_TIERS.iter().position(|&tier| f32::from(tier) >= em).map_or(font, |i| tiers[i])
}

/// Where to put a one-line label drawn from `font` (as chosen by
/// [`font_for_size`]) at `size` so its baseline falls on a device pixel
/// edge and its anchor on a device pixel. `(x, y)` is the anchor and
/// vertical centre `Label::draw` was given.
pub fn text_origin(font: &'static str, size: f32, x: f32, y: f32) -> (f32, f32) {
    let (x, _) = snap(x, y);
    let scale = match TEXT_TIERS.iter().chain(&BOLD_TIERS).position(|&t| t == font) {
        Some(i) => tier_scale(FONT_TIERS[i % FONT_TIERS.len()]),
        None if font == super::FONT_TEXT || font == super::FONT_BOLD => BASE_SCALE,
        None => return snap(x, y),
    };
    let face = ui_face();
    // The engine centres the line's `Baseline - Top` height from
    // `lrint(-height / 2)`, ties to even.
    let height = face.baseline - face.top;
    let below_centre = height + (-height / 2.0).round_ties_even();
    // Where `bake_font_pages` put the baseline in the sheet (rounded).
    let texel_baseline = (face.baseline * scale).round() / scale;
    let zoom = size / AUTHORED;
    let [_, sy] = device_scale();
    let baseline = (y + (below_centre + texel_baseline - face.baseline) * zoom) * sy;
    (x, y + (baseline.round() - baseline) / sy)
}

// ---- mesh cache -----------------------------------------------------------

#[derive(Clone)]
enum Cached {
    Flat(Mesh),
    Textured(Arc<[TexturedMeshVertex]>),
}

/// Shapes in two generations. When the young one fills up it becomes the old
/// one and the previous old one is dropped; anything drawn in between moves
/// back to the young. Emptying a single cache instead would rebuild every
/// shape on screen in one frame, a visible hitch while scrolling.
#[derive(Default)]
struct ShapeCache {
    young: HashMap<u64, Cached>,
    old: HashMap<u64, Cached>,
}

/// Bound on each generation; animated sizes would otherwise grow it forever.
const GENERATION_LIMIT: usize = 4096;

impl ShapeCache {
    fn get(&mut self, key: u64) -> Option<Cached> {
        if let Some(hit) = self.young.get(&key) {
            return Some(hit.clone());
        }
        let hit = self.old.remove(&key)?;
        self.insert(key, hit.clone());
        Some(hit)
    }

    fn insert(&mut self, key: u64, value: Cached) {
        if self.young.len() >= GENERATION_LIMIT {
            self.old = std::mem::take(&mut self.young);
        }
        self.young.insert(key, value);
    }
}

thread_local! {
    static CACHE: RefCell<ShapeCache> = RefCell::new(ShapeCache::default());
}

fn key(kind: u8, values: &[f32]) -> u64 {
    let mut h = DefaultHasher::new();
    kind.hash(&mut h);
    // A sixteenth of a canvas pixel is under a device pixel even at 8K.
    for v in values {
        ((v * 16.0).round() as i32).hash(&mut h);
    }
    let [sx, sy] = device_scale();
    ((sx * 64.0).round() as i32, (sy * 64.0).round() as i32).hash(&mut h);
    h.finish().max(1)
}

fn cached(key: u64, build: impl FnOnce() -> Cached) -> Cached {
    if let Some(hit) = CACHE.with(|c| c.borrow_mut().get(key)) {
        return hit;
    }
    let value = build();
    CACHE.with(|c| c.borrow_mut().insert(key, value.clone()));
    value
}

fn cached_flat(key: u64, build: impl FnOnce() -> Vec<MeshVertex>) -> Mesh {
    match cached(key, || Cached::Flat(build().into())) {
        Cached::Flat(mesh) => mesh,
        Cached::Textured(_) => unreachable!("cache keys are per kind"),
    }
}

// ---- geometry -------------------------------------------------------------

/// Segments per quarter circle for a corner of `radius` canvas pixels, so
/// the chord never strays more than about a tenth of a device pixel.
fn corner_segments(radius: f32) -> usize {
    let [sx, sy] = device_scale();
    let px = radius * sx.max(sy);
    ((px.max(0.0).sqrt() * 2.0).ceil() as usize).clamp(2, 24)
}

/// Points round a `w` x `h` rectangle with corner radius `r`, pushed out by
/// `d` (negative pulls in), clockwise from the left end of the top-left
/// corner; `n` segments per corner. Each ring has the same point count, so
/// rings at different `d` join index to index.
fn contour(w: f32, h: f32, r: f32, d: f32, n: usize, out: &mut Vec<[f32; 2]>) {
    out.clear();
    let rho = (r + d).max(0.0);
    let half_pi = std::f32::consts::FRAC_PI_2;
    for (cx, cy, start) in [(r, r, 2.0), (w - r, r, 3.0), (w - r, h - r, 0.0), (r, h - r, 1.0)] {
        for i in 0..=n {
            let a = (start + i as f32 / n as f32) * half_pi;
            out.push([cx + a.cos() * rho, cy + a.sin() * rho]);
        }
    }
}

fn vertex(pos: [f32; 2], alpha: f32) -> MeshVertex {
    MeshVertex { pos, color: [1.0, 1.0, 1.0, alpha] }
}

/// Twice the signed area of a triangle.
fn area2(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]).mul_add(c[1] - a[1], -(b[1] - a[1]) * (c[0] - a[0]))
}

/// Push a triangle unless it has no area. Rings collapse at sharp corners
/// and zero radii; GPUs draw nothing for those, but nothing is gained by
/// sending them and the software rasteriser can light pixels along them.
/// All triangles share one winding, which keeps shared edges watertight on
/// rasterisers whose tie-break rule depends on winding.
fn tri<V>(out: &mut Vec<V>, pos: impl Fn(&V) -> [f32; 2], t: [V; 3]) {
    let area = area2(pos(&t[0]), pos(&t[1]), pos(&t[2]));
    if area.abs() <= 1e-6 {
        return;
    }
    let [a, b, c] = t;
    if area < 0.0 { out.extend([a, b, c]) } else { out.extend([a, c, b]) }
}

fn flat_pos(v: &MeshVertex) -> [f32; 2] {
    v.pos
}

/// Triangles joining two rings point to point, closing the loop.
fn strip(out: &mut Vec<MeshVertex>, inner: &[[f32; 2]], outer: &[[f32; 2]], a_in: &[f32], a_out: &[f32]) {
    let len = inner.len();
    for i in 0..len {
        let j = (i + 1) % len;
        let (p0, p1, q0, q1) = (inner[i], inner[j], outer[i], outer[j]);
        tri(out, flat_pos, [vertex(p0, a_in[i]), vertex(q0, a_out[i]), vertex(q1, a_out[j])]);
        tri(out, flat_pos, [vertex(p0, a_in[i]), vertex(q1, a_out[j]), vertex(p1, a_in[j])]);
    }
}

/// Triangles filling a convex ring, zig-zagging between its two sides so no
/// vertex is shared by more than a few long thin triangles.
fn fill_convex<V: Copy>(out: &mut Vec<V>, ring: &[V], pos: impl Fn(&V) -> [f32; 2] + Copy) {
    let (mut lo, mut hi) = (0usize, ring.len().saturating_sub(1));
    let mut from_lo = true;
    while lo + 1 < hi {
        if from_lo {
            tri(out, pos, [ring[lo], ring[lo + 1], ring[hi]]);
            lo += 1;
        } else {
            tri(out, pos, [ring[lo], ring[hi - 1], ring[hi]]);
            hi -= 1;
        }
        from_lo = !from_lo;
    }
}

fn clamp_radius(w: f32, h: f32, radius: f32) -> f32 {
    // At least half a device pixel, so the inner edge of the feather stays
    // parallel to the outer one at square corners.
    radius.min(w * 0.5).min(h * 0.5).max(hairline() * 0.5)
}

/// A white `w` x `h` rounded rectangle with a one-device-pixel feathered
/// edge centred on its outline; origin at its top-left corner. Cached.
pub fn rounded_rect_mesh(w: f32, h: f32, radius: f32) -> Mesh {
    let r = clamp_radius(w, h, radius);
    cached_flat(key(1, &[w, h, r]), || {
        let f = hairline() * 0.5;
        let n = corner_segments(r + f);
        let (mut inner, mut outer) = (Vec::new(), Vec::new());
        contour(w, h, r, -f, n, &mut inner);
        contour(w, h, r, f, n, &mut outer);
        let mut out = Vec::with_capacity(inner.len() * 9);
        let solid: Vec<MeshVertex> = inner.iter().map(|&p| vertex(p, 1.0)).collect();
        fill_convex(&mut out, &solid, flat_pos);
        let ones = vec![1.0; inner.len()];
        let zeros = vec![0.0; inner.len()];
        strip(&mut out, &inner, &outer, &ones, &zeros);
        out
    })
}

/// A rounded outline `thickness` wide just inside the rectangle's edge,
/// feathered on both sides. Cached.
pub fn rounded_outline_mesh(w: f32, h: f32, radius: f32, thickness: f32) -> Mesh {
    let r = clamp_radius(w, h, radius);
    cached_flat(key(2, &[w, h, r, thickness]), || {
        let f = hairline() * 0.5;
        let t = thickness.max(hairline());
        let n = corner_segments(r + f);
        let rings: Vec<Vec<[f32; 2]>> = [f, -f, -t + f, -t - f]
            .into_iter()
            .map(|d| {
                let mut ring = Vec::new();
                contour(w, h, r, d, n, &mut ring);
                ring
            })
            .collect();
        let len = rings[0].len();
        let (ones, zeros) = (vec![1.0; len], vec![0.0; len]);
        let mut out = Vec::with_capacity(len * 18);
        strip(&mut out, &rings[1], &rings[0], &ones, &zeros);
        strip(&mut out, &rings[2], &rings[1], &ones, &ones);
        strip(&mut out, &rings[3], &rings[2], &zeros, &ones);
        out
    })
}

/// Signed distance from `p` to a `w` x `h` rounded rectangle at `origin`.
fn rounded_rect_distance(p: [f32; 2], origin: [f32; 2], w: f32, h: f32, r: f32) -> f32 {
    let qx = (p[0] - origin[0] - w * 0.5).abs() - (w * 0.5 - r);
    let qy = (p[1] - origin[1] - h * 0.5).abs() - (h * 0.5 - r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// Complementary error function (Abramowitz and Stegun 7.1.26, |error| < 1.5e-7).
fn erfc(x: f32) -> f32 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * z);
    let poly = t * (0.254_829_6 + t * (-0.284_496_7 + t * (1.421_413_7 + t * (-1.453_152 + t * 1.061_405_4))));
    let r = poly * (-z * z).exp();
    if x >= 0.0 { r } else { 2.0 - r }
}

#[derive(Clone, Copy)]
enum Falloff {
    /// Light: bright at the edge with a long soft tail.
    Glow { spread: f32 },
    /// A box blurred by a gaussian of the given sigma.
    Shadow { sigma: f32 },
    /// A round gaussian dot reaching zero at `radius`.
    Radial { radius: f32 },
}

impl Falloff {
    fn at(self, distance: f32) -> f32 {
        match self {
            Self::Glow { spread } => {
                let x = distance.max(0.0) / spread.max(0.01);
                0.6f32.mul_add((-2.5 * x * x).exp(), 0.4 * (-3.0 * x).exp())
            }
            Self::Shadow { sigma } => 0.5 * erfc(distance / (sigma.max(0.01) * std::f32::consts::SQRT_2)),
            Self::Radial { radius } => {
                let x = (distance.max(0.0) / radius.max(0.01)).min(1.0);
                (-4.5 * x * x).exp() * x.mul_add(-x, 1.0)
            }
        }
    }
}

/// A white halo outside a `w` x `h` rounded rectangle and nothing inside it,
/// its alpha a falloff from a source shape of the same size moved by `drop`.
/// Rings are packed toward the edge, where the falloff changes fastest.
#[allow(clippy::too_many_arguments)]
fn halo_mesh(w: f32, h: f32, r: f32, falloff: Falloff, extent: f32, drop: [f32; 2], kind: u8, params: &[f32]) -> Mesh {
    let mut values = vec![w, h, r, extent, drop[0], drop[1]];
    values.extend_from_slice(params);
    cached_flat(key(kind, &values), || {
        const RINGS: usize = 9;
        let f = hairline() * 0.5;
        let n = corner_segments(r + extent * 0.5);
        let mut rings = Vec::with_capacity(RINGS + 1);
        let mut alphas = Vec::with_capacity(RINGS + 1);
        for k in 0..=RINGS {
            let t = k as f32 / RINGS as f32;
            let d = (extent + f).mul_add(t.powf(1.6), -f);
            let mut ring = Vec::new();
            contour(w, h, r, d, n, &mut ring);
            let alpha: Vec<f32> = ring
                .iter()
                .map(|&p| if k == RINGS { 0.0 } else { falloff.at(rounded_rect_distance(p, drop, w, h, r)) })
                .collect();
            rings.push(ring);
            alphas.push(alpha);
        }
        let mut out = Vec::with_capacity(rings[0].len() * RINGS * 6);
        // A shape with no area (a point source) collapses its first ring;
        // fill the next one instead of fanning every triangle into one point.
        let first = usize::from(w <= 0.0 && h <= 0.0);
        if first == 1 {
            let solid: Vec<MeshVertex> = rings[1].iter().zip(&alphas[1]).map(|(&p, &a)| vertex(p, a)).collect();
            fill_convex(&mut out, &solid, flat_pos);
        }
        for k in first..RINGS {
            strip(&mut out, &rings[k], &rings[k + 1], &alphas[k], &alphas[k + 1]);
        }
        out
    })
}

fn push_mesh(actors: &mut Vec<Actor>, vertices: Mesh, x: f32, y: f32, c: [f32; 4], blend: BlendMode, z: i16) {
    actors.push(Actor::Mesh {
        vertex_color_encoding: Default::default(),
        align: [0.0, 0.0],
        offset: [x, y],
        size: [SizeSpec::Px(0.0), SizeSpec::Px(0.0)],
        tint: c,
        vertices,
        visible: true,
        blend,
        z,
    });
}

// ---- shapes ---------------------------------------------------------------

/// A filled rounded rectangle with antialiased edges.
pub fn rounded(actors: &mut Vec<Actor>, r: Rect, radius: f32, c: [f32; 4], z: i16) {
    if r.w <= 0.0 || r.h <= 0.0 || c[3] <= 0.0 {
        return;
    }
    push_mesh(actors, rounded_rect_mesh(r.w, r.h, radius), r.x, r.y, c, BlendMode::Alpha, z);
}

/// Alpha at `x` for a horizontal ramp `[x0, a0, x1, a1]`: `a0` left of
/// `x0`, `a1` right of `x1`, linear between.
fn ramp(x: f32, fade: [f32; 4]) -> f32 {
    let [x0, a0, x1, a1] = fade;
    if (x1 - x0).abs() < 1e-4 {
        return if x < x0 { a0 } else { a1 };
    }
    (a1 - a0).mul_add(((x - x0) / (x1 - x0)).clamp(0.0, 1.0), a0)
}

/// Top and bottom of a convex ring where the vertical line at `x` crosses it.
fn span(ring: &[[f32; 2]], x: f32) -> (f32, f32) {
    let (mut top, mut bottom) = (f32::MAX, f32::MIN);
    for i in 0..ring.len() {
        let (p, q) = (ring[i], ring[(i + 1) % ring.len()]);
        let (lo, hi) = (p[0].min(q[0]), p[0].max(q[0]));
        if x < lo - 1e-4 || x > hi + 1e-4 {
            continue;
        }
        let ys = if hi - lo < 1e-5 {
            [p[1], q[1]]
        } else {
            let y = (q[1] - p[1]).mul_add(((x - p[0]) / (q[0] - p[0])).clamp(0.0, 1.0), p[1]);
            [y, y]
        };
        for y in ys {
            top = top.min(y);
            bottom = bottom.max(y);
        }
    }
    (top, bottom)
}

/// A white rounded rectangle like [`rounded_rect_mesh`] whose alpha follows
/// the horizontal ramp `fade` (see [`ramp`]; positions from its left edge),
/// for gradients that must keep rounded ends. Cached.
pub fn rounded_fade_mesh(w: f32, h: f32, radius: f32, fade: [f32; 4]) -> Mesh {
    let r = clamp_radius(w, h, radius);
    cached_flat(key(8, &[w, h, r, fade[0], fade[1] * 64.0, fade[2], fade[3] * 64.0]), || {
        let f = hairline() * 0.5;
        let n = corner_segments(r + f);
        let (mut inner, mut outer) = (Vec::new(), Vec::new());
        contour(w, h, r, -f, n, &mut inner);
        contour(w, h, r, f, n, &mut outer);
        // Break the long top and bottom edges where the ramp bends, on both
        // rings alike, so alpha is exact there rather than spread corner to corner.
        let mut cuts: Vec<f32> = [fade[0], fade[2]].into_iter().filter(|x| *x > r && *x < w - r).collect();
        cuts.sort_by(f32::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
        let split = |ring: &[[f32; 2]]| -> Vec<[f32; 2]> {
            let mut out = Vec::with_capacity(ring.len() + cuts.len() * 2);
            for (i, &p) in ring.iter().enumerate() {
                out.push(p);
                if i == n {
                    out.extend(cuts.iter().map(|&x| [x, p[1]]));
                } else if i == 3 * n + 2 {
                    out.extend(cuts.iter().rev().map(|&x| [x, p[1]]));
                }
            }
            out
        };
        let (inner, outer) = (split(&inner), split(&outer));
        let mut out = Vec::with_capacity(inner.len() * 12);
        // Fill in vertical slabs between every distinct x of the ring, so
        // the piecewise-linear ramp is interpolated exactly.
        let mut xs: Vec<f32> = inner.iter().map(|p| p[0]).collect();
        xs.sort_by(f32::total_cmp);
        xs.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
        for pair in xs.windows(2) {
            let (xa, xb) = (pair[0], pair[1]);
            let ((ta, ba), (tb, bb)) = (span(&inner, xa), span(&inner, xb));
            let (aa, ab) = (ramp(xa, fade), ramp(xb, fade));
            tri(&mut out, flat_pos, [vertex([xa, ta], aa), vertex([xb, tb], ab), vertex([xb, bb], ab)]);
            tri(&mut out, flat_pos, [vertex([xa, ta], aa), vertex([xb, bb], ab), vertex([xa, ba], aa)]);
        }
        let a_in: Vec<f32> = inner.iter().map(|p| ramp(p[0], fade)).collect();
        strip(&mut out, &inner, &outer, &a_in, &vec![0.0; inner.len()]);
        out
    })
}

/// A rounded rectangle filled with `c` whose opacity follows a horizontal
/// ramp: `fade` is `[x0, a0, x1, a1]` in canvas pixels from `r.x`, with
/// opacity `a0` (times `c`'s alpha) left of `x0`, `a1` right of `x1`. Use it
/// in place of a `faderight` / `fadeleft` quad over anything rounded.
pub fn rounded_fade(actors: &mut Vec<Actor>, r: Rect, radius: f32, c: [f32; 4], fade: [f32; 4], z: i16) {
    if r.w <= 0.0 || r.h <= 0.0 || c[3] <= 0.0 || fade[1].max(fade[3]) <= 0.0 {
        return;
    }
    push_mesh(actors, rounded_fade_mesh(r.w, r.h, radius, fade), r.x, r.y, c, BlendMode::Alpha, z);
}

/// A rounded outline `thickness` wide, drawn inside `r`.
pub fn outline(actors: &mut Vec<Actor>, r: Rect, radius: f32, thickness: f32, c: [f32; 4], z: i16) {
    if r.w <= 0.0 || r.h <= 0.0 || c[3] <= 0.0 {
        return;
    }
    push_mesh(actors, rounded_outline_mesh(r.w, r.h, radius, thickness), r.x, r.y, c, BlendMode::Alpha, z);
}

/// Light around a rounded shape: outside it only, so translucent fills over
/// it stay clean, fading over about `spread` canvas pixels with a long tail.
/// Alpha-blended: additive light washed artwork out to white.
#[allow(clippy::too_many_arguments)]
pub fn glow_rounded(actors: &mut Vec<Actor>, r: Rect, radius: f32, color: Rgb, spread: f32, alpha: f32, z: i16) {
    if r.w <= 0.0 || r.h <= 0.0 || alpha <= 0.0 || spread <= 0.0 {
        return;
    }
    let rad = clamp_radius(r.w, r.h, radius);
    let mesh = halo_mesh(r.w, r.h, rad, Falloff::Glow { spread }, spread * 2.2, [0.0, 0.0], 3, &[spread]);
    push_mesh(actors, mesh, r.x, r.y, [color[0], color[1], color[2], alpha], BlendMode::Alpha, z);
}

/// A soft shadow cast by a rounded shape lit from above: the shape blurred
/// by `blur` and dropped by `drop`, drawn only outside the shape itself, so
/// a translucent card never shows a dark slab through it.
#[allow(clippy::too_many_arguments)]
pub fn shadow_rounded(actors: &mut Vec<Actor>, r: Rect, radius: f32, blur: f32, drop: f32, alpha: f32, z: i16) {
    if r.w <= 0.0 || r.h <= 0.0 || alpha <= 0.0 {
        return;
    }
    let rad = clamp_radius(r.w, r.h, radius);
    let sigma = (blur * 0.42).max(hairline());
    let mesh = halo_mesh(r.w, r.h, rad, Falloff::Shadow { sigma }, sigma * 2.8 + drop.abs(), [0.0, drop], 4, &[sigma]);
    push_mesh(actors, mesh, r.x, r.y, [0.0, 0.0, 0.0, alpha], BlendMode::Alpha, z);
}

/// A round soft light centred on (`x`, `y`), fading to nothing at `radius`.
pub fn burst_round(actors: &mut Vec<Actor>, x: f32, y: f32, radius: f32, color: Rgb, alpha: f32, z: i16) {
    if radius <= 0.0 || alpha <= 0.0 {
        return;
    }
    // A point source: every ring is a circle about the centre.
    let mesh = halo_mesh(0.0, 0.0, 0.0, Falloff::Radial { radius }, radius, [0.0, 0.0], 5, &[radius]);
    push_mesh(actors, mesh, x, y, [color[0], color[1], color[2], alpha], BlendMode::Add, z);
}

/// A white elliptical light `rx` x `ry` (semi-axes, canvas pixels) turned
/// `degrees`, centred on its origin: full at the centre, falling off as
/// `(1 - d^2)^3` to exactly nothing at the rim, so it has no edge at all.
/// Cached; animate it by position and tint, not size.
pub fn pool_mesh(rx: f32, ry: f32, degrees: f32) -> Mesh {
    cached_flat(key(13, &[rx, ry, degrees]), || {
        const RINGS: usize = 12;
        const SEGMENTS: usize = 64;
        let (sin, cos) = degrees.to_radians().sin_cos();
        let ring = |k: usize| -> Vec<MeshVertex> {
            let d = k as f32 / RINGS as f32;
            let a = (1.0 - d * d).powi(3);
            (0..SEGMENTS)
                .map(|i| {
                    let th = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
                    let (x, y) = (th.cos() * rx * d, th.sin() * ry * d);
                    vertex([x.mul_add(cos, -y * sin), x.mul_add(sin, y * cos)], a)
                })
                .collect()
        };
        let mut out = Vec::with_capacity(SEGMENTS * RINGS * 6);
        let mut inner = ring(1);
        fill_convex(&mut out, &inner, flat_pos);
        for k in 2..=RINGS {
            let outer = ring(k);
            for i in 0..SEGMENTS {
                let j = (i + 1) % SEGMENTS;
                tri(&mut out, flat_pos, [inner[i], outer[i], outer[j]]);
                tri(&mut out, flat_pos, [inner[i], outer[j], inner[j]]);
            }
            inner = outer;
        }
        out
    })
}

/// A soft pool of `color` light (see [`pool_mesh`]) centred on (`x`, `y`),
/// drawn additively.
#[allow(clippy::too_many_arguments)]
pub fn pool(actors: &mut Vec<Actor>, x: f32, y: f32, rx: f32, ry: f32, degrees: f32, color: Rgb, alpha: f32, z: i16) {
    if rx <= 0.0 || ry <= 0.0 || alpha <= 0.0 {
        return;
    }
    push_mesh(actors, pool_mesh(rx, ry, degrees), x, y, [color[0], color[1], color[2], alpha], BlendMode::Add, z);
}

/// A solid rectangle centred on (`cx`, `cy`) and turned `degrees` like `rotationz`,
/// with antialiased edges (the engine's rotated quads alias).
#[allow(clippy::too_many_arguments)]
pub fn quad_rotated(actors: &mut Vec<Actor>, cx: f32, cy: f32, w: f32, h: f32, degrees: f32, c: [f32; 4], z: i16) {
    quad_rotated_blend(actors, cx, cy, w, h, degrees, c, BlendMode::Alpha, z);
}

/// [`quad_rotated`] drawn additively, for light: streaks, glints.
#[allow(clippy::too_many_arguments)]
pub fn quad_rotated_add(actors: &mut Vec<Actor>, cx: f32, cy: f32, w: f32, h: f32, degrees: f32, c: [f32; 4], z: i16) {
    quad_rotated_blend(actors, cx, cy, w, h, degrees, c, BlendMode::Add, z);
}

#[allow(clippy::too_many_arguments)]
fn quad_rotated_blend(
    actors: &mut Vec<Actor>,
    cx: f32,
    cy: f32,
    w: f32,
    h: f32,
    degrees: f32,
    c: [f32; 4],
    blend: BlendMode,
    z: i16,
) {
    if w <= 0.0 || h <= 0.0 || c[3] <= 0.0 {
        return;
    }
    let f = hairline() * 0.5;
    // Same sense as the DSL's `rotationz`: positive turns anticlockwise.
    let (sin, cos) = (-degrees).to_radians().sin_cos();
    let ring = |grow: f32| -> Vec<[f32; 2]> {
        let (hx, hy) = ((w * 0.5 + grow).max(0.0), (h * 0.5 + grow).max(0.0));
        [[-hx, -hy], [hx, -hy], [hx, hy], [-hx, hy]]
            .into_iter()
            .map(|[x, y]| [x * cos - y * sin, x * sin + y * cos])
            .collect()
    };
    let (inner, outer) = (ring(-f), ring(f));
    let mut out = Vec::with_capacity(30);
    let solid: Vec<MeshVertex> = inner.iter().map(|&p| vertex(p, 1.0)).collect();
    fill_convex(&mut out, &solid, flat_pos);
    strip(&mut out, &inner, &outer, &[1.0; 4], &[0.0; 4]);
    push_mesh(actors, out.into(), cx, cy, c, blend, z);
}

/// A solid triangle pointing up (apex at the top centre of a `w` x `h`
/// box) centred on (`cx`, `cy`) and turned `degrees` like `rotationz`, with
/// antialiased edges; for chevrons and markers in place of `TEX_TRIANGLE`,
/// whose 256 px texture aliases when shrunk to icon size.
#[allow(clippy::too_many_arguments)]
pub fn triangle(actors: &mut Vec<Actor>, cx: f32, cy: f32, w: f32, h: f32, degrees: f32, c: [f32; 4], z: i16) {
    if w <= 0.0 || h <= 0.0 || c[3] <= 0.0 {
        return;
    }
    let f = hairline() * 0.5;
    let corners = [[0.0, -h * 0.5], [w * 0.5, h * 0.5], [-w * 0.5, h * 0.5]];
    // Offsetting a triangle's edges is a scaling about its incentre.
    let side = |a: [f32; 2], b: [f32; 2]| (b[0] - a[0]).hypot(b[1] - a[1]);
    let (la, lb, lc) = (side(corners[1], corners[2]), side(corners[2], corners[0]), side(corners[0], corners[1]));
    let perimeter = la + lb + lc;
    let incentre = [0, 1].map(|i| (la * corners[0][i] + lb * corners[1][i] + lc * corners[2][i]) / perimeter);
    let inradius = area2(corners[0], corners[1], corners[2]).abs() / perimeter;
    // Same sense as the DSL's `rotationz`: positive turns anticlockwise.
    let (sin, cos) = (-degrees).to_radians().sin_cos();
    let ring = |grow: f32| -> Vec<[f32; 2]> {
        let k = ((inradius + grow) / inradius).max(0.0);
        corners
            .iter()
            .map(|p| {
                let (x, y) = (incentre[0] + (p[0] - incentre[0]) * k, incentre[1] + (p[1] - incentre[1]) * k);
                [x * cos - y * sin, x * sin + y * cos]
            })
            .collect()
    };
    let (inner, outer) = (ring(-f), ring(f));
    let mut out = Vec::with_capacity(21);
    tri(&mut out, flat_pos, [vertex(inner[0], 1.0), vertex(inner[1], 1.0), vertex(inner[2], 1.0)]);
    strip(&mut out, &inner, &outer, &[1.0; 3], &[0.0; 3]);
    push_mesh(actors, out.into(), cx, cy, c, BlendMode::Alpha, z);
}

/// Upward triangles, each `(cx, cy, size, alpha)`: apex at the top centre
/// of a `size` square centred on (`cx`, `cy`), base along its foot, opacity
/// `alpha` at the apex falling linearly to `alpha * foot` at the base, every
/// edge antialiased. One mesh, drawn additively in `color`.
pub fn triangles_add(actors: &mut Vec<Actor>, items: impl IntoIterator<Item = (f32, f32, f32, f32)>, foot: f32, color: Rgb, z: i16) {
    let f = hairline() * 0.5;
    let mut out = Vec::new();
    for (cx, cy, size, alpha) in items {
        if size <= f * 4.0 || alpha <= 0.0 {
            continue;
        }
        let h = size * 0.5;
        let corners = [[0.0, -h], [h, h], [-h, h]];
        let side = |a: [f32; 2], b: [f32; 2]| (b[0] - a[0]).hypot(b[1] - a[1]);
        let (la, lb, lc) = (side(corners[1], corners[2]), side(corners[2], corners[0]), side(corners[0], corners[1]));
        let perimeter = la + lb + lc;
        let incentre = [0, 1].map(|i| (la * corners[0][i] + lb * corners[1][i] + lc * corners[2][i]) / perimeter);
        let inradius = area2(corners[0], corners[1], corners[2]).abs() / perimeter;
        let ring = |grow: f32| -> [[f32; 2]; 3] {
            let k = ((inradius + grow) / inradius).max(0.0);
            corners.map(|p| [cx + incentre[0] + (p[0] - incentre[0]) * k, cy + incentre[1] + (p[1] - incentre[1]) * k])
        };
        // The shade is affine in y, so it is exact across every triangle.
        let shade = |p: [f32; 2]| alpha * (foot - 1.0).mul_add(((p[1] - (cy - h)) / size).clamp(0.0, 1.0), 1.0);
        let (inner, outer) = (ring(-f), ring(f));
        let a_in = inner.map(shade);
        tri(&mut out, flat_pos, [0, 1, 2].map(|i| vertex(inner[i], a_in[i])));
        strip(&mut out, &inner, &outer, &a_in, &[0.0; 3]);
    }
    if !out.is_empty() {
        push_mesh(actors, out.into(), 0.0, 0.0, [color[0], color[1], color[2], 1.0], BlendMode::Add, z);
    }
}

/// The corners of a parallelogram whose bottom edge is `r`'s and whose top
/// edge is `r`'s pushed `lean` to the right (clockwise from top left), with
/// every edge moved `grow` outward (negative shrinks). Shapes laid side by
/// side `w` apart share their slanted edges, so they tile without gaps.
fn slant_ring(r: Rect, lean: f32, grow: f32) -> Vec<[f32; 2]> {
    let (x0, y0, x1, y1) = (r.x, r.y, r.x + r.w, r.y + r.h);
    // A vertical offset leaves the slanted sides' x at the middle unchanged;
    // the slanted sides move sideways by grow / cos, i.e. grow * hyp / h.
    let side = grow * lean.hypot(r.h) / r.h.max(1e-3);
    let (yt, yb) = (y0 - grow, y1 + grow);
    // x on the left edge at height y: from (x0, y1) to (x0 + lean, y0).
    let left = |y: f32| x0 + lean * (y1 - y) / r.h.max(1e-3) - side;
    let right = |y: f32| x1 + lean * (y1 - y) / r.h.max(1e-3) + side;
    vec![[left(yt), yt], [right(yt), yt], [right(yb), yb], [left(yb), yb]]
}

/// A solid parallelogram on `r`'s bottom edge with its top edge shifted
/// `lean` px right (negative leans left), every edge antialiased.
/// `top` and `bottom` scale the alpha down the shape, for a sheen.
#[allow(clippy::too_many_arguments)]
pub fn slant(actors: &mut Vec<Actor>, r: Rect, lean: f32, c: [f32; 4], top: f32, bottom: f32, z: i16) {
    if r.w <= 0.0 || r.h <= 0.0 || c[3] <= 0.0 {
        return;
    }
    let f = hairline() * 0.5;
    let (inner, outer) = (slant_ring(r, lean, -f), slant_ring(r, lean, f));
    let shade = [top, top, bottom, bottom];
    let mut out = Vec::with_capacity(30);
    let solid: Vec<MeshVertex> = inner.iter().zip(shade).map(|(&p, a)| vertex(p, a)).collect();
    fill_convex(&mut out, &solid, flat_pos);
    strip(&mut out, &inner, &outer, &shade, &[0.0; 4]);
    push_mesh(actors, out.into(), 0.0, 0.0, c, BlendMode::Alpha, z);
}

/// A parallelogram outline `thickness` wide just inside the edge of
/// [`slant`]'s shape, feathered on both sides.
pub fn slant_outline(actors: &mut Vec<Actor>, r: Rect, lean: f32, thickness: f32, c: [f32; 4], z: i16) {
    if r.w <= 0.0 || r.h <= 0.0 || c[3] <= 0.0 {
        return;
    }
    let f = hairline() * 0.5;
    let rings = [-thickness - f, -thickness + f, -f, f].map(|g| slant_ring(r, lean, g));
    let mut out = Vec::with_capacity(72);
    strip(&mut out, &rings[1], &rings[0], &[1.0; 4], &[0.0; 4]);
    strip(&mut out, &rings[1], &rings[2], &[1.0; 4], &[1.0; 4]);
    strip(&mut out, &rings[2], &rings[3], &[1.0; 4], &[0.0; 4]);
    push_mesh(actors, out.into(), 0.0, 0.0, c, BlendMode::Alpha, z);
}

/// [`slant`]'s shape filled with colour that varies across it: `stops` are
/// (distance along the shape from its left edge, RGBA, straight alpha) in
/// increasing order, blended linearly between, each slice cut on the slant.
/// Every edge is feathered like [`slant`]'s, so a gradient box is one
/// antialiased mesh: compose layers into the stops rather than stacking
/// shapes, whose coincident feathered edges would show a seam.
pub fn slant_wash(actors: &mut Vec<Actor>, r: Rect, lean: f32, stops: &[(f32, [f32; 4])], z: i16) {
    if stops.is_empty() || r.w <= 0.0 || r.h <= 0.0 {
        return;
    }
    let f = hairline() * 0.5;
    let h = r.h.max(1e-3);
    // The slanted sides move sideways by f / cos to sit f px off the edge.
    let side = f * lean.hypot(h) / h;
    let along = |x: f32, y: f32| [r.x + x + lean * (r.y + r.h - y) / h, y];
    // Columns from edge to edge: the first and last stops stretch to the ends.
    let mut cols: Vec<(f32, [f32; 4])> = Vec::with_capacity(stops.len() + 2);
    let first = stops[0].1;
    let last = stops[stops.len() - 1].1;
    cols.push((side, first));
    for &(x, c) in stops {
        if x > side && x < r.w - side {
            cols.push((x, c));
        }
    }
    cols.push((r.w - side, last));
    let (yt, yb, ot, ob) = (r.y + f, r.y + r.h - f, r.y - f, r.y + r.h + f);
    let clear = |c: [f32; 4]| [c[0], c[1], c[2], 0.0];
    let v = |p: [f32; 2], color: [f32; 4]| MeshVertex { pos: p, color };
    let mut out = Vec::with_capacity(cols.len() * 18 + 12);
    for pair in cols.windows(2) {
        let ((xa, ca), (xb, cb)) = (pair[0], pair[1]);
        if xb <= xa {
            continue;
        }
        let (bl, br, tr, tl) = (along(xa, yb), along(xb, yb), along(xb, yt), along(xa, yt));
        tri(&mut out, flat_pos, [v(tl, ca), v(tr, cb), v(br, cb)]);
        tri(&mut out, flat_pos, [v(tl, ca), v(br, cb), v(bl, ca)]);
        // Feathers above and below, out to the shape's outer edge.
        let (otl, otr, obl, obr) = (along(xa, ot), along(xb, ot), along(xa, ob), along(xb, ob));
        tri(&mut out, flat_pos, [v(otl, clear(ca)), v(otr, clear(cb)), v(tr, cb)]);
        tri(&mut out, flat_pos, [v(otl, clear(ca)), v(tr, cb), v(tl, ca)]);
        tri(&mut out, flat_pos, [v(bl, ca), v(br, cb), v(obr, clear(cb))]);
        tri(&mut out, flat_pos, [v(bl, ca), v(obr, clear(cb)), v(obl, clear(ca))]);
    }
    // Feathers down the slanted ends, corner to corner.
    for (x_in, x_out, c) in [(side, -side, first), (r.w - side, r.w + side, last)] {
        let (ti, bi) = (along(x_in, yt), along(x_in, yb));
        let (to, bo) = (along(x_out, ot), along(x_out, ob));
        let (ti_o, bi_o) = (along(x_in, ot), along(x_in, ob));
        tri(&mut out, flat_pos, [v(ti, c), v(bi, c), v(bo, clear(c))]);
        tri(&mut out, flat_pos, [v(ti, c), v(bo, clear(c)), v(to, clear(c))]);
        // The corners between the end feather and the top and bottom ones.
        tri(&mut out, flat_pos, [v(ti, c), v(to, clear(c)), v(ti_o, clear(c))]);
        tri(&mut out, flat_pos, [v(bi, c), v(bi_o, clear(c)), v(bo, clear(c))]);
    }
    if !out.is_empty() {
        push_mesh(actors, out.into(), 0.0, 0.0, [1.0; 4], BlendMode::Alpha, z);
    }
}

/// Soft light around [`slant`]'s shape, fading to nothing `spread` px out;
/// drawn additively.
#[allow(clippy::too_many_arguments)]
pub fn slant_glow(actors: &mut Vec<Actor>, r: Rect, lean: f32, color: Rgb, spread: f32, alpha: f32, z: i16) {
    if r.w <= 0.0 || r.h <= 0.0 || alpha <= 0.0 || spread <= 0.0 {
        return;
    }
    const BANDS: usize = 6;
    let mut out = Vec::with_capacity(BANDS * 24);
    for k in 0..BANDS {
        let (t0, t1) = (k as f32 / BANDS as f32, (k + 1) as f32 / BANDS as f32);
        let fall = |t: f32| (1.0 - t).powi(2);
        let (a, b) = (slant_ring(r, lean, t0 * spread), slant_ring(r, lean, t1 * spread));
        strip(&mut out, &a, &b, &[fall(t0); 4], &[fall(t1); 4]);
    }
    push_mesh(actors, out.into(), 0.0, 0.0, [color[0], color[1], color[2], alpha], BlendMode::Add, z);
}

/// Coloured vertices (canvas pixels) drawn additively, as light.
pub fn mesh_add(actors: &mut Vec<Actor>, vertices: Mesh, alpha: f32, z: i16) {
    if alpha > 0.0 && !vertices.is_empty() {
        push_mesh(actors, vertices, 0.0, 0.0, [1.0, 1.0, 1.0, alpha], BlendMode::Add, z);
    }
}

/// A ring like [`super::ring_mesh`] with both edges feathered, and for a
/// part ring, both cut ends too.
pub(super) fn ring(radius: f32, thickness: f32, fraction: f32, color: [f32; 4]) -> Mesh {
    let fraction = fraction.clamp(0.0, 1.0);
    let mut values = vec![radius, thickness, fraction * 64.0];
    values.extend(color.map(|c| c * 64.0));
    cached_flat(key(6, &values), || {
        let f = hairline() * 0.5;
        let segments = (corner_segments(radius) * 4).max(48);
        let filled = (fraction * segments as f32).ceil() as usize;
        let at = |angle: f32, r: f32| [radius + angle.sin() * r, radius - angle.cos() * r];
        let edges = [radius + f, radius - f, radius - thickness + f, radius - thickness - f];
        let alphas = [0.0, 1.0, 1.0, 0.0];
        let c = |a: f32| [color[0], color[1], color[2], a];
        let mut out = Vec::with_capacity(filled * 18 + 36);
        // One slice of the ring between two angles, its alpha scaled by
        // `k0` at the first and `k1` at the second.
        let mut slice = |a0: f32, a1: f32, k0: f32, k1: f32| {
            for band in 0..3 {
                let (r0, r1) = (edges[band], edges[band + 1].max(0.0));
                let (b0, b1) = (alphas[band] * color[3], alphas[band + 1] * color[3]);
                let v = |p, a| MeshVertex { pos: p, color: c(a) };
                out.extend([v(at(a0, r0), b0 * k0), v(at(a1, r0), b0 * k1), v(at(a1, r1), b1 * k1)]);
                out.extend([v(at(a0, r0), b0 * k0), v(at(a1, r1), b1 * k1), v(at(a0, r1), b1 * k0)]);
            }
        };
        let turn = |i: usize| (i as f32 / segments as f32).min(fraction) * std::f32::consts::TAU;
        for i in 0..filled {
            slice(turn(i), turn(i + 1), 1.0, 1.0);
        }
        if fraction > 0.0 && fraction < 1.0 {
            // Each cut end fades out over a device pixel (measured at the
            // ring's middle) past the nominal end.
            let d = 2.0 * f / (radius - thickness * 0.5).max(f);
            let end = fraction * std::f32::consts::TAU;
            slice(end, end + d, 1.0, 0.0);
            slice(-d, 0.0, 0.0, 1.0);
        }
        out
    })
}

// ---- images ---------------------------------------------------------------

/// Unit-UV rounded-rectangle vertices for an image, feathered at the edge.
fn rounded_image_mesh(w: f32, h: f32, r: f32) -> (Arc<[TexturedMeshVertex]>, u64) {
    let key = key(7, &[w, h, r]);
    let vertices = match cached(key, || {
        let f = hairline() * 0.5;
        let n = corner_segments(r + f);
        let (mut inner, mut outer) = (Vec::new(), Vec::new());
        contour(w, h, r, -f, n, &mut inner);
        contour(w, h, r, f, n, &mut outer);
        // The feather straddles the outline, so UVs run a hair past 0..1
        // and the clamped sampler repeats the edge texels there.
        let v = |p: [f32; 2], a: f32| TexturedMeshVertex {
            pos: [p[0], p[1], 0.0],
            uv: [p[0] / w, p[1] / h],
            color: [1.0, 1.0, 1.0, a],
            ..TexturedMeshVertex::default()
        };
        let mut out = Vec::with_capacity(inner.len() * 9);
        let tpos = |v: &TexturedMeshVertex| [v.pos[0], v.pos[1]];
        let solid: Vec<TexturedMeshVertex> = inner.iter().map(|&p| v(p, 1.0)).collect();
        fill_convex(&mut out, &solid, tpos);
        for i in 0..inner.len() {
            let j = (i + 1) % inner.len();
            tri(&mut out, tpos, [v(inner[i], 1.0), v(outer[i], 0.0), v(outer[j], 0.0)]);
            tri(&mut out, tpos, [v(inner[i], 1.0), v(outer[j], 0.0), v(inner[j], 1.0)]);
        }
        Cached::Textured(out.into())
    }) {
        Cached::Textured(vertices) => vertices,
        Cached::Flat(_) => unreachable!("cache keys are per kind"),
    };
    (vertices, key)
}

/// An image clipped to a rounded rectangle with antialiased edges. `uv` is
/// the part of the texture to show (`[u0, v0, u1, v1]`, like
/// `customtexturerect`); `tint` multiplies it.
#[allow(clippy::too_many_arguments)]
pub fn image_tinted(actors: &mut Vec<Actor>, texture: &str, r: Rect, radius: f32, uv: [f32; 4], tint: [f32; 4], z: i16) {
    if r.w <= 0.0 || r.h <= 0.0 || tint[3] <= 0.0 {
        return;
    }
    let rad = clamp_radius(r.w, r.h, radius);
    let (vertices, geom_cache_key) = rounded_image_mesh(r.w, r.h, rad);
    push_image(actors, MeshTexture::Key(Arc::from(texture)), None, r, vertices, geom_cache_key, uv, tint, z);
}

#[allow(clippy::too_many_arguments)]
fn push_image(
    actors: &mut Vec<Actor>,
    texture: MeshTexture,
    environment: Option<MeshEnvironment>,
    r: Rect,
    vertices: Arc<[TexturedMeshVertex]>,
    geom_cache_key: u64,
    uv: [f32; 4],
    tint: [f32; 4],
    z: i16,
) {
    actors.push(Actor::TexturedMesh {
        vertex_color_encoding: Default::default(),
        environment,
        align: [0.0, 0.0],
        offset: [r.x, r.y],
        world_z: 0.0,
        size: [SizeSpec::Px(0.0), SizeSpec::Px(0.0)],
        local_transform: deadlib_math::Mat4::IDENTITY,
        texture,
        tint,
        glow: [0.0; 4],
        vertices,
        geom_cache_key,
        uv_scale: [uv[2] - uv[0], uv[3] - uv[1]],
        uv_offset: [uv[0], uv[1]],
        uv_tex_shift: [0.0, 0.0],
        depth_test: false,
        depth_write: false,
        depth_test_on_fail: false,
        clear_depth: false,
        clear_depth_after: false,
        cull_mode: CullMode::None,
        visible: true,
        blend: BlendMode::Alpha,
        z,
    });
}

/// An image clipped to a rounded rectangle; see [`image_tinted`].
pub fn image(actors: &mut Vec<Actor>, texture: &str, r: Rect, radius: f32, uv: [f32; 4], alpha: f32, z: i16) {
    image_tinted(actors, texture, r, radius, uv, [1.0, 1.0, 1.0, alpha], z);
}

/// An image clipped to a rounded rectangle whose opacity follows a
/// horizontal ramp, as [`rounded_fade`]: `fade` is `[x0, a0, x1, a1]` in
/// canvas pixels from `r.x`. For art that washes in from one side, in place
/// of a `fadeleft` / `faderight` sprite.
#[allow(clippy::too_many_arguments)]
pub fn image_fade(actors: &mut Vec<Actor>, texture: &str, r: Rect, radius: f32, uv: [f32; 4], alpha: f32, fade: [f32; 4], z: i16) {
    if r.w <= 0.0 || r.h <= 0.0 || alpha <= 0.0 || fade[1].max(fade[3]) <= 0.0 {
        return;
    }
    let rad = clamp_radius(r.w, r.h, radius);
    let key = key(9, &[r.w, r.h, rad, fade[0], fade[1] * 64.0, fade[2], fade[3] * 64.0]);
    let vertices = match cached(key, || {
        let flat = rounded_fade_mesh(r.w, r.h, rad, fade);
        Cached::Textured(
            flat.iter()
                .map(|v| TexturedMeshVertex {
                    pos: [v.pos[0], v.pos[1], 0.0],
                    uv: [v.pos[0] / r.w, v.pos[1] / r.h],
                    color: v.color,
                    ..TexturedMeshVertex::default()
                })
                .collect(),
        )
    }) {
        Cached::Textured(vertices) => vertices,
        Cached::Flat(_) => unreachable!("cache keys are per kind"),
    };
    push_image(actors, MeshTexture::Key(Arc::from(texture)), None, r, vertices, key, uv, [1.0, 1.0, 1.0, alpha], z);
}

// ---- gradients ------------------------------------------------------------

/// `mesh` with every vertex's alpha scaled by a vertical ramp from `top` at
/// y = 0 to `bottom` at y = `h`. Exact for any of the rounded meshes here:
/// the ramp is affine, so interpolation across their long triangles is too.
fn vertical(mesh: &[MeshVertex], h: f32, top: f32, bottom: f32) -> Vec<MeshVertex> {
    mesh.iter()
        .map(|v| {
            let t = (v.pos[1] / h.max(1e-3)).clamp(0.0, 1.0);
            let mut v = *v;
            v.color[3] *= (bottom - top).mul_add(t, top);
            v
        })
        .collect()
}

/// A filled rounded rectangle in `c` whose opacity runs from `top` at its
/// top edge to `bottom` at its foot (times `c`'s alpha).
#[allow(clippy::too_many_arguments)]
pub fn rounded_vfade(actors: &mut Vec<Actor>, r: Rect, radius: f32, c: [f32; 4], top: f32, bottom: f32, z: i16) {
    if r.w <= 0.0 || r.h <= 0.0 || c[3] <= 0.0 || top.max(bottom) <= 0.0 {
        return;
    }
    let rad = clamp_radius(r.w, r.h, radius);
    let mesh = cached_flat(key(10, &[r.w, r.h, rad, top * 64.0, bottom * 64.0]), || {
        vertical(&rounded_rect_mesh(r.w, r.h, rad), r.h, top, bottom)
    });
    push_mesh(actors, mesh, r.x, r.y, c, BlendMode::Alpha, z);
}

/// A rounded outline like [`outline`] whose opacity runs from `top` at its
/// top edge to `bottom` at its foot: a rim catching light from above.
#[allow(clippy::too_many_arguments)]
pub fn rim(actors: &mut Vec<Actor>, r: Rect, radius: f32, thickness: f32, c: [f32; 4], top: f32, bottom: f32, z: i16) {
    if r.w <= 0.0 || r.h <= 0.0 || c[3] <= 0.0 || top.max(bottom) <= 0.0 {
        return;
    }
    let rad = clamp_radius(r.w, r.h, radius);
    let mesh = cached_flat(key(11, &[r.w, r.h, rad, thickness, top * 64.0, bottom * 64.0]), || {
        vertical(&rounded_outline_mesh(r.w, r.h, rad, thickness), r.h, top, bottom)
    });
    push_mesh(actors, mesh, r.x, r.y, c, BlendMode::Alpha, z);
}

/// A rectangle of `color` whose opacity at each point is `alpha(u, v)`
/// (both 0..1 across `r`), sampled on a `cols` x `rows` grid and
/// interpolated between: for smooth washes such as a vignette, in one
/// cached mesh. `params` must be everything `alpha` depends on; it keys
/// the cache.
#[allow(clippy::too_many_arguments)]
pub fn field(
    actors: &mut Vec<Actor>,
    r: Rect,
    color: Rgb,
    grid: [usize; 2],
    params: &[f32],
    alpha: impl Fn(f32, f32) -> f32,
    z: i16,
) {
    if r.w <= 0.0 || r.h <= 0.0 {
        return;
    }
    let [cols, rows] = grid.map(|n| n.max(1));
    let mut values = vec![r.w, r.h, cols as f32, rows as f32];
    values.extend(params.iter().map(|p| p * 64.0));
    let mesh = cached_flat(key(12, &values), || {
        let at = |i: usize, j: usize| {
            let (u, v) = (i as f32 / cols as f32, j as f32 / rows as f32);
            MeshVertex { pos: [u * r.w, v * r.h], color: [1.0, 1.0, 1.0, alpha(u, v).clamp(0.0, 1.0)] }
        };
        let mut out = Vec::with_capacity(cols * rows * 6);
        for j in 0..rows {
            for i in 0..cols {
                let quad = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                tri(&mut out, flat_pos, [quad[0], quad[1], quad[2]]);
                tri(&mut out, flat_pos, [quad[0], quad[2], quad[3]]);
            }
        }
        out
    });
    push_mesh(actors, mesh, r.x, r.y, [color[0], color[1], color[2], 1.0], BlendMode::Alpha, z);
}

// ---- frosted glass --------------------------------------------------------

/// What frosted glass sees through: the blurred copy of the scene art, laid
/// out exactly as the backdrop is drawn, so a pane shows a blur of what is
/// behind it and follows the backdrop as it drifts.
#[derive(Clone)]
pub struct Frost {
    /// Glass textures with opacity, previous first: while songs change the
    /// arriving one fades in over the one before. `None` until art arrives.
    pub layers: [(Option<Arc<str>>, f32); 2],
    /// The canvas rectangle each layer's texture is stretched over.
    pub frames: [Rect; 2],
    /// Tints the rim light, very faintly.
    pub accent: Rgb,
    /// The live blur of the whole scene behind the glass (a render target,
    /// see [`crate::live_glass`]) and the canvas rectangle it covers. When
    /// set, panes sample it instead of `layers`.
    pub live: Option<(TextureHandle, Rect)>,
    /// Time and loudness, for the light moving in shader glass.
    pub light: crate::shade::Light,
}

impl Frost {
    /// Plain dark glass, with no art behind it.
    pub fn bare() -> Self {
        Self {
            layers: [(None, 0.0), (None, 0.0)],
            frames: [Rect::new(0.0, 0.0, 1.0, 1.0); 2],
            accent: [1.0; 3],
            live: None,
            light: crate::shade::Light::default(),
        }
    }

    /// UVs into layer `layer`'s texture for the canvas rectangle `r`.
    fn uv(&self, layer: usize, r: Rect) -> [f32; 4] {
        frame_uv(self.frames[layer], r)
    }
}

/// UVs into a texture stretched over `f` for the canvas rectangle `r`.
fn frame_uv(f: Rect, r: Rect) -> [f32; 4] {
    [(r.x - f.x) / f.w, (r.y - f.y) / f.h, (r.x + r.w - f.x) / f.w, (r.y + r.h - f.y) / f.h]
}

/// How much the art behind is dimmed through glass, and the dark tint over it.
const GLASS_SHOW: f32 = 0.5;
/// The same through live glass. The live scene is the softened backdrop
/// and its light, not the CPU glass copy, which is graded darker for text.
const GLASS_SHOW_LIVE: f32 = 0.58;
const GLASS_TINT: [f32; 4] = [0.035, 0.04, 0.06, 0.48];
/// The pane with no art behind it: the tint over the plain background.
const GLASS_BARE: [f32; 4] = [0.07, 0.08, 0.11, 0.6];

/// A frosted-glass pane: the blurred scene art behind `r` (lined up with the
/// backdrop), dimmed under a dark tint so text on it reads, with a soft top
/// sheen and a hairline rim lit from above. `lift` (0..1) brightens it, for hover. About six cached meshes.
pub fn glass(actors: &mut Vec<Actor>, frost: &Frost, r: Rect, radius: f32, alpha: f32, lift: f32, z: i16) {
    pane(actors, frost, r, radius, alpha, lift, 0.0, z);
}

/// How wide the bent rim of shader glass is, and how far it bends what is
/// behind, in canvas pixels. Small panes get a rim in proportion.
const LENS_DEPTH: f32 = 11.0;
const LENS_BEND: f32 = 20.0;

/// [`glass`] with light rippling through it as through water, `water` 0-1
/// (shader glass only).
#[allow(clippy::too_many_arguments)]
fn pane(actors: &mut Vec<Actor>, frost: &Frost, r: Rect, radius: f32, alpha: f32, lift: f32, water: f32, z: i16) {
    use crate::shade;
    if r.w <= 0.0 || r.h <= 0.0 || alpha <= 0.0 {
        return;
    }
    if let Some((_, frame)) = frost.live.filter(|_| shade::enabled()) {
        let depth = LENS_DEPTH.min(r.h * 0.22);
        let material = shade::Material::Glass {
            uv: frame_uv(frame, r),
            depth,
            bend: LENS_BEND * depth / LENS_DEPTH,
            water,
            water_colour: super::mix(frost.accent, [0.45, 0.65, 1.0], 0.5),
            show: GLASS_SHOW_LIVE * lift.mul_add(0.25, 1.0),
            tint: [GLASS_TINT[0], GLASS_TINT[1], GLASS_TINT[2], GLASS_TINT[3] * lift.mul_add(-0.3, 1.0)],
            edge: super::mix([1.0; 3], frost.accent, 0.2),
            lift,
        };
        shade::push(actors, r, shade::Shape::Round(clamp_radius(r.w, r.h, radius)), material, 1.0, alpha, frost.light, z);
        return;
    }
    let live = frost.live.is_some();
    let mut covered = false;
    if let Some((target, frame)) = frost.live {
        // Clamped: panes reach past the screen edge, and a target's
        // default for meshes would wrap round to the far side.
        let clamp = MeshEnvironment {
            sampler: Some(MeshSampler::Override { filter: SamplerFilter::Linear, wrap: SamplerWrap::Clamp }),
            camera: None,
            transform: deadlib_math::Mat4::IDENTITY,
            additive_texture: None,
            additive_uv: [0.0, 0.0, 1.0, 1.0],
        };
        let show = GLASS_SHOW_LIVE * lift.mul_add(0.25, 1.0);
        let rad = clamp_radius(r.w, r.h, radius);
        let (vertices, geom_cache_key) = rounded_image_mesh(r.w, r.h, rad);
        let uv = frame_uv(frame, r);
        push_image(actors, MeshTexture::Handle(target), Some(clamp), r, vertices, geom_cache_key, uv, [show, show, show, alpha], z);
        covered = true;
    }
    let show = GLASS_SHOW * lift.mul_add(0.25, 1.0);
    for (layer, (key, a)) in frost.layers.iter().enumerate().filter(|_| !live) {
        let Some(key) = key else {
            continue;
        };
        // The first layer drawn is opaque, so the pane never shows the
        // sharp backdrop through it; later ones fade in over it.
        let a = if covered { *a } else { 1.0 };
        if a > 0.0 {
            image_tinted(actors, key, r, radius, frost.uv(layer, r), [show, show, show, a * alpha], z);
            covered = true;
        }
    }
    let tint = if covered { GLASS_TINT } else { GLASS_BARE };
    let tint_a = tint[3] * lift.mul_add(-0.3, 1.0);
    rounded(actors, r, radius, [tint[0], tint[1], tint[2], tint_a * alpha], z);
    // Light falling on the pane from above.
    rounded_vfade(actors, r, radius, [1.0, 1.0, 1.0, alpha], 0.045 + lift * 0.04, 0.0, z);
    let edge = super::mix([1.0; 3], frost.accent, 0.2);
    let px = hairline();
    rim(actors, r, radius, px, [edge[0], edge[1], edge[2], alpha], 0.32 + lift * 0.1, 0.06, z);
}

/// A card made of glass: a soft shadow at `z`, then a [`RADIUS`](super::RADIUS)
/// [`glass`] pane at `z + 1`. Draw contents from `z + 2` up.
pub fn glass_card(actors: &mut Vec<Actor>, frost: &Frost, r: Rect, alpha: f32, z: i16) {
    shadow_rounded(actors, r, super::RADIUS, 18.0, 6.0, 0.4 * alpha, z);
    pane(actors, frost, r, super::RADIUS, alpha, 0.0, 0.5, z + 1);
}

// ---- strokes --------------------------------------------------------------
//
// A stroke is built as the outline of its whole shape, never as overlapping
// pieces: translucent pieces that overlap blend twice and show as dark
// knots. Each joint is a filleted union, filled once, and the one outline
// round everything carries the feather.

/// A point on a stroke's centre line and its colour there (straight alpha).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    pub pos: [f32; 2],
    pub color: [f32; 4],
}

/// A side branch of a [`tree`]. It leaves trunk point `at` toward the
/// trunk's right (looking along the trunk) and follows `line`, whose first
/// point is that trunk point. Best leaving square to the trunk.
#[derive(Clone, Copy)]
pub struct Branch<'a> {
    pub at: usize,
    pub line: &'a [Ink],
}

fn add2(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] + b[0], a[1] + b[1]]
}

fn sub2(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn mul2(a: [f32; 2], s: f32) -> [f32; 2] {
    [a[0] * s, a[1] * s]
}

fn cross2(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0].mul_add(b[1], -(a[1] * b[0]))
}

fn unit2(a: [f32; 2]) -> [f32; 2] {
    let len = a[0].hypot(a[1]);
    if len > 1e-6 { mul2(a, 1.0 / len) } else { [0.0, 0.0] }
}

fn lerp2(a: [f32; 2], b: [f32; 2], u: f32) -> [f32; 2] {
    [(b[0] - a[0]).mul_add(u, a[0]), (b[1] - a[1]).mul_add(u, a[1])]
}

fn lerp4(a: [f32; 4], b: [f32; 4], u: f32) -> [f32; 4] {
    std::array::from_fn(|i| (b[i] - a[i]).mul_add(u, a[i]))
}

/// A centre line with unit normals pointing to its right.
struct Spine {
    c: Vec<[f32; 2]>,
    n: Vec<[f32; 2]>,
    col: Vec<[f32; 4]>,
}

impl Spine {
    fn new(line: &[Ink]) -> Self {
        let c: Vec<[f32; 2]> = line.iter().map(|p| p.pos).collect();
        let last = c.len().saturating_sub(1);
        let n = (0..c.len())
            .map(|k| {
                let t = unit2(sub2(c[(k + 1).min(last)], c[k.saturating_sub(1)]));
                [t[1], -t[0]]
            })
            .collect();
        Self { c, n, col: line.iter().map(|p| p.color).collect() }
    }

    fn end(&self) -> f32 {
        self.c.len().saturating_sub(1) as f32
    }

    /// Parameter `s` (point index plus fraction) as a segment and fraction.
    fn split(&self, s: f32) -> (usize, f32) {
        let k = (s.max(0.0).floor() as usize).min(self.c.len().saturating_sub(2));
        (k, (s - k as f32).clamp(0.0, 1.0))
    }

    /// The point at `s` pushed `off` to the right (`side` 1) or left (-1).
    /// Between points it runs straight, exactly along the drawn edge.
    fn at(&self, s: f32, side: f32, off: f32) -> [f32; 2] {
        let (k, u) = self.split(s);
        let p = |i: usize| add2(self.c[i], mul2(self.n[i], side * off));
        lerp2(p(k), p(k + 1), u)
    }

    fn normal(&self, s: f32, side: f32) -> [f32; 2] {
        let (k, u) = self.split(s);
        mul2(unit2(lerp2(self.n[k], self.n[k + 1], u)), side)
    }

    fn color(&self, s: f32) -> [f32; 4] {
        let (k, u) = self.split(s);
        lerp4(self.col[k], self.col[k + 1], u)
    }

    /// The edge on `side`, `hw` out, from `from` to `to` (either way), through
    /// every point between.
    fn edge(&self, from: f32, to: f32, side: f32, hw: f32, out: &mut Vec<Rim>) {
        for s in params(from, to) {
            out.push(Rim { p: self.at(s, side, hw), n: self.normal(s, side), col: self.color(s) });
        }
    }

    /// A round cap at point `k`: from the `side` edge round through the
    /// direction `ahead` (1 forward, -1 back) to the other edge.
    fn cap(&self, k: usize, side: f32, ahead: f32, hw: f32, out: &mut Vec<Rim>) {
        let n = mul2(self.n[k], side);
        let t = mul2([-self.n[k][1], self.n[k][0]], ahead);
        let segs = (corner_segments(hw) * 2).max(4);
        for i in 0..=segs {
            let (sin, cos) = (i as f32 / segs as f32 * std::f32::consts::PI).sin_cos();
            let dir = add2(mul2(n, cos), mul2(t, sin));
            out.push(Rim { p: add2(self.c[k], mul2(dir, hw)), n: dir, col: self.col[k] });
        }
    }
}

/// Parameters from `from` to `to` inclusive, through each whole point
/// strictly between.
fn params(from: f32, to: f32) -> Vec<f32> {
    const EPS: f32 = 1e-3;
    let mut out = vec![from];
    if to > from {
        let mut k = from.floor() + 1.0;
        while k < to - EPS {
            if k > from + EPS {
                out.push(k);
            }
            k += 1.0;
        }
    } else {
        let mut k = from.ceil() - 1.0;
        while k > to + EPS {
            if k < from - EPS {
                out.push(k);
            }
            k -= 1.0;
        }
    }
    if (to - from).abs() > EPS {
        out.push(to);
    }
    out
}

/// A point on a stroke's outline, its outward normal and colour.
#[derive(Clone, Copy)]
struct Rim {
    p: [f32; 2],
    n: [f32; 2],
    col: [f32; 4],
}

/// Where segments `p0`-`p1` and `q0`-`q1` cross, as a fraction along each.
fn crossing(p0: [f32; 2], p1: [f32; 2], q0: [f32; 2], q1: [f32; 2]) -> Option<(f32, f32)> {
    let (d, e) = (sub2(p1, p0), sub2(q1, q0));
    let den = cross2(d, e);
    if den.abs() < 1e-9 {
        return None;
    }
    let w = sub2(q0, p0);
    let (u, v) = (cross2(w, e) / den, cross2(w, d) / den);
    ((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v)).then_some((u, v))
}

/// A concave round of radius `r` where `branch`'s `side` edge meets the
/// trunk's right edge within trunk segments `range`: the outline from the
/// trunk edge round to the branch edge, and where it leaves each.
struct Fillet {
    s: f32,
    t: f32,
    rim: Vec<Rim>,
}

fn fillet(trunk: &Spine, range: std::ops::Range<usize>, near: f32, branch: &Spine, side: f32, hw: f32, r: f32) -> Option<Fillet> {
    // The round's centre is where the two edges, pushed out by `r`, cross.
    let off = hw + r;
    let (s, t) = (0..branch.c.len().saturating_sub(1)).find_map(|j| {
        let (q0, q1) = (branch.at(j as f32, side, off), branch.at(j as f32 + 1.0, side, off));
        range
            .clone()
            .filter_map(|i| {
                let (p0, p1) = (trunk.at(i as f32, 1.0, off), trunk.at(i as f32 + 1.0, 1.0, off));
                crossing(p0, p1, q0, q1).map(|(u, v)| (i as f32 + u, j as f32 + v))
            })
            .min_by(|a, b| (a.0 - near).abs().total_cmp(&(b.0 - near).abs()))
    })?;
    let centre = trunk.at(s, 1.0, off);
    let (a, b) = (trunk.at(s, 1.0, hw), branch.at(t, side, hw));
    let (d1, d2) = (unit2(sub2(a, centre)), unit2(sub2(b, centre)));
    let turn = cross2(d1, d2).atan2(d1[0].mul_add(d2[0], d1[1] * d2[1]));
    let segs = ((turn.abs() / (std::f32::consts::PI / 10.0)).ceil() as usize).max(2);
    let (ca, cb) = (trunk.color(s), branch.color(t));
    let rim = (0..=segs)
        .map(|i| {
            let f = i as f32 / segs as f32;
            let (sin, cos) = (turn * f).sin_cos();
            let dir = [d1[0] * cos - d1[1] * sin, d1[0] * sin + d1[1] * cos];
            let p = if i == 0 { a } else if i == segs { b } else { add2(centre, mul2(dir, r)) };
            Rim { p, n: mul2(dir, -1.0), col: lerp4(ca, cb, f) }
        })
        .collect();
    Some(Fillet { s, t, rim })
}

fn stroke_vertex(p: [f32; 2], col: [f32; 4]) -> MeshVertex {
    MeshVertex { pos: p, color: col }
}

/// Fill a quad strip between two point rows of equal length.
fn ribbon(out: &mut Vec<MeshVertex>, a: &[Rim], b: &[Rim]) {
    for k in 0..a.len().min(b.len()).saturating_sub(1) {
        let [p0, p1, q0, q1] = [a[k], a[k + 1], b[k], b[k + 1]].map(|r| stroke_vertex(r.p, r.col));
        tri(out, flat_pos, [p0, q0, q1]);
        tri(out, flat_pos, [p0, q1, p1]);
    }
}

/// Fill a fan from `centre` over `rim`.
fn fan(out: &mut Vec<MeshVertex>, centre: [f32; 2], col: [f32; 4], rim: &[Rim]) {
    for w in rim.windows(2) {
        tri(out, flat_pos, [stroke_vertex(centre, col), stroke_vertex(w[0].p, w[0].col), stroke_vertex(w[1].p, w[1].col)]);
    }
}

/// Triangulate a simple polygon by clipping ears.
fn ear_clip(out: &mut Vec<MeshVertex>, poly: &[Rim]) {
    let n = poly.len();
    if n < 3 {
        return;
    }
    let area: f32 = (0..n).map(|i| cross2(poly[i].p, poly[(i + 1) % n].p)).sum();
    let sign = area.signum();
    let mut idx: Vec<usize> = (0..n).collect();
    let inside = |p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
        let (d1, d2, d3) = (area2(a, b, p) * sign, area2(b, c, p) * sign, area2(c, a, p) * sign);
        d1 > 1e-7 && d2 > 1e-7 && d3 > 1e-7
    };
    while idx.len() > 3 {
        let m = idx.len();
        let ear = (0..m).find_map(|i| {
            let (a, b, c) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let turn = area2(poly[a].p, poly[b].p, poly[c].p) * sign;
            if turn < -1e-7 {
                return None;
            }
            if turn <= 1e-7 {
                return Some((i, None));
            }
            let blocked = idx.iter().any(|&o| ![a, b, c].contains(&o) && inside(poly[o].p, poly[a].p, poly[b].p, poly[c].p));
            (!blocked).then_some((i, Some([a, b, c])))
        });
        let Some((i, t)) = ear else {
            break;
        };
        if let Some(t) = t {
            tri(out, flat_pos, t.map(|k| stroke_vertex(poly[k].p, poly[k].col)));
        }
        idx.remove(i);
    }
    if idx.len() == 3 {
        tri(out, flat_pos, [idx[0], idx[1], idx[2]].map(|k| stroke_vertex(poly[k].p, poly[k].col)));
    }
}

/// Append `rims`, skipping any point that repeats the one before it.
fn extend_rims(out: &mut Vec<Rim>, rims: impl IntoIterator<Item = Rim>) {
    for r in rims {
        if out.last().is_none_or(|l| (l.p[0] - r.p[0]).abs() + (l.p[1] - r.p[1]).abs() > 1e-4) {
            out.push(r);
        }
    }
}

/// A branch joined to the trunk: what fills it, and its outline from the
/// lower round (trunk side) out round its tip and back to the upper round.
struct Joint {
    outline: Vec<Rim>,
    s_upper: f32,
    s_lower: f32,
}

fn joint(out: &mut Vec<MeshVertex>, trunk: &Spine, branch: &Spine, at: usize, hw: f32, r: f32) -> Option<Joint> {
    const REACH: usize = 12;
    let near = at as f32;
    let last_seg = trunk.c.len().checked_sub(1)?;
    let up = fillet(trunk, at.saturating_sub(REACH)..at, near, branch, 1.0, hw, r)?;
    let down = fillet(trunk, at..(at + REACH).min(last_seg), near, branch, -1.0, hw, r)?;
    if !(up.s < near && down.s > near) {
        return None;
    }
    let tm = up.t.max(down.t);
    if tm >= branch.end() {
        return None;
    }
    // The joint: round the upper fillet, across the branch where both
    // fillets are behind, back round the lower one and up the trunk edge.
    let mut poly = Vec::new();
    extend_rims(&mut poly, up.rim.iter().copied());
    branch.edge(up.t, tm, 1.0, hw, &mut poly);
    let mut lower = Vec::new();
    branch.edge(tm, down.t, -1.0, hw, &mut lower);
    extend_rims(&mut poly, lower);
    extend_rims(&mut poly, down.rim.iter().rev().copied());
    let mut back = Vec::new();
    trunk.edge(down.s, up.s, 1.0, hw, &mut back);
    let skip = back.len().saturating_sub(1);
    extend_rims(&mut poly, back.into_iter().take(skip));
    ear_clip(out, &poly);
    // The branch beyond, and its tip.
    let (mut upper, mut lower) = (Vec::new(), Vec::new());
    branch.edge(tm, branch.end(), 1.0, hw, &mut upper);
    branch.edge(tm, branch.end(), -1.0, hw, &mut lower);
    ribbon(out, &upper, &lower);
    let last = branch.c.len() - 1;
    let mut tip = Vec::new();
    branch.cap(last, -1.0, 1.0, hw, &mut tip);
    fan(out, branch.c[last], branch.col[last], &tip);
    let mut outline = down.rim;
    let mut edge = Vec::new();
    branch.edge(down.t, branch.end(), -1.0, hw, &mut edge);
    extend_rims(&mut outline, edge);
    extend_rims(&mut outline, tip);
    let mut edge = Vec::new();
    branch.edge(branch.end(), up.t, 1.0, hw, &mut edge);
    extend_rims(&mut outline, edge);
    extend_rims(&mut outline, up.rim.into_iter().rev());
    Some(Joint { outline, s_upper: up.s, s_lower: down.s })
}

/// Build a stroke `trunk` with `branches` into `out`, each point of the
/// shape covered once and its outline feathered over one device pixel.
fn build_tree(out: &mut Vec<MeshVertex>, trunk: &[Ink], branches: &[Branch], width: f32, round: f32) {
    if trunk.len() < 2 {
        return;
    }
    let f = hairline();
    // The solid core stops half a feather short of the nominal edge.
    let hw = (width - f).max(f * 0.5) * 0.5;
    let spine = Spine::new(trunk);
    let last = trunk.len() - 1;
    let (mut left, mut right) = (Vec::new(), Vec::new());
    spine.edge(0.0, spine.end(), -1.0, hw, &mut left);
    spine.edge(0.0, spine.end(), 1.0, hw, &mut right);
    ribbon(out, &left, &right);
    let (mut head, mut tail) = (Vec::new(), Vec::new());
    spine.cap(0, 1.0, -1.0, hw, &mut head);
    spine.cap(last, -1.0, 1.0, hw, &mut tail);
    fan(out, spine.c[0], spine.col[0], &head);
    fan(out, spine.c[last], spine.col[last], &tail);
    // Branches nearest the tail first: the outline climbs the right edge.
    let mut joints: Vec<Joint> = Vec::new();
    let mut order: Vec<&Branch> = branches.iter().filter(|b| b.at > 0 && b.at < last && b.line.len() >= 2).collect();
    order.sort_by_key(|b| std::cmp::Reverse(b.at));
    for b in order {
        let branch = Spine::new(b.line);
        let fits = joints.last().is_none_or(|j| j.s_upper > b.at as f32);
        match joint(out, &spine, &branch, b.at, hw, round).filter(|j| fits && j.s_lower < joints.last().map_or(f32::MAX, |p| p.s_upper)) {
            Some(j) => joints.push(j),
            // Too tight to join cleanly: drawn on its own over the trunk.
            None => build_tree(out, b.line, &[], width, round),
        }
    }
    // The outline: over the head, down the left, round the tail, and back
    // up the right, out and round each branch on the way.
    let mut outline = head;
    extend_rims(&mut outline, left);
    extend_rims(&mut outline, tail);
    let mut s = spine.end();
    for j in joints {
        let mut edge = Vec::new();
        spine.edge(s, j.s_lower, 1.0, hw, &mut edge);
        extend_rims(&mut outline, edge);
        extend_rims(&mut outline, j.outline);
        s = j.s_upper;
    }
    let mut edge = Vec::new();
    spine.edge(s, 0.0, 1.0, hw, &mut edge);
    extend_rims(&mut outline, edge);
    // The feather: one band all the way round, opaque inside, clear out.
    let n = outline.len();
    for i in 0..n {
        let (a, b) = (outline[i], outline[(i + 1) % n]);
        let clear = |r: Rim| stroke_vertex(add2(r.p, mul2(r.n, f)), [r.col[0], r.col[1], r.col[2], 0.0]);
        let (pa, pb, qa, qb) = (stroke_vertex(a.p, a.col), stroke_vertex(b.p, b.col), clear(a), clear(b));
        tri(out, flat_pos, [pa, qa, qb]);
        tri(out, flat_pos, [pa, qb, pb]);
    }
}

/// An antialiased stroke `width` thick along `trunk`, with round ends and
/// filleted `branches` (joints rounded to `round`), coloured per point.
/// The whole shape is one mesh in which no pixel is covered twice, so a
/// translucent tree has the same opacity everywhere, joints included.
/// Rebuilt per call (it is cheap); not cached.
pub fn tree(actors: &mut Vec<Actor>, trunk: &[Ink], branches: &[Branch], width: f32, round: f32, z: i16) {
    let mut out = Vec::with_capacity(trunk.len() * 18 + branches.len() * 160);
    build_tree(&mut out, trunk, branches, width, round);
    if !out.is_empty() {
        push_mesh(actors, out.into(), 0.0, 0.0, [1.0; 4], BlendMode::Alpha, z);
    }
}

/// Antialiased lines `width` thick along each of `lines`, coloured per
/// point, drawn additively as light in one mesh. Built as a plain strip per
/// line (a solid core and a one-device-pixel feather each side, joints
/// mitred by the averaged normal), so it is cheap enough to rebuild for
/// dozens of lines every frame. Points should be closely spaced.
pub fn threads_add<'a>(actors: &mut Vec<Actor>, lines: impl IntoIterator<Item = &'a [Ink]>, width: f32, z: i16) {
    let f = hairline();
    let core = (width - f).max(f * 0.5) * 0.5;
    let edge = core + f;
    let mut out: Vec<MeshVertex> = Vec::new();
    for line in lines {
        let n = line.len();
        if n < 2 {
            continue;
        }
        let normal = |i: usize| {
            let (a, b) = (line[i.saturating_sub(1)].pos, line[(i + 1).min(n - 1)].pos);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = dx.hypot(dy).max(1e-6);
            [-dy / len, dx / len]
        };
        let mut prev: Option<[MeshVertex; 4]> = None;
        for (i, ink) in line.iter().enumerate() {
            let nm = normal(i);
            let at = |d: f32, a: f32| MeshVertex {
                pos: [nm[0].mul_add(d, ink.pos[0]), nm[1].mul_add(d, ink.pos[1])],
                color: [ink.color[0], ink.color[1], ink.color[2], ink.color[3] * a],
            };
            let row = [at(-edge, 0.0), at(-core, 1.0), at(core, 1.0), at(edge, 0.0)];
            if let Some(p) = prev {
                for k in 0..3 {
                    out.extend([p[k], row[k], row[k + 1], p[k], row[k + 1], p[k + 1]]);
                }
            }
            prev = Some(row);
        }
    }
    if !out.is_empty() {
        push_mesh(actors, out.into(), 0.0, 0.0, [1.0; 4], BlendMode::Add, z);
    }
}

#[cfg(test)]
mod glass_tests {
    use super::*;

    fn vertices(actors: &[Actor]) -> usize {
        actors
            .iter()
            .map(|actor| match actor {
                Actor::Mesh { vertices, .. } => vertices.len(),
                Actor::TexturedMesh { vertices, .. } => vertices.len(),
                _ => 0,
            })
            .sum()
    }

    fn frost() -> Frost {
        Frost {
            layers: [(None, 1.0), (Some(Arc::from("glass")), 1.0)],
            frames: [Rect::new(-40.0, -20.0, 940.0, 520.0); 2],
            accent: [1.0, 0.5, 0.2],
            live: None,
            light: crate::shade::Light::default(),
        }
    }

    /// What a glass card costs per frame against the flat card it replaces
    /// (`cargo test -p deadsync-theme-proto glass_cost -- --nocapture`).
    #[test]
    fn glass_cost() {
        let r = Rect::new(28.0, 158.0, 454.0, 150.0);
        let mut flat = Vec::new();
        super::super::card(&mut flat, r, 1.0, 2);
        let mut pane = Vec::new();
        glass_card(&mut pane, &frost(), r, 1.0, 2);
        println!(
            "card: {} actors / {} vertices; glass card: {} / {}",
            flat.len(),
            vertices(&flat),
            pane.len(),
            vertices(&pane)
        );
        assert_eq!(pane.len(), flat.len() + 3, "shadow, art, tint, sheen, rim");
    }

    #[test]
    fn glass_samples_the_backdrop_under_the_pane() {
        let f = frost();
        let uv = f.uv(1, Rect::new(-40.0, -20.0, 940.0, 520.0));
        assert_eq!(uv, [0.0, 0.0, 1.0, 1.0]);
        let [u0, v0, u1, v1] = f.uv(1, Rect::new(430.0, 240.0, 94.0, 52.0));
        assert!((u0 - 0.5).abs() < 1e-6 && (v0 - 0.5).abs() < 1e-6);
        assert!((u1 - 0.6).abs() < 1e-6 && (v1 - 0.6).abs() < 1e-6);
    }

    #[test]
    fn live_glass_samples_the_blurred_scene_clamped_and_skips_the_art() {
        let f = Frost { live: Some((42, Rect::new(0.0, 0.0, 854.0, 480.0))), ..frost() };
        let mut actors = Vec::new();
        glass(&mut actors, &f, Rect::new(427.0, 240.0, 500.0, 40.0), 7.0, 1.0, 0.0, 4);
        let images: Vec<_> = actors
            .iter()
            .filter_map(|a| match a {
                Actor::TexturedMesh { texture, environment, uv_offset, uv_scale, .. } => {
                    Some((texture.clone(), environment.as_ref().and_then(|e| e.sampler), *uv_offset, *uv_scale))
                }
                _ => None,
            })
            .collect();
        assert_eq!(images.len(), 1);
        let (texture, sampler, offset, scale) = &images[0];
        assert_eq!(*texture, MeshTexture::Handle(42));
        assert!(matches!(sampler, Some(MeshSampler::Override { wrap: SamplerWrap::Clamp, .. })));
        assert!((offset[0] - 0.5).abs() < 1e-6 && (offset[1] - 0.5).abs() < 1e-6);
        // Reaching past the screen edge is fine: the sampler clamps.
        assert!(offset[0] + scale[0] > 1.0);
    }

    #[test]
    fn bare_glass_has_no_texture() {
        let mut actors = Vec::new();
        glass(&mut actors, &Frost::bare(), Rect::new(0.0, 0.0, 100.0, 40.0), 7.0, 1.0, 0.0, 4);
        assert!(actors.iter().all(|a| matches!(a, Actor::Mesh { .. })));
    }
}

#[cfg(test)]
mod stroke_tests {
    use super::*;

    /// Summed coverage at `p` over every triangle: 1 where the stroke is
    /// solid, never more (a pixel covered twice would blend twice).
    fn coverage(mesh: &[MeshVertex], p: [f32; 2]) -> f32 {
        mesh.chunks(3)
            .filter_map(|t| {
                let (a, b, c) = (t[0].pos, t[1].pos, t[2].pos);
                let area = area2(a, b, c);
                let (wa, wb, wc) = (area2(b, c, p) / area, area2(c, a, p) / area, area2(a, b, p) / area);
                (wa > 1e-5 && wb > 1e-5 && wc > 1e-5).then(|| wa * t[0].color[3] + wb * t[1].color[3] + wc * t[2].color[3])
            })
            .sum()
    }

    fn ink(x: f32, y: f32) -> Ink {
        Ink { pos: [x, y], color: [1.0; 4] }
    }

    #[test]
    fn a_tree_covers_each_point_once() {
        // A gently bowed trunk with square branches, one bent into an S.
        let trunk: Vec<Ink> = (0..60).map(|k| ink(20.0 + (k as f32 * 0.05).sin() * 3.0, k as f32 * 2.0)).collect();
        let at = |k: usize, dy: f32| -> Vec<Ink> {
            let j = trunk[k].pos;
            (0..=8)
                .map(|i| {
                    let u = i as f32 / 8.0;
                    let s = u * u * (3.0 - 2.0 * u);
                    ink(j[0] + u * 5.0, j[1] + dy * s)
                })
                .collect()
        };
        let lines = [at(12, 0.0), at(30, -4.0), at(45, 3.0)];
        let branches: Vec<Branch> = [12, 30, 45].iter().zip(&lines).map(|(&at, line)| Branch { at, line }).collect();
        let mut out = Vec::new();
        build_tree(&mut out, &trunk, &branches, 1.5, 1.0);
        let mut worst: f32 = 0.0;
        let mut solid = 0;
        for i in 0..200 {
            for j in 0..650 {
                let c = coverage(&out, [10.0 + i as f32 * 0.1, -4.0 + j as f32 * 0.2]);
                worst = worst.max(c);
                solid += usize::from(c > 0.999);
            }
        }
        assert!(worst < 1.0 + 1e-3, "a point is covered {worst} times over");
        // A branch that failed to join is drawn over the trunk, covering it twice.
        assert!(solid > 500, "the stroke has a solid core");
    }
}

#[cfg(test)]
mod shape_cache_tests {
    use super::*;

    #[test]
    fn shapes_in_use_survive_the_cache_filling_up() {
        let mut cache = ShapeCache::default();
        let shape = || Cached::Flat(Vec::new().into());
        cache.insert(u64::MAX, shape());
        for key in 0..GENERATION_LIMIT as u64 * 5 {
            assert!(cache.get(u64::MAX).is_some(), "dropped at {key}");
            cache.insert(key, shape());
            assert!(cache.young.len() + cache.old.len() <= GENERATION_LIMIT * 2);
        }
        assert!(cache.get(0).is_none());
    }
}
