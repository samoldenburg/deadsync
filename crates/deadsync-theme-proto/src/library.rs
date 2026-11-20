//! Song library: packs on the left, the chosen pack's songs beside them, and
//! the selected song's artwork and charts on the right.

use crate::design::{self as ds, Align, Label, Rect};
use crate::{ProtoEffect, ProtoRuntimeRequest, ProtoScreen, act};
use deadlib_present::actors::Actor;
use deadlib_present::space::{screen_height, screen_width};
use deadsync_chart::{ChartData, SongData, SongPack};
use deadsync_input::{InputEvent, VirtualAction};
use deadsync_theme::{AudioCut, ThemeEffect};
use std::sync::Arc;

const ROW_H: f32 = 30.0;
const ROWS_EACH_SIDE: i32 = 6;
const HEADER_H: f32 = 56.0;
const FOOTER_H: f32 = 34.0;
const PACK_W: f32 = 210.0;
const DETAIL_W: f32 = 300.0;
const BANNER_RATIO: f32 = 418.0 / 164.0;
/// Wait for the cursor to rest before loading artwork and starting a preview.
const SETTLE_SECONDS: f32 = 0.18;
const CHART_TYPE: &str = "dance-single";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Packs,
    Songs,
}

pub struct State {
    scanning: bool,
    loaded: bool,
    progress: (usize, usize),
    progress_label: String,
    packs: Vec<SongPack>,
    focus: Focus,
    pack_ix: usize,
    song_ix: usize,
    chart_ix: usize,
    pack_scroll: ds::Spring,
    song_scroll: ds::Spring,
    /// Seconds on this screen; drives ambient motion.
    t: f32,
    /// Position in the previewed music, for the beat pulse.
    preview: Option<f32>,
    /// Pointer position in canvas pixels, once the mouse has moved.
    cursor: Option<(f32, f32)>,
    /// 1 on each beat of the preview, decaying to 0 before the next.
    pulse: f32,
    /// Jumps on every cursor move and decays; drives the selection's pop.
    nudge: f32,
    settle: Option<f32>,
    banner: Option<Arc<str>>,
    art_alpha: f32,
    /// Blurred backdrops: the current one fades in over the previous one.
    backdrop: Option<Arc<str>>,
    backdrop_prev: Option<Arc<str>>,
    backdrop_alpha: f32,
    accent: ds::Rgb,
    accent_target: ds::Rgb,
    intro: f32,
    player: Arc<str>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            scanning: false,
            loaded: false,
            progress: (0, 0),
            progress_label: String::new(),
            packs: Vec::new(),
            focus: Focus::Packs,
            pack_ix: 0,
            song_ix: 0,
            chart_ix: usize::MAX,
            pack_scroll: ds::Spring::default(),
            song_scroll: ds::Spring::default(),
            t: 0.0,
            preview: None,
            cursor: None,
            pulse: 0.0,
            nudge: 0.0,
            settle: None,
            banner: None,
            art_alpha: 0.0,
            backdrop: None,
            backdrop_prev: None,
            backdrop_alpha: 0.0,
            accent: ds::ACCENT,
            accent_target: ds::ACCENT,
            intro: 0.0,
            player: Arc::from(""),
        }
    }
}

fn single_charts(song: &SongData) -> impl Iterator<Item = &ChartData> {
    song.charts.iter().filter(|c| c.chart_type == CHART_TYPE)
}

impl State {
    pub fn enter(&mut self) -> ProtoEffect {
        self.player = deadsync_profile::compat::get().display_name.into();
        self.intro = 0.0;
        if self.loaded {
            self.settle = Some(0.0);
            ThemeEffect::None
        } else if self.scanning {
            ThemeEffect::None
        } else {
            self.scanning = true;
            ThemeEffect::Runtime(ProtoRuntimeRequest::ScanLibrary)
        }
    }

    pub fn scan_progress(&mut self, done: usize, total: usize, label: String) {
        self.progress = (done, total);
        self.progress_label = label;
    }

    pub fn library_ready(&mut self) {
        self.packs = deadsync_simfile::runtime_cache::get_song_cache()
            .iter()
            .filter(|pack| pack.songs.iter().any(|s| single_charts(s).next().is_some()))
            .cloned()
            .collect();
        self.scanning = false;
        self.loaded = true;
        self.settle = Some(0.0);
    }

    pub fn media_ready(&mut self, banner: Option<Arc<str>>) {
        self.banner = banner;
        self.art_alpha = 0.0;
    }

    pub fn backdrop_ready(&mut self, key: Option<Arc<str>>, accent: Option<ds::Rgb>) {
        self.backdrop_prev = self.backdrop.take();
        self.backdrop = key;
        self.backdrop_alpha = 0.0;
        self.accent_target = accent.unwrap_or(ds::ACCENT);
    }

    fn pack(&self) -> Option<&SongPack> {
        self.packs.get(self.pack_ix)
    }

    fn song(&self) -> Option<&Arc<SongData>> {
        self.pack()?.songs.get(self.song_ix)
    }

    /// The chart the cursor is on; defaults to the hardest single chart.
    fn chart_index(&self, song: &SongData) -> usize {
        let count = single_charts(song).count();
        self.chart_ix.min(count.saturating_sub(1))
    }

    fn selection_effect(&self) -> ProtoEffect {
        let song = match self.focus {
            Focus::Songs => self.song(),
            Focus::Packs => None,
        };
        let Some(song) = song else {
            return ThemeEffect::batch(vec![
                ThemeEffect::Runtime(ProtoRuntimeRequest::StopMusic),
                ThemeEffect::Runtime(ProtoRuntimeRequest::ShowMedia {
                    banner: self.pack().and_then(|p| p.banner_path.clone()),
                    background: self.pack().and_then(|p| p.banner_path.clone()),
                }),
            ]);
        };
        let media = ThemeEffect::Runtime(ProtoRuntimeRequest::ShowMedia {
            banner: song.banner_path.clone(),
            background: song.background_path.clone().or_else(|| song.banner_path.clone()),
        });
        let music = song.music_path.clone().map_or(
            ThemeEffect::Runtime(ProtoRuntimeRequest::StopMusic),
            |path| {
                ThemeEffect::Runtime(ProtoRuntimeRequest::PlayMusic {
                    path,
                    cut: AudioCut {
                        start_sec: f64::from(song.sample_start.unwrap_or(0.0)),
                        length_sec: f64::from(song.sample_length.unwrap_or(12.0)),
                        fade_in_sec: 0.25,
                        fade_out_sec: 1.0,
                    },
                })
            },
        );
        ThemeEffect::batch(vec![media, music])
    }

    /// Advance the preview clock and return how hard the UI should pulse.
    /// Assumes a constant tempo, which is enough for an ambient effect.
    fn beat_pulse(&mut self, dt: f32) -> f32 {
        let (Some(time), Focus::Songs) = (self.preview, self.focus) else {
            return ds::approach(self.pulse, 0.0, ds::GLIDE, dt);
        };
        let time = time + dt;
        self.preview = Some(time);
        let Some(song) = self.song() else {
            return 0.0;
        };
        let length = song.sample_length.unwrap_or(12.0).max(1.0);
        let music_time = song.sample_start.unwrap_or(0.0) + time.rem_euclid(length);
        let beat = (music_time + song.offset) * (song.max_bpm as f32 / 60.0);
        (-beat.rem_euclid(1.0) * 5.0).exp()
    }

    pub fn update(&mut self, dt: f32) -> ProtoEffect {
        self.t += dt;
        self.pack_scroll.update(self.pack_ix as f32, 3.2, 0.0, dt);
        self.song_scroll.update(self.song_ix as f32, 3.2, 0.0, dt);
        self.nudge = ds::approach(self.nudge, 0.0, ds::GLIDE, dt);
        self.pulse = self.beat_pulse(dt);
        self.art_alpha = ds::approach(self.art_alpha, 1.0, ds::GLIDE, dt);
        self.backdrop_alpha = ds::approach(self.backdrop_alpha, 1.0, ds::DRIFT, dt);
        self.accent = ds::approach_rgb(self.accent, self.accent_target, ds::DRIFT, dt);
        self.intro = ds::approach(self.intro, 1.0, ds::GLIDE, dt);
        if let Some(left) = self.settle.as_mut() {
            *left -= dt;
            if *left <= 0.0 {
                self.settle = None;
                self.preview = (self.focus == Focus::Songs).then_some(0.0);
                return self.selection_effect();
            }
        }
        ThemeEffect::None
    }

    fn step(ix: &mut usize, len: usize, forward: bool) {
        if len == 0 {
            return;
        }
        *ix = if forward { (*ix + 1) % len } else { (*ix + len - 1) % len };
    }

    pub fn handle_input(&mut self, ev: &InputEvent) -> ProtoEffect {
        use VirtualAction as A;
        if !ev.pressed {
            return ThemeEffect::None;
        }
        let back = matches!(ev.action, A::p1_back | A::p2_back);
        if !self.loaded {
            return if back {
                ThemeEffect::Navigate(ProtoScreen::Title)
            } else {
                ThemeEffect::None
            };
        }
        let up = matches!(ev.action, A::p1_up | A::p1_menu_up | A::p2_up | A::p2_menu_up);
        let down = matches!(ev.action, A::p1_down | A::p1_menu_down | A::p2_down | A::p2_menu_down);
        let left = matches!(ev.action, A::p1_left | A::p1_menu_left | A::p2_left | A::p2_menu_left);
        let right =
            matches!(ev.action, A::p1_right | A::p1_menu_right | A::p2_right | A::p2_menu_right);
        let start = matches!(ev.action, A::p1_start | A::p2_start);
        self.navigate(up, down, left, right, start, back)
    }

    /// One navigation step, shared by buttons and the pointer.
    #[allow(clippy::fn_params_excessive_bools)]
    fn navigate(&mut self, up: bool, down: bool, left: bool, right: bool, start: bool, back: bool) -> ProtoEffect {
        match self.focus {
            Focus::Packs => {
                if up || down {
                    Self::step(&mut self.pack_ix, self.packs.len(), down);
                    self.song_ix = 0;
                    self.song_scroll = ds::Spring::default();
                    self.settle = Some(SETTLE_SECONDS);
                    self.nudge = 1.0;
                } else if start || right {
                    self.focus = Focus::Songs;
                    self.settle = Some(0.0);
                } else if back || left {
                    return ThemeEffect::batch(vec![
                        ThemeEffect::Runtime(ProtoRuntimeRequest::StopMusic),
                        ThemeEffect::Runtime(ProtoRuntimeRequest::ShowMedia {
                            banner: None,
                            background: None,
                        }),
                        ThemeEffect::Navigate(ProtoScreen::Title),
                    ]);
                }
            }
            Focus::Songs => {
                let songs = self.pack().map_or(0, |p| p.songs.len());
                if up || down {
                    Self::step(&mut self.song_ix, songs, down);
                    self.settle = Some(SETTLE_SECONDS);
                    self.nudge = 1.0;
                } else if left || right {
                    if let Some(song) = self.song() {
                        let count = single_charts(song).count();
                        let ix = self.chart_index(song);
                        self.chart_ix = if right {
                            (ix + 1).min(count.saturating_sub(1))
                        } else {
                            ix.saturating_sub(1)
                        };
                    }
                } else if start {
                    let request = self.song().and_then(|song| {
                        let chart = single_charts(song).nth(self.chart_index(song))?;
                        Some(ProtoRuntimeRequest::StartGameplay {
                            simfile: song.simfile_path.clone(),
                            chart_hash: chart.short_hash.clone(),
                        })
                    });
                    if let Some(request) = request {
                        // A pending settle would restart the preview under gameplay.
                        self.settle = None;
                        return ThemeEffect::batch(vec![
                            ThemeEffect::Runtime(ProtoRuntimeRequest::StopMusic),
                            ThemeEffect::Runtime(request),
                        ]);
                    }
                } else if back {
                    self.focus = Focus::Packs;
                    self.settle = Some(0.0);
                }
            }
        }
        ThemeEffect::None
    }

    /// The pack list, song list and detail areas for a `w` by `h` canvas.
    fn layout(w: f32, h: f32, top: f32) -> (Rect, Rect, Rect) {
        let body_h = h - HEADER_H - FOOTER_H - ds::GAP;
        let packs = Rect::new(ds::MARGIN, top, PACK_W, body_h);
        let detail = Rect::new(w - ds::MARGIN - DETAIL_W, top, DETAIL_W, body_h);
        let songs_x = packs.x + packs.w + ds::GAP;
        let songs = Rect::new(songs_x, top, detail.x - ds::GAP - songs_x, body_h);
        (packs, songs, detail)
    }

    /// The row of `area` under canvas point (`x`, `y`), given its scroll.
    fn row_at(area: Rect, x: f32, y: f32, scroll: f32, len: usize) -> Option<usize> {
        if x < area.x || x > area.x + area.w || y < area.y || y > area.y + area.h {
            return None;
        }
        let row = ((y - (area.y + area.h * 0.5)) / (ROW_H + 4.0) + scroll).round();
        (row >= 0.0 && (row as usize) < len).then_some(row as usize)
    }

    fn hovered(&self) -> (Option<usize>, Option<usize>) {
        let Some((x, y)) = self.cursor else {
            return (None, None);
        };
        let (packs, songs, _) = Self::layout(screen_width(), screen_height(), HEADER_H);
        let song_count = self.pack().map_or(0, |p| p.songs.len());
        (
            Self::row_at(packs, x, y, self.pack_scroll.value, self.packs.len()),
            Self::row_at(songs, x, y, self.song_scroll.value, song_count),
        )
    }

    /// Hover highlights rows, a click selects (or confirms the selection),
    /// and the wheel steps whichever list is under the cursor.
    pub fn pointer(&mut self, event: crate::Pointer) -> ProtoEffect {
        use crate::Pointer;
        if let Pointer::Move { x, y } = event {
            self.cursor = Some((x, y));
            return ThemeEffect::None;
        }
        if !self.loaded {
            return ThemeEffect::None;
        }
        let (pack, song) = self.hovered();
        let step = |this: &mut Self, down: bool| this.navigate(!down, down, false, false, false, false);
        let confirm = |this: &mut Self| this.navigate(false, false, false, false, true, false);
        let leave = |this: &mut Self| this.navigate(false, false, false, false, false, true);
        match event {
            Pointer::Press => {
                if let Some(i) = pack {
                    let was_selected = i == self.pack_ix;
                    let left = if self.focus == Focus::Songs { leave(self) } else { ThemeEffect::None };
                    if was_selected {
                        return ThemeEffect::batch(vec![left, confirm(self)]);
                    }
                    self.pack_ix = i;
                    self.song_ix = 0;
                    self.song_scroll = ds::Spring::default();
                    self.settle = Some(SETTLE_SECONDS);
                    self.nudge = 1.0;
                    return left;
                }
                if let Some(i) = song {
                    if self.focus == Focus::Packs {
                        self.focus = Focus::Songs;
                    } else if i == self.song_ix {
                        return confirm(self);
                    }
                    self.song_ix = i;
                    self.settle = Some(SETTLE_SECONDS);
                    self.nudge = 1.0;
                }
                ThemeEffect::None
            }
            Pointer::Scroll(lines) if lines != 0.0 => {
                let down = lines < 0.0;
                match (pack, song, self.focus) {
                    (Some(_), _, Focus::Songs) => {
                        let left = leave(self);
                        ThemeEffect::batch(vec![left, step(self, down)])
                    }
                    (_, Some(_), Focus::Packs) => {
                        self.focus = Focus::Songs;
                        step(self, down)
                    }
                    (None, None, _) => ThemeEffect::None,
                    _ => step(self, down),
                }
            }
            _ => ThemeEffect::None,
        }
    }

    fn push_backdrop(&self, actors: &mut Vec<Actor>, w: f32, h: f32) {
        // Oversized so slow drift and list parallax never expose an edge.
        let grow = 1.1 + self.pulse * 0.006;
        let (bw, bh) = (w * grow, h * grow);
        let drift_x = (self.t * 0.11).sin() * 9.0 - (self.song_scroll.value * 2.0).clamp(-14.0, 14.0);
        let drift_y = (self.t * 0.08).cos() * 6.0 - (self.pack_scroll.value * 2.0).clamp(-10.0, 10.0);
        for (key, alpha) in [(&self.backdrop_prev, 1.0), (&self.backdrop, self.backdrop_alpha)] {
            if let Some(key) = key {
                actors.push(act!(sprite(key):
                    align(0.5, 0.5): xy(w * 0.5 + drift_x, h * 0.5 + drift_y): zoomto(bw, bh):
                    diffuse(1.0, 1.0, 1.0, alpha): z(0)
                ));
            }
        }
        // An even dim keeps text readable; the art stays the scene.
        ds::quad(actors, Rect::new(0.0, 0.0, w, h), ds::with_alpha(ds::BG, 0.5), 1);
        ds::triangles(actors, w, h, self.t, [0.0; 2], self.accent, self.pulse, 1);
    }

    pub fn push_actors(&self, actors: &mut Vec<Actor>) {
        let w = screen_width();
        let h = screen_height();
        self.push_backdrop(actors, w, h);
        let rise = (1.0 - ds::ease_out(self.intro)) * 14.0;
        let a = self.intro;

        Label::new("Library", ds::TITLE, ds::TEXT).bold().alpha(a).draw(actors, ds::MARGIN, 32.0, 10);
        let name_w = 110.0;
        ds::chip(
            actors,
            w - ds::MARGIN - name_w,
            32.0,
            name_w,
            &self.player,
            ds::with_alpha(self.accent, a),
            ds::ink_on(self.accent),
            10,
        );

        if !self.loaded {
            let (done, total) = self.progress;
            let frac = if total == 0 { 0.0 } else { done as f32 / total as f32 };
            let bar = Rect::new(ds::MARGIN, h * 0.5, w - ds::MARGIN * 2.0, 6.0);
            ds::panel(actors, bar, 3.0, ds::SURFACE_RAISED, 5);
            ds::panel(actors, Rect::new(bar.x, bar.y, bar.w * frac, bar.h), 3.0, ds::with_alpha(self.accent, 1.0), 6);
            Label::new(&format!("Scanning songs  {done} / {total}"), ds::HEADING, ds::TEXT)
                .draw(actors, ds::MARGIN, bar.y - 22.0, 10);
            Label::new(&self.progress_label, ds::LABEL, ds::TEXT_DIM)
                .fit(bar.w)
                .draw(actors, ds::MARGIN, bar.y + 24.0, 10);
            return;
        }

        let top = HEADER_H + rise;
        let (packs, songs, detail) = Self::layout(w, h, top);
        let (pack_hover, song_hover) = self.hovered();

        ds::card(actors, detail, a, 2);
        self.push_list(actors, packs, self.pack_ix, self.pack_scroll.value, self.packs.len(),
            self.focus == Focus::Packs, pack_hover, |i| self.packs[i].name.as_str());
        if let Some(pack) = self.pack() {
            self.push_list(actors, songs, self.song_ix, self.song_scroll.value, pack.songs.len(),
                self.focus == Focus::Songs, song_hover, |i| pack.songs[i].title.as_str());
        }
        self.push_detail(actors, detail);
    }

    #[allow(clippy::too_many_arguments)]
    fn push_list<'a>(
        &self,
        actors: &mut Vec<Actor>,
        area: Rect,
        selected: usize,
        scroll: f32,
        len: usize,
        focused: bool,
        hovered: Option<usize>,
        label: impl Fn(usize) -> &'a str,
    ) {
        if len == 0 {
            return;
        }
        let mid = area.y + area.h * 0.5;
        let reach = ROW_H * (ROWS_EACH_SIDE as f32 + 0.5);
        for off in -ROWS_EACH_SIDE..=ROWS_EACH_SIDE {
            let Some(i) = selected.checked_add_signed(off as isize).filter(|i| *i < len) else {
                continue;
            };
            // Distance from the selection in rows; the spring lets it overshoot.
            let d = i as f32 - scroll;
            let y = d.mul_add(ROW_H + 4.0, mid);
            if y < area.y || y > area.y + area.h {
                continue;
            }
            let near = (1.0 - d.abs()).clamp(0.0, 1.0);
            let enter = ds::stagger(self.intro, off.unsigned_abs() as usize, 0.07);
            let fade = (1.0 - (d.abs() * ROW_H / reach).powi(2)).clamp(0.0, 1.0) * enter;
            // Rows curve away from the selection and the selected row grows.
            let indent = d * d * 2.4 + (1.0 - enter) * 40.0;
            let grow = near * (3.0 + self.nudge * 3.0);
            let row = Rect::new(area.x + indent - grow, y - ROW_H * 0.5 - grow * 0.4, area.w - indent + grow * 2.0, ROW_H + grow * 0.8);
            let on = i == selected;
            if on && focused {
                let beat = self.pulse.mul_add(0.3, 0.25) + self.nudge * 0.25;
                ds::glow_rounded(actors, row, ds::RADIUS_SMALL, self.accent, 12.0, beat * fade, 3);
                ds::panel(actors, row, ds::RADIUS_SMALL, ds::with_alpha(self.accent, fade), 4);
            } else {
                let lit = on || hovered == Some(i);
                let mut fill = if lit { ds::SURFACE_RAISED } else { ds::SURFACE };
                fill[3] *= fade;
                ds::panel(actors, row, ds::RADIUS_SMALL, fill, 4);
            }
            let color = match (on, focused) {
                (true, true) => ds::ink_on(self.accent),
                (true, false) => ds::TEXT,
                _ => ds::TEXT_DIM,
            };
            let size = near.mul_add(1.5, ds::BODY);
            let mut text = Label::new(label(i), size, color).alpha(fade).fit(row.w - 28.0);
            if on {
                text = text.bold();
            }
            text.draw(actors, row.x + 14.0, y, 10);
        }
    }

    fn push_detail(&self, actors: &mut Vec<Actor>, area: Rect) {
        let a = self.intro;
        let inner = area.inset(ds::PAD);
        let banner = Rect::new(inner.x, inner.y, inner.w, inner.w / BANNER_RATIO);
        let mut placeholder = ds::SURFACE_RAISED;
        placeholder[3] *= a;
        ds::panel(actors, banner, ds::RADIUS_SMALL, placeholder, 4);
        if let Some(key) = &self.banner {
            ds::image(actors, key, banner, ds::RADIUS_SMALL, [0.0, 0.0, 1.0, 1.0], self.art_alpha * a, 5);
        }
        let mut y = banner.y + banner.h + 24.0;
        let (Focus::Songs, Some(song)) = (self.focus, self.song()) else {
            if let Some(pack) = self.pack() {
                Label::new(&pack.name, ds::HEADING, ds::TEXT).bold().alpha(a).fit(inner.w)
                    .draw(actors, inner.x, y, 10);
                Label::new(&format!("{} songs", pack.songs.len()), ds::BODY, ds::TEXT_DIM).alpha(a)
                    .draw(actors, inner.x, y + 24.0, 10);
            }
            return;
        };
        Label::new(&song.title, ds::HEADING, ds::TEXT).bold().alpha(a).fit(inner.w)
            .draw(actors, inner.x, y, 10);
        y += 22.0;
        Label::new(&song.artist, ds::BODY, ds::TEXT_DIM).alpha(a).fit(inner.w)
            .draw(actors, inner.x, y, 10);
        y += 26.0;
        let bpm = if (song.max_bpm - song.min_bpm).abs() < 0.5 {
            format!("{:.0} BPM", song.max_bpm)
        } else {
            format!("{:.0} - {:.0} BPM", song.min_bpm, song.max_bpm)
        };
        ds::chip(actors, inner.x, y, 84.0, &bpm, ds::SURFACE_RAISED, ds::TEXT, 6);
        y += 30.0;
        let chosen = self.chart_index(song);
        for (i, chart) in single_charts(song).enumerate() {
            let on = i == chosen;
            if on {
                ds::panel(actors, Rect::new(inner.x - 6.0, y - 12.0, inner.w + 12.0, 24.0),
                    ds::RADIUS_SMALL, ds::with_alpha(self.accent, a), 4);
            }
            let color = if on { ds::ink_on(self.accent) } else { ds::TEXT_DIM };
            Label::new(&ds::difficulty_name(&chart.difficulty), ds::BODY, color).alpha(a).draw(actors, inner.x + 4.0, y, 10);
            Label::new(&chart.meter.to_string(), ds::BODY, color).bold().alpha(a).align(Align::Right)
                .draw(actors, inner.x + inner.w - 4.0, y, 10);
            y += 26.0;
        }
    }
}
