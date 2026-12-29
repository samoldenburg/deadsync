//! Light that moves with the music: a bundle of fine threads of the
//! song's colour, flowing slowly across the room behind the glass. Along its
//! length the bundle fans open with a part of the preview's spectrum, low
//! notes at one end and high at the other, and the whole room brightens with
//! the music's loudness. The threads are crisp where the room is open and
//! turn to soft colour behind the frosted panes.
//!
//! The flow never waits for the music: the threads drift from the moment the
//! screen opens, and the music's hold on them eases in as it is heard.

use super::State;
use crate::design::{self as ds, Ink};
use crate::sound::{self, BANDS};
use deadlib_present::actors::Actor;

/// Bands rise quickly and fall back slower, as a meter's needle would.
const ATTACK: ds::Feel = ds::Feel { hz: 12.0, damping: 1.0 };
const RELEASE: ds::Feel = ds::Feel { hz: 3.5, damping: 1.0 };
/// How quickly the music takes hold once heard, and lets go when it stops.
const GRIP: ds::Feel = ds::Feel { hz: 1.2, damping: 1.0 };
/// Points along each thread on screen, and in the blurred scene behind
/// the glass, where only soft colour survives.
const POINTS: usize = 56;
const POINTS_BLURRED: usize = 20;
/// Thread width, canvas pixels.
const WIDTH: f32 = 1.1;

/// One bundle: where it rests (fraction of the screen's height), how many
/// threads, its spread at rest and how far the music fans it, how fast and
/// how long its waves are, the hue it leans to, its brightness, its depth
/// (how far the pointer and wheel move it), and which way its spectrum runs.
struct Bundle {
    y: f32,
    threads: usize,
    rest: f32,
    swell: f32,
    speed: f32,
    waves: f32,
    hue: ds::Rgb,
    lean: f32,
    strength: f32,
    depth: f32,
    reversed: bool,
}

const BUNDLES: [Bundle; 1] = [
    Bundle { y: 0.42, threads: 14, rest: 9.0, swell: 44.0, speed: -0.045, waves: 1.6, hue: [0.45, 0.6, 1.0], lean: 0.45, strength: 0.42, depth: 0.7, reversed: true },
];

impl State {
    /// Ease the bands toward the preview's sound at the music clock. The
    /// clip is asked for as soon as a song is on the stage, so it is usually
    /// ready before its music starts.
    pub(super) fn step_sound(&mut self, dt: f32) {
        let clip = self.song().and_then(|(_, song)| {
            let path = song.music_path.as_ref()?;
            let (start, length) = self.preview_window()?;
            sound::bands(path, start, length)
        });
        let heard = clip.zip(self.heard).map(|(bands, at)| bands.at(at));
        self.m.grip.step(if heard.is_some() { 1.0 } else { 0.0 }, GRIP, dt);
        let (target, level) = heard.unwrap_or(([0.0; BANDS], 0.0));
        for (body, goal) in self.m.bands.iter_mut().zip(target) {
            body.step(goal, if goal > body.pos { ATTACK } else { RELEASE }, dt);
        }
        let feel = if level > self.m.level.pos { ATTACK } else { RELEASE };
        self.m.level.step(level, feel, dt);
    }

    /// The spectrum `u` (0-1) of the way along, interpolated smoothly and
    /// scaled by how firmly the music holds the threads.
    fn spectrum(&self, u: f32) -> f32 {
        let f = u.clamp(0.0, 1.0) * (BANDS - 1) as f32;
        let i = (f as usize).min(BANDS - 2);
        let t = f - i as f32;
        let t = t * t * (3.0 - 2.0 * t);
        let at = |k: usize| self.m.bands[k].pos.clamp(0.0, 1.0);
        (at(i + 1) - at(i)).mul_add(t, at(i)) * self.m.grip.pos.clamp(0.0, 1.0)
    }

    /// The threads; `blurred` draws the coarse copy the glass frosts, every
    /// other thread at a third of the points and twice the width.
    pub(super) fn push_aurora(&self, actors: &mut Vec<Actor>, w: f32, h: f32, blurred: bool) {
        let (points, every, width) = if blurred { (POINTS_BLURRED, 2, WIDTH * 2.5) } else { (POINTS, 1, WIDTH) };
        let grip = self.m.grip.pos.clamp(0.0, 1.0);
        let level = self.m.level.pos.clamp(0.0, 1.0) * grip;
        let sway = self.m.sway.pos;
        let tau = std::f32::consts::TAU;
        let (x0, x1) = (-40.0, w + 40.0);
        let mut lines: Vec<Vec<Ink>> = Vec::new();
        for (n, b) in BUNDLES.iter().enumerate() {
            let color = ds::mix(self.accent, b.hue, b.lean);
            let strength = b.strength * level.mul_add(0.8, 0.45) * self.intro;
            if strength <= 0.002 {
                continue;
            }
            let phase = (n + 1) as f32 * 1.9;
            // The bundle's spine and spread, once per column.
            let spine: Vec<(f32, f32, f32, f32)> = (0..=points)
                .map(|c| {
                    let u = c as f32 / points as f32;
                    let x = (x1 - x0).mul_add(u, x0) - self.look[0] * 26.0 * b.depth;
                    let s = self.spectrum(if b.reversed { 1.0 - u } else { u });
                    let wave = (u * b.waves * tau + self.t * b.speed * tau + phase).sin() * 26.0
                        + (u * b.waves * 0.43 * tau - self.t * b.speed * 0.7 * tau + phase * 1.7).sin() * 16.0;
                    let y = b.y * h + wave - self.look[1] * 16.0 * b.depth + sway * 18.0 * b.depth;
                    let spread = b.swell.mul_add(s * s, b.rest) + level * b.rest;
                    (u, x, y, spread)
                })
                .collect();
            lines.clear();
            for k in (0..b.threads).step_by(every) {
                // -1 at one edge of the bundle, 1 at the other.
                let o = (k as f32 / (b.threads - 1) as f32).mul_add(2.0, -1.0);
                let fade = 1.0 - o.abs().powf(1.6) * 0.75;
                let twist = k as f32 * 0.61 + phase;
                let mut line = Vec::with_capacity(points + 1);
                for &(u, x, y, spread) in &spine {
                    // Each thread wanders a little on its own, so the bundle
                    // braids rather than moving as one sheet.
                    let own = (u * b.waves * 2.3 * tau + self.t * b.speed * 1.9 * tau + twist).sin() * 4.0;
                    // Threads fade in from the screen's ends.
                    let edge = (u * 6.0).min((1.0 - u) * 6.0).clamp(0.0, 1.0);
                    let a = strength * fade * edge;
                    line.push(Ink { pos: [x, o.mul_add(spread, y) + own], color: [color[0], color[1], color[2], a] });
                }
                lines.push(line);
            }
            ds::threads_add(actors, lines.iter().map(Vec::as_slice), width, 1);
        }
    }
}
