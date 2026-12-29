//! Results: the stage the host just finished, with its scores, judgment
//! counts, and where the score was saved or sent.

use crate::design::{self as ds, Align, Label, Rect};
use crate::{ProtoEffect, ProtoScreen, StageReport};
use deadlib_present::actors::Actor;
use deadlib_present::space::{screen_height, screen_width};
use deadsync_input::{InputEvent, VirtualAction};
use deadsync_theme::ThemeEffect;

const HEADER_H: f32 = 56.0;
const FOOTER_H: f32 = 34.0;
const COUNT_ROW_H: f32 = 34.0;
const UPLOAD_ROW_H: f32 = 20.0;
const JUDGMENT_NAMES: [&str; 7] =
    ["Fantastic", "Fantastic", "Excellent", "Great", "Decent", "Way Off", "Miss"];

#[derive(Default)]
pub struct State {
    report: StageReport,
    intro: ds::Body,
}

pub fn handle_input(ev: &InputEvent) -> ProtoEffect {
    use VirtualAction as A;
    if ev.pressed && matches!(ev.action, A::p1_back | A::p2_back | A::p1_start | A::p2_start) {
        return ThemeEffect::Navigate(ProtoScreen::Browse);
    }
    ThemeEffect::None
}

/// Shown for the moment between asking the host for gameplay and getting it.
pub fn push_starting(actors: &mut Vec<Actor>) {
    Label::new("Starting last played song", ds::HEADING, ds::TEXT_DIM)
        .align(Align::Center)
        .draw(actors, screen_width() * 0.5, screen_height() * 0.5, 10);
}

impl State {
    pub fn set_report(&mut self, report: StageReport) {
        self.report = report;
    }

    pub fn set_uploads(&mut self, uploads: Vec<(String, String)>) {
        self.report.uploads = uploads;
    }

    pub fn enter(&mut self) {
        self.intro = ds::Body::at(0.0);
    }

    pub fn update(&mut self, dt: f32) {
        self.intro.step(1.0, ds::SMOOTH, dt);
    }

    pub fn push_actors(&self, actors: &mut Vec<Actor>) {
        let report = &self.report;
        let w = screen_width();
        let h = screen_height();
        let a = self.intro.pos.clamp(0.0, 1.0);
        let rise = (1.0 - ds::ease_out(a)) * 14.0;

        Label::new("Results", ds::TITLE, ds::TEXT).bold().alpha(a).draw(actors, ds::MARGIN, 32.0, 10);
        let (outcome, fill) =
            if report.failed { ("Failed", ds::FAILED) } else { ("Cleared", ds::ACCENT) };
        let chip_w = 84.0;
        ds::chip(
            actors,
            w - ds::MARGIN - chip_w,
            32.0,
            chip_w,
            outcome,
            ds::with_alpha(fill, a),
            ds::ink_on(fill),
            10,
        );

        let top = HEADER_H + rise;
        let body_h = h - HEADER_H - FOOTER_H - ds::GAP;
        let body_w = w - ds::MARGIN * 2.0 - ds::GAP;
        let score = Rect::new(ds::MARGIN, top, body_w * 0.56, body_h);
        let counts = Rect::new(score.x + score.w + ds::GAP, top, body_w - score.w, body_h);
        ds::card(actors, score, a, 2);
        ds::card(actors, counts, a, 2);
        self.push_score(actors, score.inset(ds::PAD));
        self.push_counts(actors, counts.inset(ds::PAD));
    }

    fn push_score(&self, actors: &mut Vec<Actor>, area: Rect) {
        let report = &self.report;
        let a = self.intro.pos.clamp(0.0, 1.0);
        let mut y = area.y + 12.0;
        Label::new(&report.title, ds::HEADING, ds::TEXT).bold().alpha(a).fit(area.w)
            .draw(actors, area.x, y, 10);
        y += 22.0;
        Label::new(&report.artist, ds::BODY, ds::TEXT_DIM).alpha(a).fit(area.w)
            .draw(actors, area.x, y, 10);
        y += 28.0;
        let chart = format!("{}  {}", ds::difficulty_name(&report.difficulty), report.meter);
        ds::chip(actors, area.x, y, 110.0, &chart, ds::SURFACE_RAISED, ds::TEXT, 6);

        y += 36.0;
        Label::new("EX SCORE", ds::LABEL, ds::TEXT_DIM).alpha(a).draw(actors, area.x, y, 10);
        y += 36.0;
        Label::new(&format!("{:.2}%", report.ex_percent), ds::DISPLAY, ds::JUDGMENTS[0])
            .bold()
            .alpha(a)
            .draw(actors, area.x, y, 10);
        y += 44.0;
        Label::new("ITG SCORE", ds::LABEL, ds::TEXT_DIM).alpha(a).draw(actors, area.x, y, 10);
        y += 24.0;
        Label::new(&format!("{:.2}%", report.score_percent), ds::TITLE, ds::TEXT)
            .bold()
            .alpha(a)
            .draw(actors, area.x, y, 10);

        // Save and upload status sits at the foot of the card.
        let mut y = area.y + area.h - UPLOAD_ROW_H * report.uploads.len() as f32 + 6.0;
        for (service, status) in &report.uploads {
            Label::new(service, ds::LABEL, ds::TEXT_DIM).alpha(a).draw(actors, area.x, y, 10);
            Label::new(status, ds::LABEL, ds::TEXT).alpha(a).align(Align::Right).fit(area.w - 96.0)
                .draw(actors, area.x + area.w, y, 10);
            y += UPLOAD_ROW_H;
        }
    }

    fn push_counts(&self, actors: &mut Vec<Actor>, area: Rect) {
        let a = self.intro.pos.clamp(0.0, 1.0);
        let mut y = area.y + COUNT_ROW_H * 0.5;
        for ((name, color), count) in JUDGMENT_NAMES.into_iter().zip(ds::JUDGMENTS).zip(self.report.counts) {
            Label::new(name, ds::HEADING, color).bold().alpha(a).draw(actors, area.x, y, 10);
            Label::new(&count.to_string(), ds::HEADING, ds::TEXT).bold().alpha(a).align(Align::Right)
                .draw(actors, area.x + area.w, y, 10);
            y += COUNT_ROW_H;
        }
    }
}
