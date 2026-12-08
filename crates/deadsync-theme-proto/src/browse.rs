//! Song browser: a collapsible carousel (series, then packs, then songs)
//! down the right and a stage for the selected chart on the left covering
//! what the chart does, the player's score and how they compare.

use crate::design::{self as ds, Align, Label, Rect, graph};
use crate::{Pointer, ProtoEffect, ProtoRuntimeRequest, ProtoScreen, act};
use deadlib_present::actors::Actor;
use deadlib_present::space::{screen_height, screen_width};
use deadsync_chart::{ChartData, SongData, SongPack};
use deadsync_input::{InputEvent, VirtualAction};
use deadsync_profile::PlayerSide;
use crate::board;
use crate::field::{self, FieldNotes, FieldOptions, FieldSkin};
use deadsync_score::{CachedPlayerLeaderboardData, Grade};
use deadsync_theme::{AudioCut, ThemeEffect};
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod aurora;
mod group_stage;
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
/// Pointer input left of this belongs to the stage, never the wheel, even
/// where the selected row pops out over the gap.
const LIST_EDGE: f32 = STAGE_X + STAGE_W + 12.0;
const STAGE_X: f32 = 28.0;
const STAGE_W: f32 = 454.0;
const CHART_H: f32 = 84.0;
/// A technique that makes up this share of a chart's steps fills its meter.
const TECH_FULL_SHARE: f32 = 0.2;
/// The density card: its plot and axis labels end 18px above its foot.
const DENSITY_H: f32 = 150.0;
/// The chart preview's card, beside the density card at its height.
const FIELD_W: f32 = 112.0;
/// The density graph's share of the card it shares with the preview field.
const DENSITY_W: f32 = STAGE_W - FIELD_W;
/// Charts whose notes are kept, newest last.
const NOTES_KEPT: usize = 8;
/// After a song's preview is asked for, music heard this soon is still the
/// last song's.
const MUSIC_SWITCH: f32 = 0.15;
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
    /// The slab's extra lean, following how fast it travels.
    skew: ds::Body,
    /// The preview's loudness in each band, and overall, eased.
    bands: [ds::Body; crate::sound::BANDS],
    level: ds::Body,
    /// How firmly the music holds the threads: 0 before it is heard.
    grip: ds::Body,
    /// Focus rings on the difficulty bar and the board's tabs.
    ring: [ds::Body; 2],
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
    /// The chart preview waking as its music starts, and settling as it stops.
    live: ds::Body,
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
    /// How the chart preview's notes travel at the player's speed.
    travel: field::Travel,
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
    /// The slab's centre last frame, for its speed.
    slab_at: Option<f32>,
    skew: f32,
    ring: [f32; 2],
    focus: Focus,
    t: f32,
    /// Seconds since this song's preview music was asked for.
    preview: Option<f32>,
    /// The host's music position this frame, and where the preview is in
    /// the song once that is this song's music: seconds into the file.
    music: Option<f32>,
    heard: Option<f32>,
    /// The chart preview: the player's options and noteskin, and the notes
    /// of recently shown charts by hash (`None` for one that did not load).
    field_options: FieldOptions,
    field_skin: Option<FieldSkin>,
    field_notes: Vec<(String, Option<Arc<FieldNotes>>)>,
    notes_asked: Option<String>,
    live: f32,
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
            slab_at: None,
            skew: 0.0,
            ring: [0.0; 2],
            focus: Focus::Wheel,
            t: 0.0,
            preview: None,
            music: None,
            heard: None,
            field_options: FieldOptions::default(),
            field_skin: None,
            field_notes: Vec::new(),
            notes_asked: None,
            live: 0.0,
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
const FOLD_CLOSED: (f32, f32) = (42.0, 32.0);
const FOLD_OPEN: (f32, f32) = (150.0, 32.0);
const FOLD_GAP: f32 = 0.0;
const FOLD_LEAN: f32 = ds::SLANT;
/// How the accordion eases between choices: critically damped, unhurried
/// enough that the slab is seen to travel.
const FOLD_FEEL: ds::Feel = ds::Feel { hz: 5.0, damping: 1.0 };

/// Where keyboard and pad input goes: the wheel, or a control on the stage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Focus {
    #[default]
    Wheel,
    Steps,
    Board,
}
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
        // The player's options are read once a visit; the host keeps their
        // noteskin ready (and reloads it only if it changed or went missing).
        self.field_options = FieldOptions::from_profile();
        let skin = ThemeEffect::Runtime(ProtoRuntimeRequest::LoadNoteskin { name: self.field_options.noteskin.clone() });
        let scan = if self.loaded {
            self.settle = Some(0.0);
            ThemeEffect::None
        } else if self.scanning {
            ThemeEffect::None
        } else {
            self.scanning = true;
            ThemeEffect::Runtime(ProtoRuntimeRequest::ScanLibrary)
        };
        ThemeEffect::batch(vec![scan, skin])
    }

    /// Host report: the noteskin asked for with `LoadNoteskin` is ready to
    /// draw, or `None` if it would not load.
    pub fn field_skin_ready(&mut self, skin: Option<FieldSkin>) {
        if let Some(skin) = skin {
            self.field_skin = Some(skin);
        }
    }

    /// Host report: the notes of chart `hash`, or `None` if they would not load.
    pub fn chart_notes_ready(&mut self, hash: String, notes: Option<FieldNotes>) {
        if self.notes_asked.as_deref() == Some(hash.as_str()) {
            self.notes_asked = None;
        }
        self.field_notes.retain(|(known, _)| *known != hash);
        if self.field_notes.len() >= NOTES_KEPT {
            self.field_notes.remove(0);
        }
        self.field_notes.push((hash, notes.map(Arc::new)));
    }

    pub const fn field_options(&self) -> &FieldOptions {
        &self.field_options
    }

    pub fn set_field_options(&mut self, options: FieldOptions) {
        self.field_options = options;
        self.gather();
    }

    /// Host report: the music's position, seconds into its file, before each
    /// update; `None` without audio.
    pub fn set_music_time(&mut self, seconds: Option<f32>) {
        self.music = seconds;
    }

    /// The selected song's preview window, `(start, length)` in seconds of
    /// its music, as it is asked to play.
    pub fn preview_window(&self) -> Option<(f32, f32)> {
        let (_, song) = self.song()?;
        song.music_path.as_ref()?;
        Some((song.sample_start.unwrap_or(0.0), song.sample_length.unwrap_or(12.0).max(1.0)))
    }

    /// The music's position if it is this song's preview playing: inside its
    /// window, and not in the moment the last song's music is still heard.
    fn hear(&self) -> Option<f32> {
        let asked = self.preview?;
        let at = self.music?;
        let (start, length) = self.preview_window()?;
        (asked >= MUSIC_SWITCH && (start - 0.5..=start + length + 1.5).contains(&at)).then_some(at)
    }

    /// The notes of the chart on the stage, once loaded.
    fn notes(&self) -> Option<&FieldNotes> {
        self.field_notes.iter().find(|(hash, _)| *hash == self.info.hash).and_then(|(_, notes)| notes.as_deref())
    }

    /// The chart on the stage's notes, if they have not been asked for.
    fn want_notes(&mut self) -> Option<ProtoRuntimeRequest> {
        if self.settle.is_some() || self.info.hash.is_empty() || self.notes_asked.is_some() {
            return None;
        }
        if self.field_notes.iter().any(|(hash, _)| *hash == self.info.hash) {
            return None;
        }
        let (song, _, _) = self.chart()?;
        let request = ProtoRuntimeRequest::LoadChartNotes {
            simfile: song.simfile_path.clone(),
            chart_hash: self.info.hash.clone(),
        };
        self.notes_asked = Some(self.info.hash.clone());
        Some(request)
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
        let width = DENSITY_W - ds::PAD * 2.0 - 26.0;
        let chart_mesh = ds::area_chart(&samples, first, last, width, CHART_H, difficulty_color(steps));
        let average_nps = chart.stats.total_steps as f32 / (last - first).max(1.0);
        let travel = self.field_options.travel(song, chart);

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
            travel,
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

    /// Where the preview is in the song, in song seconds: the music's own
    /// position, so everything timed by it is in step with what is heard.
    fn preview_second(&self) -> Option<f32> {
        self.heard
    }

    fn beat_pulse(&mut self, dt: f32) -> f32 {
        let Some(time) = self.heard else {
            return ds::approach(self.pulse, 0.0, ds::GLIDE, dt);
        };
        // The chart's own clock once its notes are in; the song's tempo until then.
        let beat = match self.notes() {
            Some(notes) => notes.beat_at(time),
            None => {
                let Some((_, song)) = self.song() else {
                    return 0.0;
                };
                (time + song.offset) * (song.max_bpm as f32 / 60.0)
            }
        };
        (-beat.rem_euclid(1.0) * 5.0).exp()
    }

    pub fn update(&mut self, dt: f32) -> ProtoEffect {
        crate::perf::section("update", || self.update_inner(dt))
    }

    fn update_inner(&mut self, dt: f32) -> ProtoEffect {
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
        // The stage's controls exist only for a song.
        if open.is_none() {
            self.focus = Focus::Wheel;
        }
        let focus = self.focus;
        let m = &mut self.m;
        m.intro.step(1.0, ds::SMOOTH, dt);
        let mut lead = 1.0;
        for part in &mut m.parts {
            part.step(lead, ds::LIVELY, dt);
            lead = part.pos.clamp(0.0, 1.0);
        }
        m.nudge.step(0.0, ds::LIVELY, dt);
        for (slot, body) in m.fold.iter_mut().enumerate() {
            body.step(if Some(slot) == open { 1.0 } else { 0.0 }, FOLD_FEEL, dt);
        }
        for (body, zone) in m.ring.iter_mut().zip([Focus::Steps, Focus::Board]) {
            body.step(if focus == zone { 1.0 } else { 0.0 }, ds::TIGHT, dt);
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
        self.ring = m.ring.map(|body| body.pos.clamp(0.0, 1.0));
        self.art_alpha = m.art.pos.clamp(0.0, 1.0);
        self.backdrop_alpha = m.backdrop.pos.clamp(0.0, 1.0);
        self.accent = m.accent.map(|body| body.pos.clamp(0.0, 1.0));
        self.look = m.look.map(|body| body.pos);
        if let Some(asked) = self.preview.as_mut() {
            *asked += dt;
        }
        self.heard = self.hear();
        let live = self.heard.is_some() && self.notes().is_some();
        self.m.live.step(if live { 1.0 } else { 0.0 }, ds::SMOOTH, dt);
        self.live = self.m.live.pos.clamp(0.0, 1.0);
        self.pulse = self.beat_pulse(dt);
        self.step_sound(dt);
        // The slab leans into its travel, and straightens as it lands.
        let at = self.slab().map(|(r, _, _)| r.x + r.w * 0.5);
        let speed = match (at, self.slab_at) {
            (Some(now), Some(then)) if dt > 0.0 && (now - then).abs() < 60.0 => (now - then) / dt,
            _ => 0.0,
        };
        self.slab_at = at;
        self.m.skew.step((speed * 0.01).clamp(-9.0, 9.0), ds::TIGHT, dt);
        self.skew = self.m.skew.pos;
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
        let mut effects = Vec::new();
        if self.loaded {
            effects.extend(self.want_art().map(ThemeEffect::Runtime));
        }
        if let Some(left) = self.settle.as_mut() {
            *left -= dt;
            if *left <= 0.0 {
                self.settle = None;
                effects.push(self.selection_effect());
            }
        }
        if self.loaded {
            effects.extend(self.want_notes().map(ThemeEffect::Runtime));
        }
        ThemeEffect::batch(effects)
    }

    fn select(&mut self, row: usize) {
        if row != self.sel && row < self.rows.len() {
            self.focus = Focus::Wheel;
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
            if self.focus == Focus::Steps && matches!(self.row(), Some(Row::Song { .. })) {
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
        if matches!(ev.action, A::p1_back | A::p2_back) && self.focus != Focus::Wheel {
            self.focus = Focus::Wheel;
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
            // Up and down run the wheel, or hop between the stage's controls.
            _ if vertical(ev.action) != 0 => match self.focus {
                Focus::Wheel => {
                    self.hold_v.press(ev.action);
                    self.step(vertical(ev.action));
                }
                Focus::Steps if vertical(ev.action) > 0 && !self.board_pane().tabs().is_empty() => {
                    self.focus = Focus::Board;
                }
                Focus::Board if vertical(ev.action) < 0 => self.focus = Focus::Steps,
                _ => {}
            },
            A::p1_start | A::p2_start => return self.confirm(),
            // Select cycles the standing pane's score type.
            A::p1_select | A::p2_select => self.cycle_board(),
            // The stage sits left of the wheel: left steps into it, and
            // right off its far end steps back out.
            _ if (left || right) && self.focus == Focus::Steps => {
                let last = self.song().and_then(|(_, song)| steps_available(song).last().copied());
                let at_end = self.chart().map(|(_, _, steps)| steps) == last;
                if right && at_end {
                    self.focus = Focus::Wheel;
                } else {
                    self.hold_h.press(ev.action);
                    self.shift_steps(right);
                }
            }
            _ if (left || right) && self.focus == Focus::Board => {
                let pane = self.board_pane();
                let tabs = pane.tabs();
                let at = tabs.iter().position(|k| *k == pane.shown()).unwrap_or(0);
                match (right, at + 1 >= tabs.len()) {
                    (true, true) => self.focus = Focus::Wheel,
                    (true, false) => self.pick_board(tabs[at + 1]),
                    (false, _) if at > 0 => self.pick_board(tabs[at - 1]),
                    _ => {}
                }
            }
            _ if left || right => match self.row() {
                Some(Row::Song { .. }) => {
                    if left {
                        self.focus = Focus::Steps;
                    }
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
        if x < LIST_EDGE || self.rows.is_empty() {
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
        let on_list = |x: f32| x >= LIST_EDGE;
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
        crate::perf::section("glass_scene", || self.push_glass_scene_inner(actors, w, h));
    }

    fn push_glass_scene_inner(&self, actors: &mut Vec<Actor>, w: f32, h: f32) {
        ds::quad(actors, Rect::new(0.0, 0.0, w, h), [ds::BG[0], ds::BG[1], ds::BG[2], 1.0], 0);
        self.push_backdrop_art(actors, w, h);
        self.push_light(actors, w, h, true);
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
        self.push_light(actors, w, h, false);
    }

    /// The song's colour hangs in the room as a few soft pools of light,
    /// each drifting on its own slow orbit and at its own depth, so the
    /// pointer and the wheel move them by different amounts. They breathe
    /// with the preview's beat and flare as a new song's art arrives.
    fn push_light(&self, actors: &mut Vec<Actor>, w: f32, h: f32, blurred: bool) {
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
        crate::perf::section("aurora", || self.push_aurora(actors, w, h, blurred));
    }

    pub fn push_actors(&self, actors: &mut Vec<Actor>) {
        crate::perf::frame();
        let w = screen_width();
        let h = screen_height();
        crate::perf::section("backdrop", || self.push_backdrop(actors, w, h));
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
        crate::perf::section("list", || self.push_list(actors, &frost, w));
        match self.row() {
            Some(Row::Song { .. }) => crate::perf::section("stage", || self.push_stage(actors, &frost)),
            Some(row) => crate::perf::section("group", || self.push_group(actors, &frost, row)),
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

        let a = part(1);
        let bx = self.push_accordion(actors, song, lift(1), a) + 10.0;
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

        // One card: the chart playing on the left, its density beside it.
        let card = Rect::new(STAGE_X, 158.0 + lift(2), STAGE_W, DENSITY_H);
        ds::glass_card(actors, frost, card, part(2), 2);
        let preview = Rect::new(card.x, card.y, FIELD_W, card.h);
        crate::perf::section("stage.field", || self.push_field(actors, preview, part(2)));
        let mut divider = graph::Sketch::with_capacity(6);
        divider.vline(card.x + FIELD_W, card.y + 14.0, card.y + card.h - 14.0, 0.0, ds::with_alpha(ds::TEXT, 0.13 * part(2)));
        divider.draw(actors, 5);
        crate::perf::section("stage.density", || self.push_density(actors, song, chart, tone, Rect::new(card.x + FIELD_W, card.y, DENSITY_W, card.h), part(2)));
        let technique = Rect::new(STAGE_X, STANDING.y + lift(3), TECHNIQUE_W, STANDING.h);
        self.push_technique(actors, frost, chart, tone, technique, part(3));
        let standing = Rect::new(STANDING.x, STANDING.y + lift(4), STANDING.w, STANDING.h);
        crate::perf::section("stage.board", || board::draw(actors, &self.board_pane(), &self.m.board, frost, standing, part(4), self.t));
        // Focus: a ring of light round the board's tabs.
        let pane = self.board_pane();
        if let Some(track) = board::tab_track(standing, pane.tabs().len()).filter(|_| self.ring[1] > 0.01) {
            let ring = Rect::new(track.x - 3.0, track.y - 3.0, track.w + 6.0, track.h + 6.0);
            let k = self.ring[1] * part(4);
            ds::glow_rounded(actors, ring, ring.h * 0.5, ds::TEXT, 6.0, 0.18 * k, 9);
            ds::outline(actors, ring, ring.h * 0.5, 1.5, ds::with_alpha(ds::TEXT, 0.85 * k), 9);
        }
    }

    /// The lit slab of the accordion as (rectangle, colour, strength): the
    /// boxes' rectangles and colours averaged by how open each is, so as one
    /// box closes and another opens the slab slides and stretches between
    /// them.
    fn slab(&self) -> Option<(Rect, ds::Rgb, f32)> {
        let blocks = self.difficulty_blocks();
        let total: f32 = blocks.iter().map(|b| b.2).sum();
        if total < 0.02 {
            return None;
        }
        let mut acc = [0.0_f32; 7];
        for (slot, r, open) in &blocks {
            let c = difficulty_color(*slot);
            for (k, v) in [r.x, r.w, r.y, r.h, c[0], c[1], c[2]].into_iter().enumerate() {
                acc[k] += v * open / total;
            }
        }
        Some((Rect::new(acc[0], acc[2], acc[1], acc[3]), [acc[4], acc[5], acc[6]], total.min(1.0)))
    }

    /// The difficulty selector: one slanted box. Every chart has a place
    /// along it; the chosen one's place is wide enough for its name, the
    /// others just hold their meters. As the choice moves, places trade
    /// width so the contents slide sideways, and the box's colour, a light
    /// pooled under the choice, slides and blends with them. Nothing in it
    /// moves vertically. Returns the box's right end.
    fn push_accordion(&self, actors: &mut Vec<Actor>, song: &SongData, dy: f32, a: f32) -> f32 {
        let places: Vec<(usize, Rect, f32)> = self
            .difficulty_blocks()
            .into_iter()
            .map(|(slot, r, open)| (slot, Rect::new(r.x, r.y + dy, r.w, r.h), open))
            .collect();
        let (Some(first), Some(last)) = (places.first(), places.last()) else {
            return STAGE_X;
        };
        let bx = Rect::new(first.1.x, first.1.y, last.1.x + last.1.w - first.1.x, first.1.h);
        let lean = bx.h * FOLD_LEAN;
        // The choice as one place: rectangles and colours averaged by
        // openness, so mid-change it sits between the two.
        let (light, color, k) = self.slab().unwrap_or((bx, ds::TEXT_DIM, 0.0));
        let centre = light.x - bx.x + light.w * 0.5;
        let flare = self.pulse.mul_add(0.25, 0.45) + self.nudge * 0.35;

        if crate::shade::enabled() {
            // One lit slab: base, light, gloss, stripes, rim and glow together.
            crate::shade::push(
                actors,
                bx,
                crate::shade::Shape::Slant(lean),
                crate::shade::Material::Slab {
                    lit: color,
                    base: ds::mix(ds::BG, color, 0.16),
                    alpha: 0.96 * a,
                    centre,
                    reach: light.w * 0.5,
                    open: k,
                    skew: self.skew,
                    pointer: -999.0,
                },
                24.0,
                1.0,
                crate::shade::Light { time: self.t, tilt: [0.0; 2], level: flare },
                4,
            );
        } else {
            ds::slant_glow(actors, bx, lean, color, self.pulse.mul_add(4.0, 10.0), flare * k * a, 3);
            // The box and its light in one mesh: the light (full colour across
            // the choice, falling away either side) composed over the dark base
            // per stop, so no two antialiased edges stack.
            let base = ds::mix(ds::BG, color, 0.18);
            let base_a = 0.94 * a;
            let reach = light.w * 0.5;
            let stops: Vec<(f32, [f32; 4])> = (0..=40)
                .map(|n| {
                    let x = n as f32 / 40.0 * bx.w;
                    let d = ((x - centre).abs() - reach * 0.75).max(0.0) / (reach * 0.9 + 20.0);
                    let s = (-d * d * 2.2).exp() * k * 0.95 * a;
                    let out_a = s.mul_add(1.0 - base_a, base_a);
                    let rgb: [f32; 3] = std::array::from_fn(|i| (color[i] * s + base[i] * base_a * (1.0 - s)) / out_a.max(1e-4));
                    (x, [rgb[0], rgb[1], rgb[2], out_a])
                })
                .collect();
            ds::slant_wash(actors, bx, lean, &stops, 4);
            // Gloss across the top half of the whole box.
            let gloss = Rect::new(bx.x + lean * 0.52, bx.y, bx.w, bx.h * 0.48);
            ds::slant(actors, gloss, lean * 0.48, [1.0, 1.0, 1.0, 0.13 * a], 1.0, 0.0, 6);
            // Racing stripes ride the choice's leading edge, leaning into travel.
            for (dx, w, s) in [(6.0, 3.5, 0.8), (12.5, 1.8, 0.5)] {
                let stripe = Rect::new(light.x + dx, bx.y, w, bx.h);
                ds::slant(actors, stripe, lean + self.skew, [1.0, 1.0, 1.0, s * k * a], 1.0, 1.0, 7);
            }
            ds::slant_outline(actors, bx, lean, 1.0, ds::with_alpha(ds::mix(color, ds::TEXT, 0.55), 0.55 * a), 8);
        }
        if self.ring[0] > 0.01 {
            let ring = Rect::new(bx.x - 4.0, bx.y - 4.0, bx.w + 8.0, bx.h + 8.0);
            let lean = ring.h * FOLD_LEAN;
            ds::slant_outline(actors, ring, lean, 1.5, ds::with_alpha(ds::TEXT, 0.85 * self.ring[0] * a), 9);
        }

        // Contents: each place's meter (and the choice's name), with a pip
        // of its colour beneath; all slide with the places.
        let ink = ds::ink_on(color);
        for (slot, r, open) in &places {
            let Some(chart) = song.chart_for_steps_index(CHART_TYPE, *slot) else {
                continue;
            };
            let lit = open * open * (3.0 - 2.0 * open);
            let own = difficulty_color(*slot);
            let cy = r.y + r.h * 0.5 - 1.0;
            let size = (22.0 - ds::HEADING).mul_add(lit, ds::HEADING);
            let text = chart.meter.to_string();
            let half = text.len() as f32 * size * 0.29;
            let (closed_x, open_x) = (r.x + lean * 0.5 + r.w * 0.5, r.x + r.w + lean * 0.5 - 14.0 - half);
            let mx = (open_x - closed_x).mul_add(lit, closed_x);
            Label::new(&text, size, ds::mix(own, ink, lit)).bold().alpha(a).align(Align::Center).draw(actors, mx, cy, 10);
            let pip = Rect::new(r.x + lean * 0.12 + r.w * 0.5 - 7.0, r.y + r.h - 5.0, 14.0, 2.0);
            ds::slant(actors, pip, lean * 0.06, ds::with_alpha(own, (1.0 - lit) * 0.9 * a), 1.0, 1.0, 9);
            let name = lit.powi(3);
            if name > 0.02 {
                Label::new(&ds::difficulty_name(&chart.difficulty).to_uppercase(), ds::LABEL, ink).bold()
                    .alpha(name * a).fit(r.w - 64.0).draw(actors, r.x + lean * 0.5 + 24.0, cy, 10);
            }
        }
        bx.x + bx.w + lean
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
    fn push_density(&self, actors: &mut Vec<Actor>, song: &SongData, chart: &ChartData, tone: ds::Rgb, area: Rect, a: f32) {
        // Figures count up and a scan line crosses the plot as the stage arrives.
        let rise = self.m.parts[2].pos.clamp(0.0, 1.0);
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
        // Gridlines at each round step of the NPS scale, labelled, and a
        // tick each half minute along the time axis.
        let (first, last) = (chart.first_second, song.precise_last_second());
        let span = (last - first).max(1.0);
        let frame = graph::Plot::new(plot, (0.0, span), (0.0, graph.scale.top));
        let axis_y = plot.y + plot.h + 4.0;
        let mut back = graph::Sketch::with_capacity(96);
        frame.grid(&mut back, &graph.scale, ds::with_alpha(ds::TEXT, 0.11 * a), ds::with_alpha(ds::TEXT, 0.3 * a));
        let mut mark = 30.0;
        while mark < span {
            back.vline(frame.px(mark), axis_y - 4.0, axis_y, 0.0, ds::with_alpha(ds::TEXT, 0.3 * a));
            mark += 30.0;
        }
        back.draw(actors, 5);
        frame.y_labels(actors, &graph.scale, 10.0, ds::TEXT_FAINT, a, 6.0, 10);
        graph::draw(actors, &graph.mesh, plot.x, plot.y, a, 6);
        if rise < 0.995 {
            let scan = Rect::new(plot.x + plot.w * rise, plot.y, 2.0, plot.h);
            ds::glow_rounded(actors, scan, 1.0, tone, 10.0, (1.0 - rise) * a, 8);
            ds::panel(actors, scan, 1.0, ds::with_alpha(ds::TEXT, (1.0 - rise) * a), 9);
        }
        // The average as a dashed line, so the peaks read against it; the
        // preview's playhead rides the line, back to the start as it loops.
        let mut over = graph::Sketch::with_capacity(320);
        let playhead = self.preview_second().map(|at| {
            let x = ((at - first) / span).clamp(0.0, 1.0) * plot.w;
            [plot.x + x, plot.y + graph.height_at(x)]
        });
        if let Some([x, y]) = playhead {
            over.vline(x, y, plot.y + plot.h, 1.0, ds::with_alpha(tone, 0.35 * a));
        }
        let average_y = frame.py(self.info.average_nps.min(graph.scale.top));
        over.dashes(plot.x, plot.x + plot.w, average_y, 1.0, 5.0, 5.0, ds::with_alpha(ds::TEXT, 0.45 * a));
        over.draw(actors, 7);
        if let Some([x, y]) = playhead {
            graph::marker(actors, x, y, 3.5, ds::with_alpha(ds::TEXT, a), tone, (0.6 + self.pulse * 0.3) * a, 8);
        }

        Label::new("0:00", 10.0, ds::TEXT_FAINT).alpha(a).draw(actors, plot.x, axis_y + 8.0, 10);
        Label::new(&clock(span), 10.0, ds::TEXT_FAINT).alpha(a).align(Align::Right)
            .draw(actors, plot.x + plot.w, axis_y + 8.0, 10);
        if !chart.simple_breakdown.is_empty() {
            Label::new(&chart.simple_breakdown, ds::LABEL, ds::TEXT_DIM).alpha(a).align(Align::Center).fit(plot.w - 80.0)
                .draw(actors, plot.x + plot.w * 0.5, axis_y + 8.0, 10);
        }
    }

    /// The chart in miniature, beside its density: gameplay's field drawn
    /// small with the player's noteskin, speed and mini, scrolling with the
    /// preview's music.
    fn push_field(&self, actors: &mut Vec<Actor>, area: Rect, a: f32) {
        let view = field::View {
            skin: self.field_skin.as_ref(),
            notes: self.notes(),
            travel: self.info.travel,
            options: &self.field_options,
            time: self.heard,
            idle_time: self.t,
            live: self.live,
        };
        field::push(actors, &view, area, a);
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
        let mut bars = graph::Sketch::with_capacity(400);
        bars.hline(left, right, area.y + 42.0, 0.0, ds::with_alpha(ds::TEXT, 0.13 * a));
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
            bars.track(track, share, 4.0, back, ds::with_alpha(tone, a));
            Label::new(&format!("{:.0}", count as f32 * rise), 10.5, ds::TEXT).bold().alpha(a).align(Align::Right)
                .draw(actors, right, y, 10);
        }
        bars.draw(actors, 6);
    }
}
