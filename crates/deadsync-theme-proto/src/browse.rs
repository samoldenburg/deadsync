//! Song browser: a collapsible carousel (series, then packs, then songs)
//! down the right and a stage for the selected chart on the left covering
//! what the chart does, the player's score and how they compare.

use crate::design::{self as ds, Align, Label, Rect};
use crate::{Pointer, ProtoEffect, ProtoRuntimeRequest, ProtoScreen, act};
use deadlib_present::actors::Actor;
use deadlib_present::space::{screen_height, screen_width};
use deadsync_chart::{ChartData, SongData, SongPack};
use deadsync_input::{InputEvent, VirtualAction};
use deadsync_profile::PlayerSide;
use crate::board;
use deadsync_score::{CachedPlayerLeaderboardData, Grade};
use deadsync_theme::{AudioCut, ThemeEffect};
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod strings;

const CHART_TYPE: &str = "dance-single";
const SETTLE_SECONDS: f32 = 0.08;
/// Resting heights of each kind of row: series are section headers, packs
/// stand a little taller than the songs dealt out beneath them.
const SERIES_H: f32 = 50.0;
const PACK_H: f32 = 46.0;
const SONG_H: f32 = 40.0;
/// Rows per pixel of drag are reckoned against a typical row.
const ROW_PITCH: f32 = SONG_H + ROW_GAP;
/// Each level of the hierarchy sits this much further in.
const INDENT: f32 = 18.0;
/// The tree's rails run this far into their group's row, under its chevron.
const RAIL_IN: f32 = 13.0;
/// Extra room above a series, and below a closed pack for its stacked cards.
const SERIES_SPACE: f32 = 10.0;
const STACK_SPACE: f32 = 4.0;
/// Thumbnails are requested for this many rows either side of the cursor.
const ART_REACH: usize = 10;
/// While the wheel moves faster than this (rows per second), rows passing
/// by are not worth decoding art for.
const ART_SPEED: f32 = 7.0;
/// Art keeps its aspect within these bounds; beyond, it is cropped.
const ART_ASPECT: (f32, f32) = (1.0, 4.0);
/// Row art may be enlarged up to this many device pixels per source pixel.
const ART_ZOOM: f32 = 1.6;
const ROW_GAP: f32 = 5.0;
/// The selected row is this much taller, pushing its neighbours apart.
const SEL_GROW: f32 = 24.0;
/// How far the selected row breaks out of the list toward the stage.
const SEL_POP: f32 = 34.0;
/// Corner radius of list rows and the banner art filling them.
const ROW_RADIUS: f32 = ds::RADIUS_SMALL;
/// Corner radius of the selection's banner on the stage.
const BANNER_RADIUS: f32 = ds::RADIUS;
const LIST_W: f32 = 346.0;
const STAGE_X: f32 = 28.0;
const STAGE_W: f32 = 454.0;
const CHART_H: f32 = 84.0;
/// A technique that makes up this share of a chart's steps fills its meter.
const TECH_FULL_SHARE: f32 = 0.2;
/// The density card: its plot and axis labels end 18px above its foot.
const DENSITY_H: f32 = 150.0;
const TECHNIQUE_W: f32 = 188.0;
/// The player's standing, beside technique in the row under the density card.
const STANDING: Rect = Rect::new(
    STAGE_X + TECHNIQUE_W + ds::GAP,
    158.0 + DENSITY_H + ds::GAP,
    STAGE_W - TECHNIQUE_W - ds::GAP,
    452.0 - (158.0 + DENSITY_H + ds::GAP),
);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Series(usize),
    Pack(usize),
    Song { pack: usize, song: usize },
}

struct Series {
    name: String,
    packs: Vec<usize>,
    songs: usize,
}

/// A row thumbnail: its texture, the image it shows, its size in pixels,
/// and how far it has faded in.
struct Thumb {
    key: Arc<str>,
    path: PathBuf,
    size: (u32, u32),
    shown: ds::Body,
}

/// A top-level entry: a series of packs, or a pack that belongs to none.
enum Top {
    Series(usize),
    Pack(usize),
}

/// Every animated quantity on this screen, each a body on a spring.
#[derive(Default)]
struct Motion {
    /// The screen arriving.
    intro: ds::Body,
    /// Stage sections, coupled in a chain: each follows the one before.
    parts: [ds::Body; 5],
    /// Rests at zero; kicked whenever the cursor lands.
    nudge: ds::Body,
    /// How open each difficulty's box is, by steps slot.
    fold: [ds::Body; FOLDS],
    art: ds::Body,
    backdrop: ds::Body,
    accent: [ds::Body; 3],
    look: [ds::Body; 2],
    /// The preview's beat, eased so the light swells on it rather than snaps.
    breath: ds::Body,
    /// Rests at zero; kicked as a new song's art arrives, flaring the light.
    arrive: ds::Body,
    /// Follows how fast the wheel is moving; the light trails it.
    sway: ds::Body,
    /// Runs to one when a song is chosen.
    launch: ds::Body,
    board: board::Motion,
}

/// Everything shown about the selected chart, gathered once per selection.
#[derive(Default)]
struct Info {
    hash: String,
    chart: Option<ds::AreaChart>,
    average_nps: f32,
    /// The player's best for each score type, indexed by [`board::Kind`].
    own: [Option<board::Own>; 3],
    boards: Option<CachedPlayerLeaderboardData>,
    /// The boards have been asked for since this chart was gathered.
    asked: bool,
}

pub struct State {
    scanning: bool,
    loaded: bool,
    progress: (usize, usize),
    packs: Vec<SongPack>,
    /// Songs of each pack that have a singles chart.
    playable: Vec<Vec<usize>>,
    series: Vec<Series>,
    tops: Vec<Top>,
    open_series: Option<usize>,
    open_pack: Option<usize>,
    /// The rows currently visible, given what is open.
    rows: Vec<Row>,
    sel: usize,
    scroll: ds::Scroller,
    /// A press on the list: where the pointer was last, and how far it has moved.
    drag: Option<(f32, f32)>,
    /// Preferred steps slot: 0-4 are Beginner to Challenge, 5+ are edits.
    steps: usize,
    /// The score type the player last chose for the standing pane.
    board_pick: Option<board::Kind>,
    /// Made-up boards shown in place of the online ones (offline renders).
    board_sample: Option<board::Sample>,
    settle: Option<f32>,
    info: Info,
    banner: Option<Arc<str>>,
    art_alpha: f32,
    backdrop: Option<Arc<str>>,
    backdrop_prev: Option<Arc<str>>,
    /// Frosted copies of the two backdrops, for glass panes.
    glass: Option<Arc<str>>,
    glass_prev: Option<Arc<str>>,
    backdrop_alpha: f32,
    accent: ds::Rgb,
    accent_target: ds::Rgb,
    intro: f32,
    m: Motion,
    nudge: f32,
    /// [`Motion::fold`]'s positions, for drawing and hit tests.
    fold: [f32; FOLDS],
    t: f32,
    preview: Option<f32>,
    pulse: f32,
    cursor: Option<(f32, f32)>,
    /// Where the scene leans, following the pointer (-1..1 on each axis).
    look: [f32; 2],
    /// Click bursts as (x, y, a body expanding from zero to one).
    bursts: Vec<(f32, f32, ds::Body)>,
    /// A chosen song waits out a short flourish before gameplay starts.
    launch: Option<ProtoRuntimeRequest>,
    /// Row thumbnails the host has delivered.
    thumbs: Vec<Thumb>,
    /// Held up/down and left/right buttons, repeating.
    hold_v: ds::Repeater<VirtualAction>,
    hold_h: ds::Repeater<VirtualAction>,
    /// Images already asked for, so each is requested once.
    asked: Vec<PathBuf>,
    /// The tree's lines, hanging from each open group.
    strings: strings::Strings,
    /// Glass blurs the live scene on the GPU ([`crate::live_glass`]) rather
    /// than sampling the CPU-blurred art; set by the host when its renderer
    /// draws render targets.
    live_glass: bool,
}

/// How dark the backdrop is dimmed: overall, behind the stage, and how much
/// more into the corners.
const SCRIM: f32 = 0.52;
const SCRIM_STAGE: f32 = 0.72;
const SCRIM_VIGNETTE: f32 = 0.42;
/// Arriving art starts this much larger and settles as it fades in.
const ARRIVE_ZOOM: f32 = 0.05;
const BREATH: ds::Feel = ds::Feel { hz: 3.2, damping: 1.0 };
const ARRIVE: ds::Feel = ds::Feel { hz: 0.9, damping: 1.0 };

const LAUNCH: ds::Feel = ds::Feel { hz: 1.7, damping: 1.0 };
const BURST: ds::Feel = ds::Feel { hz: 2.4, damping: 1.0 };

impl Default for State {
    fn default() -> Self {
        Self {
            scanning: false,
            loaded: false,
            progress: (0, 0),
            packs: Vec::new(),
            playable: Vec::new(),
            series: Vec::new(),
            tops: Vec::new(),
            open_series: None,
            open_pack: None,
            rows: Vec::new(),
            sel: 0,
            scroll: ds::Scroller::default(),
            drag: None,
            steps: 4,
            board_pick: None,
            board_sample: None,
            settle: None,
            info: Info::default(),
            banner: None,
            art_alpha: 0.0,
            backdrop: None,
            backdrop_prev: None,
            glass: None,
            glass_prev: None,
            live_glass: false,
            backdrop_alpha: 0.0,
            accent: ds::ACCENT,
            accent_target: ds::ACCENT,
            intro: 0.0,
            m: Motion::default(),
            nudge: 0.0,
            fold: [0.0; FOLDS],
            t: 0.0,
            preview: None,
            pulse: 0.0,
            cursor: None,
            look: [0.0; 2],
            bursts: Vec::new(),
            launch: None,
            thumbs: Vec::new(),
            hold_v: ds::Repeater::new(ds::REPEAT_LIST),
            hold_h: ds::Repeater::new(ds::REPEAT_STEP),
            asked: Vec::new(),
            strings: strings::Strings::default(),
        }
    }
}

/// Difficulty slots with an accordion box each.
const FOLDS: usize = 8;
/// Accordion boxes: closed and open widths and heights, the gap between
/// them, and how far each leans (as a share of its height).
const FOLD_CLOSED: (f32, f32) = (44.0, 30.0);
const FOLD_OPEN: (f32, f32) = (138.0, 38.0);
const FOLD_GAP: f32 = 3.0;
const FOLD_LEAN: f32 = 0.3;
/// The difficulty row's vertical centre.
const FOLD_Y: f32 = 129.0;

fn steps_available(song: &SongData) -> Vec<usize> {
    (0..song.steps_len(CHART_TYPE))
        .filter(|i| song.chart_for_steps_index(CHART_TYPE, *i).is_some())
        .collect()
}

fn difficulty_color(steps: usize) -> ds::Rgb {
    ds::DIFFICULTY[steps.min(ds::DIFFICULTY.len() - 1)]
}

fn clock(seconds: f32) -> String {
    let s = seconds.max(0.0) as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

/// -1 for up, 1 for down, else 0.
fn vertical(action: VirtualAction) -> isize {
    use VirtualAction as A;
    match action {
        A::p1_up | A::p1_menu_up | A::p2_up | A::p2_menu_up => -1,
        A::p1_down | A::p1_menu_down | A::p2_down | A::p2_menu_down => 1,
        _ => 0,
    }
}

/// -1 for left, 1 for right, else 0.
fn horizontal(action: VirtualAction) -> isize {
    use VirtualAction as A;
    match action {
        A::p1_left | A::p1_menu_left | A::p2_left | A::p2_menu_left => -1,
        A::p1_right | A::p1_menu_right | A::p2_right | A::p2_menu_right => 1,
        _ => 0,
    }
}

fn series_name(pack: &SongPack) -> &str {
    if pack.series.is_empty() { &pack.folder_series } else { &pack.series }
}

/// A list row as laid out this frame.
struct Slot {
    row: Row,
    /// Vertical centre.
    y: f32,
    rect: Rect,
    depth: usize,
    /// 1 at the list's position, falling to 0 a row away.
    near: f32,
    /// How selected the row looks, eased from `near`.
    lit: f32,
    fade: f32,
    hover: bool,
    /// How far the row has popped out toward the stage.
    pop: f32,
}

/// Rows drawn either side of the list's position.
const LIST_REACH: usize = 7;

/// A label kept legible over any art by a soft halo: one device pixel each
/// way and a little more below, dark under light text (`dark`) or light
/// under dark text, without the doubled edge a single offset copy gives.
#[allow(clippy::too_many_arguments)]
fn halo(actors: &mut Vec<Actor>, text: &str, size: f32, color: ds::Rgb, bold: bool, x: f32, y: f32, alpha: f32, fit: f32, dark: bool) {
    let px = ds::hairline();
    let shade = if dark { [0.0; 3] } else { [1.0; 3] };
    let strength = if dark { 1.0 } else { 0.35 };
    let label = |text, color, alpha| {
        let label = Label::new(text, size, color).alpha(alpha).fit(fit);
        if bold { label.bold() } else { label }
    };
    for (dx, dy, a) in [(0.0, px * 1.5, 0.45), (px, 0.0, 0.3), (-px, 0.0, 0.3), (0.0, -px, 0.3), (0.0, px * 2.5, 0.25)] {
        label(text, shade, alpha * a * strength).draw(actors, x + dx, y + dy, 9);
    }
    label(text, color, alpha).draw(actors, x, y, 10);
}

impl State {
    pub fn enter(&mut self) -> ProtoEffect {
        self.m.intro = ds::Body::at(0.0);
        self.restage(0.0);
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

    pub fn scan_progress(&mut self, done: usize, total: usize) {
        self.progress = (done, total);
    }

    pub fn library_ready(&mut self) {
        self.packs = deadsync_simfile::runtime_cache::get_song_cache().iter().cloned().collect();
        self.playable = self
            .packs
            .iter()
            .map(|pack| (0..pack.songs.len()).filter(|s| !steps_available(&pack.songs[*s]).is_empty()).collect())
            .collect();
        self.series.clear();
        self.tops.clear();
        for (p, pack) in self.packs.iter().enumerate() {
            if self.playable[p].is_empty() {
                continue;
            }
            let name = series_name(pack);
            if name.is_empty() {
                self.tops.push(Top::Pack(p));
                continue;
            }
            let at = self.series.iter().position(|s| s.name.eq_ignore_ascii_case(name)).unwrap_or_else(|| {
                self.series.push(Series {
                    name: name.to_owned(),
                    packs: Vec::new(),
                    songs: 0,
                });
                self.tops.push(Top::Series(self.series.len() - 1));
                self.series.len() - 1
            });
            self.series[at].packs.push(p);
            self.series[at].songs += self.playable[p].len();
        }
        // Open the first pack so the screen starts on a song.
        let first = self.tops.first().map(|top| match top {
            Top::Series(s) => (Some(*s), self.series[*s].packs[0]),
            Top::Pack(p) => (None, *p),
        });
        if let Some((series, pack)) = first {
            self.open_series = series;
            self.open_pack = Some(pack);
            self.rebuild(Row::Song {
                pack,
                song: self.playable[pack][0],
            });
        }
        self.scroll = ds::Scroller::at(self.sel as f32);
        self.scanning = false;
        self.loaded = true;
        self.settle = Some(0.0);
    }

    /// Recompute the visible rows and keep the cursor on `keep`.
    fn rebuild(&mut self, keep: Row) {
        self.rows.clear();
        let push_pack = |rows: &mut Vec<Row>, p: usize, open: Option<usize>, playable: &[Vec<usize>]| {
            rows.push(Row::Pack(p));
            if open == Some(p) {
                rows.extend(playable[p].iter().map(|s| Row::Song { pack: p, song: *s }));
            }
        };
        for top in &self.tops {
            match *top {
                Top::Pack(p) => push_pack(&mut self.rows, p, self.open_pack, &self.playable),
                Top::Series(s) => {
                    self.rows.push(Row::Series(s));
                    if self.open_series == Some(s) {
                        for p in &self.series[s].packs {
                            push_pack(&mut self.rows, *p, self.open_pack, &self.playable);
                        }
                    }
                }
            }
        }
        let was = self.sel as f32;
        self.sel = self.rows.iter().position(|r| *r == keep).unwrap_or(0);
        // Rows above the cursor may have appeared or gone; shift the body
        // with it so the list does not lurch.
        self.scroll.rebase(self.sel as f32 - was);
    }

    /// Open or close the group on `row`, accordion style.
    fn toggle(&mut self, row: Row) {
        match row {
            Row::Series(s) => {
                self.open_series = (self.open_series != Some(s)).then_some(s);
                if self.open_pack.is_some_and(|p| !series_name(&self.packs[p]).is_empty()) {
                    self.open_pack = None;
                }
            }
            Row::Pack(p) => self.open_pack = (self.open_pack != Some(p)).then_some(p),
            Row::Song { .. } => return,
        }
        self.rebuild(row);
        self.land();
    }

    pub fn media_ready(&mut self, banner: Option<Arc<str>>) {
        self.banner = banner;
        self.m.art = ds::Body::at(0.0);
    }

    /// Send the stage back to `from` (0 is fully away) so it arrives again.
    fn restage(&mut self, from: f32) {
        for part in &mut self.m.parts {
            part.pos = part.pos.min(from);
        }
        self.m.board.restart(from <= 0.0);
    }

    /// The cursor landed on a row. While a held button runs down the list
    /// the landings are too quick to mark; the run's end is marked instead.
    fn land(&mut self) {
        if !self.hold_v.repeating() {
            self.m.nudge.kick(16.0);
        }
    }

    /// Show `sample` on the standing pane instead of the online boards.
    #[doc(hidden)]
    pub fn use_board_sample(&mut self, sample: board::Sample) {
        self.board_sample = Some(sample);
    }

    pub fn row_art_ready(&mut self, path: PathBuf, key: Arc<str>, size: (u32, u32)) {
        self.thumbs.retain(|thumb| thumb.key != key);
        self.thumbs.push(Thumb { key, path, size, shown: ds::Body::at(0.0) });
    }

    /// The art a row shows: a song's banner (or its pack's, if it has
    /// none), a pack's banner, or the first few of a series' packs'.
    fn row_art(&self, row: Row) -> Vec<&Path> {
        let banner = |p: usize| self.packs[p].banner_path.as_deref();
        match row {
            Row::Series(s) => self.series[s].packs.iter().filter_map(|p| banner(*p)).take(3).collect(),
            Row::Pack(p) => banner(p).into_iter().collect(),
            Row::Song { pack, song } => {
                self.packs[pack].songs[song].banner_path.as_deref().or_else(|| banner(pack)).into_iter().collect()
            }
        }
    }

    fn thumb_of(&self, path: &Path) -> Option<&Thumb> {
        self.thumbs.iter().find(|thumb| thumb.path == path)
    }

    /// Ask for thumbnails of rows near the cursor that have none yet,
    /// nearest first, and none while the wheel is flying past.
    fn want_art(&mut self) -> Option<ProtoRuntimeRequest> {
        if self.scroll.vel().abs() > ART_SPEED || self.hold_v.repeating() {
            return None;
        }
        let mut near: Vec<usize> = (self.sel.saturating_sub(ART_REACH)..(self.sel + ART_REACH + 1).min(self.rows.len())).collect();
        near.sort_by_key(|i| i.abs_diff(self.sel));
        let mut paths: Vec<PathBuf> = Vec::new();
        for i in near {
            for path in self.row_art(self.rows[i]) {
                if !self.asked.iter().any(|p| p == path) && !paths.iter().any(|p| p == path) {
                    paths.push(path.to_path_buf());
                }
            }
        }
        if paths.is_empty() {
            return None;
        }
        self.asked.extend(paths.iter().cloned());
        // The host keeps a limited number; forget old requests so rows
        // scrolled back to are asked for again.
        let excess = self.asked.len().saturating_sub(40);
        self.asked.drain(..excess);
        let asked = &self.asked;
        self.thumbs.retain(|thumb| asked.contains(&thumb.path));
        Some(ProtoRuntimeRequest::RowArt { paths })
    }

    pub fn backdrop_ready(&mut self, key: Option<Arc<str>>, glass: Option<Arc<str>>, accent: Option<ds::Rgb>) {
        self.backdrop_prev = self.backdrop.take();
        self.backdrop = key;
        self.glass_prev = self.glass.take();
        self.glass = glass;
        self.m.backdrop = ds::Body::at(0.0);
        self.accent_target = accent.unwrap_or(ds::ACCENT);
        // Peaks near one about a sixth of a second after the art arrives.
        let kick = ARRIVE.hz * std::f32::consts::TAU * std::f32::consts::E;
        self.m.arrive.vel = self.m.arrive.vel.max(kick);
    }

    /// Whether glass blurs the live scene; see [`crate::live_glass`].
    pub fn set_live_glass(&mut self, on: bool) {
        self.live_glass = on;
    }

    /// The offscreen passes this frame needs: the scene behind the glass
    /// and its blur, when glass is live and there is glass on screen.
    pub fn push_render_targets(&self, out: &mut Vec<deadlib_present::actors::RenderTarget>) {
        if !self.live_glass || !self.loaded {
            return;
        }
        let (w, h) = (screen_width(), screen_height());
        let mut scene = Vec::with_capacity(8);
        self.push_glass_scene(&mut scene, w, h);
        crate::live_glass::push_targets(out, scene, w, h);
    }

    fn row(&self) -> Option<Row> {
        self.rows.get(self.sel).copied()
    }

    fn song(&self) -> Option<(&SongPack, &Arc<SongData>)> {
        match self.row()? {
            Row::Song { pack, song } => Some((&self.packs[pack], &self.packs[pack].songs[song])),
            _ => None,
        }
    }

    /// The steps slot shown for `song`: the preferred one, or the nearest.
    fn steps_for(&self, song: &SongData) -> Option<usize> {
        steps_available(song).into_iter().min_by_key(|i| i.abs_diff(self.steps))
    }

    fn chart(&self) -> Option<(&Arc<SongData>, &ChartData, usize)> {
        let (_, song) = self.song()?;
        let steps = self.steps_for(song)?;
        Some((song, song.chart_for_steps_index(CHART_TYPE, steps)?, steps))
    }

    /// Read everything the stage shows for the current chart. Score lookups
    /// touch disk the first time, so this runs per selection, never per frame.
    fn gather(&mut self) {
        let Some((song, chart, steps)) = self.chart() else {
            self.info = Info::default();
            return;
        };
        let hash = chart.short_hash.clone();
        let (first, last) = (chart.first_second, song.precise_last_second());
        let samples: Vec<(f32, f32)> = chart
            .measure_seconds_vec
            .iter()
            .zip(&chart.measure_nps_vec)
            .map(|(time, nps)| (*time, *nps as f32))
            .collect();
        let width = STAGE_W - ds::PAD * 2.0 - 26.0;
        let chart_mesh = ds::area_chart(&samples, first, last, width, CHART_H, difficulty_color(steps));
        let average_nps = chart.stats.total_steps as f32 / (last - first).max(1.0);

        // Each score type from this machine's records and from ArrowCloud's,
        // keeping the better: a score set elsewhere lives only online.
        use deadsync_profile::compat as scores;
        let side = PlayerSide::P1;
        let online = scores::cached_ac_scores_for_side(&hash, side).unwrap_or_default();
        let local = |score: Option<deadsync_score::LocalScalarScore>| {
            score.map(|s| board::Own { percent: s.percent, failed: s.is_fail, grade: None })
        };
        let cloud = |score: Option<deadsync_score::ArrowCloudScore>| {
            score.map(|s| board::Own {
                percent: s.score_percent * 100.0,
                failed: s.is_fail,
                grade: s.server_grade.map(board::Mark::from_server),
            })
        };
        let itg = scores::cached_best_itg_score_for_side(&hash, side).map(|s| board::Own {
            percent: s.score_percent * 100.0,
            failed: s.grade == Grade::Failed,
            grade: Some(board::Mark::from_grade(s.grade)),
        });
        let mut own = [None; 3];
        own[board::Kind::HardEx.index()] =
            board::best([local(scores::cached_local_hard_ex_score_for_side(&hash, side)), cloud(online.hard_ex)]);
        own[board::Kind::Ex.index()] =
            board::best([local(scores::cached_local_ex_score_for_side(&hash, side)), cloud(online.ex)]);
        own[board::Kind::Itg.index()] = board::best([itg, cloud(online.itg)]);
        self.info = Info {
            hash,
            chart: chart_mesh,
            average_nps,
            own,
            boards: None,
            asked: false,
        };
    }

    fn selection_effect(&mut self) -> ProtoEffect {
        self.gather();
        self.restage(0.0);
        let (banner, background, music) = match self.row() {
            Some(Row::Song { pack, song }) => {
                let song = &self.packs[pack].songs[song];
                let cut = AudioCut {
                    start_sec: f64::from(song.sample_start.unwrap_or(0.0)),
                    length_sec: f64::from(song.sample_length.unwrap_or(12.0)),
                    fade_in_sec: 0.25,
                    fade_out_sec: 1.0,
                };
                (
                    song.banner_path.clone(),
                    song.background_path.clone().or_else(|| song.banner_path.clone()),
                    song.music_path.clone().map(|path| (path, cut)),
                )
            }
            Some(Row::Pack(p)) => (self.packs[p].banner_path.clone(), self.packs[p].banner_path.clone(), None),
            Some(Row::Series(s)) => {
                let art = self.packs[self.series[s].packs[0]].banner_path.clone();
                (art.clone(), art, None)
            }
            None => (None, None, None),
        };
        self.preview = music.is_some().then_some(0.0);
        let music = music.map_or(ProtoRuntimeRequest::StopMusic, |(path, cut)| {
            ProtoRuntimeRequest::PlayMusic { path, cut }
        });
        ThemeEffect::batch(vec![
            ThemeEffect::Runtime(ProtoRuntimeRequest::ShowMedia { banner, background }),
            ThemeEffect::Runtime(music),
        ])
    }

    /// Where the preview is in the song, in song seconds.
    fn preview_second(&self, song: &SongData) -> Option<f32> {
        let time = self.preview?;
        let length = song.sample_length.unwrap_or(12.0).max(1.0);
        Some(song.sample_start.unwrap_or(0.0) + time.rem_euclid(length))
    }

    fn beat_pulse(&mut self, dt: f32) -> f32 {
        let Some(time) = self.preview else {
            return ds::approach(self.pulse, 0.0, ds::GLIDE, dt);
        };
        let time = time + dt;
        self.preview = Some(time);
        let Some((_, song)) = self.song() else {
            return 0.0;
        };
        let length = song.sample_length.unwrap_or(12.0).max(1.0);
        let music_time = song.sample_start.unwrap_or(0.0) + time.rem_euclid(length);
        let beat = (music_time + song.offset) * (song.max_bpm as f32 / 60.0);
        (-beat.rem_euclid(1.0) * 5.0).exp()
    }

    pub fn update(&mut self, dt: f32) -> ProtoEffect {
        self.t += dt;
        self.repeat(dt);
        self.scroll.update(dt, self.rows.len());
        // The cursor is wherever the list's body is heading.
        let aim = self.scroll.aim(self.rows.len());
        if self.loaded && aim != self.sel {
            self.sel = aim;
            self.settle = Some(self.settle_time());
            self.land();
        }
        for thumb in &mut self.thumbs {
            thumb.shown.step(1.0, ds::SMOOTH, dt);
        }
        // Step every body, then read their positions for drawing.
        let open = self.chart().map(|(_, _, steps)| steps.min(FOLDS - 1));
        let m = &mut self.m;
        m.intro.step(1.0, ds::SMOOTH, dt);
        let mut lead = 1.0;
        for part in &mut m.parts {
            part.step(lead, ds::LIVELY, dt);
            lead = part.pos.clamp(0.0, 1.0);
        }
        m.nudge.step(0.0, ds::LIVELY, dt);
        for (slot, body) in m.fold.iter_mut().enumerate() {
            body.step(if Some(slot) == open { 1.0 } else { 0.0 }, ds::TIGHT, dt);
        }
        m.art.step(1.0, ds::SMOOTH, dt);
        m.backdrop.step(1.0, ds::LAZY, dt);
        for (body, target) in m.accent.iter_mut().zip(self.accent_target) {
            body.step(target, ds::LAZY, dt);
        }
        let aim = self.cursor.map_or([0.0; 2], |(x, y)| {
            [x / screen_width() * 2.0 - 1.0, y / screen_height() * 2.0 - 1.0]
        });
        for (body, target) in m.look.iter_mut().zip(aim) {
            body.step(target, ds::LAZY, dt);
        }
        self.intro = m.intro.pos.clamp(0.0, 1.0);
        self.nudge = m.nudge.pos.max(0.0);
        self.fold = m.fold.map(|body| body.pos.clamp(0.0, 1.0));
        self.art_alpha = m.art.pos.clamp(0.0, 1.0);
        self.backdrop_alpha = m.backdrop.pos.clamp(0.0, 1.0);
        self.accent = m.accent.map(|body| body.pos.clamp(0.0, 1.0));
        self.look = m.look.map(|body| body.pos);
        self.pulse = self.beat_pulse(dt);
        self.step_light(dt);
        self.step_strings(dt);
        self.bursts.retain_mut(|(_, _, body)| {
            body.step(1.0, BURST, dt);
            body.pos < 0.97
        });
        if self.launch.is_some() {
            self.m.launch.step(1.0, LAUNCH, dt);
            if self.m.launch.pos > 0.96 {
                let request = self.launch.take().expect("checked above");
                return ThemeEffect::Runtime(request);
            }
            return ThemeEffect::None;
        }
        if let Some(sample) = &self.board_sample {
            self.info.boards = Some(sample.boards.clone());
            self.info.own = sample.own;
            self.info.asked = true;
        } else if self.loaded && self.settle.is_none() && !self.info.hash.is_empty() {
            // Returns the cached boards at once and fetches off-thread if needed.
            self.info.boards = deadsync_online::score_compat::get_or_fetch_player_leaderboards_for_side(
                &self.info.hash,
                PlayerSide::P1,
                board::ROWS,
            );
            self.info.asked = true;
        }
        let pane = board::Pane {
            boards: self.info.boards.as_ref(),
            asked: self.info.asked,
            own: &self.info.own,
            pick: self.board_pick,
        };
        board::update(&mut self.m.board, &pane, dt);
        let art = if self.loaded { self.want_art().map(ThemeEffect::Runtime) } else { None };
        if let Some(left) = self.settle.as_mut() {
            *left -= dt;
            if *left <= 0.0 {
                self.settle = None;
                let selection = self.selection_effect();
                return ThemeEffect::batch(art.into_iter().chain([selection]).collect());
            }
        }
        art.unwrap_or(ThemeEffect::None)
    }

    fn select(&mut self, row: usize) {
        if row != self.sel && row < self.rows.len() {
            self.sel = row;
            self.scroll.go(row as f32);
            self.settle = Some(self.settle_time());
            self.land();
        }
    }

    /// How long the cursor must rest before the stage loads what is under
    /// it. While a held button runs down the list, longer than its steps,
    /// so nothing loads until it stops.
    fn settle_time(&self) -> f32 {
        if self.hold_v.repeating() { self.hold_v.slow + 0.1 } else { SETTLE_SECONDS }
    }

    /// Fire held buttons.
    fn repeat(&mut self, dt: f32) {
        if !self.loaded || self.launch.is_some() {
            return;
        }
        if let Some((action, times)) = self.hold_v.update(dt) {
            self.step(vertical(action) * times as isize);
        }
        if let Some((action, times)) = self.hold_h.update(dt) {
            if matches!(self.row(), Some(Row::Song { .. })) {
                for _ in 0..times {
                    self.shift_steps(horizontal(action) > 0);
                }
            } else {
                self.hold_h.clear();
            }
        }
    }

    fn step(&mut self, delta: isize) {
        let last = self.rows.len().saturating_sub(1) as isize;
        let from = self.scroll.aim(self.rows.len()) as isize;
        self.select((from + delta).clamp(0, last) as usize);
    }

    fn shift_steps(&mut self, forward: bool) {
        let Some((_, song)) = self.song() else {
            return;
        };
        let available = steps_available(song);
        let Some(current) = self.steps_for(song) else {
            return;
        };
        let at = available.iter().position(|i| *i == current).unwrap_or(0);
        let next = if forward { (at + 1).min(available.len() - 1) } else { at.saturating_sub(1) };
        self.set_steps(available[next]);
    }

    fn set_steps(&mut self, slot: usize) {
        if self.steps != slot {
            self.steps = slot;
            self.gather();
            self.restage(0.5);
            self.land();
        }
    }

    /// The difficulty accordion of the selected song as (steps slot, box,
    /// openness 0-1). Boxes grow and shrink on springs; neighbours ride along.
    fn difficulty_blocks(&self) -> Vec<(usize, Rect, f32)> {
        let Some((song, _, _)) = self.chart() else {
            return Vec::new();
        };
        let mut x = STAGE_X;
        steps_available(song)
            .into_iter()
            .map(|slot| {
                let open = self.fold[slot.min(FOLDS - 1)];
                let w = (FOLD_OPEN.0 - FOLD_CLOSED.0).mul_add(open, FOLD_CLOSED.0);
                let h = (FOLD_OPEN.1 - FOLD_CLOSED.1).mul_add(open, FOLD_CLOSED.1);
                let block = Rect::new(x, FOLD_Y - h * 0.5, w, h);
                x += w + FOLD_GAP;
                (slot, block, open)
            })
            .collect()
    }

    /// Start on a song plays it; on a series or pack it opens or closes it.
    fn confirm(&mut self) -> ProtoEffect {
        let Some(row) = self.row() else {
            return ThemeEffect::None;
        };
        let Some((song, chart, _)) = self.chart() else {
            self.toggle(row);
            return ThemeEffect::None;
        };
        let request = ProtoRuntimeRequest::StartGameplay {
            simfile: song.simfile_path.clone(),
            chart_hash: chart.short_hash.clone(),
        };
        // A pending settle would restart the preview under gameplay.
        self.settle = None;
        self.preview = None;
        self.m.launch = ds::Body::at(0.0);
        self.launch = Some(request);
        ThemeEffect::Runtime(ProtoRuntimeRequest::StopMusic)
    }

    pub fn handle_input(&mut self, ev: &InputEvent) -> ProtoEffect {
        use VirtualAction as A;
        if !ev.pressed {
            // The end of a run down the list lands like a single step.
            let ran = self.hold_v.repeating() && self.hold_v.held() == Some(ev.action);
            self.hold_v.release(ev.action);
            self.hold_h.release(ev.action);
            if ran {
                self.land();
            }
            return ThemeEffect::None;
        }
        // Any other press takes over from a held one.
        self.hold_v.clear();
        self.hold_h.clear();
        if self.launch.is_some() {
            return ThemeEffect::None;
        }
        if matches!(ev.action, A::p1_back | A::p2_back) {
            self.preview = None;
            return ThemeEffect::batch(vec![
                ThemeEffect::Runtime(ProtoRuntimeRequest::StopMusic),
                ThemeEffect::Navigate(ProtoScreen::Title),
            ]);
        }
        if !self.loaded {
            return ThemeEffect::None;
        }
        let (left, right) = (horizontal(ev.action) < 0, horizontal(ev.action) > 0);
        match ev.action {
            _ if vertical(ev.action) != 0 => {
                self.hold_v.press(ev.action);
                self.step(vertical(ev.action));
            }
            A::p1_start | A::p2_start => return self.confirm(),
            // Select cycles the standing pane's score type.
            A::p1_select | A::p2_select => self.cycle_board(),
            _ if left || right => match self.row() {
                Some(Row::Song { .. }) => {
                    self.hold_h.press(ev.action);
                    self.shift_steps(right);
                }
                // On a group, right opens it and left closes it.
                Some(row) => {
                    let open = match row {
                        Row::Series(s) => self.open_series == Some(s),
                        Row::Pack(p) => self.open_pack == Some(p),
                        Row::Song { .. } => false,
                    };
                    if open != right {
                        self.toggle(row);
                    }
                }
                None => {}
            },
            _ => {}
        }
        ThemeEffect::None
    }

    /// Vertical centre and height of row `i` as drawn. The row nearest the
    /// list's position grows and pushes the rows either side of it apart,
    /// continuously, so nothing jumps as the list moves.
    fn row_band(&self, i: usize) -> (f32, f32) {
        let pos = self.scroll.pos();
        let last = self.rows.len().saturating_sub(1);
        // Centre to centre from the row the list is at (or past, at either
        // end) to row `i`, then back by the fraction it has moved on.
        let at = (pos.floor().max(0.0) as usize).min(last);
        let mut off: f32 = if i >= at { (at..i).map(|k| self.pitch(k)).sum() } else { -(i..at).map(|k| self.pitch(k)).sum::<f32>() };
        off -= (pos - at as f32) * self.pitch(at);
        let d = i as f32 - pos;
        let near = (1.0 - d.abs()).clamp(0.0, 1.0);
        let y = off + screen_height() * 0.5 + d.clamp(-1.0, 1.0) * SEL_GROW * 0.5;
        let base = self.rows.get(i).map_or(SONG_H, |row| Self::row_h(*row));
        (y, SEL_GROW.mul_add(near, base))
    }

    const fn row_h(row: Row) -> f32 {
        match row {
            Row::Series(_) => SERIES_H,
            Row::Pack(_) => PACK_H,
            Row::Song { .. } => SONG_H,
        }
    }

    /// Centre to centre from row `k` to the row after it (past the end, a
    /// row like it).
    fn pitch(&self, k: usize) -> f32 {
        let Some(row) = self.rows.get(k) else {
            return ROW_PITCH;
        };
        let next = self.rows.get(k + 1).copied();
        let space = match (row, next) {
            (_, Some(Row::Series(_))) => SERIES_SPACE,
            (Row::Pack(p), _) if self.open_pack != Some(*p) => STACK_SPACE,
            _ => 0.0,
        };
        let h = Self::row_h(*row);
        (h + next.map_or(h, Self::row_h)) * 0.5 + ROW_GAP + space
    }

    /// How deep in the hierarchy `row` sits: 0 for series and loose packs.
    fn depth(&self, row: Row) -> usize {
        let in_series = |p: usize| usize::from(!series_name(&self.packs[p]).is_empty());
        match row {
            Row::Series(_) => 0,
            Row::Pack(p) => in_series(p),
            Row::Song { pack, .. } => in_series(pack) + 1,
        }
    }

    fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        if x < screen_width() - LIST_W - SEL_POP - 14.0 || self.rows.is_empty() {
            return None;
        }
        let center = self.scroll.pos().round() as isize;
        ((center - 8)..=(center + 8))
            .filter_map(|i| usize::try_from(i).ok().filter(|i| *i < self.rows.len()))
            .find(|i| {
                let (cy, h) = self.row_band(*i);
                (y - cy).abs() <= (h + ROW_GAP) * 0.5
            })
    }

    pub fn pointer(&mut self, event: Pointer) -> ProtoEffect {
        let pitch = ROW_PITCH;
        let on_list = |x: f32| x >= screen_width() - LIST_W - SEL_POP - 14.0;
        match event {
            Pointer::Move { x, y } => {
                if let (Some((last_y, moved)), Some((_, old_y))) = (self.drag.as_mut(), self.cursor) {
                    // Drag faster than the hand so a short pull covers a long list.
                    self.scroll.drag((old_y - y) / pitch * 1.6);
                    *moved += (y - *last_y).abs();
                    *last_y = y;
                }
                self.cursor = Some((x, y));
            }
            // Each notch is a whole row, so a single click always lands on
            // the next song; spinning faster simply moves the target further.
            Pointer::Scroll(lines) if self.loaded && lines != 0.0 => {
                let rows = lines.abs().round().max(1.0) as isize;
                self.step(if lines < 0.0 { rows } else { -rows });
            }
            Pointer::Press if self.loaded && self.launch.is_none() => {
                let Some((x, y)) = self.cursor else {
                    return ThemeEffect::None;
                };
                self.bursts.push((x, y, ds::Body::at(0.0)));
                if on_list(x) {
                    self.scroll.grab();
                    self.drag = Some((y, 0.0));
                } else if let Some((slot, _, _)) = self
                    .difficulty_blocks()
                    .into_iter()
                    .find(|(_, r, _)| x >= r.x && x <= r.x + r.w && y >= r.y - 4.0 && y <= r.y + r.h + 4.0)
                {
                    self.set_steps(slot);
                } else if let Some(kind) = board::tab_at(STANDING, &self.board_pane().tabs(), x, y) {
                    self.pick_board(kind);
                }
            }
            Pointer::Release => {
                let Some((_, moved)) = self.drag.take() else {
                    return ThemeEffect::None;
                };
                self.scroll.release();
                // A press that barely moved is a click on that row.
                if moved < 5.0
                    && let Some(row) = self.cursor.and_then(|(x, y)| self.row_at(x, y))
                {
                    let group = !matches!(self.rows[row], Row::Song { .. });
                    if row == self.sel || group {
                        self.sel = row;
                        self.scroll.go(row as f32);
                        return self.confirm();
                    }
                    self.select(row);
                }
            }
            _ => {}
        }
        ThemeEffect::None
    }

    /// Advance the ambient light: the beat it breathes with, the flare
    /// of a new song arriving, and the lean it takes from the wheel.
    fn step_light(&mut self, dt: f32) {
        let m = &mut self.m;
        m.breath.step(self.pulse, BREATH, dt);
        m.arrive.step(0.0, ARRIVE, dt);
        m.sway.step((self.scroll.vel() / 24.0).clamp(-1.0, 1.0), ds::LAZY, dt);
    }

    /// Where a backdrop texture is stretched this frame: oversized so it
    /// can drift and lean with the pointer without showing an edge, and
    /// `fresh` (1 as art arrives, settling to 0) larger still, so new art
    /// settles into place as it fades in. Glass samples through the same.
    fn backdrop_frame(&self, w: f32, h: f32, fresh: f32) -> Rect {
        let grow = fresh.mul_add(ARRIVE_ZOOM, 1.1);
        let drift_x = (self.t * 0.11).sin() * 9.0 - self.look[0] * 12.0;
        let drift_y = (self.t * 0.08).cos() * 6.0 - (self.scroll.pos() - self.sel as f32) * 3.0 - self.look[1] * 8.0;
        Rect::new(w * (1.0 - grow) * 0.5 + drift_x, h * (1.0 - grow) * 0.5 + drift_y, w * grow, h * grow)
    }

    /// The previous backdrop's frame and the arriving one's.
    fn backdrop_frames(&self, w: f32, h: f32) -> [Rect; 2] {
        [self.backdrop_frame(w, h, 0.0), self.backdrop_frame(w, h, 1.0 - self.backdrop_alpha)]
    }

    /// What glass panes on this screen see through.
    fn frost(&self, w: f32, h: f32) -> ds::Frost {
        ds::Frost {
            layers: [(self.glass_prev.clone(), 1.0), (self.glass.clone(), self.backdrop_alpha)],
            frames: self.backdrop_frames(w, h),
            accent: self.accent,
            live: self.live_glass.then(|| (crate::live_glass::OUTPUT, Rect::new(0.0, 0.0, w, h))),
        }
    }

    /// The backdrop art, both while songs cross-fade.
    fn push_backdrop_art(&self, actors: &mut Vec<Actor>, w: f32, h: f32) {
        let frames = self.backdrop_frames(w, h);
        for ((key, alpha), frame) in [(&self.backdrop_prev, 1.0), (&self.backdrop, self.backdrop_alpha)].into_iter().zip(frames) {
            if let Some(key) = key {
                actors.push(act!(sprite(key):
                    align(0.0, 0.0): xy(frame.x, frame.y): zoomto(frame.w, frame.h):
                    diffuse(1.0, 1.0, 1.0, alpha): z(0)
                ));
            }
        }
    }

    /// What live glass sees through: the art and the light in the room,
    /// without the scrim, which only keeps text on the bare backdrop
    /// legible (glass has its own tint for that).
    fn push_glass_scene(&self, actors: &mut Vec<Actor>, w: f32, h: f32) {
        ds::quad(actors, Rect::new(0.0, 0.0, w, h), [ds::BG[0], ds::BG[1], ds::BG[2], 1.0], 0);
        self.push_backdrop_art(actors, w, h);
        self.push_light(actors, w, h);
    }

    fn push_backdrop(&self, actors: &mut Vec<Actor>, w: f32, h: f32) {
        self.push_backdrop_art(actors, w, h);
        // The art is already softened; dim it less than flat art needed, but
        // most on the stage side where the text is, and into the corners.
        ds::field(actors, Rect::new(0.0, 0.0, w, h), ds::BG, [17, 11], &[SCRIM, SCRIM_STAGE, SCRIM_VIGNETTE], |u, v| {
            let stage = 1.0 - ((u - 0.25) / 0.45).clamp(0.0, 1.0);
            let stage = stage * stage * (3.0 - 2.0 * stage);
            let (dx, dy) = ((u - 0.5) * 2.0, (v - 0.5) * 2.0);
            let corner = (dx.mul_add(dx, dy * dy) * 0.5).clamp(0.0, 1.0).powf(1.5);
            let dim = stage.mul_add(SCRIM_STAGE - SCRIM, SCRIM);
            1.0 - (1.0 - dim) * (1.0 - corner * SCRIM_VIGNETTE)
        }, 1);
        self.push_light(actors, w, h);
    }

    /// The song's colour hangs in the room as a few soft pools of light,
    /// each drifting on its own slow orbit and at its own depth, so the
    /// pointer and the wheel move them by different amounts. They breathe
    /// with the preview's beat and flare as a new song's art arrives.
    fn push_light(&self, actors: &mut Vec<Actor>, w: f32, h: f32) {
        let breath = self.m.breath.pos.clamp(0.0, 1.0);
        let arrive = self.m.arrive.pos.clamp(0.0, 1.5);
        let sway = self.m.sway.pos;
        let glow = arrive.mul_add(0.35, breath.mul_add(0.9, 1.0));
        // (centre, semi-axes, tilt, depth, orbit periods, strength, whiteness)
        let pools = [
            ((STAGE_X + 300.0, 34.0), (420.0, 150.0), -6.0, 1.0, (29.0, 23.0), 0.26, 0.0),
            ((w - 70.0, 0.0), (300.0, 190.0), 24.0, 0.6, (37.0, 31.0), 0.18, 0.3),
            ((w * 0.42, h + 30.0), (440.0, 120.0), 4.0, 0.8, (41.0, 19.0), 0.14, 0.15),
        ];
        for (n, ((x, y), (rx, ry), tilt, depth, (px, py), strength, white)) in pools.into_iter().enumerate() {
            let phase = n as f32 * 2.1;
            let tau = std::f32::consts::TAU;
            let x = x + (self.t * tau / px + phase).sin() * 26.0 - self.look[0] * 30.0 * depth;
            let y = y + (self.t * tau / py + phase).cos() * 14.0 - self.look[1] * 18.0 * depth + sway * 22.0 * depth;
            let color = ds::mix(self.accent, [1.0; 3], white);
            ds::pool(actors, x, y, rx, ry, tilt, color, strength * glow, 1);
        }
    }

    pub fn push_actors(&self, actors: &mut Vec<Actor>) {
        let w = screen_width();
        let h = screen_height();
        self.push_backdrop(actors, w, h);
        if !self.loaded {
            let (done, total) = self.progress;
            let frac = if total == 0 { 0.0 } else { done as f32 / total as f32 };
            let bar = Rect::new(ds::MARGIN, h * 0.5, w - ds::MARGIN * 2.0, 6.0);
            ds::panel(actors, bar, 3.0, ds::SURFACE_RAISED, 5);
            ds::panel(actors, Rect::new(bar.x, bar.y, bar.w * frac, bar.h), 3.0, ds::with_alpha(self.accent, 1.0), 6);
            Label::new(&format!("Scanning songs  {done} / {total}"), ds::HEADING, ds::TEXT)
                .draw(actors, ds::MARGIN, bar.y - 22.0, 10);
            return;
        }
        let frost = self.frost(w, h);
        self.push_list(actors, &frost, w);
        match self.row() {
            Some(Row::Song { .. }) => self.push_stage(actors, &frost),
            Some(row) => self.push_group(actors, &frost, row),
            None => {}
        }
        for (x, y, body) in &self.bursts {
            let life = body.pos.clamp(0.0, 1.0);
            ds::burst(actors, *x, *y, life.mul_add(70.0, 8.0), self.accent, (1.0 - life) * 0.8, 50);
        }
        if self.launch.is_some() {
            // The chosen song swells into light before the cut to gameplay.
            let life = self.m.launch.pos.clamp(0.0, 1.0);
            ds::burst(actors, w - LIST_W * 0.5, h * 0.5, life.mul_add(900.0, 60.0), self.accent, life, 60);
            ds::quad(actors, Rect::new(0.0, 0.0, w, h), [1.0, 1.0, 1.0, life * life * 0.9], 61);
        }
    }

    /// A small arrow that points right when closed and down when open.
    fn chevron(actors: &mut Vec<Actor>, x: f32, y: f32, open: bool, color: ds::Rgb, alpha: f32) {
        // `triangle` turns anticlockwise: -90 points it right.
        let turn = if open { 180.0 } else { -90.0 };
        ds::triangle(actors, x, y, 9.0, 7.5, turn, ds::with_alpha(color, alpha), 10);
    }

    /// Where row `i` is drawn this frame, or `None` if it does not exist.
    fn slot(&self, i: isize, w: f32, hover: Option<usize>) -> Option<Slot> {
        let i = usize::try_from(i).ok()?;
        let row = *self.rows.get(i)?;
        let d = i as f32 - self.scroll.pos();
        let (y, h) = self.row_band(i);
        let near = (1.0 - d.abs()).clamp(0.0, 1.0);
        // How selected the row looks follows the list's position, not the
        // cursor, so a run down the list hands the light along smoothly
        // instead of flicking it from row to row ahead of the motion.
        let lit = near * near * (3.0 - 2.0 * near);
        let fade = (1.0 - (d.abs() / (LIST_REACH as f32 + 0.5)).powi(2)).clamp(0.0, 1.0) * self.intro;
        // Rows swing away to the right as they leave the selection, and
        // trail behind when the list is moving fast, like a chain being pulled.
        let trail = (self.scroll.vel() * d * 0.25).clamp(-14.0, 14.0).abs();
        let swing = d * d * 1.1 + trail + (1.0 - self.m.intro.pos) * 60.0;
        let pop = near * (SEL_POP + self.nudge * 6.0);
        let base = w - LIST_W + swing;
        let depth = self.depth(row);
        let x = (depth as f32).mul_add(INDENT, base) - pop;
        Some(Slot {
            row,
            y,
            rect: Rect::new(x, y - h * 0.5, w - x + 20.0, h),
            depth,
            near,
            lit,
            // Everything but the selection steps back, so it stands alone.
            fade: fade * lit.mul_add(0.28, 0.72),
            hover: hover == Some(i),
            pop,
        })
    }

    fn push_list(&self, actors: &mut Vec<Actor>, frost: &ds::Frost, w: f32) {
        let hover = self.cursor.and_then(|(x, y)| self.row_at(x, y));
        let center = self.scroll.pos().round() as isize;
        let reach = LIST_REACH as isize;
        let slots: Vec<Option<Slot>> = ((center - reach)..=(center + reach)).map(|i| self.slot(i, w, hover)).collect();
        self.push_strings(actors, w);
        for slot in slots.iter().flatten() {
            if slot.fade <= 0.0 {
                continue;
            }
            match slot.row {
                Row::Series(s) => self.push_series_row(actors, slot, s, w),
                Row::Pack(p) => self.push_pack_row(actors, frost, slot, p, w),
                Row::Song { pack, song } => self.push_song_row(actors, frost, slot, &self.packs[pack].songs[song], w),
            }
        }
    }

    /// Row art for `path` at its own aspect, as tall as `r` (unless that
    /// would enlarge it past what it holds), its right end at `right`, washing
    /// in from its left. Returns where its left end is; `right` if none.
    #[allow(clippy::too_many_arguments)]
    fn push_art(&self, actors: &mut Vec<Actor>, path: &Path, r: Rect, right: f32, alpha: f32, wash: f32, z: i16) -> f32 {
        let Some(thumb) = self.thumb_of(path) else {
            return right;
        };
        let (tw, th) = (thumb.size.0.max(1) as f32, thumb.size.1.max(1) as f32);
        let aspect = tw / th;
        let shown = aspect.clamp(ART_ASPECT.0, ART_ASPECT.1);
        // Art too wide or too tall for a row shows its middle.
        let uv = if aspect > shown {
            let u = shown / aspect;
            [(1.0 - u) * 0.5, 0.0, (1.0 + u) * 0.5, 1.0]
        } else if aspect < shown {
            let v = aspect / shown;
            [0.0, (1.0 - v) * 0.5, 1.0, (1.0 + v) * 0.5]
        } else {
            [0.0, 0.0, 1.0, 1.0]
        };
        let most = th * (uv[3] - uv[1]) * ART_ZOOM / ds::device_scale()[1];
        let h = r.h.min(most);
        let art = Rect::new(right - h * shown, r.y + (r.h - h) * 0.5, h * shown, h);
        let alpha = alpha * thumb.shown.pos.clamp(0.0, 1.0);
        ds::image_fade(actors, &thumb.key, art, ROW_RADIUS, uv, alpha, [0.0, 0.0, art.w * wash, 1.0], z);
        art.x
    }

    /// The glow that calls out the selection, rising with it.
    fn push_glow(&self, actors: &mut Vec<Actor>, s: &Slot) {
        if s.lit > 0.01 {
            let glow = (0.5 + self.pulse * 0.3 + self.nudge * 0.25) * s.fade * s.lit;
            ds::glow_rounded(actors, s.rect, ROW_RADIUS, self.accent, 18.0, glow, 3);
        }
    }

    /// A series: a section header. An opaque slab, not glass, in capitals,
    /// with its first packs' banners fanned like a hand of cards.
    fn push_series_row(&self, actors: &mut Vec<Actor>, s: &Slot, series: usize, w: f32) {
        let (r, a) = (s.rect, s.fade);
        let info = &self.series[series];
        self.push_glow(actors, s);
        let slab = ds::mix(ds::mix(ds::BG, self.accent, 0.12), self.accent, s.lit);
        ds::rounded_vfade(actors, r, ROW_RADIUS, ds::with_alpha(slab, a), 0.97, 0.9, 4);
        // Light along the top edge, as on a raised header.
        ds::rim(actors, r, ROW_RADIUS, 1.0, ds::with_alpha(ds::mix(self.accent, ds::TEXT, 0.4 + s.lit * 0.6), a), 0.8, 0.0, 5);
        if s.lit > 0.01 {
            ds::rounded_fade(actors, r, ROW_RADIUS, [1.0, 1.0, 1.0, s.lit * a], [40.0, 0.0, r.w, 0.2], 5);
        }
        // The fan: the first pack in front, the others behind and smaller.
        let arts = self.row_art(s.row);
        let card_h = (r.h - 16.0).max(1.0);
        let mut right = w - 10.0;
        let mut left = right;
        for (n, path) in arts.iter().enumerate() {
            let Some(thumb) = self.thumb_of(path) else {
                continue;
            };
            let scale = 1.0 - n as f32 * 0.14;
            let ch = card_h * scale;
            let aspect = (thumb.size.0.max(1) as f32 / thumb.size.1.max(1) as f32).clamp(ART_ASPECT.0, ART_ASPECT.1);
            let card = Rect::new(right - ch * aspect, s.y - ch * 0.5, ch * aspect, ch);
            let z = 8 - n as i16;
            if n == 0 {
                ds::shadow_rounded(actors, card, ROW_RADIUS, 6.0, 1.5, 0.55 * a * thumb.shown.pos.clamp(0.0, 1.0), z);
            }
            self.push_art(actors, path, card, card.x + card.w, a * (1.0 - n as f32 * 0.25), if n == 0 { 0.0 } else { 0.5 }, z);
            left = left.min(card.x);
            right = card.x + card.w * 0.42;
        }
        let ink = ds::mix(ds::TEXT, ds::ink_on(self.accent), s.lit);
        let sub = ds::mix(ds::TEXT_DIM, ds::ink_on(self.accent), s.lit);
        Self::chevron(actors, r.x + RAIL_IN, s.y, self.open_series == Some(series), ds::mix(self.accent, ink, s.lit), a);
        let tx = r.x + 26.0;
        let fit = left - tx - 10.0;
        Label::new(&info.name.to_uppercase(), s.near.mul_add(2.0, 16.0), ink).bold().alpha(a).fit(fit)
            .draw(actors, tx, s.y - 7.5, 10);
        Label::new(&format!("{} packs  ·  {} songs", info.packs.len(), info.songs), ds::LABEL, sub).alpha(a * 0.9).fit(fit)
            .draw(actors, tx, s.y + 10.5, 10);
    }

    /// A pack: a pane of glass with its banner washing in from the right.
    /// Closed, it is a stack of cards; open, they are dealt out below it.
    fn push_pack_row(&self, actors: &mut Vec<Actor>, frost: &ds::Frost, s: &Slot, p: usize, w: f32) {
        let (r, a) = (s.rect, s.fade);
        let open = self.open_pack == Some(p);
        self.push_glow(actors, s);
        if !open {
            for (k, shade) in [(2.0, 0.42), (1.0, 0.6)] {
                let card = Rect::new(r.x + k * 6.0, r.y + k * 3.5, r.w, r.h);
                ds::panel(actors, card, ROW_RADIUS, ds::with_alpha(ds::mix(ds::BG, ds::TEXT, 0.16), a * shade), 3);
                ds::rim(actors, card, ROW_RADIUS, 1.0, ds::with_alpha(ds::TEXT, a * shade * 0.35), 0.0, 1.0, 3);
            }
        }
        ds::glass(actors, frost, r, ROW_RADIUS, a * (1.0 - s.lit * 0.85), if s.hover { 1.0 } else { 0.0 }, 4);
        if s.lit > 0.01 {
            ds::panel(actors, r, ROW_RADIUS, ds::with_alpha(self.accent, a * s.lit), 4);
            ds::rounded_fade(actors, r, ROW_RADIUS, [1.0, 1.0, 1.0, s.lit * a], [40.0, 0.0, r.w, 0.22], 5);
        }
        let art = self.row_art(s.row);
        let left = art.first().map_or(w, |path| self.push_art(actors, path, r, w + ROW_RADIUS, a * s.lit.mul_add(0.25, 0.75), 0.6, 6));
        let ink = ds::mix(ds::TEXT, ds::ink_on(self.accent), s.lit);
        let sub = ds::mix(ds::TEXT_DIM, ds::ink_on(self.accent), s.lit);
        Self::chevron(actors, r.x + RAIL_IN, s.y, open, ds::mix(self.accent, ink, s.lit), a);
        let tx = r.x + 26.0;
        // Names run over the banner's faded end; a halo keeps them legible.
        let fit = (w - 14.0 - tx).min(left + (w - left) * 0.55 - tx).max(60.0);
        let dark = s.lit < 0.5 || ds::ink_on(self.accent)[0] > 0.5;
        halo(actors, &self.packs[p].name, s.near.mul_add(2.0, ds::BODY + 0.5), ink, true, tx, s.y - 7.5, a, fit, dark);
        halo(actors, &format!("{} songs", self.playable[p].len()), ds::LABEL, sub, false, tx, s.y + 10.5, a * 0.9, fit, dark);
    }

    /// A song: dealt out under its pack, its level leading, its banner
    /// washing in from the right.
    fn push_song_row(&self, actors: &mut Vec<Actor>, frost: &ds::Frost, s: &Slot, song: &SongData, w: f32) {
        let (r, a) = (s.rect, s.fade);
        self.push_glow(actors, s);
        ds::glass(actors, frost, r, ROW_RADIUS, a * (1.0 - s.lit * 0.85), if s.hover { 1.0 } else { 0.0 }, 4);
        if s.lit > 0.01 {
            // A deep wash of the accent, brightest at the leading edge.
            let deep = ds::mix(ds::BG, self.accent, 0.3);
            ds::panel(actors, r, ROW_RADIUS, ds::with_alpha(deep, 0.94 * a * s.lit), 4);
            ds::rounded_fade(actors, r, ROW_RADIUS, ds::with_alpha(self.accent, a * s.lit), [0.0, 0.45, r.w * 0.6, 0.0], 5);
        }
        let art = self.row_art(s.row);
        let left = art.first().map_or(w, |path| self.push_art(actors, path, r, w + ROW_RADIUS, a * s.lit.mul_add(0.3, 0.7), 0.6, 6));
        if s.lit > 0.01 {
            ds::outline(actors, r, ROW_RADIUS, 1.5, ds::with_alpha(ds::mix(self.accent, ds::TEXT, 0.35), a * s.lit), 8);
            // A glint across the row each time the cursor lands.
            let glint = Rect::new(r.x + (1.0 - self.nudge) * r.w, r.y, 46.0, r.h);
            ds::panel(actors, glint, ROW_RADIUS, [1.0, 1.0, 1.0, self.nudge * 0.3 * a * s.lit], 8);
        }
        // The level you would play, leading the row in its difficulty colour.
        let mut tx = r.x + 12.0;
        if let Some(slot) = self.steps_for(song)
            && let Some(chart) = song.chart_for_steps_index(CHART_TYPE, slot)
        {
            let color = difficulty_color(slot);
            let size = r.h - 12.0;
            let tag = Rect::new(r.x + 6.0, s.y - size * 0.5, size, size);
            ds::panel(actors, tag, ROW_RADIUS - 2.0, ds::with_alpha(color, a), 9);
            Label::new(&chart.meter.to_string(), size * 0.5, ds::ink_on(color)).bold().alpha(a).align(Align::Center)
                .draw(actors, tag.x + tag.w * 0.5, s.y, 10);
            tx = tag.x + tag.w + 10.0;
        }
        let fit = (w - 14.0 - tx).min(left + (w - left) * 0.55 - tx).max(60.0);
        let spread = s.near.mul_add(4.5, 7.5);
        let sub = ds::mix(ds::TEXT_DIM, ds::TEXT, s.lit * 0.55);
        halo(actors, &song.title, s.near.mul_add(5.0, ds::BODY), ds::TEXT, s.lit > 0.5, tx, s.y - spread, a, fit, true);
        halo(actors, &song.artist, s.near.mul_add(1.5, 10.5), sub, false, tx, s.y + spread + 1.0, a * 0.9, fit, true);
    }

    /// The stage for a series or pack: what is inside it.
    fn push_group(&self, actors: &mut Vec<Actor>, frost: &ds::Frost, row: Row) {
        let a = self.m.parts[0].pos.clamp(0.0, 1.0) * self.intro;
        let (kind, name, line) = match row {
            Row::Series(s) => {
                let series = &self.series[s];
                ("SERIES", series.name.clone(), format!("{} packs, {} songs", series.packs.len(), series.songs))
            }
            Row::Pack(p) => ("PACK", self.packs[p].name.clone(), format!("{} songs", self.playable[p].len())),
            Row::Song { .. } => return,
        };
        let banner = Rect::new(STAGE_X, 60.0, 306.0, 120.0);
        self.push_banner(actors, frost, banner, a);
        Label::new(kind, ds::LABEL, self.accent).bold().alpha(a).draw(actors, STAGE_X, 208.0, 10);
        Label::new(&name, 38.0, ds::TEXT).bold().alpha(a).fit(STAGE_W).draw(actors, STAGE_X, 238.0, 10);
        Label::new(&line, ds::HEADING, ds::TEXT_DIM).alpha(a).draw(actors, STAGE_X, 270.0, 10);
    }

    /// The selection's banner: a rounded image over a placeholder of the
    /// same shape, with a soft shadow.
    fn push_banner(&self, actors: &mut Vec<Actor>, frost: &ds::Frost, banner: Rect, a: f32) {
        // Art of another shape keeps it, fitted in the frame from the left.
        let dims = self.banner.as_deref().and_then(deadlib_assets::registry::texture_dims);
        let banner = dims.map_or(banner, |dims| {
            let aspect = (dims.w.max(1) as f32 / dims.h.max(1) as f32).clamp(ART_ASPECT.0, ART_ASPECT.1);
            let w = banner.w.min(banner.h * aspect);
            Rect::new(banner.x, banner.y, w, w / aspect)
        });
        ds::shadow_rounded(actors, banner, BANNER_RADIUS, 16.0, 6.0, 0.5 * a, 3);
        // A pane of glass the banner sits in, seen while it loads or if it is missing.
        ds::glass(actors, frost, banner, BANNER_RADIUS, a, 1.0, 4);
        if let Some(key) = &self.banner {
            ds::image(actors, key, banner, BANNER_RADIUS, [0.0, 0.0, 1.0, 1.0], self.art_alpha * a, 5);
        }
    }

    fn push_stage(&self, actors: &mut Vec<Actor>, frost: &ds::Frost) {
        let Some((song, chart, steps)) = self.chart() else {
            return;
        };
        let tone = difficulty_color(steps);
        // Opacity is clamped; the offset is not, so sections overshoot and settle.
        let part = |index: usize| self.m.parts[index].pos.clamp(0.0, 1.0) * self.intro;
        let lift = |index: usize| (1.0 - self.m.parts[index].pos) * 22.0;

        // Ghosted meter numeral, oversized behind everything.
        Label::new(&chart.meter.to_string(), 230.0, tone).bold().alpha(0.07 * part(0)).align(Align::Right)
            .draw(actors, STAGE_X + STAGE_W + 6.0, 112.0, 2);

        // Header: banner, title, artist and quick facts.
        let a = part(0);
        let banner = Rect::new(STAGE_X, 18.0 + lift(0), 204.0, 80.0);
        self.push_banner(actors, frost, banner, a);
        let tx = banner.x + banner.w + 16.0;
        let tw = STAGE_X + STAGE_W - tx;
        Label::new(&song.title, 30.0, ds::TEXT).bold().alpha(a).fit(tw).draw(actors, tx, 36.0 + lift(0), 10);
        Label::new(&song.artist, ds::BODY, ds::TEXT_DIM).alpha(a).fit(tw).draw(actors, tx, 62.0 + lift(0), 10);
        let bpm = song.formatted_chart_display_bpm(Some(chart)) + " BPM";
        ds::chip(actors, tx, 86.0 + lift(0), 92.0, &bpm, ds::with_alpha([0.0; 3], 0.45 * a), ds::TEXT, 6);

        // The difficulty accordion: a slanted box per chart, the chosen one
        // thrown open.
        let a = part(1);
        let mut bx = STAGE_X;
        for (slot, block, open) in self.difficulty_blocks() {
            let Some(other) = song.chart_for_steps_index(CHART_TYPE, slot) else {
                continue;
            };
            let block = Rect::new(block.x, block.y + lift(1), block.w, block.h);
            self.push_fold(actors, block, open, difficulty_color(slot), &other.difficulty, other.meter, a);
            bx = block.x + block.w + FOLD_GAP;
        }
        // Who made the chart, and what they called it.
        let author = [&chart.step_artist, &chart.description, &chart.chart_name]
            .into_iter()
            .find(|text| !text.trim().is_empty());
        let mut notes: Vec<&str> = [&chart.chart_name, &chart.description]
            .into_iter()
            .map(|text| text.trim())
            .filter(|text| !text.is_empty() && Some(*text) != author.map(|a| a.trim()))
            .collect();
        notes.dedup();
        let credit_w = STAGE_X + STAGE_W - bx - 8.0;
        if let Some(author) = author {
            let y = if notes.is_empty() { FOLD_Y } else { FOLD_Y - 7.0 } + lift(1);
            Label::new(author.trim(), ds::HEADING, ds::TEXT).bold().alpha(a).align(Align::Right).fit(credit_w)
                .draw(actors, STAGE_X + STAGE_W, y, 10);
        }
        if !notes.is_empty() {
            Label::new(&notes.join("  /  "), ds::LABEL, ds::TEXT_DIM).alpha(a).align(Align::Right).fit(credit_w)
                .draw(actors, STAGE_X + STAGE_W, FOLD_Y + 10.0 + lift(1), 10);
        }

        self.push_density(actors, frost, song, chart, tone, Rect::new(STAGE_X, 158.0 + lift(2), STAGE_W, DENSITY_H), part(2));
        let technique = Rect::new(STAGE_X, STANDING.y + lift(3), TECHNIQUE_W, STANDING.h);
        self.push_technique(actors, frost, chart, tone, technique, part(3));
        let standing = Rect::new(STANDING.x, STANDING.y + lift(4), STANDING.w, STANDING.h);
        board::draw(actors, &self.board_pane(), &self.m.board, frost, standing, part(4), self.t);
    }

    /// One box of the difficulty accordion, `open` (0-1) of the way from a
    /// dark slanted tab holding the meter to a lit slab in the difficulty's
    /// colour with its name, racing stripes and a glow on the beat.
    #[allow(clippy::too_many_arguments)]
    fn push_fold(&self, actors: &mut Vec<Actor>, r: Rect, open: f32, color: ds::Rgb, difficulty: &str, meter: u32, a: f32) {
        let lean = r.h * FOLD_LEAN;
        let lit = open * open * (3.0 - 2.0 * open);
        if lit > 0.01 {
            let glow = (0.45 + self.pulse * 0.3 + self.nudge * 0.35) * lit * a;
            ds::slant_glow(actors, r, lean, color, 10.0 + self.pulse * 4.0, glow, 3);
        }
        // Closed: a dark glassy tab in the colour; open: the colour itself,
        // brighter at the top.
        let closed = ds::with_alpha(ds::mix(ds::BG, color, 0.3), 0.88 * a);
        ds::slant(actors, r, lean, closed, 1.0, 1.0, 4);
        if lit > 0.0 {
            ds::slant(actors, r, lean, ds::with_alpha(color, lit * a), 1.0, 0.8, 4);
            // A gloss over the top half.
            let gloss = Rect::new(r.x + lean * 0.5, r.y, r.w, r.h * 0.48);
            ds::slant(actors, gloss, lean * 0.48, [1.0, 1.0, 1.0, 0.22 * lit * a], 1.0, 0.15, 5);
            // Racing stripes in from the left edge.
            for (dx, w, k) in [(7.0, 4.0, 0.85), (14.0, 2.0, 0.55)] {
                let stripe = Rect::new(r.x + dx, r.y, w, r.h);
                ds::slant(actors, stripe, lean, [1.0, 1.0, 1.0, k * lit * a], 1.0, 1.0, 6);
            }
        }
        ds::slant_outline(actors, r, lean, 1.0, ds::with_alpha(ds::mix(color, ds::TEXT, 0.4), (0.35 + 0.4 * lit) * a), 7);

        let cy = r.y + r.h * 0.5;
        let ink = ds::mix(color, ds::ink_on(color), lit);
        // The meter slides from the middle to the right end as the box opens.
        let size = (25.0 - ds::HEADING).mul_add(lit, ds::HEADING);
        let text = meter.to_string();
        let half = text.len() as f32 * size * 0.29;
        let (closed_x, open_x) = (r.x + r.w * 0.5, r.x + r.w - lean * 0.5 - 11.0 - half);
        let mx = (open_x - closed_x).mul_add(lit, closed_x);
        Label::new(&text, size, ink).bold().alpha(a).align(Align::Center).draw(actors, mx, cy, 10);
        let name = lit.powi(3);
        if name > 0.02 {
            let nx = r.x + lean * 0.5 + 22.0;
            Label::new(&ds::difficulty_name(difficulty).to_uppercase(), ds::LABEL, ds::ink_on(color)).bold()
                .alpha(name * a).fit(r.w - 64.0).draw(actors, nx, cy, 10);
        }
    }

    fn board_pane(&self) -> board::Pane<'_> {
        board::Pane {
            boards: self.info.boards.as_ref(),
            asked: self.info.asked,
            own: &self.info.own,
            pick: self.board_pick,
        }
    }

    /// Show `kind` on the standing pane, and keep it for later songs.
    fn pick_board(&mut self, kind: board::Kind) {
        if self.board_pane().shown() != kind {
            self.m.board.restart(false);
        }
        self.board_pick = Some(kind);
    }

    fn cycle_board(&mut self) {
        let pane = self.board_pane();
        let tabs = pane.tabs();
        let at = tabs.iter().position(|k| *k == pane.shown()).unwrap_or(0);
        if let Some(next) = tabs.get((at + 1) % tabs.len().max(1)).copied() {
            self.pick_board(next);
        }
    }

    /// The hero of the stage: how dense the chart is from start to finish.
    #[allow(clippy::too_many_arguments)]
    fn push_density(&self, actors: &mut Vec<Actor>, frost: &ds::Frost, song: &SongData, chart: &ChartData, tone: ds::Rgb, area: Rect, a: f32) {
        ds::glass_card(actors, frost, area, a, 2);
        // Figures count up and a scan line crosses the plot as the stage arrives.
        let rise = self.m.parts[2].pos.clamp(0.0, 1.0);
        Label::new("DENSITY", ds::LABEL, ds::TEXT_FAINT).bold().alpha(a).draw(actors, area.x + ds::PAD, area.y + 16.0, 10);
        // Headline figures read right to left: the biggest number last.
        let stream = if chart.total_measures == 0 { 0.0 } else { chart.total_streams as f32 / chart.total_measures as f32 };
        let figures = [
            (format!("{:.0}%", stream * 100.0 * rise), "stream"),
            (format!("{:.1}", self.info.average_nps * rise), "avg NPS"),
            (format!("{:.1}", chart.max_nps as f32 * rise), "peak NPS"),
        ];
        let mut fx = area.x + area.w - ds::PAD;
        for (value, unit) in figures.iter().rev() {
            Label::new(unit, ds::LABEL, ds::TEXT_DIM).alpha(a).align(Align::Right).draw(actors, fx, area.y + 17.0, 10);
            fx -= unit.len() as f32 * 5.6 + 6.0;
            Label::new(value, ds::HEADING, ds::TEXT).bold().alpha(a).align(Align::Right).draw(actors, fx, area.y + 16.0, 10);
            fx -= value.len() as f32 * 9.5 + 16.0;
        }

        let plot = Rect::new(area.x + ds::PAD + 26.0, area.y + 36.0, area.w - ds::PAD * 2.0 - 26.0, CHART_H);
        let Some(graph) = &self.info.chart else {
            Label::new("No step data", ds::LABEL, ds::TEXT_DIM).alpha(a).align(Align::Center)
                .draw(actors, plot.x + plot.w * 0.5, plot.y + plot.h * 0.5, 10);
            return;
        };
        // Gridlines at the ceiling, its half and the baseline, labelled in NPS.
        for (fraction, strength) in [(1.0, 0.1), (0.5, 0.1), (0.0, 0.22)] {
            let y = plot.y + plot.h * (1.0 - fraction);
            ds::quad(actors, Rect::new(plot.x, y, plot.w, 1.0), ds::with_alpha(ds::TEXT, strength * a), 5);
            Label::new(&format!("{:.0}", graph.ceiling * fraction), 10.0, ds::TEXT_FAINT).alpha(a).align(Align::Right)
                .draw(actors, plot.x - 6.0, y, 10);
        }
        ds::mesh(actors, &graph.fill, plot.x, plot.y, plot.w, plot.h, a, 6);
        ds::mesh(actors, &graph.line, plot.x, plot.y, plot.w, plot.h, a, 7);
        if rise < 0.995 {
            let scan = Rect::new(plot.x + plot.w * rise, plot.y, 2.0, plot.h);
            ds::glow_rounded(actors, scan, 1.0, tone, 10.0, (1.0 - rise) * a, 8);
            ds::panel(actors, scan, 1.0, ds::with_alpha(ds::TEXT, (1.0 - rise) * a), 9);
        }
        // The average as a dashed line, so the peaks read against it.
        let average_y = plot.y + plot.h * (1.0 - (self.info.average_nps / graph.ceiling).min(1.0));
        let mut dash = plot.x;
        while dash < plot.x + plot.w {
            ds::quad(actors, Rect::new(dash, average_y, 5.0, 1.0), ds::with_alpha(ds::TEXT, 0.45 * a), 8);
            dash += 10.0;
        }
        // The preview's playhead rides the line, back to the start as it loops.
        if let Some(at) = self.preview_second(song) {
            let x = ((at - chart.first_second) / (song.precise_last_second() - chart.first_second).max(1.0)).clamp(0.0, 1.0) * plot.w;
            let y = graph.height_at(x);
            let dot = Rect::new(plot.x + x - 3.5, plot.y + y - 3.5, 7.0, 7.0);
            ds::quad(actors, Rect::new(plot.x + x - 0.5, plot.y + y, 1.0, plot.h - y), ds::with_alpha(tone, 0.35 * a), 7);
            ds::glow_rounded(actors, dot, 3.5, tone, 8.0, (0.6 + self.pulse * 0.3) * a, 8);
            ds::panel(actors, dot, 3.5, ds::with_alpha(ds::TEXT, a), 9);
        }

        // Time axis: a tick each half minute, labelled at the ends.
        let (first, last) = (chart.first_second, song.precise_last_second());
        let span = (last - first).max(1.0);
        let axis_y = plot.y + plot.h + 4.0;
        let mut mark = 30.0;
        while mark < span {
            ds::quad(actors, Rect::new(plot.x + mark / span * plot.w, axis_y - 4.0, 1.0, 4.0), ds::with_alpha(ds::TEXT, 0.25 * a), 6);
            mark += 30.0;
        }
        Label::new("0:00", 10.0, ds::TEXT_FAINT).alpha(a).draw(actors, plot.x, axis_y + 8.0, 10);
        Label::new(&clock(span), 10.0, ds::TEXT_FAINT).alpha(a).align(Align::Right)
            .draw(actors, plot.x + plot.w, axis_y + 8.0, 10);
        if !chart.simple_breakdown.is_empty() {
            Label::new(&chart.simple_breakdown, ds::LABEL, ds::TEXT_DIM).alpha(a).align(Align::Center).fit(plot.w - 80.0)
                .draw(actors, plot.x + plot.w * 0.5, axis_y + 8.0, 10);
        }
    }

    /// The chart's make-up, then technique as a share of its steps, so charts
    /// compare fairly.
    fn push_technique(&self, actors: &mut Vec<Actor>, frost: &ds::Frost, chart: &ChartData, tone: ds::Rgb, area: Rect, a: f32) {
        ds::glass_card(actors, frost, area, a, 2);
        let rise = self.m.parts[3].pos.clamp(0.0, 1.0);
        let (left, right) = (area.x + ds::PAD, area.x + area.w - ds::PAD);
        // What the chart is made of, as figures heading the card: the step
        // total is also what every technique bar below is a share of.
        let s = &chart.stats;
        let column = (right - left) / 4.0;
        for (n, (count, unit)) in [(s.total_steps, "steps"), (s.holds, "holds"), (s.mines, "mines"), (s.rolls, "rolls")]
            .into_iter()
            .enumerate()
        {
            let x = left + n as f32 * column;
            Label::new(&format!("{:.0}", count as f32 * rise), 13.0, ds::TEXT).bold().alpha(a).fit(column - 3.0)
                .draw(actors, x, area.y + 18.0, 10);
            Label::new(unit, 10.0, ds::TEXT_DIM).alpha(a).draw(actors, x, area.y + 31.0, 10);
        }
        ds::quad(actors, Rect::new(left, area.y + 42.0, right - left, 1.0), ds::with_alpha(ds::TEXT, 0.08 * a), 5);
        let steps = chart.stats.total_steps.max(1) as f32;
        let t = &chart.tech_counts;
        let items = [
            ("Crossovers", t.crossovers),
            ("Footswitches", t.footswitches),
            ("Sideswitches", t.sideswitches),
            ("Jacks", t.jacks),
            ("Brackets", t.brackets),
            ("Jumps", chart.stats.jumps),
        ];
        let (bar_x, bar_end) = (left + 74.0, right - 28.0);
        for (n, (name, count)) in items.into_iter().enumerate() {
            let y = area.y + 54.0 + n as f32 * 12.6;
            let share = (count as f32 / steps / TECH_FULL_SHARE).clamp(0.0, 1.0) * rise;
            Label::new(name, 10.5, ds::TEXT_DIM).alpha(a).draw(actors, left, y, 10);
            let track = Rect::new(bar_x, y - 2.0, bar_end - bar_x, 4.0);
            let mut back = ds::SURFACE_RAISED;
            back[3] *= a;
            ds::panel(actors, track, 2.0, back, 6);
            if share > 0.0 {
                ds::panel(actors, Rect::new(track.x, track.y, (track.w * share).max(4.0), 4.0), 2.0, ds::with_alpha(tone, a), 7);
            }
            Label::new(&format!("{:.0}", count as f32 * rise), 10.5, ds::TEXT).bold().alpha(a).align(Align::Right)
                .draw(actors, right, y, 10);
        }
    }
}
