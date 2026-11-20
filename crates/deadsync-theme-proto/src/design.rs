//! Proto's design system: colour, type, spacing, shape and motion tokens, and
//! the few primitives every screen is built from. Screens should not reach
//! for raw colours, font names or pixel sizes outside this module.

use crate::act;
use deadlib_present::actors::Actor;
use deadlib_present::actors::SizeSpec;
use deadlib_present::render::{BlendMode, MeshVertex};
use image::{Rgba, RgbaImage};
use std::sync::Arc;

mod crisp;
pub use crisp::{
    FONT_TIERS, UI_FACES, UiFace, burst_round, device_scale, font_for_size, glow_rounded, hairline, image,
    image_tinted, outline, quad_rotated, rounded, rounded_outline_mesh, rounded_rect_mesh, shadow_rounded, snap,
    triangle,
};
pub use crisp::{UI_FONT_AUTHORED_PX, image_fade, select_ui_face, ui_face, ui_font_sheets, ui_fonts, quad_rotated_add, rounded_fade, rounded_fade_mesh};
pub use crisp::{Branch, Frost, Ink, field, glass, glass_card, pool, rim, rounded_vfade, tree};
pub use crisp::{set_single_tier, single_tier, slant, slant_glow, slant_outline};

// ---- colour ---------------------------------------------------------------
pub type Rgb = [f32; 3];
pub const BG: Rgb = [0.043, 0.051, 0.071];
/// Translucent card surface, meant to sit over blurred artwork.
pub const SURFACE: [f32; 4] = [0.07, 0.08, 0.11, 0.6];
pub const SURFACE_RAISED: [f32; 4] = [0.12, 0.135, 0.185, 0.9];
pub const TEXT: Rgb = [0.95, 0.96, 0.98];
pub const TEXT_DIM: Rgb = [0.62, 0.66, 0.74];
pub const TEXT_FAINT: Rgb = [0.37, 0.41, 0.49];
/// Used until artwork supplies its own accent.
pub const ACCENT: Rgb = [0.49, 0.62, 1.0];

const fn rgb8(r: u8, g: u8, b: u8) -> Rgb {
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0]
}
/// The conventional judgment colours: blue Fantastic, white Fantastic,
/// Excellent, Great, Decent, Way Off, Miss.
pub const JUDGMENTS: [Rgb; 7] = [
    rgb8(0x21, 0xCC, 0xE8),
    TEXT,
    rgb8(0xE2, 0x9C, 0x18),
    rgb8(0x66, 0xC9, 0x55),
    rgb8(0xB4, 0x5C, 0xFF),
    rgb8(0xC9, 0x85, 0x5E),
    rgb8(0xFF, 0x30, 0x30),
];
pub const FAILED: Rgb = JUDGMENTS[6];

// ---- type -----------------------------------------------------------------
/// The UI text face: Pretendard JP 500 and 700 (`assets/fonts/proto/ptjp-*`).
/// The sheets carry ASCII; everything else is rasterised as it is needed
/// (see [`crate::glyph_cache_config`]).
pub const FONT_TEXT: &str = "ptjp-500";
pub const FONT_BOLD: &str = "ptjp-700";
/// Baked fonts are authored at this pixel size; see `examples/bake_font.rs`.
const AUTHORED_PX: f32 = 44.0;
/// Sizes in canvas pixels on the 480-tall canvas.
pub const DISPLAY: f32 = 52.0;
pub const TITLE: f32 = 26.0;
pub const HEADING: f32 = 18.0;
pub const BODY: f32 = 15.0;
pub const LABEL: f32 = 12.0;

// ---- spacing and shape ----------------------------------------------------
pub const GAP: f32 = 12.0;
pub const PAD: f32 = 16.0;
pub const MARGIN: f32 = 28.0;
pub const RADIUS: f32 = 12.0;
pub const RADIUS_SMALL: f32 = 7.0;

// ---- motion ---------------------------------------------------------------
/// Rates for [`approach`]: higher settles sooner.
pub const SNAP: f32 = 22.0;
pub const GLIDE: f32 = 12.0;
pub const DRIFT: f32 = 5.0;

/// Frame-rate independent exponential approach; all Proto motion uses it.
pub fn approach(current: f32, target: f32, rate: f32, dt: f32) -> f32 {
    (current - target).mul_add((-rate * dt).exp(), target)
}

pub fn approach_rgb(current: Rgb, target: Rgb, rate: f32, dt: f32) -> Rgb {
    std::array::from_fn(|i| approach(current[i], target[i], rate, dt))
}

/// A damped spring for motion that should overshoot and settle, such as a
/// selection landing or a panel popping in. `bounce` 0 never overshoots.
#[derive(Clone, Copy, Default)]
pub struct Spring {
    pub value: f32,
    velocity: f32,
}

impl Spring {
    pub const fn at(value: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
        }
    }

    /// `speed` is roughly how many times per second it could cross the gap.
    pub fn update(&mut self, target: f32, speed: f32, bounce: f32, dt: f32) {
        let omega = speed * std::f32::consts::TAU;
        let damping = 2.0 * (1.0 - bounce.clamp(0.0, 0.95)) * omega;
        // Small fixed steps keep the integration stable at low frame rates.
        let steps = (dt / 0.004).ceil().max(1.0);
        let h = dt / steps;
        for _ in 0..steps as u32 {
            let accel = (target - self.value) * omega * omega - self.velocity * damping;
            self.velocity += accel * h;
            self.value += self.velocity * h;
        }
    }
}

// ---- physics ---------------------------------------------------------------
// Every moving thing in Proto is a `Body` on a spring: a position and a
// velocity pulled toward a target. Inputs change targets or add velocity;
// nothing is tweened along a fixed curve, so motion can be interrupted,
// redirected and thrown at any moment and still looks continuous.

/// How a spring behaves: how fast it is and how much it rings.
#[derive(Clone, Copy)]
pub struct Feel {
    /// Natural frequency in cycles per second.
    pub hz: f32,
    /// 1 settles without overshoot; lower rings. Proto keeps every feel at
    /// 1: motion should read as quick and exact, never wobbly.
    pub damping: f32,
}

/// Direct manipulation: lists, cursors, anything under the hand.
pub const TIGHT: Feel = Feel { hz: 9.0, damping: 1.0 };
/// Arrivals: quick, and settling without any ringing.
pub const LIVELY: Feel = Feel { hz: 6.0, damping: 1.0 };
/// Fades and colour, which should never overshoot.
pub const SMOOTH: Feel = Feel { hz: 4.5, damping: 1.0 };
/// Slow background drift.
pub const LAZY: Feel = Feel { hz: 1.1, damping: 1.0 };

#[derive(Clone, Copy, Default)]
pub struct Body {
    pub pos: f32,
    pub vel: f32,
}

impl Body {
    pub const fn at(pos: f32) -> Self {
        Self { pos, vel: 0.0 }
    }

    /// Add velocity, as from an impact.
    pub fn kick(&mut self, velocity: f32) {
        self.vel += velocity;
    }

    /// Advance `dt` seconds under a spring toward `target`.
    pub fn step(&mut self, target: f32, feel: Feel, dt: f32) {
        self.push(|pos, vel| {
            let omega = feel.hz * std::f32::consts::TAU;
            (target - pos) * omega * omega - vel * 2.0 * feel.damping * omega
        }, dt);
    }

    /// Advance under an arbitrary force law `accel(pos, vel)`. Small fixed
    /// substeps keep stiff springs stable at low frame rates.
    pub fn push(&mut self, accel: impl Fn(f32, f32) -> f32, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        let steps = (dt / 0.002).ceil().max(1.0);
        let h = dt / steps;
        for _ in 0..steps as u32 {
            self.vel += accel(self.pos, self.vel) * h;
            self.pos += self.vel * h;
        }
    }

    pub fn resting_at(&self, target: f32) -> bool {
        (self.pos - target).abs() < 0.002 && self.vel.abs() < 0.02
    }
}

/// A scrolling list as a physical body: it has position and velocity, can be
/// dragged and thrown, coasts under friction, and is pulled onto the nearest
/// row as it slows. Positions are in rows.
#[derive(Clone, Copy, Default)]
pub struct Scroller {
    body: Body,
    target: Option<f32>,
    grabbed: bool,
    /// Movement applied by the hand since the last update, for throw speed.
    dragged: f32,
}

impl Scroller {
    /// Fraction of speed lost per second while coasting.
    const FRICTION: f32 = 2.4;
    /// Below this speed (rows per second) the nearest row takes hold.
    const GRIP_SPEED: f32 = 9.0;

    pub fn at(pos: f32) -> Self {
        Self {
            body: Body::at(pos),
            ..Self::default()
        }
    }

    pub const fn pos(&self) -> f32 {
        self.body.pos
    }

    pub const fn vel(&self) -> f32 {
        self.body.vel
    }

    /// Travel to `row` under spring power, keeping current momentum.
    pub fn go(&mut self, row: f32) {
        self.target = Some(row);
    }

    /// Add speed, as from a wheel notch.
    pub fn kick(&mut self, rows_per_second: f32) {
        self.body.kick(rows_per_second);
        self.target = None;
    }

    pub fn grab(&mut self) {
        self.grabbed = true;
        self.target = None;
        self.dragged = 0.0;
    }

    pub fn drag(&mut self, rows: f32) {
        self.body.pos += rows;
        self.dragged += rows;
    }

    pub fn release(&mut self) {
        self.grabbed = false;
    }

    /// Shift everything by `rows`, for when rows appear or vanish above.
    pub fn rebase(&mut self, rows: f32) {
        self.body.pos += rows;
        self.target = self.target.map(|t| t + rows);
    }

    /// The row this body is heading for, within a list of `len` rows.
    pub fn aim(&self, len: usize) -> usize {
        let last = len.saturating_sub(1) as f32;
        self.target.unwrap_or(self.body.pos).round().clamp(0.0, last) as usize
    }

    pub fn update(&mut self, dt: f32, len: usize) {
        if dt <= 0.0 {
            return;
        }
        let last = len.saturating_sub(1) as f32;
        if self.grabbed {
            // Track the hand's speed, smoothed, so a release throws the list.
            let speed = self.dragged / dt;
            self.body.vel += (speed - self.body.vel) * (1.0 - (-dt * 22.0).exp());
            self.dragged = 0.0;
            return;
        }
        let omega = TIGHT.hz * std::f32::consts::TAU;
        let spring = |to: f32, pos: f32, vel: f32| (to - pos) * omega * omega - vel * 2.0 * TIGHT.damping * omega;
        if let Some(target) = self.target {
            let target = target.clamp(0.0, last);
            self.body.push(|pos, vel| spring(target, pos, vel), dt);
            if self.body.resting_at(target) {
                self.body = Body::at(target);
                self.target = None;
            }
            return;
        }
        self.body.push(
            |pos, vel| {
                if pos < 0.0 || pos > last {
                    // Past either end: pulled back like stretched rubber.
                    return spring(pos.clamp(0.0, last), pos, vel) * 1.5;
                }
                // Coast under friction; the nearest row takes hold as it slows.
                let grip = 1.0 - (vel.abs() / Self::GRIP_SPEED).min(1.0);
                spring(pos.round(), pos, vel) * grip - vel * Self::FRICTION
            },
            dt,
        );
    }
}

/// Hold-to-repeat for a button: the press acts at once, then after `delay`
/// the held button repeats, starting at `slow` seconds apart and quickening
/// to `fast` apart over `ramp` seconds of holding, so a long hold cruises.
/// One button at a time: pressing another takes over, and only releasing
/// the held one stops it. Pads and the OS's own key repeat are ignored by
/// design (callers pass presses and releases only), so timing is ours.
#[derive(Clone, Copy)]
pub struct Repeater<K: Copy + PartialEq> {
    pub delay: f32,
    pub slow: f32,
    pub fast: f32,
    pub ramp: f32,
    /// The held button, seconds held, and seconds until it next fires.
    held: Option<(K, f32, f32)>,
}

/// List navigation: a beat to let a single tap stay single, then a
/// quickening run up to 30 rows a second.
pub const REPEAT_LIST: (f32, f32, f32, f32) = (0.3, 0.09, 1.0 / 30.0, 1.2);
/// Stepping through a short set (difficulties): no acceleration.
pub const REPEAT_STEP: (f32, f32, f32, f32) = (0.32, 0.12, 0.12, 1.0);

impl<K: Copy + PartialEq> Repeater<K> {
    pub const fn new((delay, slow, fast, ramp): (f32, f32, f32, f32)) -> Self {
        Self { delay, slow, fast, ramp, held: None }
    }

    /// A button went down. The caller acts on the press itself.
    pub fn press(&mut self, key: K) {
        self.held = Some((key, 0.0, self.delay));
    }

    /// A button went up; stops repeating if it was the held one.
    pub fn release(&mut self, key: K) {
        if self.held.is_some_and(|(held, ..)| held == key) {
            self.held = None;
        }
    }

    pub fn clear(&mut self) {
        self.held = None;
    }

    /// The held button, if any.
    pub fn held(&self) -> Option<K> {
        self.held.map(|(key, ..)| key)
    }

    /// Past the initial delay and firing.
    pub fn repeating(&self) -> bool {
        self.held.is_some_and(|(_, time, _)| time >= self.delay)
    }

    /// Advance `dt` seconds; returns the held button and how many times it
    /// fired (several at once only after a long frame).
    pub fn update(&mut self, dt: f32) -> Option<(K, u32)> {
        let (key, time, next) = self.held.as_mut()?;
        *time += dt;
        *next -= dt;
        let mut fired = 0;
        while *next <= 0.0 && fired < 8 {
            fired += 1;
            let t = ((*time - self.delay) / self.ramp.max(1e-3)).clamp(0.0, 1.0);
            let t = t * t * (3.0 - 2.0 * t);
            *next += (self.fast - self.slow).mul_add(t, self.slow);
        }
        // A hitch must not queue a burst of catch-up steps.
        *next = next.max(0.0);
        (fired > 0).then_some((*key, fired))
    }
}

/// Entrance progress for item `index` of a staggered group, given the
/// group's own progress `t` in 0..1 and how far apart items start.
pub fn stagger(t: f32, index: usize, gap: f32) -> f32 {
    ease_out((t * (1.0 + gap * 8.0) - index as f32 * gap).clamp(0.0, 1.0))
}

pub fn ease_out(t: f32) -> f32 {
    let t = 1.0 - t.clamp(0.0, 1.0);
    1.0 - t * t * t
}

// ---- generated textures ---------------------------------------------------
pub const TEX_CIRCLE: &str = "proto/circle";
pub const TEX_SHADOW: &str = "proto/shadow";
pub const TEX_TRIANGLE: &str = "proto/triangle";
const SHADOW_SOLID: f32 = 0.25;

/// Shape textures drawn once at startup; the engine has no rounded-rectangle
/// or shadow primitive, so panels are assembled from these.
#[must_use]
pub fn generated_textures() -> Vec<(&'static str, RgbaImage)> {
    const SIZE: u32 = 256;
    let half = SIZE as f32 * 0.5;
    let circle = RgbaImage::from_fn(SIZE, SIZE, |x, y| {
        let d = (x as f32 + 0.5 - half).hypot(y as f32 + 0.5 - half);
        let a = (half - d).clamp(0.0, 1.0);
        Rgba([255, 255, 255, (a * 255.0) as u8])
    });
    // A round gaussian dot (shapes no longer use it; kept for sprites).
    let shadow = RgbaImage::from_fn(SIZE, SIZE, |x, y| {
        let d = (x as f32 + 0.5 - half).hypot(y as f32 + 0.5 - half) / half;
        let a = if d >= 1.0 { 0.0 } else { (-4.5 * d * d).exp() * (1.0 - d * d) };
        Rgba([255, 255, 255, (a * 255.0).round() as u8])
    });
    // An upward triangle, brighter toward its top edge, for ambient shapes.
    let triangle = RgbaImage::from_fn(SIZE, SIZE, |x, y| {
        let (u, v) = ((x as f32 + 0.5) / SIZE as f32, (y as f32 + 0.5) / SIZE as f32);
        let edge = (v * 0.5 - (u - 0.5).abs()) * SIZE as f32;
        let a = edge.clamp(0.0, 1.0) * (1.0 - v * 0.75);
        Rgba([255, 255, 255, (a * 255.0) as u8])
    });
    let mut textures = vec![(TEX_CIRCLE, circle), (TEX_SHADOW, shadow), (TEX_TRIANGLE, triangle)];
    textures.extend(crate::icons::textures());
    textures
}

// ---- primitives -----------------------------------------------------------
#[derive(Clone, Copy)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn inset(self, by: f32) -> Self {
        Self::new(self.x + by, self.y + by, self.w - by * 2.0, self.h - by * 2.0)
    }
}

pub fn quad(actors: &mut Vec<Actor>, r: Rect, c: [f32; 4], z: i16) {
    if r.w <= 0.0 || r.h <= 0.0 {
        return;
    }
    actors.push(act!(quad:
        align(0.0, 0.0): xy(r.x, r.y): zoomto(r.w, r.h): diffuse(c[0], c[1], c[2], c[3]): z(z)
    ));
}

fn slice(actors: &mut Vec<Actor>, tex: &'static str, r: Rect, uv: [f32; 4], c: [f32; 4], z: i16) {
    if r.w <= 0.0 || r.h <= 0.0 {
        return;
    }
    actors.push(act!(sprite(tex):
        align(0.0, 0.0): xy(r.x, r.y): zoomto(r.w, r.h):
        customtexturerect(uv[0], uv[1], uv[2], uv[3]):
        diffuse(c[0], c[1], c[2], c[3]): z(z)
    ));
}

/// A filled rounded rectangle with antialiased edges (see [`rounded`]).
pub fn panel(actors: &mut Vec<Actor>, r: Rect, radius: f32, c: [f32; 4], z: i16) {
    rounded(actors, r, radius, c, z);
}

/// The old textured-corner panel, kept for comparison renders: its corners
/// are a 256 px circle minified 5-8x without mips, and alias.
#[doc(hidden)]
pub fn panel_textured(actors: &mut Vec<Actor>, r: Rect, radius: f32, c: [f32; 4], z: i16) {
    let rad = radius.min(r.w * 0.5).min(r.h * 0.5).max(0.0);
    quad(actors, Rect::new(r.x + rad, r.y, r.w - rad * 2.0, r.h), c, z);
    quad(actors, Rect::new(r.x, r.y + rad, rad, r.h - rad * 2.0), c, z);
    quad(actors, Rect::new(r.x + r.w - rad, r.y + rad, rad, r.h - rad * 2.0), c, z);
    let (right, bottom) = (r.x + r.w - rad, r.y + r.h - rad);
    for (x, y, uv) in [
        (r.x, r.y, [0.0, 0.0, 0.5, 0.5]),
        (right, r.y, [0.5, 0.0, 1.0, 0.5]),
        (r.x, bottom, [0.0, 0.5, 0.5, 1.0]),
        (right, bottom, [0.5, 0.5, 1.0, 1.0]),
    ] {
        slice(actors, TEX_CIRCLE, Rect::new(x, y, rad, rad), uv, c, z);
    }
}

/// A field of slowly rising triangles tinted `color`, drawn additively.
/// `energy` (0..1, e.g. a beat pulse) brightens them.
#[allow(clippy::too_many_arguments)]
pub fn triangles(actors: &mut Vec<Actor>, w: f32, h: f32, t: f32, shift: [f32; 2], color: Rgb, energy: f32, z: i16) {
    const COUNT: u32 = 34;
    for i in 0..COUNT {
        // Cheap fixed hashes give every triangle its own lane, size and pace.
        let hash = |salt: u32| (i.wrapping_mul(2_654_435_761).wrapping_add(salt.wrapping_mul(40_503)) >> 8) as f32 / 16_777_216.0;
        let size = hash(1).mul_add(150.0, 36.0);
        let speed = hash(2).mul_add(14.0, 5.0) * (190.0 / size).min(2.0);
        let travel = h + size * 2.0;
        let y = h + size - (t * speed + hash(3) * travel).rem_euclid(travel);
        // Larger triangles sit nearer, so they answer the pointer more.
        let depth = size / 186.0;
        let x = hash(4) * (w + size) - size * 0.5 + (t * 0.25 + hash(5) * 6.3).sin() * 10.0 + shift[0] * depth;
        let y = y + shift[1] * depth;
        let alpha = hash(6).mul_add(0.07, 0.035) * energy.mul_add(0.9, 1.0);
        actors.push(act!(sprite(TEX_TRIANGLE):
            align(0.5, 0.5): xy(x, y): zoomto(size, size): blend(add):
            diffuse(color[0], color[1], color[2], alpha): z(z)
        ));
    }
}

/// A left-to-right highlight over `r`, to give flat fills some life.
pub fn sheen(actors: &mut Vec<Actor>, r: Rect, alpha: f32, z: i16) {
    actors.push(act!(quad:
        align(0.0, 0.0): xy(r.x, r.y): zoomto(r.w, r.h): fadeleft(1.0):
        diffuse(1.0, 1.0, 1.0, alpha): z(z)
    ));
}

/// A soft round burst of light centred on (`x`, `y`), `radius` wide.
pub fn burst(actors: &mut Vec<Actor>, x: f32, y: f32, radius: f32, color: Rgb, alpha: f32, z: i16) {
    burst_round(actors, x, y, radius, color, alpha, z);
}

/// A soft shadow under `r`, spreading `blur` pixels and dropped by `drop`.
/// Assumes a [`RADIUS`] card; use [`shadow_rounded`] to give the shape.
pub fn shadow(actors: &mut Vec<Actor>, r: Rect, blur: f32, drop: f32, alpha: f32, z: i16) {
    shadow_rounded(actors, r, RADIUS, blur, drop, alpha, z);
}

/// A coloured halo around `r`, for focus and emphasis. Assumes a
/// [`RADIUS_SMALL`] shape; use [`glow_rounded`] to give the shape.
pub fn glow(actors: &mut Vec<Actor>, r: Rect, color: Rgb, spread: f32, alpha: f32, z: i16) {
    glow_rounded(actors, r, RADIUS_SMALL, color, spread, alpha, z);
}

/// The old 9-slice glow, kept for comparison renders: a square-cornered
/// core that shows past rounded shapes and through translucent ones.
#[doc(hidden)]
pub fn glow_textured(actors: &mut Vec<Actor>, r: Rect, color: Rgb, spread: f32, alpha: f32, z: i16) {
    let c = [color[0], color[1], color[2], alpha];
    // Each texture quadrant is a solid corner plus falloff; size it so the
    // falloff covers exactly `spread` outside the rectangle.
    let corner = (spread / (1.0 - SHADOW_SOLID)).min(r.w * 0.5 + spread).min(r.h * 0.5 + spread);
    let (x0, y0) = (r.x - spread, r.y - spread);
    let (x1, y1) = (r.x + r.w + spread - corner, r.y + r.h + spread - corner);
    let (mid_w, mid_h) = (x1 - x0 - corner, y1 - y0 - corner);
    let (e0, e1) = (0.499, 0.501);
    for (x, y, w, h, uv) in [
        (x0, y0, corner, corner, [0.0, 0.0, 0.5, 0.5]),
        (x0 + corner, y0, mid_w, corner, [e0, 0.0, e1, 0.5]),
        (x1, y0, corner, corner, [0.5, 0.0, 1.0, 0.5]),
        (x0, y0 + corner, corner, mid_h, [0.0, e0, 0.5, e1]),
        (x0 + corner, y0 + corner, mid_w, mid_h, [e0, e0, e1, e1]),
        (x1, y0 + corner, corner, mid_h, [0.5, e0, 1.0, e1]),
        (x0, y1, corner, corner, [0.0, 0.5, 0.5, 1.0]),
        (x0 + corner, y1, mid_w, corner, [e0, 0.5, e1, 1.0]),
        (x1, y1, corner, corner, [0.5, 0.5, 1.0, 1.0]),
    ] {
        slice(actors, TEX_SHADOW, Rect::new(x, y, w, h), uv, c, z);
    }
}

/// A button. Focused buttons take the accent and a glow; `press` 0..1 sinks it.
pub fn button(actors: &mut Vec<Actor>, r: Rect, text: &str, accent: Rgb, focused: bool, press: f32, z: i16) {
    let r = r.inset(press * 1.5);
    if focused {
        glow_rounded(actors, r, r.h * 0.5, accent, 10.0, 0.45, z);
        panel(actors, r, r.h * 0.5, with_alpha(accent, 1.0), z + 1);
    } else {
        panel(actors, r, r.h * 0.5, SURFACE_RAISED, z + 1);
    }
    let ink = if focused { ink_on(accent) } else { TEXT };
    Label::new(text, BODY, ink).bold().align(Align::Center).fit(r.w - 16.0)
        .draw(actors, r.x + r.w * 0.5, r.y + r.h * 0.5, z + 2);
}

/// A caption over a large figure, for scores and counts.
pub fn stat(actors: &mut Vec<Actor>, x: f32, y: f32, caption: &str, value: &str, color: Rgb, z: i16) {
    Label::new(caption, LABEL, TEXT_DIM).draw(actors, x, y, z);
    Label::new(value, TITLE, color).bold().draw(actors, x, y + 22.0, z);
}

/// A card: shadow plus translucent rounded surface.
pub fn card(actors: &mut Vec<Actor>, r: Rect, alpha: f32, z: i16) {
    shadow_rounded(actors, r, RADIUS, 18.0, 6.0, 0.4 * alpha, z);
    let mut c = SURFACE;
    c[3] *= alpha;
    panel(actors, r, RADIUS, c, z + 1);
}

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Center,
    Right,
}

pub struct Label<'a> {
    pub text: &'a str,
    pub font: &'static str,
    pub size: f32,
    pub color: Rgb,
    pub alpha: f32,
    pub align: Align,
    /// Squeeze the text to fit this many canvas pixels.
    pub max_width: Option<f32>,
}

impl<'a> Label<'a> {
    pub const fn new(text: &'a str, size: f32, color: Rgb) -> Self {
        Self {
            text,
            font: FONT_TEXT,
            size,
            color,
            alpha: 1.0,
            align: Align::Left,
            max_width: None,
        }
    }
    pub const fn bold(mut self) -> Self {
        self.font = FONT_BOLD;
        self
    }
    /// Draw from another baked face, authored at the same 44 px em.
    pub const fn font(mut self, font: &'static str) -> Self {
        self.font = font;
        self
    }
    pub const fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }
    pub const fn alpha(mut self, alpha: f32) -> Self {
        self.alpha = alpha;
        self
    }
    pub const fn fit(mut self, width: f32) -> Self {
        self.max_width = Some(width);
        self
    }

    /// Draw with the text's vertical centre at `y` and its anchor edge at `x`.
    pub fn draw(self, actors: &mut Vec<Actor>, x: f32, y: f32, z: i16) {
        let zoom = self.size / AUTHORED_PX;
        // Draw from the sheet baked nearest above this size on screen, so
        // glyphs are not minified into aliasing; every sheet of a face has
        // the same metrics, so layout does not change between them.
        let font = font_for_size(self.font, self.size);
        let (x, y) = crisp::text_origin(font, self.size, x, y);
        // `maxwidth` after `zoom` is in zoomed (canvas) units.
        let max = self.max_width.unwrap_or(100_000.0);
        let [r, g, b] = self.color;
        let text = display_text(self.text);
        actors.push(match self.align {
            Align::Left => act!(text:
                font(font): settext(text): align(0.0, 0.5): horizalign(left):
                xy(x, y): zoom(zoom): maxwidth(max): diffuse(r, g, b, self.alpha): z(z)
            ),
            Align::Center => act!(text:
                font(font): settext(text): align(0.5, 0.5): horizalign(center):
                xy(x, y): zoom(zoom): maxwidth(max): diffuse(r, g, b, self.alpha): z(z)
            ),
            Align::Right => act!(text:
                font(font): settext(text): align(1.0, 0.5): horizalign(right):
                xy(x, y): zoom(zoom): maxwidth(max): diffuse(r, g, b, self.alpha): z(z)
            ),
        });
    }
}

/// `text` as Proto shows it: composed (NFC), so a title stored decomposed
/// (an `E` and a combining acute) draws as the single glyph the fonts
/// have, and without zero-width spaces, joiners and BOMs, which packs use
/// to steer sort order. Strings from simfiles, profiles and leaderboards
/// all reach the screen through here.
pub fn display_text(text: &str) -> String {
    use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfc_quick};
    let invisible = |c: char| matches!(c, '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}');
    if text.is_ascii() {
        return text.to_owned();
    }
    if is_nfc_quick(text.chars()) == IsNormalized::Yes {
        return text.chars().filter(|&c| !invisible(c)).collect();
    }
    text.chars().filter(|&c| !invisible(c)).nfc().collect()
}

/// Small rounded tag, sized to a fixed width.
#[allow(clippy::too_many_arguments)]
pub fn chip(actors: &mut Vec<Actor>, x: f32, y: f32, w: f32, text: &str, fill: [f32; 4], ink: Rgb, z: i16) {
    let h = 20.0;
    panel(actors, Rect::new(x, y - h * 0.5, w, h), h * 0.5, fill, z);
    Label::new(text, LABEL, ink).align(Align::Center).fit(w - 10.0).draw(actors, x + w * 0.5, y, z + 1);
}

/// Text colour that stays readable on `fill`.
pub fn ink_on(fill: Rgb) -> Rgb {
    let luma = 0.2126 * fill[0] + 0.7152 * fill[1] + 0.0722 * fill[2];
    if luma > 0.55 { [0.05, 0.06, 0.09] } else { TEXT }
}

pub const fn with_alpha(c: Rgb, a: f32) -> [f32; 4] {
    [c[0], c[1], c[2], a]
}

// ---- drawn data -----------------------------------------------------------
pub type Mesh = Arc<[MeshVertex]>;

/// Colours for the standard difficulties, then Edit.
pub const DIFFICULTY: [Rgb; 6] = [
    [0.38, 0.78, 1.0],
    [0.42, 0.9, 0.5],
    [1.0, 0.82, 0.3],
    [1.0, 0.42, 0.42],
    [0.78, 0.5, 1.0],
    [0.72, 0.74, 0.78],
];

/// The name shown for a chart's difficulty: Beginner, Easy, Medium, Hard,
/// Expert (the data's "Challenge") or Edit; anything else title-cased.
pub fn difficulty_name(raw: &str) -> String {
    let raw = raw.trim();
    if raw.eq_ignore_ascii_case("challenge") {
        return "Expert".to_owned();
    }
    let mut chars = raw.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect()
    })
}

pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| (b[i] - a[i]).mul_add(t.clamp(0.0, 1.0), a[i]))
}

/// Draw a prepared mesh with its local origin at (`x`, `y`).
#[allow(clippy::too_many_arguments)]
pub fn mesh(actors: &mut Vec<Actor>, vertices: &Mesh, x: f32, y: f32, w: f32, h: f32, alpha: f32, z: i16) {
    actors.push(Actor::Mesh {
        align: [0.0, 0.0],
        offset: [x, y],
        size: [SizeSpec::Px(w), SizeSpec::Px(h)],
        tint: [1.0, 1.0, 1.0, alpha],
        vertices: Arc::clone(vertices),
        visible: true,
        blend: BlendMode::Alpha,
        z,
    });
}

fn push_quad(out: &mut Vec<MeshVertex>, p: [[f32; 2]; 4], c: [[f32; 4]; 4]) {
    for i in [0, 1, 2, 0, 2, 3] {
        out.push(MeshVertex { pos: p[i], color: c[i] });
    }
}

/// A chart of one series over time, ready to draw: a gradient fill under
/// a line, both in a `w` by `h` box with the baseline at the bottom.
pub struct AreaChart {
    pub fill: Mesh,
    pub line: Mesh,
    /// Position of the highest point, in box pixels.
    pub peak: [f32; 2],
    /// The line's points, left to right, in box pixels.
    pub points: Vec<[f32; 2]>,
    /// The value the top of the box represents (a round number above the peak).
    pub ceiling: f32,
}

/// Build an [`AreaChart`] from `(time, value)` samples spanning `first` to
/// `last`. Each sample holds until the next; columns take the highest
/// value they cover, so a one-measure burst keeps its full height, and
/// the result is only lightly softened.
pub fn area_chart(samples: &[(f32, f32)], first: f32, last: f32, w: f32, h: f32, color: Rgb) -> Option<AreaChart> {
    const COLUMNS: usize = 180;
    let span = last - first;
    let top = samples.iter().map(|s| s.1).fold(0.0_f32, f32::max);
    if samples.len() < 2 || span <= 0.0 || top <= 0.0 {
        return None;
    }
    let column = |time: f32| ((time - first) / span * COLUMNS as f32).clamp(0.0, COLUMNS as f32);
    let mut columns = [0.0_f32; COLUMNS];
    for (n, (time, value)) in samples.iter().enumerate() {
        let end = samples.get(n + 1).map_or(last, |next| next.0);
        let (from, to) = (column(*time).floor() as usize, (column(end).ceil() as usize).max(column(*time) as usize + 1));
        for c in &mut columns[from.min(COLUMNS - 1)..to.min(COLUMNS)] {
            *c = c.max(*value);
        }
    }
    // One light pass takes the stair edges off without flattening bursts.
    let pass = |values: &[f32], f: &dyn Fn(f32, f32, f32) -> f32| -> Vec<f32> {
        (0..values.len())
            .map(|i| f(values[i.saturating_sub(1)], values[i], values[(i + 1).min(values.len() - 1)]))
            .collect()
    };
    let smooth = pass(&columns, &|a, b, c| b.mul_add(0.6, (a + c) * 0.2));
    let step = if top > 16.0 { 8.0 } else if top > 8.0 { 4.0 } else { 2.0 };
    let ceiling = (top / step).ceil() * step;
    let points: Vec<[f32; 2]> = smooth
        .iter()
        .enumerate()
        .map(|(i, v)| [i as f32 / (COLUMNS - 1) as f32 * w, h - (v / ceiling).min(1.0) * h])
        .collect();
    let (strong, faint) = (with_alpha(color, 0.62), with_alpha(color, 0.1));
    let mut fill = Vec::with_capacity(COLUMNS * 6);
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        // Fade toward the baseline in proportion to height, so tall
        // sections read as denser than short ones.
        let shade = |y: f32| {
            let t = 1.0 - y / h;
            [strong[0], strong[1], strong[2], t.mul_add(strong[3] - faint[3], faint[3])]
        };
        push_quad(&mut fill, [a, b, [b[0], h], [a[0], h]], [shade(a[1]), shade(b[1]), faint, faint]);
    }
    let peak = points.iter().copied().fold(points[0], |best, p| if p[1] < best[1] { p } else { best });
    Some(AreaChart {
        fill: fill.into(),
        line: deadlib_present::line::build_graph_line_mesh(&points, 1.8, with_alpha(mix(color, TEXT, 0.35), 1.0)),
        peak,
        ceiling,
        points,
    })
}

impl AreaChart {
    /// The line's height (box pixels from the top) at `x` along the box.
    pub fn height_at(&self, x: f32) -> f32 {
        let p = &self.points;
        let i = p.partition_point(|q| q[0] < x).clamp(1, p.len() - 1);
        let (a, b) = (p[i - 1], p[i]);
        let t = if b[0] > a[0] { ((x - a[0]) / (b[0] - a[0])).clamp(0.0, 1.0) } else { 0.0 };
        (b[1] - a[1]).mul_add(t, a[1])
    }
}

/// A ring of `radius` and `thickness` filled clockwise from the top for
/// `fraction` of the way round, in a box of `radius * 2` square.
pub fn ring_mesh(radius: f32, thickness: f32, fraction: f32, color: [f32; 4]) -> Mesh {
    crisp::ring(radius, thickness, fraction, color)
}

/// The old hard-edged ring, kept for comparison renders.
#[doc(hidden)]
pub fn ring_mesh_hard(radius: f32, thickness: f32, fraction: f32, color: [f32; 4]) -> Mesh {
    const SEGMENTS: usize = 72;
    let filled = (fraction.clamp(0.0, 1.0) * SEGMENTS as f32).ceil() as usize;
    let point = |i: usize, r: f32| {
        let angle = (i as f32 / SEGMENTS as f32).min(fraction.clamp(0.0, 1.0)) * std::f32::consts::TAU;
        [radius + angle.sin() * r, radius - angle.cos() * r]
    };
    let mut out = Vec::with_capacity(filled * 6);
    for i in 0..filled {
        push_quad(
            &mut out,
            [point(i, radius), point(i + 1, radius), point(i + 1, radius - thickness), point(i, radius - thickness)],
            [color; 4],
        );
    }
    out.into()
}

/// A labelled horizontal meter: caption, value text and a filled track.
#[allow(clippy::too_many_arguments)]
pub fn meter(actors: &mut Vec<Actor>, r: Rect, caption: &str, value: &str, fraction: f32, color: Rgb, alpha: f32, z: i16) {
    Label::new(caption, LABEL, TEXT_DIM).alpha(alpha).draw(actors, r.x, r.y + 6.0, z);
    Label::new(value, LABEL, TEXT).bold().alpha(alpha).align(Align::Right).draw(actors, r.x + r.w, r.y + 6.0, z);
    let track = Rect::new(r.x, r.y + 15.0, r.w, 4.0);
    let mut back = SURFACE_RAISED;
    back[3] *= alpha;
    panel(actors, track, 2.0, back, z);
    let fill = fraction.clamp(0.0, 1.0) * r.w;
    if fill > 0.5 {
        panel(actors, Rect::new(track.x, track.y, fill.max(4.0), 4.0), 2.0, with_alpha(color, alpha), z + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::difficulty_name;

    #[test]
    fn held_buttons_wait_then_quicken() {
        let mut hold = super::Repeater::new(super::REPEAT_LIST);
        let run = |hold: &mut super::Repeater<u8>, seconds: f32| {
            let mut fired = 0;
            for _ in 0..(seconds * 120.0).round() as u32 {
                fired += hold.update(1.0 / 120.0).map_or(0, |(_, n)| n);
            }
            fired
        };
        hold.press(1);
        assert_eq!(run(&mut hold, 0.29), 0);
        assert_eq!(run(&mut hold, 0.02), 1);
        // Slow at first, then near 30 a second once the ramp is done.
        assert!(run(&mut hold, 0.5) <= 7);
        run(&mut hold, 1.0);
        let fast = run(&mut hold, 1.0);
        assert!((28..=31).contains(&fast), "{fast}");
        // Releasing another button does nothing; releasing this one stops it.
        hold.release(2);
        assert!(run(&mut hold, 0.2) > 0);
        hold.release(1);
        assert_eq!(run(&mut hold, 1.0), 0);
    }

    #[test]
    fn difficulty_names_follow_the_display_labels() {
        assert_eq!(difficulty_name("Challenge"), "Expert");
        assert_eq!(difficulty_name("CHALLENGE"), "Expert");
        assert_eq!(difficulty_name("beginner"), "Beginner");
        assert_eq!(difficulty_name("Medium"), "Medium");
        assert_eq!(difficulty_name("HARD"), "Hard");
        assert_eq!(difficulty_name("edit"), "Edit");
        assert_eq!(difficulty_name(""), "");
    }
}
