//! The tree's lines as strings: each open group's line hangs from under its
//! chevron and is tied to each row it holds. The rows are fixed to the
//! wheel; the line between them has mass, so as the wheel moves it trails a
//! little behind, bows where rows swing out or pop toward the stage, and
//! settles once the wheel stops. Each line is drawn as one feathered mesh
//! (`ds::tree`), so its ticks join it without any doubled opacity.

use super::{INDENT, LIST_REACH, RAIL_IN, Row, State};
use crate::design::{self as ds, Branch, Ink};
use deadlib_present::actors::Actor;
use deadlib_present::space::screen_width;

/// Line thickness, and the radius rounding each tick into its line.
const WIDTH: f32 = 1.5;
const ROUND: f32 = 0.7;
/// A tick stops this short of its row's left edge.
const TICK_GAP: f32 = 1.5;
/// Below its chevron the line hangs this much further out than the
/// chevron's own column, leaving its ticks room to read as branches.
const HANG: f32 = 2.0;
/// A tick never runs shorter than this (when the line swings under its row,
/// the tick runs under the row with it rather than doubling back).
const TICK_MIN: f32 = 3.2;
/// The last tick turns in from this far above its row: the line's elbow.
const ELBOW: f32 = 4.0;
/// How much of a row's pop toward the stage the line follows; the tick
/// stretches to cover the rest, so the line only leans toward the
/// selection rather than bulging round it.
const POP_FOLLOW: f32 = 0.4;
/// Spline samples are at most this far apart.
const SAMPLE: f32 = 4.0;

/// The physics. Each knot (one per row the line passes) is held to where
/// the layout puts it by a spring of `HZ` damped at `DAMPING` (1 would
/// settle without overshoot; a touch under gives a single soft follow-through
/// and no ringing), coupled to its neighbours by `TENSION` (per second
/// squared), trails behind a moving row by `DRAG` seconds of its speed, and
/// feels `INERTIA` of each change in the row's speed (a full 1 would fling
/// it a whole row's height when the wheel snaps to a stop).
const HZ: f32 = 3.6;
const DAMPING: f32 = 0.72;
const TENSION: f32 = 260.0;
const DRAG: f32 = 0.011;
const INERTIA: f32 = 0.1;
/// How far a knot may stray from its place, softly: across and along.
const REACH: [f32; 2] = [9.0, 6.0];
/// Fixed simulation step (seconds), so motion is the same at any frame rate
/// and in the offscreen renderer; at most this many per frame after a hitch.
const STEP: f32 = 1.0 / 240.0;
const MAX_STEPS: u32 = 48;
/// A row that moves further than this in one frame was re-laid out (a group
/// opened above it), not moved: its knot is carried over without a jolt.
const TELEPORT: f32 = 60.0;
/// A new line grows down from its chevron; a closed one draws back into it.
const GROW: ds::Feel = ds::Feel { hz: 3.4, damping: 1.0 };
const RETRACT: ds::Feel = ds::Feel { hz: 4.0, damping: 1.0 };

#[derive(Clone, Copy)]
struct Knot {
    row: Row,
    /// Offset from its place, and how fast that is changing.
    off: [f32; 2],
    vel: [f32; 2],
    /// Its place last frame and how fast the place was moving.
    place: [f32; 2],
    speed: [f32; 2],
    /// Pinned under the group's chevron.
    fixed: bool,
    alpha: f32,
}

struct Strand {
    header: Row,
    knots: Vec<Knot>,
    grow: ds::Body,
}

/// A closed group's line drawing back in: where its knots last were, and
/// where its header was then.
struct Ghost {
    header: Row,
    points: Vec<([f32; 2], f32)>,
    header_y: f32,
    left: ds::Body,
}

#[derive(Default)]
pub(super) struct Strings {
    strands: Vec<Strand>,
    ghosts: Vec<Ghost>,
    clock: f32,
}

/// Where the layout puts one knot of a line this frame.
struct Pin {
    row: Row,
    at: [f32; 2],
    /// For a row the line ticks in to: the tick's end, at the row's edge.
    end: Option<[f32; 2]>,
    anchor: bool,
    lit: f32,
    fade: f32,
}

/// The visible part of one group's line.
struct Layout {
    pins: Vec<Pin>,
    /// The line ends in an elbow into its last row (rather than running on
    /// past the rows drawn).
    elbow: bool,
}

fn soft(off: [f32; 2]) -> [f32; 2] {
    [0, 1].map(|a| REACH[a] * (off[a] / REACH[a]).tanh())
}

fn lerp(a: [f32; 2], b: [f32; 2], u: f32) -> [f32; 2] {
    [(b[0] - a[0]).mul_add(u, a[0]), (b[1] - a[1]).mul_add(u, a[1])]
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

fn unit(a: [f32; 2]) -> [f32; 2] {
    let len = a[0].hypot(a[1]);
    if len > 1e-6 { [a[0] / len, a[1] / len] } else { [0.0, 1.0] }
}

/// A cubic from `p0` leaving along `d0` to `p3` arriving along `d3`,
/// sampled `n` times past its start.
#[allow(clippy::too_many_arguments)]
fn bezier(p0: [f32; 2], d0: [f32; 2], p3: [f32; 2], d3: [f32; 2], reach: f32, n: usize, color: [f32; 4], out: &mut Vec<Ink>) {
    let p1 = [d0[0].mul_add(reach, p0[0]), d0[1].mul_add(reach, p0[1])];
    let p2 = [(-d3[0]).mul_add(reach, p3[0]), (-d3[1]).mul_add(reach, p3[1])];
    for i in 1..=n {
        let u = i as f32 / n as f32;
        let v = 1.0 - u;
        let (a, b, c, d) = (v * v * v, 3.0 * v * v * u, 3.0 * v * u * u, u * u * u);
        let pos = [0, 1].map(|k| a * p0[k] + b * p1[k] + c * p2[k] + d * p3[k]);
        out.push(Ink { pos, color });
    }
}

impl State {
    /// The groups open now, each with the depth of the rows it holds.
    fn open_groups(&self) -> Vec<(Row, usize)> {
        let mut out = Vec::new();
        if let Some(s) = self.open_series {
            out.push((Row::Series(s), 1));
        }
        if let Some(p) = self.open_pack.map(Row::Pack).filter(|r| self.rows.contains(r)) {
            out.push((p, self.depth(p) + 1));
        }
        out
    }

    /// Where `header`'s line runs this frame, for the rows drawn.
    fn layout(&self, header: Row, level: usize, w: f32) -> Option<Layout> {
        let h = self.rows.iter().position(|r| *r == header)?;
        let center = self.scroll.pos().round() as isize;
        let reach = LIST_REACH as isize + 1;
        let lo = usize::try_from(center - reach).unwrap_or(0);
        let hi = usize::try_from(center + reach).ok()?;
        if h > hi {
            return None;
        }
        // The line ends at the group's last row of its own depth, or runs on
        // past the rows drawn.
        let mut last = None;
        let mut runs_on = false;
        for i in h + 1..self.rows.len() {
            let depth = self.depth(self.rows[i]);
            if depth < level {
                break;
            }
            if depth == level {
                if i > hi {
                    runs_on = true;
                    break;
                }
                last = Some(i);
            }
        }
        let end = if runs_on { hi.min(self.rows.len() - 1) } else { last? };
        let mut pins = Vec::new();
        if h >= lo {
            let s = self.slot(h as isize, w, None)?;
            pins.push(Pin { row: header, at: [s.rect.x + RAIL_IN, s.y], end: None, anchor: true, lit: 0.0, fade: s.fade });
        }
        for i in (h + 1).max(lo)..=end {
            let s = self.slot(i as isize, w, None)?;
            let tick = s.depth == level;
            let elbow = !runs_on && i == end;
            let x = s.pop.mul_add(1.0 - POP_FOLLOW, s.rect.x) - (s.depth + 1 - level) as f32 * INDENT + RAIL_IN - HANG;
            let y = if elbow { s.y - ELBOW } else { s.y };
            pins.push(Pin {
                row: s.row,
                at: [x, y],
                end: tick.then_some([s.rect.x - TICK_GAP, s.y]),
                anchor: false,
                lit: if tick { s.lit } else { 0.0 },
                fade: s.fade,
            });
        }
        (pins.len() >= 2).then_some(Layout { pins, elbow: !runs_on })
    }

    fn ink_color(&self, lit: f32, fade: f32) -> [f32; 4] {
        // A row's own tick and the line beside it light with it.
        ds::with_alpha(ds::mix(ds::TEXT_DIM, self.accent, lit), fade * lit.mul_add(0.4, 0.45))
    }

    /// Advance the strings `dt` seconds, after everything they hang from.
    pub(super) fn step_strings(&mut self, dt: f32) {
        if dt <= 0.0 || !self.loaded {
            return;
        }
        let w = screen_width();
        let groups = self.open_groups();
        let mut strings = std::mem::take(&mut self.strings);
        // Closed groups' lines draw back in.
        let (keep, closed): (Vec<Strand>, Vec<Strand>) =
            strings.strands.into_iter().partition(|s| groups.iter().any(|(h, _)| *h == s.header));
        strings.strands = keep;
        for s in closed {
            let points: Vec<([f32; 2], f32)> = s.knots.iter().map(|k| {
                let o = soft(k.off);
                ([k.place[0] + o[0], k.place[1] + o[1]], k.alpha * s.grow.pos.clamp(0.0, 1.0))
            }).collect();
            let header_y = self.header_y(s.header, w).unwrap_or(0.0);
            if points.len() >= 2 {
                strings.ghosts.push(Ghost { header: s.header, points, header_y, left: ds::Body::at(1.0) });
            }
        }
        for g in &mut strings.ghosts {
            g.left.step(0.0, RETRACT, dt);
        }
        strings.ghosts.retain(|g| g.left.pos > 0.01);
        for (header, _) in &groups {
            if !strings.strands.iter().any(|s| s.header == *header) {
                strings.strands.push(Strand { header: *header, knots: Vec::new(), grow: ds::Body::at(0.0) });
            }
        }
        // Each knot's place this frame, and how its row moved to get there.
        for strand in &mut strings.strands {
            strand.grow.step(1.0, GROW, dt);
            let level = groups.iter().find(|(h, _)| *h == strand.header).map_or(1, |g| g.1);
            let pins = self.layout(strand.header, level, w).map_or_else(Vec::new, |l| l.pins);
            let old = std::mem::take(&mut strand.knots);
            for pin in pins {
                let known = old.iter().find(|k| k.row == pin.row).copied();
                // A row just come into view joins moving like its neighbour.
                let mut k = known.unwrap_or_else(|| {
                    let like = strand.knots.last().or(old.first()).copied();
                    like.map_or(
                        Knot { row: pin.row, off: [0.0; 2], vel: [0.0; 2], place: pin.at, speed: [0.0; 2], fixed: false, alpha: 0.0 },
                        |n| Knot { row: pin.row, place: [0, 1].map(|a| n.speed[a].mul_add(-dt, pin.at[a])), ..n },
                    )
                });
                k.follow(pin.at, dt);
                k.fixed = pin.anchor;
                k.alpha = self.ink_color(pin.lit, pin.fade)[3];
                if k.fixed {
                    (k.off, k.vel) = ([0.0; 2], [0.0; 2]);
                }
                strand.knots.push(k);
            }
        }
        strings.clock = (strings.clock + dt).min(STEP * MAX_STEPS as f32);
        while strings.clock >= STEP {
            strings.clock -= STEP;
            for strand in &mut strings.strands {
                simulate(&mut strand.knots, STEP);
            }
        }
        self.strings = strings;
    }

    fn header_y(&self, header: Row, w: f32) -> Option<f32> {
        let h = self.rows.iter().position(|r| *r == header)?;
        Some(self.slot(h as isize, w, None)?.y)
    }

    pub(super) fn push_strings(&self, actors: &mut Vec<Actor>, w: f32) {
        let groups = self.open_groups();
        for strand in &self.strings.strands {
            let Some(level) = groups.iter().find(|(h, _)| *h == strand.header).map(|g| g.1) else {
                continue;
            };
            let Some(layout) = self.layout(strand.header, level, w) else {
                continue;
            };
            self.push_strand(actors, strand, &layout);
        }
        for g in &self.strings.ghosts {
            let shift = self.header_y(g.header, w).map_or(0.0, |y| y - g.header_y);
            let left = g.left.pos.clamp(0.0, 1.0);
            let pts: Vec<[f32; 2]> = g.points.iter().map(|(p, _)| [p[0], p[1] + shift]).collect();
            let colors: Vec<[f32; 4]> = g.points.iter().map(|(_, a)| ds::with_alpha(ds::TEXT_DIM, a * left)).collect();
            let (mut trunk, _) = spline(&pts, &colors);
            trim(&mut trunk, left);
            ds::tree(actors, &trunk, &[], WIDTH, ROUND, 2);
        }
    }

    fn push_strand(&self, actors: &mut Vec<Actor>, strand: &Strand, layout: &Layout) {
        let pins = &layout.pins;
        let pts: Vec<[f32; 2]> = pins
            .iter()
            .map(|p| {
                let o = strand.knots.iter().find(|k| k.row == p.row).map_or([0.0; 2], |k| soft(k.off));
                [p.at[0] + o[0], p.at[1] + o[1]]
            })
            .collect();
        let colors: Vec<[f32; 4]> = pins.iter().map(|p| self.ink_color(p.lit, p.fade)).collect();
        let (mut trunk, knots) = spline(&pts, &colors);
        let last = pins.len() - 1;
        // The elbow: the line turns from its last knot into the last row.
        if layout.elbow
            && let Some(end) = pins[last].end
        {
            let p = pts[last];
            let d = unit([p[0] - pts[last - 1][0], p[1] - pts[last - 1][1]]);
            let e = [end[0].max(p[0] + TICK_MIN), end[1]];
            let reach = dist(p, e) * 0.55;
            bezier(p, d, e, [1.0, 0.0], reach, 8, colors[last], &mut trunk);
        }
        let grow = strand.grow.pos.clamp(0.0, 1.0);
        let shown = trim(&mut trunk, grow);
        // Ticks: square off the line, then easing level into their rows.
        let mut lines: Vec<(usize, Vec<Ink>)> = Vec::new();
        let tail = if layout.elbow { last } else { last + 1 };
        for (i, pin) in pins.iter().enumerate().take(tail) {
            let Some(end) = pin.end else { continue };
            let at = knots[i];
            if at == 0 || at + 1 >= trunk.len() {
                continue;
            }
            let j = trunk[at].pos;
            let t = unit([trunk[at + 1].pos[0] - trunk[at - 1].pos[0], trunk[at + 1].pos[1] - trunk[at - 1].pos[1]]);
            let normal = [t[1], -t[0]];
            let e = [end[0].max(j[0] + TICK_MIN), end[1]];
            // Ticks below where the line has grown to fade in as it passes.
            let along = shown.get(at).copied().unwrap_or(f32::MAX);
            let reveal = ((shown.last().copied().unwrap_or(0.0) - along) / 24.0).clamp(0.0, 1.0);
            let mut color = colors[i];
            color[3] *= reveal;
            let mut line = vec![Ink { pos: j, color }];
            // Taut toward its row: it leaves partly square, partly aimed at
            // where it is tied, and arrives level.
            let aim = unit([e[0] - j[0], e[1] - j[1]]);
            let leave = unit([normal[0].mul_add(0.45, aim[0] * 0.55), normal[1].mul_add(0.45, aim[1] * 0.55)]);
            let arrive = unit([0.6 + aim[0] * 0.4, aim[1] * 0.4]);
            bezier(j, leave, e, arrive, dist(j, e) * 0.35, 10, color, &mut line);
            lines.push((at, line));
        }
        let branches: Vec<Branch> = lines.iter().map(|(at, line)| Branch { at: *at, line }).collect();
        ds::tree(actors, &trunk, &branches, WIDTH, ROUND, 2);
    }
}

impl Knot {
    /// Its row's place this frame is `at`, `dt` after the last: it feels the
    /// change in the row's speed, unless the row was laid out afresh.
    fn follow(&mut self, at: [f32; 2], dt: f32) {
        let moved = [at[0] - self.place[0], at[1] - self.place[1]];
        if moved[0].hypot(moved[1]) < TELEPORT {
            let speed = moved.map(|m| m / dt);
            for ((vel, now), was) in self.vel.iter_mut().zip(speed).zip(self.speed) {
                *vel -= INERTIA * (now - was);
            }
            self.speed = speed;
        }
        self.place = at;
    }
}

/// Step every knot `h` seconds: held to its place, pulled straight by its
/// neighbours, trailing its row's motion.
fn simulate(knots: &mut [Knot], h: f32) {
    let omega = HZ * std::f32::consts::TAU;
    let (k, c) = (omega * omega, 2.0 * DAMPING * omega);
    let offs: Vec<[f32; 2]> = knots.iter().map(|k| k.off).collect();
    let n = knots.len();
    for (i, knot) in knots.iter_mut().enumerate() {
        if knot.fixed {
            continue;
        }
        // An end with no neighbour hangs free.
        let above = if i > 0 { offs[i - 1] } else { offs[i] };
        let below = if i + 1 < n { offs[i + 1] } else { offs[i] };
        for a in 0..2 {
            let bend = above[a] + below[a] - 2.0 * offs[i][a];
            let accel = TENSION.mul_add(bend, -k * DRAG.mul_add(knot.speed[a], knot.off[a])) - c * knot.vel[a];
            knot.vel[a] += accel * h;
            knot.off[a] += knot.vel[a] * h;
        }
    }
}

/// A Catmull-Rom curve through `pts`, sampled at most [`SAMPLE`] apart,
/// with where each point landed among the samples.
fn spline(pts: &[[f32; 2]], colors: &[[f32; 4]]) -> (Vec<Ink>, Vec<usize>) {
    let n = pts.len();
    let mut out = Vec::new();
    let mut knots = Vec::with_capacity(n);
    if n < 2 {
        return (out, knots);
    }
    let tangent = |i: usize| {
        let (a, b) = (pts[i.saturating_sub(1)], pts[(i + 1).min(n - 1)]);
        let s = if i == 0 || i == n - 1 { 1.0 } else { 0.5 };
        [(b[0] - a[0]) * s, (b[1] - a[1]) * s]
    };
    for i in 0..n - 1 {
        knots.push(out.len());
        let (p0, p1, m0, m1) = (pts[i], pts[i + 1], tangent(i), tangent(i + 1));
        let steps = ((dist(p0, p1) / SAMPLE).ceil() as usize).clamp(1, 24);
        for s in 0..steps {
            let u = s as f32 / steps as f32;
            let (u2, u3) = (u * u, u * u * u);
            let (h00, h10, h01, h11) = (2.0 * u3 - 3.0 * u2 + 1.0, u3 - 2.0 * u2 + u, -2.0 * u3 + 3.0 * u2, u3 - u2);
            let pos = [0, 1].map(|k| h00 * p0[k] + h10 * m0[k] + h01 * p1[k] + h11 * m1[k]);
            let c = colors[i];
            let d = colors[i + 1];
            let color = std::array::from_fn(|k| (d[k] - c[k]).mul_add(u, c[k]));
            out.push(Ink { pos, color });
        }
    }
    knots.push(out.len());
    out.push(Ink { pos: pts[n - 1], color: colors[n - 1] });
    (out, knots)
}

/// Cut `line` to the first `fraction` of its length; returns how far along
/// each remaining point is.
fn trim(line: &mut Vec<Ink>, fraction: f32) -> Vec<f32> {
    let mut along = Vec::with_capacity(line.len());
    let mut total = 0.0;
    for (i, p) in line.iter().enumerate() {
        if i > 0 {
            total += dist(line[i - 1].pos, p.pos);
        }
        along.push(total);
    }
    if fraction >= 1.0 {
        return along;
    }
    let keep = total * fraction.max(0.0);
    if let Some(cut) = along.iter().position(|&a| a > keep) {
        if cut == 0 {
            line.clear();
            along.clear();
            return along;
        }
        let (a, b) = (line[cut - 1], line[cut]);
        let u = (keep - along[cut - 1]) / (along[cut] - along[cut - 1]).max(1e-6);
        line.truncate(cut);
        along.truncate(cut);
        if u > 1e-3 {
            line.push(Ink { pos: lerp(a.pos, b.pos, u), color: a.color });
            along.push(keep);
        }
    }
    along
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line of knots under rows that run at `speed` px/s for `run`
    /// seconds and then stop dead; returns the largest offset along the
    /// motion every 10 ms from the stop on.
    fn stop_after(speed: f32, run: f32) -> (f32, Vec<f32>) {
        let row = Row::Series(0);
        let mut knots: Vec<Knot> = (0..8)
            .map(|i| Knot { row, off: [0.0; 2], vel: [0.0; 2], place: [0.0, i as f32 * 45.0], speed: [0.0; 2], fixed: i == 0, alpha: 1.0 })
            .collect();
        let frame = 1.0 / 60.0;
        let mut t = 0.0;
        let mut y = 0.0;
        let mut trail: f32 = 0.0;
        let mut after = Vec::new();
        let mut clock = 0.0;
        while t < run + 0.6 {
            if t < run {
                y -= speed * frame;
            }
            for (i, k) in knots.iter_mut().enumerate() {
                k.follow([0.0, y + i as f32 * 45.0], frame);
            }
            clock += frame;
            while clock >= STEP {
                clock -= STEP;
                simulate(&mut knots, STEP);
            }
            let worst = knots.iter().map(|k| k.off[1].abs()).fold(0.0, f32::max);
            if t < run {
                trail = trail.max(worst);
            } else {
                after.push(knots.iter().map(|k| k.off[1]).fold(0.0, |m: f32, o| if o.abs() > m.abs() { o } else { m }));
            }
            t += frame;
        }
        (trail, after)
    }

    #[test]
    fn strings_trail_a_moving_wheel_and_settle_quickly() {
        // A held button cruising at about 15 rows a second.
        let (trail, after) = stop_after(675.0, 1.0);
        assert!(trail > 3.0 && trail < 12.0, "trails {trail} px behind");
        // Settled to under a third of a pixel within 300 ms of the stop...
        let settled = after.iter().skip(18).map(|o| o.abs()).fold(0.0, f32::max);
        assert!(settled < 0.33, "still {settled} px out 300 ms after the stop");
        // ...swinging through at most once, and only a little.
        let overshoot = after.iter().map(|o| -o).fold(0.0, f32::max);
        assert!(overshoot < trail * 0.35, "swings {overshoot} px past against a {trail} px trail");
        let crossings = after.windows(2).filter(|w| w[0].signum() != w[1].signum() && w[0].abs().max(w[1].abs()) > 0.05).count();
        assert!(crossings <= 1, "rings: {after:?}");
    }
}
