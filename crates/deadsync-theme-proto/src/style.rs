//! The living style page: every token and primitive of the design system on
//! one screen, so the system can be judged and tuned as a whole.

use crate::design::{self as ds, Label, Rect};
use deadlib_present::actors::Actor;
use deadlib_present::space::screen_width;

#[derive(Default)]
pub struct State {
    t: f32,
    /// A dot thrown back and forth on a spring, to show the motion feel.
    spring: ds::Body,
}

const SAMPLE_ACCENTS: [ds::Rgb; 4] =
    [ds::ACCENT, [1.0, 0.45, 0.62], [0.36, 0.85, 0.66], [1.0, 0.74, 0.3]];

impl State {
    pub fn update(&mut self, dt: f32) {
        self.t += dt;
        let target = if (self.t * 0.5).fract() < 0.5 { 1.0 } else { 0.0 };
        self.spring.step(target, ds::LIVELY, dt);
    }

    pub fn push_actors(&self, actors: &mut Vec<Actor>) {
        let w = screen_width();
        let section = |actors: &mut Vec<Actor>, name: &str, x: f32, y: f32| {
            Label::new(name, ds::LABEL, ds::TEXT_FAINT).draw(actors, x, y, 10);
        };
        Label::new("Proto design system", ds::TITLE, ds::TEXT).bold().draw(actors, ds::MARGIN, 30.0, 10);

        // Type ramp.
        let x = ds::MARGIN;
        section(actors, "TYPE", x, 62.0);
        let mut y = 92.0;
        for (name, size) in [("Display", ds::DISPLAY), ("Title", ds::TITLE), ("Heading", ds::HEADING),
            ("Body", ds::BODY), ("Label", ds::LABEL)] {
            Label::new(&format!("{name} {size:.0}"), size, ds::TEXT).bold().draw(actors, x, y, 10);
            Label::new("Wavelength 97.31%", size.min(ds::TITLE), ds::TEXT_DIM)
                .fit(140.0).draw(actors, x + 250.0, y, 10);
            y += size.mul_add(0.9, 14.0);
        }

        // Colour.
        section(actors, "COLOUR", x, 290.0);
        let swatches: [(&str, [f32; 4]); 6] = [
            ("Surface", ds::SURFACE), ("Raised", ds::SURFACE_RAISED),
            ("Text", ds::with_alpha(ds::TEXT, 1.0)), ("Dim", ds::with_alpha(ds::TEXT_DIM, 1.0)),
            ("Faint", ds::with_alpha(ds::TEXT_FAINT, 1.0)), ("Accent", ds::with_alpha(ds::ACCENT, 1.0)),
        ];
        for (i, (name, c)) in swatches.into_iter().enumerate() {
            let sx = (i as f32).mul_add(70.0, x);
            ds::panel(actors, Rect::new(sx, 304.0, 60.0, 40.0), ds::RADIUS_SMALL, c, 5);
            Label::new(name, ds::LABEL, ds::TEXT_DIM).draw(actors, sx, 356.0, 10);
        }
        section(actors, "ACCENTS FROM ARTWORK", x, 384.0);
        for (i, accent) in SAMPLE_ACCENTS.into_iter().enumerate() {
            ds::chip(actors, (i as f32).mul_add(104.0, x), 408.0, 94.0, "Expert 14",
                ds::with_alpha(accent, 1.0), ds::ink_on(accent), 5);
        }

        // Components.
        let cx = w * 0.5 + 20.0;
        section(actors, "CARD, LIST ROWS, CHIPS", cx, 62.0);
        let card = Rect::new(cx, 78.0, w - cx - ds::MARGIN, 190.0);
        ds::card(actors, card, 1.0, 2);
        let rows = ["9guys1pack", "ITL Online 2026", "In The Golf - Beta Pines", "Short Snack Simfiles"];
        // The selection glides between rows to show list motion.
        let phase = (self.t * 0.6).fract() * rows.len() as f32;
        let target = phase.floor();
        let pos = target + ds::ease_out((phase - target) * 4.0) - 1.0;
        let row_y = |i: f32| i.mul_add(30.0, card.y + 34.0);
        ds::panel(actors, Rect::new(card.x + 6.0, row_y(pos.max(0.0)) - 13.0, card.w - 12.0, 26.0),
            ds::RADIUS_SMALL, ds::with_alpha(ds::ACCENT, 1.0), 4);
        for (i, name) in rows.into_iter().enumerate() {
            let on = (pos.round() as usize).min(rows.len() - 1) == i;
            let color = if on { ds::ink_on(ds::ACCENT) } else { ds::TEXT_DIM };
            Label::new(name, ds::BODY, color).draw(actors, card.x + 18.0, row_y(i as f32), 10);
        }
        ds::chip(actors, card.x + 14.0, card.y + card.h - 22.0, 70.0, "200 BPM", ds::SURFACE_RAISED, ds::TEXT, 5);
        ds::chip(actors, card.x + 92.0, card.y + card.h - 22.0, 60.0, "M760", ds::SURFACE_RAISED, ds::TEXT, 5);

        section(actors, "PROGRESS", cx, 290.0);
        let bar = Rect::new(cx, 306.0, card.w, 6.0);
        ds::panel(actors, bar, 3.0, ds::SURFACE_RAISED, 5);
        ds::panel(actors, Rect::new(bar.x, bar.y, bar.w * (self.t * 0.2).fract(), bar.h), 3.0,
            ds::with_alpha(ds::ACCENT, 1.0), 6);

        section(actors, "BUTTONS, STATS", cx, 436.0);
        let press = (1.0 - (self.t * 0.8).fract() * 6.0).clamp(0.0, 1.0);
        ds::button(actors, Rect::new(cx, 448.0, 96.0, 26.0), "Play", ds::ACCENT, true, press, 4);
        ds::button(actors, Rect::new(cx + 106.0, 448.0, 96.0, 26.0), "Options", ds::ACCENT, false, 0.0, 4);
        ds::stat(actors, cx + 230.0, 436.0, "EX SCORE", "97.31", ds::TEXT, 10);
        ds::stat(actors, cx + 310.0, 436.0, "FANTASTIC", "1196", [0.13, 0.8, 0.91], 10);

        section(actors, "MOTION: SNAP, GLIDE, DRIFT, SPRING", cx, 340.0);
        let bounce = Rect::new(self.spring.pos.mul_add(card.w - 14.0, cx), 408.0, 14.0, 14.0);
        ds::glow_rounded(actors, bounce, 7.0, ds::ACCENT, 8.0, 0.5, 4);
        ds::panel(actors, bounce, 7.0, ds::with_alpha(ds::ACCENT, 1.0), 5);
        let cycle = (self.t * 0.5).fract();
        for (i, rate) in [ds::SNAP, ds::GLIDE, ds::DRIFT].into_iter().enumerate() {
            let settled = 1.0 - (-rate * cycle * 2.0).exp();
            let dot = Rect::new(settled.mul_add(card.w - 14.0, cx), (i as f32).mul_add(18.0, 354.0), 14.0, 14.0);
            ds::panel(actors, dot, 7.0, ds::with_alpha(ds::TEXT, 1.0), 5);
        }
    }
}
