use crate::design::{self as ds, ACCENT, Align, Label, Rect, TEXT_DIM as DIM};
use crate::{ProtoEffect, ProtoScreen, approach};
use deadlib_present::actors::Actor;
use deadlib_present::space::{screen_center_x, screen_center_y, screen_height};
use deadsync_input::{InputEvent, VirtualAction};
use deadsync_theme::ThemeEffect;

const PANEL: f32 = 84.0;
const GAP: f32 = 8.0;
// Left, Down, Up, Right as offsets from the pad centre, in panel steps.
const LAYOUT: [(f32, f32); 4] = [(-1.0, 0.0), (0.0, 1.0), (0.0, -1.0), (1.0, 0.0)];

#[derive(Default)]
pub struct State {
    held: [[bool; 4]; 2],
    glow: [[f32; 4]; 2],
    presses: u32,
}

const fn panel(action: VirtualAction) -> Option<(usize, usize)> {
    use VirtualAction as A;
    Some(match action {
        A::p1_left => (0, 0),
        A::p1_down => (0, 1),
        A::p1_up => (0, 2),
        A::p1_right => (0, 3),
        A::p2_left => (1, 0),
        A::p2_down => (1, 1),
        A::p2_up => (1, 2),
        A::p2_right => (1, 3),
        _ => return None,
    })
}

impl State {
    pub fn update(&mut self, dt: f32) {
        for (held, glow) in self.held.iter().zip(&mut self.glow) {
            for (held, glow) in held.iter().zip(glow) {
                *glow = if *held { 1.0 } else { approach(*glow, 0.0, 9.0, dt) };
            }
        }
    }

    pub fn handle_input(&mut self, ev: &InputEvent) -> ProtoEffect {
        if let Some((side, ix)) = panel(ev.action) {
            self.held[side][ix] = ev.pressed;
            if ev.pressed {
                self.presses += 1;
            }
            return ThemeEffect::None;
        }
        use VirtualAction as A;
        if ev.pressed && matches!(ev.action, A::p1_back | A::p2_back | A::p1_start | A::p2_start) {
            return ThemeEffect::Navigate(ProtoScreen::Title);
        }
        ThemeEffect::None
    }

    pub fn push_actors(&self, actors: &mut Vec<Actor>) {
        let cx = screen_center_x();
        let cy = screen_center_y() + 10.0;
        Label::new("PAD TEST", 35.6, ds::TEXT).bold().align(Align::Center).draw(actors, cx, 48.0, 10);
        for (side, label) in ["P1", "P2"].into_iter().enumerate() {
            let pad_x = (side as f32).mul_add(2.0, -1.0).mul_add(190.0, cx);
            for (ix, (dx, dy)) in LAYOUT.into_iter().enumerate() {
                let glow = self.glow[side][ix];
                let lit = |base: f32, accent: f32| (accent - base).mul_add(glow, base);
                let (x, y) = (dx.mul_add(PANEL + GAP, pad_x), dy.mul_add(PANEL + GAP, cy));
                let panel = Rect::new(x - PANEL * 0.5, y - PANEL * 0.5, PANEL, PANEL);
                ds::glow_rounded(actors, panel, ds::RADIUS, ACCENT, 14.0, 0.5 * glow, 4);
                ds::panel(actors, panel, ds::RADIUS, [lit(0.1, ACCENT[0]), lit(0.12, ACCENT[1]), lit(0.2, ACCENT[2]), 1.0], 5);
            }
            Label::new(label, 23.8, DIM).bold().align(Align::Center).draw(actors, pad_x, cy, 10);
        }
        Label::new(&format!("{} presses", self.presses), 15.0, DIM).alpha(0.9).align(Align::Center)
            .draw(actors, cx, screen_height() - 28.0, 10);
    }
}
