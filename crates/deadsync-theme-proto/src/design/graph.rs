//! Charts: scales with round ticks, a plot frame mapping data to the
//! canvas, and a [`Sketch`] that gathers a chart's marks into one mesh.
//!
//! Every mark is built to be crisp at the window's resolution. Axis-aligned
//! marks (gridlines, ticks, dashes, bars) have their edges snapped to device
//! pixels, so they land exactly on pixel boundaries and need no blur; curved
//! and diagonal marks (lines, area tops, rounded corners, dots) carry a
//! one-device-pixel alpha ramp. Building is a single pass over the data
//! with no caching, cheap enough to redo every frame while a chart animates;
//! a static chart can keep its [`Mesh`] and redraw it with an offset and
//! alpha.

use super::{Align, Ink, Label, Mesh, Rect, Rgb, device_scale, hairline};
use deadlib_present::actors::{Actor, SizeSpec};
use deadlib_present::render::{BlendMode, MeshVertex};
use std::f32::consts::{FRAC_PI_2, PI};

// ---- scales ---------------------------------------------------------------

/// A value axis from zero to a round `top`, divided every `step`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub step: f32,
    pub top: f32,
}

impl Scale {
    /// The tightest round axis over `0..=max` with at most `divisions`
    /// steps. Steps are 1, 2, 2.5, 4 or 5 times a power of ten (whole
    /// numbers only when `whole`); of those that fit, the one whose top is
    /// lowest wins, then the one with more divisions.
    pub fn fit(max: f32, divisions: usize, whole: bool) -> Self {
        let divisions = divisions.max(1);
        let max = if max.is_finite() && max > 0.0 { max } else { 1.0 };
        let raw = max / divisions as f32;
        let base = raw.log10().floor() as i32 - 1;
        let mut best: Option<Self> = None;
        for e in base..base + 3 {
            // Exact powers (`powi` of a negative exponent is not), so whole
            // steps test as whole.
            let power = if e >= 0 { 10_f32.powi(e) } else { 1.0 / 10_f32.powi(-e) };
            for m in [1.0, 2.0, 2.5, 4.0, 5.0] {
                let step = m * power;
                if step < raw * 0.999_9 || (whole && (step.fract() != 0.0 || step < 1.0)) {
                    continue;
                }
                let count = (max / step - 1e-4).ceil().max(1.0);
                if count > divisions as f32 {
                    continue;
                }
                let top = count * step;
                if best.is_none_or(|b| top < b.top - 1e-4 || ((top - b.top).abs() <= 1e-4 && step < b.step)) {
                    best = Some(Self { step, top });
                }
            }
        }
        best.unwrap_or(Self { step: max, top: max })
    }

    /// Number of steps from zero to the top.
    pub fn divisions(&self) -> usize {
        (self.top / self.step).round() as usize
    }

    /// Tick values from zero to the top, inclusive.
    pub fn ticks(&self) -> impl Iterator<Item = f32> + '_ {
        (0..=self.divisions()).map(|k| k as f32 * self.step)
    }

    /// A tick value as text: no decimals unless the step has them.
    pub fn label(&self, value: f32) -> String {
        if self.step.fract().abs() < 1e-4 {
            format!("{value:.0}")
        } else if (self.step * 10.0).fract().abs() < 1e-3 {
            format!("{value:.1}")
        } else {
            format!("{value:.2}")
        }
    }
}

// ---- plot frame -----------------------------------------------------------

/// A plot area on the canvas and the data ranges its edges stand for;
/// `y` runs up (its first value sits on the bottom edge).
#[derive(Clone, Copy)]
pub struct Plot {
    pub rect: Rect,
    pub x: (f32, f32),
    pub y: (f32, f32),
}

impl Plot {
    pub const fn new(rect: Rect, x: (f32, f32), y: (f32, f32)) -> Self {
        Self { rect, x, y }
    }

    /// Canvas x of data `x`.
    pub fn px(&self, x: f32) -> f32 {
        let span = self.x.1 - self.x.0;
        if span.abs() < 1e-9 { self.rect.x } else { (x - self.x.0) / span * self.rect.w + self.rect.x }
    }

    /// Canvas y of data `y`.
    pub fn py(&self, y: f32) -> f32 {
        let span = self.y.1 - self.y.0;
        let bottom = self.rect.y + self.rect.h;
        if span.abs() < 1e-9 { bottom } else { bottom - (y - self.y.0) / span * self.rect.h }
    }

    pub fn at(&self, x: f32, y: f32) -> [f32; 2] {
        [self.px(x), self.py(y)]
    }

    /// A horizontal gridline at each of `scale`'s ticks; the baseline in
    /// `base`, the others in `line`.
    pub fn grid(&self, sketch: &mut Sketch, scale: &Scale, line: [f32; 4], base: [f32; 4]) {
        for (k, v) in scale.ticks().enumerate() {
            let c = if k == 0 { base } else { line };
            sketch.hline(self.rect.x, self.rect.x + self.rect.w, self.py(v), 0.0, c);
        }
    }

    /// `scale`'s tick values right-aligned `gap` left of the plot.
    #[allow(clippy::too_many_arguments)]
    pub fn y_labels(&self, actors: &mut Vec<Actor>, scale: &Scale, size: f32, color: Rgb, alpha: f32, gap: f32, z: i16) {
        for v in scale.ticks() {
            Label::new(&scale.label(v), size, color).alpha(alpha).align(Align::Right)
                .draw(actors, self.rect.x - gap, self.py(v), z);
        }
    }
}

// ---- curves ---------------------------------------------------------------

/// A monotone cubic (Fritsch-Carlson) through `points` (x increasing),
/// sampled `steps` times per span: smooth, and never above or below the
/// points either side of it, so no peak is invented or flattened.
pub fn monotone(points: &[[f32; 2]], steps: usize) -> Vec<[f32; 2]> {
    let n = points.len();
    let steps = steps.max(1);
    if n < 3 {
        return points.to_vec();
    }
    let d: Vec<f32> = points
        .windows(2)
        .map(|w| {
            let dx = w[1][0] - w[0][0];
            if dx.abs() < 1e-9 { 0.0 } else { (w[1][1] - w[0][1]) / dx }
        })
        .collect();
    let mut m: Vec<f32> = (0..n)
        .map(|i| {
            if i == 0 {
                d[0]
            } else if i == n - 1 {
                d[n - 2]
            } else if d[i - 1] * d[i] <= 0.0 {
                0.0
            } else {
                (d[i - 1] + d[i]) * 0.5
            }
        })
        .collect();
    for i in 0..n - 1 {
        if d[i] == 0.0 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
            continue;
        }
        let (a, b) = (m[i] / d[i], m[i + 1] / d[i]);
        let h = a.mul_add(a, b * b);
        if h > 9.0 {
            let t = 3.0 / h.sqrt();
            m[i] = t * a * d[i];
            m[i + 1] = t * b * d[i];
        }
    }
    let mut out = Vec::with_capacity((n - 1) * steps + 1);
    for i in 0..n - 1 {
        let (p, q) = (points[i], points[i + 1]);
        let dx = q[0] - p[0];
        out.push(p);
        for k in 1..steps {
            let t = k as f32 / steps as f32;
            let (t2, t3) = (t * t, t * t * t);
            let h00 = 2.0f32.mul_add(t3, -3.0 * t2) + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = (-2.0f32).mul_add(t3, 3.0 * t2);
            let h11 = t3 - t2;
            let y = h00 * p[1] + h10 * dx * m[i] + h01 * q[1] + h11 * dx * m[i + 1];
            // Rounding can stray a hair past the ends; keep it between them.
            let (lo, hi) = (p[1].min(q[1]), p[1].max(q[1]));
            out.push([dx.mul_add(t, p[0]), y.clamp(lo, hi)]);
        }
    }
    out.push(points[n - 1]);
    out
}

// ---- marks ----------------------------------------------------------------

/// How a line ends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cap {
    /// Square at the end point (feathered).
    Butt,
    /// A half disc past the end point.
    Round,
}

/// A chart's marks gathered into one mesh, in drawing order: later marks
/// draw over earlier ones. Positions are canvas pixels (or a cached
/// chart's own box, drawn later at an offset); colours are straight RGBA.
pub struct Sketch {
    out: Vec<MeshVertex>,
    /// One device pixel, in canvas pixels.
    px: f32,
    scale: [f32; 2],
}

impl Default for Sketch {
    fn default() -> Self {
        Self::new()
    }
}

fn v(pos: [f32; 2], color: [f32; 4]) -> MeshVertex {
    MeshVertex { pos, color }
}

fn faded(c: [f32; 4], k: f32) -> [f32; 4] {
    [c[0], c[1], c[2], c[3] * k]
}

fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    std::array::from_fn(|i| (b[i] - a[i]).mul_add(t, a[i]))
}

fn unit(d: [f32; 2]) -> [f32; 2] {
    let len = d[0].hypot(d[1]);
    if len > 1e-9 { [d[0] / len, d[1] / len] } else { [1.0, 0.0] }
}

/// The span `[start, end)` of whole device pixels a band `width` wide
/// (at least one pixel) centred on `centre` covers, in canvas pixels.
fn band(centre: f32, width: f32, scale: f32) -> (f32, f32) {
    let n = (width * scale).round().max(1.0);
    let start = n.mul_add(-0.5, centre * scale).round();
    (start / scale, (start + n) / scale)
}

/// Round to the nearest device pixel edge.
fn grid(x: f32, scale: f32) -> f32 {
    (x * scale).round() / scale
}

impl Sketch {
    pub fn new() -> Self {
        Self::with_capacity(0)
    }

    pub fn with_capacity(vertices: usize) -> Self {
        Self { out: Vec::with_capacity(vertices), px: hairline(), scale: device_scale() }
    }

    pub fn len(&self) -> usize {
        self.out.len()
    }

    pub fn is_empty(&self) -> bool {
        self.out.is_empty()
    }

    /// Push a triangle with no area skipped and every triangle wound the
    /// same way, which keeps shared edges watertight on rasterisers whose
    /// tie-break rule depends on winding (as crisp's shapes do).
    fn tri(&mut self, a: MeshVertex, b: MeshVertex, c: MeshVertex) {
        let (p, q, r) = (a.pos, b.pos, c.pos);
        let area = (q[0] - p[0]).mul_add(r[1] - p[1], -(q[1] - p[1]) * (r[0] - p[0]));
        if area.abs() <= 1e-7 {
            return;
        }
        if area < 0.0 { self.out.extend([a, b, c]) } else { self.out.extend([a, c, b]) }
    }

    fn quad(&mut self, p: [[f32; 2]; 4], c: [[f32; 4]; 4]) {
        self.tri(v(p[0], c[0]), v(p[1], c[1]), v(p[2], c[2]));
        self.tri(v(p[0], c[0]), v(p[2], c[2]), v(p[3], c[3]));
    }

    /// A rectangle whose edges already sit on device pixels: hard edges are
    /// exact there, so it needs no feather.
    fn block(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: [f32; 4]) {
        if x1 > x0 && y1 > y0 && c[3] > 0.0 {
            self.quad([[x0, y0], [x1, y0], [x1, y1], [x0, y1]], [c; 4]);
        }
    }

    /// A horizontal line `width` thick (rounded to whole device pixels; 0
    /// means one) from `x0` to `x1`, snapped to the pixel grid.
    pub fn hline(&mut self, x0: f32, x1: f32, y: f32, width: f32, c: [f32; 4]) {
        let (y0, y1) = band(y, width, self.scale[1]);
        self.block(grid(x0, self.scale[0]), y0, grid(x1, self.scale[0]), y1, c);
    }

    /// A vertical line, as [`Sketch::hline`].
    pub fn vline(&mut self, x: f32, y0: f32, y1: f32, width: f32, c: [f32; 4]) {
        let (x0, x1) = band(x, width, self.scale[0]);
        self.block(x0, grid(y0, self.scale[1]), x1, grid(y1, self.scale[1]), c);
    }

    /// A dashed horizontal line: `dash` on, `gap` off, starting with a dash
    /// at `x0`, every dash's ends on the pixel grid.
    #[allow(clippy::too_many_arguments)]
    pub fn dashes(&mut self, x0: f32, x1: f32, y: f32, width: f32, dash: f32, gap: f32, c: [f32; 4]) {
        let (y0, y1) = band(y, width, self.scale[1]);
        let pitch = (dash + gap).max(self.px * 2.0);
        let mut x = x0;
        while x < x1 {
            let (a, b) = (grid(x, self.scale[0]), grid((x + dash).min(x1), self.scale[0]));
            self.block(a, y0, b.max(a + 1.0 / self.scale[0]), y1, c);
            x += pitch;
        }
    }

    /// A rounded rectangle with its edges snapped to device pixels (each
    /// side at least one pixel long) and its corners antialiased. Snapped
    /// neighbours share an edge exactly, so stacked bars show no seam.
    pub fn bar(&mut self, r: Rect, radius: f32, c: [f32; 4]) {
        if c[3] <= 0.0 || r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        let [sx, sy] = self.scale;
        let (mut x0, mut x1) = (grid(r.x, sx), grid(r.x + r.w, sx));
        let (mut y0, mut y1) = (grid(r.y, sy), grid(r.y + r.h, sy));
        if x1 - x0 < 0.5 / sx {
            (x0, x1) = band(r.x + r.w * 0.5, 0.0, sx);
        }
        if y1 - y0 < 0.5 / sy {
            (y0, y1) = band(r.y + r.h * 0.5, 0.0, sy);
        }
        self.rounded(Rect::new(x0, y0, x1 - x0, y1 - y0), radius, c);
    }

    /// A rounded rectangle at exactly `r` with a feather about one device
    /// pixel wide centred on its outline.
    pub fn rounded(&mut self, r: Rect, radius: f32, c: [f32; 4]) {
        // A shade under half a pixel each way, so on a snapped shape the
        // ramp's ends fall just either side of the pixel centres instead of
        // on them, where a rasteriser's tie-break can drop pixels.
        let f = self.px * 0.45;
        let rad = radius.min(r.w * 0.5).min(r.h * 0.5).max(f);
        if rad <= f * 1.01 && r.w >= self.px && r.h >= self.px {
            // Square corners on a snapped rectangle: exact as it is.
            self.block(r.x, r.y, r.x + r.w, r.y + r.h, c);
            return;
        }
        let n = (((rad + f) / self.px).sqrt() * 2.0).ceil().clamp(2.0, 16.0) as usize;
        let ring = |d: f32| -> Vec<[f32; 2]> {
            let rho = (rad + d).max(0.0);
            let mut out = Vec::with_capacity(4 * (n + 1));
            for (cx, cy, start) in [
                (r.x + rad, r.y + rad, 2.0),
                (r.x + r.w - rad, r.y + rad, 3.0),
                (r.x + r.w - rad, r.y + r.h - rad, 0.0),
                (r.x + rad, r.y + r.h - rad, 1.0),
            ] {
                for i in 0..=n {
                    let (sin, cos) = ((start + i as f32 / n as f32) * FRAC_PI_2).sin_cos();
                    out.push([cos.mul_add(rho, cx), sin.mul_add(rho, cy)]);
                }
            }
            out
        };
        let (inner, outer) = (ring(-f), ring(f));
        let clear = faded(c, 0.0);
        let len = inner.len();
        // The inside zig-zags between the ring's two sides rather than
        // fanning from the centre: a fan puts edges along the centre line,
        // which on a snapped shape runs through pixel centres.
        let (mut lo, mut hi, mut from_lo) = (0, len - 1, true);
        while lo + 1 < hi {
            if from_lo {
                self.tri(v(inner[lo], c), v(inner[lo + 1], c), v(inner[hi], c));
                lo += 1;
            } else {
                self.tri(v(inner[lo], c), v(inner[hi - 1], c), v(inner[hi], c));
                hi -= 1;
            }
            from_lo = !from_lo;
        }
        for i in 0..len {
            let j = (i + 1) % len;
            self.quad([inner[i], outer[i], outer[j], inner[j]], [c, clear, clear, c]);
        }
    }

    /// A round dot of radius `r`, antialiased.
    pub fn dot(&mut self, x: f32, y: f32, r: f32, c: [f32; 4]) {
        self.rounded(Rect::new(x - r, y - r, r * 2.0, r * 2.0), r, c);
    }

    /// One row across a line at `p`: edge, core, core, edge along `n`.
    fn row(p: [f32; 2], n: [f32; 2], core: f32, edge: f32, c: [f32; 4]) -> [MeshVertex; 4] {
        let at = |d: f32| [n[0].mul_add(d, p[0]), n[1].mul_add(d, p[1])];
        let clear = faded(c, 0.0);
        [v(at(-edge), clear), v(at(-core), c), v(at(core), c), v(at(edge), clear)]
    }

    fn join_rows(&mut self, a: &[MeshVertex; 4], b: &[MeshVertex; 4]) {
        for k in 0..3 {
            self.tri(a[k], b[k], b[k + 1]);
            self.tri(a[k], b[k + 1], a[k + 1]);
        }
    }

    /// A half disc cap at `p` facing `dir`, core `core` and feather to `edge`.
    fn round_cap(&mut self, p: [f32; 2], n: [f32; 2], dir: [f32; 2], core: f32, edge: f32, c: [f32; 4]) {
        let segs = ((edge / self.px).sqrt() * 3.0).ceil().clamp(4.0, 16.0) as usize;
        let clear = faded(c, 0.0);
        let at = |k: usize, r: f32| {
            let (sin, cos) = (k as f32 / segs as f32 * PI).sin_cos();
            let d = [n[0].mul_add(cos, dir[0] * sin), n[1].mul_add(cos, dir[1] * sin)];
            [d[0].mul_add(r, p[0]), d[1].mul_add(r, p[1])]
        };
        for k in 0..segs {
            let (i0, i1, o0, o1) = (at(k, core), at(k + 1, core), at(k, edge), at(k + 1, edge));
            self.tri(v(p, c), v(i0, c), v(i1, c));
            self.quad([i0, o0, o1, i1], [c, clear, clear, c]);
        }
    }

    /// An antialiased line `width` thick through `points`, coloured per
    /// point. Gentle bends are mitred; sharp ones turn round the point
    /// (a round join), so spikes keep their full width. Built in one pass
    /// with no allocation beyond the mesh; where a sharp bend folds back
    /// on itself the inside is covered twice, which only shows on a
    /// translucent line.
    pub fn line(&mut self, points: &[Ink], width: f32, cap: Cap) {
        let f = self.px;
        // Thinner than a pixel: one pixel wide, fainter, as coverage would be.
        let fade = (width / f).clamp(0.0, 1.0);
        let core = ((width - f) * 0.5).max(0.0);
        let edge = core + f;
        // Drop repeated points: they have no direction.
        let mut pts: Vec<Ink> = Vec::with_capacity(points.len());
        for p in points {
            if pts.last().is_none_or(|q: &Ink| (q.pos[0] - p.pos[0]).abs() + (q.pos[1] - p.pos[1]).abs() > 1e-4) {
                pts.push(Ink { pos: p.pos, color: faded(p.color, fade) });
            }
        }
        let n = pts.len();
        if n < 2 {
            return;
        }
        self.out.reserve(n * 18 + 120);
        let dir = |i: usize| unit([pts[i + 1].pos[0] - pts[i].pos[0], pts[i + 1].pos[1] - pts[i].pos[1]]);
        let perp = |t: [f32; 2]| [-t[1], t[0]];
        let (first, last) = (dir(0), dir(n - 2));
        let mut prev: Option<[MeshVertex; 4]> = None;
        match cap {
            Cap::Butt => {
                let p = [first[0].mul_add(-f, pts[0].pos[0]), first[1].mul_add(-f, pts[0].pos[1])];
                prev = Some(Self::row(p, perp(first), core, edge, faded(pts[0].color, 0.0)));
            }
            Cap::Round => {
                let back = [-first[0], -first[1]];
                self.round_cap(pts[0].pos, perp(first), back, core, edge, pts[0].color);
            }
        }
        let mut t_in = first;
        for (i, ink) in pts.iter().enumerate() {
            let t_out = if i + 1 < n { dir(i) } else { last };
            let (p, c) = (ink.pos, ink.color);
            let cos = t_in[0].mul_add(t_out[0], t_in[1] * t_out[1]);
            let mut push = |s: &mut Self, row: [MeshVertex; 4]| {
                if let Some(a) = prev {
                    s.join_rows(&a, &row);
                }
                prev = Some(row);
            };
            if cos > -0.2 {
                // Mitre: the averaged normal, lengthened so the edges stay
                // `core` and `edge` from each segment.
                let (na, nb) = (perp(t_in), perp(t_out));
                let m = unit([na[0] + nb[0], na[1] + nb[1]]);
                let k = 1.0 / m[0].mul_add(nb[0], m[1] * nb[1]).max(0.3);
                push(self, Self::row(p, [m[0] * k, m[1] * k], core, edge, c));
            } else {
                // Round join: rows turning about the point.
                let (a0, a1) = (t_in[1].atan2(t_in[0]), t_out[1].atan2(t_out[0]));
                let mut turn = a1 - a0;
                while turn > PI {
                    turn -= 2.0 * PI;
                }
                while turn < -PI {
                    turn += 2.0 * PI;
                }
                let steps = ((turn.abs() / (PI / 10.0)).ceil() as usize).max(2);
                for s in 0..=steps {
                    let a = (turn * s as f32).mul_add(1.0 / steps as f32, a0);
                    let (sin, cos) = a.sin_cos();
                    push(self, Self::row(p, [-sin, cos], core, edge, c));
                }
            }
            t_in = t_out;
        }
        let end = pts[n - 1];
        match cap {
            Cap::Butt => {
                let p = [last[0].mul_add(f, end.pos[0]), last[1].mul_add(f, end.pos[1])];
                let row = Self::row(p, perp(last), core, edge, faded(end.color, 0.0));
                if let Some(a) = prev {
                    self.join_rows(&a, &row);
                }
            }
            Cap::Round => self.round_cap(end.pos, perp(last), last, core, edge, end.color),
        }
    }
}

impl Sketch {
    /// The area between `points` (x increasing) and the baseline `base`,
    /// shaded by height: `top` at `top_y`, `bottom` at the baseline, linear
    /// between (exact on every triangle, as the shade is affine in y). With
    /// `feather`, the top and the two sides get a one-device-pixel ramp;
    /// leave it off when a line is drawn along the top, which then hides
    /// the edge and meets the fill without a seam.
    #[allow(clippy::too_many_arguments)]
    pub fn area(&mut self, points: &[[f32; 2]], base: f32, top_y: f32, top: [f32; 4], bottom: [f32; 4], feather: bool) {
        let n = points.len();
        if n < 2 {
            return;
        }
        let span = (base - top_y).abs().max(1e-3);
        let shade = |y: f32| lerp4(bottom, top, ((base - y) / span).clamp(0.0, 1.0));
        self.out.reserve(n * if feather { 12 } else { 6 } + 12);
        for w in points.windows(2) {
            let (a, b) = (w[0], w[1]);
            self.quad([a, b, [b[0], base], [a[0], base]], [shade(a[1]), shade(b[1]), bottom, bottom]);
        }
        if !feather {
            return;
        }
        let f = self.px;
        // The top: pushed out along the outward (upward) normal.
        let out_at = |i: usize| {
            let (a, b) = (points[i.saturating_sub(1)], points[(i + 1).min(n - 1)]);
            let t = unit([b[0] - a[0], b[1] - a[1]]);
            let nm = if t[0] >= 0.0 { [t[1], -t[0]] } else { [-t[1], t[0]] };
            [nm[0].mul_add(f, points[i][0]), nm[1].mul_add(f, points[i][1])]
        };
        for i in 0..n - 1 {
            let (ca, cb) = (shade(points[i][1]), shade(points[i + 1][1]));
            self.quad(
                [points[i], out_at(i), out_at(i + 1), points[i + 1]],
                [ca, faded(ca, 0.0), faded(cb, 0.0), cb],
            );
        }
        // The sides.
        for (p, dx) in [(points[0], -f), (points[n - 1], f)] {
            let c = shade(p[1]);
            self.quad(
                [p, [p[0] + dx, p[1]], [p[0] + dx, base], [p[0], base]],
                [c, faded(c, 0.0), faded(bottom, 0.0), bottom],
            );
        }
    }

    /// A horizontal track `r` (snapped) with a fill from its left end for
    /// `fraction` of its width, at least `min` wide when not empty.
    #[allow(clippy::too_many_arguments)]
    pub fn track(&mut self, r: Rect, fraction: f32, min: f32, back: [f32; 4], fill: [f32; 4]) {
        let radius = r.h * 0.5;
        self.bar(r, radius, back);
        let w = (r.w * fraction.clamp(0.0, 1.0)).max(min).min(r.w);
        if fraction > 0.0 && w > 0.0 {
            self.bar(Rect::new(r.x, r.y, w, r.h), radius, fill);
        }
    }

    /// The marks as a mesh, for drawing later or keeping.
    pub fn mesh(self) -> Mesh {
        self.out.into()
    }

    /// Draw the marks at `z`.
    pub fn draw(self, actors: &mut Vec<Actor>, z: i16) {
        if !self.out.is_empty() {
            draw(actors, &self.mesh(), 0.0, 0.0, 1.0, z);
        }
    }
}

/// Draw a kept mesh with its origin at (`x`, `y`) and its opacity scaled
/// by `alpha`.
pub fn draw(actors: &mut Vec<Actor>, mesh: &Mesh, x: f32, y: f32, alpha: f32, z: i16) {
    if alpha <= 0.0 || mesh.is_empty() {
        return;
    }
    actors.push(Actor::Mesh {
        vertex_color_encoding: Default::default(),
        align: [0.0, 0.0],
        offset: [x, y],
        size: [SizeSpec::Px(0.0), SizeSpec::Px(0.0)],
        tint: [1.0, 1.0, 1.0, alpha],
        vertices: std::sync::Arc::clone(mesh),
        visible: true,
        blend: BlendMode::Alpha,
        z,
    });
}

/// A dot of radius `r` in `color` with a halo of `glow` light round it,
/// for a point that needs finding: a playhead, the latest value.
#[allow(clippy::too_many_arguments)]
pub fn marker(actors: &mut Vec<Actor>, x: f32, y: f32, r: f32, color: [f32; 4], glow: Rgb, glow_alpha: f32, z: i16) {
    let dot = Rect::new(x - r, y - r, r * 2.0, r * 2.0);
    if glow_alpha > 0.0 {
        super::glow_rounded(actors, dot, r, glow, r * 2.3, glow_alpha, z);
    }
    super::rounded(actors, dot, r, color, z + 1);
}

// ---- prepared charts ------------------------------------------------------

/// A chart of one series over time, ready to draw: a gradient fill under
/// an antialiased line, in a `w` by `h` box with the baseline at the bottom.
pub struct AreaChart {
    /// The fill and the line, one mesh in box pixels.
    pub mesh: Mesh,
    /// Position of the highest point, in box pixels.
    pub peak: [f32; 2],
    /// The line's points, left to right, in box pixels.
    pub points: Vec<[f32; 2]>,
    /// The value axis: the top of the box is `scale.top`.
    pub scale: Scale,
}

/// Build an [`AreaChart`] from `(time, value)` samples spanning `first` to
/// `last`. Each sample holds until the next; columns take the highest
/// value they cover, so a one-measure burst keeps its full height, and a
/// light pass and a monotone curve take the stair edges off without
/// overshooting.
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
    let smooth: Vec<f32> = (0..COLUMNS)
        .map(|i| columns[i].mul_add(0.6, (columns[i.saturating_sub(1)] + columns[(i + 1).min(COLUMNS - 1)]) * 0.2))
        .collect();
    let scale = Scale::fit(top, 4, true);
    let knots: Vec<[f32; 2]> = smooth
        .iter()
        .enumerate()
        .map(|(i, v)| [i as f32 / (COLUMNS - 1) as f32 * w, h - (v / scale.top).min(1.0) * h])
        .collect();
    let points = monotone(&knots, 2);
    let mut sketch = Sketch::with_capacity(points.len() * 24);
    // Fades toward the baseline with height, so tall sections read denser.
    sketch.area(&points, h, 0.0, super::with_alpha(color, 0.62), super::with_alpha(color, 0.1), false);
    let ink = super::with_alpha(super::mix(color, super::TEXT, 0.35), 1.0);
    let line: Vec<Ink> = points.iter().map(|&pos| Ink { pos, color: ink }).collect();
    sketch.line(&line, 1.8, Cap::Butt);
    let peak = points.iter().copied().fold(points[0], |best, p| if p[1] < best[1] { p } else { best });
    Some(AreaChart { mesh: sketch.mesh(), peak, scale, points })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_pick_the_tightest_round_top() {
        assert_eq!(Scale::fit(57.0, 4, true), Scale { step: 20.0, top: 60.0 });
        assert_eq!(Scale::fit(15.3, 4, true), Scale { step: 4.0, top: 16.0 });
        assert_eq!(Scale::fit(9.0, 4, true), Scale { step: 5.0, top: 10.0 });
        assert_eq!(Scale::fit(3.0, 4, true), Scale { step: 1.0, top: 3.0 });
        assert_eq!(Scale::fit(1.0, 4, true), Scale { step: 1.0, top: 1.0 });
        let s = Scale::fit(0.7, 4, false);
        assert!((s.step - 0.25).abs() < 1e-6 && (s.top - 0.75).abs() < 1e-6, "{s:?}");
        assert_eq!(Scale::fit(430.0, 4, true), Scale { step: 250.0, top: 500.0 });
        let s = Scale::fit(1234.0, 4, true);
        assert!(s.top >= 1234.0 && s.divisions() <= 4, "{s:?}");
        // Bad input still gives a usable axis.
        let s = Scale::fit(0.0, 4, true);
        assert!(s.top > 0.0 && s.step > 0.0);
        assert_eq!(Scale::fit(16.0, 4, true).ticks().collect::<Vec<_>>(), vec![0.0, 4.0, 8.0, 12.0, 16.0]);
        assert_eq!(Scale { step: 2.5, top: 10.0 }.label(7.5), "7.5");
        assert_eq!(Scale { step: 4.0, top: 16.0 }.label(8.0), "8");
    }

    #[test]
    fn monotone_curves_never_overshoot() {
        let knots = [[0.0, 0.0], [1.0, 10.0], [2.0, 10.0], [3.0, 0.0], [3.5, 8.0], [6.0, 7.0], [7.0, 7.5]];
        let curve = monotone(&knots, 12);
        assert_eq!(curve.len(), (knots.len() - 1) * 12 + 1);
        for w in knots.windows(2) {
            let (lo, hi) = (w[0][1].min(w[1][1]), w[0][1].max(w[1][1]));
            for p in curve.iter().filter(|p| p[0] >= w[0][0] && p[0] <= w[1][0]) {
                assert!(p[1] >= lo - 1e-4 && p[1] <= hi + 1e-4, "{p:?} strays outside {w:?}");
            }
        }
        // It passes through every knot, in order.
        for k in knots {
            assert!(curve.iter().any(|p| (p[0] - k[0]).abs() < 1e-5 && (p[1] - k[1]).abs() < 1e-5));
        }
        assert!(curve.windows(2).all(|w| w[1][0] >= w[0][0]));
    }

    fn area2(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    }

    fn sane(mesh: &[MeshVertex]) {
        assert_eq!(mesh.len() % 3, 0);
        for vert in mesh {
            assert!(vert.pos.iter().all(|x| x.is_finite()), "{:?}", vert.pos);
            assert!(vert.color.iter().all(|c| (0.0..=1.0).contains(c)), "{:?}", vert.color);
        }
    }

    /// Summed alpha at `p` over every triangle that holds it.
    fn coverage(mesh: &[MeshVertex], p: [f32; 2]) -> f32 {
        mesh.chunks(3)
            .filter_map(|t| {
                let (a, b, c) = (t[0].pos, t[1].pos, t[2].pos);
                let area = area2(a, b, c);
                if area.abs() < 1e-9 {
                    return None;
                }
                let (wa, wb, wc) = (area2(b, c, p) / area, area2(c, a, p) / area, area2(a, b, p) / area);
                (wa > 1e-5 && wb > 1e-5 && wc > 1e-5).then(|| wa * t[0].color[3] + wb * t[1].color[3] + wc * t[2].color[3])
            })
            .sum()
    }

    fn ink(x: f32, y: f32) -> Ink {
        Ink { pos: [x, y], color: [1.0; 4] }
    }

    #[test]
    fn lines_are_solid_inside_and_clear_outside() {
        let mut s = Sketch::new();
        let px = s.px;
        let pts: Vec<Ink> = (0..=20).map(|i| ink(i as f32 * 5.0, 50.0 + (i as f32 * 0.4).sin() * 10.0)).collect();
        s.line(&pts, 3.0, Cap::Round);
        let mesh = s.mesh();
        sane(&mesh);
        // On the centre line: solid. Well off it: nothing.
        for p in &pts[1..20] {
            assert!(coverage(&mesh, [p.pos[0] + 1e-3, p.pos[1] + 1e-3]) > 0.99);
            assert!(coverage(&mesh, [p.pos[0], p.pos[1] - 3.0 - px * 2.0]) < 1e-3);
        }
        // A round cap reaches past the end.
        assert!(coverage(&mesh, [-1.0, 50.0]) > 0.99);
    }

    #[test]
    fn a_spike_keeps_its_width() {
        let mut s = Sketch::new();
        let pts = [ink(0.0, 100.0), ink(2.0, 0.0), ink(4.0, 100.0)];
        s.line(&pts, 2.0, Cap::Butt);
        let mesh = s.mesh();
        sane(&mesh);
        // Just above the tip, inside the round join.
        assert!(coverage(&mesh, [2.0, -0.4]) > 0.99, "{}", coverage(&mesh, [2.0, -0.4]));
    }

    #[test]
    fn snapped_marks_sit_on_device_pixels() {
        let mut s = Sketch::new();
        let [sx, sy] = s.scale;
        s.hline(10.3, 200.7, 33.37, 0.0, [1.0; 4]);
        s.bar(Rect::new(12.2, 40.1, 7.7, 0.05), 2.0, [1.0; 4]);
        let mesh = s.mesh();
        sane(&mesh);
        let on_grid = |x: f32, k: f32| ((x * k) - (x * k).round()).abs() < 1e-3;
        // The line: whole pixels, one pixel thick.
        let line = &mesh[..6];
        assert!(line.iter().all(|v| on_grid(v.pos[0], sx) && on_grid(v.pos[1], sy)));
        let ys: Vec<f32> = line.iter().map(|v| v.pos[1]).collect();
        let thick = ys.iter().copied().fold(f32::MIN, f32::max) - ys.iter().copied().fold(f32::MAX, f32::min);
        assert!((thick * sy - 1.0).abs() < 1e-3);
        // A bar far shorter than a pixel still shows, a pixel tall.
        assert!(mesh.len() > 6);
    }

    #[test]
    fn area_fill_shades_by_height() {
        let mut s = Sketch::new();
        let pts = [[0.0, 10.0], [50.0, 0.0], [100.0, 20.0]];
        s.area(&pts, 40.0, 0.0, [1.0, 1.0, 1.0, 0.8], [1.0, 1.0, 1.0, 0.2], true);
        let mesh = s.mesh();
        sane(&mesh);
        let near_top = coverage(&mesh, [50.3, 1.0]);
        let near_base = coverage(&mesh, [50.3, 39.0]);
        assert!(near_top > near_base && near_base > 0.15, "{near_top} {near_base}");
        assert!(coverage(&mesh, [50.0, -2.0]) < 1e-3);
    }

    #[test]
    fn area_charts_fit_their_box() {
        let samples: Vec<(f32, f32)> = (0..60).map(|i| (i as f32 * 2.0, ((i * 7) % 13) as f32)).collect();
        let chart = area_chart(&samples, 0.0, 120.0, 300.0, 84.0, [0.5, 0.6, 1.0]).expect("chart");
        sane(&chart.mesh);
        assert!(chart.scale.top >= 12.0);
        assert!(chart.points.iter().all(|p| (0.0..=300.0).contains(&p[0]) && (-1e-3..=84.0 + 1e-3).contains(&p[1])));
        assert!(chart.height_at(150.0) >= 0.0 && chart.height_at(150.0) <= 84.0);
    }
}
