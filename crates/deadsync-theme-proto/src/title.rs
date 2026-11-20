use crate::design::{self as ds, ACCENT, Label, Rect, TEXT_DIM as DIM};
use crate::{ProtoEffect, ProtoScreen, act};
use deadlib_present::actors::Actor;
use deadlib_present::space::{screen_height, screen_width};
use deadsync_input::{InputEvent, VirtualAction};
use deadsync_theme::ThemeEffect;

const ENTRIES: [&str; 5] = ["PLAY", "DESIGN SYSTEM", "PAD TEST", "ABOUT", "EXIT"];
const LEFT: f32 = 72.0;
const MENU_TOP: f32 = 236.0;
const ROW_H: f32 = 38.0;
const ABOUT: &str = "Proto is a second theme running on the DeadSync engine. It has its own \
screens, layout and flow, and shares only the renderer, fonts and input stack with Simply Love.";

pub struct State {
    selected: usize,
    elapsed: f32,
    about_open: bool,
    hover: Option<usize>,
    /// The screen arriving, the highlight's row, and the about panel.
    intro: ds::Body,
    cursor: ds::Body,
    about: ds::Body,
}

impl Default for State {
    fn default() -> Self {
        Self {
            selected: 0,
            elapsed: 0.0,
            about_open: false,
            hover: None,
            intro: ds::Body::at(0.0),
            cursor: ds::Body::at(0.0),
            about: ds::Body::at(0.0),
        }
    }
}

impl State {
    pub fn enter(&mut self) {
        self.intro = ds::Body::at(0.0);
        self.about_open = false;
        self.about = ds::Body::at(0.0);
    }

    pub fn update(&mut self, dt: f32) {
        self.elapsed += dt;
        self.intro.step(1.0, ds::SMOOTH, dt);
        self.cursor.step(self.selected as f32, ds::TIGHT, dt);
        self.about.step(if self.about_open { 1.0 } else { 0.0 }, ds::LIVELY, dt);
    }

    /// Hover moves the selection; a click confirms the entry under the cursor.
    pub fn pointer(&mut self, event: crate::Pointer) -> ProtoEffect {
        match event {
            crate::Pointer::Move { x, y } => {
                let row = ((y - MENU_TOP) / ROW_H).round();
                self.hover = (x < LEFT + 300.0 && row >= 0.0 && (row as usize) < ENTRIES.len())
                    .then_some(row as usize);
                if let Some(row) = self.hover {
                    self.selected = row;
                }
                ThemeEffect::None
            }
            crate::Pointer::Press if self.hover.is_some() => self.confirm(),
            _ => ThemeEffect::None,
        }
    }

    fn confirm(&mut self) -> ProtoEffect {
        match self.selected {
            0 => ThemeEffect::Navigate(ProtoScreen::Browse),
            1 => ThemeEffect::Navigate(ProtoScreen::Style),
            2 => ThemeEffect::Navigate(ProtoScreen::PadTest),
            3 => {
            self.about_open = !self.about_open;
            ThemeEffect::None
            }
            _ => ThemeEffect::Exit,
        }
    }

    pub fn handle_input(&mut self, ev: &InputEvent) -> ProtoEffect {
        if !ev.pressed {
            return ThemeEffect::None;
        }
        use VirtualAction as A;
        match ev.action {
            A::p1_up | A::p1_menu_up | A::p2_up | A::p2_menu_up => {
                self.selected = (self.selected + ENTRIES.len() - 1) % ENTRIES.len();
                self.about_open = false;
            }
            A::p1_down | A::p1_menu_down | A::p2_down | A::p2_menu_down => {
                self.selected = (self.selected + 1) % ENTRIES.len();
                self.about_open = false;
            }
            A::p1_start | A::p2_start => return self.confirm(),
            A::p1_back | A::p2_back => {
                if self.about_open {
                    self.about_open = false;
                } else {
                    return ThemeEffect::Exit;
                }
            }
            _ => {}
        }
        ThemeEffect::None
    }

    pub fn push_actors(&self, actors: &mut Vec<Actor>) {
        let w = screen_width();
        let h = screen_height();
        let a = self.intro.pos.clamp(0.0, 1.0);
        let slide = (1.0 - a) * -40.0;

        // Slow diagonal bands give the flat backdrop some life.
        for i in 0..6 {
            let phase = (self.elapsed * 0.05 + i as f32 / 6.0).fract();
            let band = [0.3, 0.4, 0.9, 0.035 * a];
            ds::quad_rotated(actors, phase * (w + 400.0) - 200.0, h * 0.5, 90.0, h * 1.6, 24.0, band, 1);
        }

        // Accent rail and title block.
        ds::panel(actors, Rect::new(LEFT - 24.0, -2.0, 4.0, h * a + 2.0), 2.0, ds::with_alpha(ACCENT, 1.0), 5);
        Label::new("PROTO", 63.4, ds::TEXT).bold().alpha(a).draw(actors, LEFT + slide, 120.0, 10);
        Label::new("a second theme on the deadsync engine", 18.5, DIM).alpha(a).draw(actors, LEFT + slide, 168.0, 10);

        // Menu: a sliding highlight under left-aligned entries.
        let cursor_y = self.cursor.pos.mul_add(ROW_H, MENU_TOP);
        let highlight = Rect::new(LEFT - 20.0, cursor_y - (ROW_H - 8.0) * 0.5, 300.0, ROW_H - 8.0);
        ds::glow_rounded(actors, highlight, ds::RADIUS_SMALL, ACCENT, 10.0, 0.3 * a, 7);
        ds::panel(actors, highlight, ds::RADIUS_SMALL, ds::with_alpha(ACCENT, 0.9 * a), 8);
        for (i, label) in ENTRIES.iter().copied().enumerate() {
            let y = (i as f32).mul_add(ROW_H, MENU_TOP);
            let near = (1.0 - (self.cursor.pos - i as f32).abs()).clamp(0.0, 1.0);
            let ink = ds::mix(DIM, ds::TEXT, near);
            Label::new(label, 27.7, ink).bold().alpha(a).draw(actors, LEFT + slide, y, 10);
        }

        let about = self.about.pos.clamp(0.0, 1.0);
        if about > 0.01 {
            let panel_x = w * 0.5 + 20.0;
            let panel_w = w - panel_x - 48.0;
            let panel = Rect::new(panel_x, MENU_TOP - 30.0 + (1.0 - about) * 12.0, panel_w, 170.0);
            ds::shadow_rounded(actors, panel, ds::RADIUS, 18.0, 6.0, 0.4 * about, 7);
            ds::panel(actors, panel, ds::RADIUS, [0.09, 0.11, 0.18, about], 8);
            // Wrapped text has no `Label`; draw from the sheet `Label` would
            // pick for this size, on a device pixel.
            let size = 16.7;
            let zoom = size / 44.0;
            let font = ds::font_for_size(ds::FONT_TEXT, size);
            let (x, y) = ds::snap(panel.x + 16.0, panel.y + 14.0);
            actors.push(act!(text:
                font(font):
                settext(ABOUT):
                align(0.0, 0.0):
                horizalign(left):
                xy(x, y):
                zoom(zoom):
                wrapwidthpixels((panel_w - 32.0) / zoom):
                diffuse(0.85, 0.88, 0.95, about):
                z(10)
            ));
        }
    }
}
