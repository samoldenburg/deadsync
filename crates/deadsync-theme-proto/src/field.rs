//! The chart in miniature: a small scrolling notefield of the selected chart,
//! drawn with the player's own noteskin beside the density graph while the
//! song's preview plays.
//!
//! It is gameplay's field at a smaller scale and nothing else: the card's
//! height stands for the 480-pixel gameplay field, so arrows, receptors and
//! the time a note takes to arrive are what the player will see in game with
//! the same speed, mini and reverse, only smaller. Receptors light, explode
//! and hold as notes reach them -- a perfect run of the chart -- timed to the
//! music the host is actually playing.
//!
//! The noteskin and the notes are made ready off the game thread by the host
//! ([`load_skin`], [`load_notes`]); this module only reads them. Pieces are
//! drawn with the engine's skin helpers (`deadsync_notefield::skin_draw`), the
//! ones Simply Love's previews use.

use std::cell::RefCell;
use std::path::Path;
use std::sync::Arc;

use deadlib_present::actors::Actor;
use deadlib_render_core::SamplerDesc;
use deadsync_assets::noteskin::{Noteskin, SpriteSlot, SpriteSource, Style};
use deadsync_chart::{ChartData, GameplayChartData, SongData};
use deadsync_core::note::NoteType;
use deadsync_notefield::ModelMeshCache;
use deadsync_notefield::skin_draw as draw;
use deadsync_profile::{NoCmodAlternative, PlayerSide, ScrollOption};
use deadsync_rules::scroll::ScrollSpeedSetting;
use deadsync_rules::timing::TimingData;
use deadlib_image::RgbaImage;

use crate::design::{self as ds, Rect};

/// Singles: the only style the song list shows.
const LANES: usize = 4;
const CHART_TYPE: &str = "dance-single";
/// Gameplay's field: 480 pixels tall, receptors 125 above its centre (145
/// below on reverse), arrows 64 pixels apart.
const FIELD_H: f32 = 480.0;
const RECEPTOR_NORMAL: f32 = -125.0;
const RECEPTOR_REVERSE: f32 = 145.0;
const ARROW: f32 = 64.0;
/// How far from the card's edge a note fades to nothing.
const FADE: f32 = 20.0;
/// A hold body's fading stretch is drawn in this many bands.
const FADE_BANDS: usize = 14;
/// How long a passed mine keeps rising before it is gone, as an avoided mine
/// carries on past its receptor in play.
const MINE_AFTER: f32 = 1.2;
/// The receptor of a lane being held stays down: its press, sampled here.
const HELD_PRESS: f32 = 0.04;

/// What the player plays with, from the active profile.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldOptions {
    pub noteskin: String,
    pub speed: ScrollSpeedSetting,
    pub no_cmod: NoCmodAlternative,
    pub mini_percent: f32,
    pub reverse: bool,
}

impl Default for FieldOptions {
    fn default() -> Self {
        Self {
            noteskin: deadsync_gameplay::DEFAULT_NOTESKIN_NAME.to_owned(),
            speed: ScrollSpeedSetting::default(),
            no_cmod: NoCmodAlternative::default(),
            mini_percent: 0.0,
            reverse: false,
        }
    }
}

impl FieldOptions {
    /// Player 1's options: the one player the theme host joins.
    #[must_use]
    pub fn from_profile() -> Self {
        let profile = deadsync_profile::compat::get_for_side(PlayerSide::P1);
        Self {
            noteskin: profile.noteskin.to_string(),
            speed: profile.scroll_speed,
            no_cmod: profile.no_cmod_alternative,
            mini_percent: profile.mini_percent as f32,
            reverse: profile.scroll_option.contains(ScrollOption::Reverse),
        }
    }

    /// The field's zoom: ITG's mini, half size at 100%.
    fn zoom(&self) -> f32 {
        (1.0 - self.mini_percent / 200.0).clamp(0.25, 2.0)
    }

    /// How notes travel for `chart` of `song`, in gameplay pixels at zoom 1:
    /// by time for a CMod, by beat otherwise. A CMod on a chart marked no-CMod
    /// becomes the player's chosen alternative at the same top speed, as in
    /// gameplay.
    pub(crate) fn travel(&self, song: &SongData, chart: &ChartData) -> Travel {
        let reference = song
            .chart_display_bpm_range(Some(chart))
            .map_or(song.max_bpm as f32, |(_, hi)| hi as f32);
        let reference = if reference.is_finite() && reference > 0.0 { reference } else { 120.0 };
        let speed = match self.speed {
            ScrollSpeedSetting::CMod(bpm) if song.is_no_cmod() => match self.no_cmod {
                NoCmodAlternative::None => self.speed,
                NoCmodAlternative::XMod => ScrollSpeedSetting::XMod(bpm / reference),
                NoCmodAlternative::MMod => ScrollSpeedSetting::MMod(bpm),
            },
            speed => speed,
        };
        match speed {
            ScrollSpeedSetting::CMod(bpm) => Travel::Seconds(bpm / 60.0 * ARROW),
            ScrollSpeedSetting::XMod(x) => Travel::Beats(x * ARROW),
            ScrollSpeedSetting::MMod(bpm) => Travel::Beats(bpm / reference * ARROW),
        }
    }
}

/// Pixels a note travels, per second or per displayed beat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Travel {
    Seconds(f32),
    Beats(f32),
}

impl Default for Travel {
    fn default() -> Self {
        Self::Seconds(600.0 / 60.0 * ARROW)
    }
}

// --- the skin, made ready off the game thread ---------------------------------

/// The player's noteskin, compiled, with the model geometry the field draws.
pub struct FieldSkin {
    name: String,
    skin: Arc<Noteskin>,
    /// Built on the loader's thread and sealed; borrowed once per frame.
    models: RefCell<ModelMeshCache>,
}

impl FieldSkin {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// What [`load_skin`] hands over, in order: the skin, each texture it draws
/// with (decoded, for the host to upload), then `Done` -- or `Failed`.
pub enum SkinLoad {
    Skin(Box<FieldSkin>),
    Texture { key: String, image: Arc<RgbaImage>, sampler: SamplerDesc },
    Done,
    Failed(String),
}

/// Load the noteskin `name` for the field: compile it, build its model
/// geometry, and decode every texture the field draws, handing each piece to
/// `send` as it is ready. Slow (a Lua skin compiles); for a worker thread.
/// Stops early when `send` returns false.
pub fn load_skin(name: &str, mut send: impl FnMut(SkinLoad) -> bool) {
    let style = Style { num_cols: LANES, num_players: 1 };
    let skin = match deadsync_assets::noteskin::load_itg_skin_cached(&style, name) {
        Ok(skin) => skin,
        Err(error) => {
            send(SkinLoad::Failed(error));
            return;
        }
    };
    let textures = skin_textures(&skin);
    let models = skin_models(&skin);
    let field = FieldSkin { name: name.to_owned(), skin, models: RefCell::new(models) };
    if !send(SkinLoad::Skin(Box::new(field))) {
        return;
    }
    for (key, model) in textures {
        let key = deadsync_assets::textures::canonical_texture_key(key.as_ref());
        match decode(&key, model) {
            Ok(Some((image, sampler))) => {
                if !send(SkinLoad::Texture { key, image, sampler }) {
                    return;
                }
            }
            Ok(None) => {}
            Err(error) => deadlib_log::warn!("Proto field: texture '{key}' did not decode: {error}"),
        }
    }
    send(SkinLoad::Done);
}

/// Every slot the field draws: the shared helpers' field pieces, and each
/// column's hold and roll explosion, lit while a lane is held.
fn for_each_slot<'a>(skin: &'a Noteskin, mut visit: impl FnMut(&'a SpriteSlot)) {
    draw::for_each_field_slot(skin, LANES, &mut visit);
    for col in 0..LANES {
        for roll in [false, true] {
            if let Some(slot) = skin.hold_visuals_for_col(col, roll).explosion.as_ref() {
                visit(slot);
            }
        }
    }
}

/// Each texture the field draws with, once, and whether a model samples it.
fn skin_textures(skin: &Noteskin) -> Vec<(Arc<str>, bool)> {
    let mut textures: Vec<(Arc<str>, bool)> = Vec::new();
    for_each_slot(skin, |slot| {
        for texture_slot in std::iter::once(slot).chain(slot.model_additive.as_deref()) {
            let primary = match texture_slot.source.as_ref() {
                SpriteSource::Atlas { texture_key, .. } | SpriteSource::Animated { texture_key, .. } => texture_key,
            };
            for key in std::iter::once(primary).chain(texture_slot.model_texture_keys.iter()) {
                match textures.iter_mut().find(|(known, _)| *known == *key) {
                    Some((_, model)) => *model |= slot.model.is_some(),
                    None => textures.push((Arc::clone(key), slot.model.is_some())),
                }
            }
        }
    });
    textures
}

/// The model geometry of every model slot the field draws, built once and
/// sealed, as gameplay's notefield cache is.
fn skin_models(skin: &Noteskin) -> ModelMeshCache {
    let mut slots: Vec<&SpriteSlot> = Vec::new();
    for_each_slot(skin, |slot| {
        if slot.model.is_some() && !slots.iter().any(|known| std::ptr::eq(*known, slot)) {
            slots.push(slot);
        }
    });
    let mut cache = ModelMeshCache::with_capacity(slots.len());
    for slot in slots {
        let _ = cache.prewarm_slot(slot);
    }
    cache.seal();
    cache.reset_stats();
    cache
}

/// One texture's pixels and sampler, as gameplay's loader decodes them.
fn decode(key: &str, model: bool) -> Result<Option<(Arc<RgbaImage>, SamplerDesc)>, String> {
    if key.is_empty() {
        return Ok(None);
    }
    if let Some(generated) = deadlib_assets::generated_texture(key) {
        let sampler =
            if model { deadsync_assets::textures::model_texture_sampler(key) } else { generated.sampler };
        return Ok(Some((generated.image, sampler)));
    }
    // Generator-owned keys have no file; their generator uploads them.
    if key.starts_with("__") {
        return Ok(None);
    }
    let job = deadsync_assets::textures::texture_decode_job(key, model);
    let image = deadlib_assets::decode_texture_image(&job.path, &job.hints).map_err(|e| e.to_string())?;
    Ok(Some((Arc::new(image), job.sampler)))
}

// --- the notes ------------------------------------------------------------------

/// One row of notes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Row {
    /// Seconds into the music file, as gameplay times it.
    time: f32,
    /// Displayed beat: where a beat-based speed places it.
    beat: f32,
    /// Columns with a note, lowest bit leftmost; and which are lifts, mines,
    /// and hold or roll heads (drawn with their bodies).
    cols: u8,
    lifts: u8,
    mines: u8,
    holds: u8,
    /// 0 = 4th .. 8 = finer.
    quant: u8,
}

/// One hold or roll.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hold {
    start: f32,
    end: f32,
    start_beat: f32,
    end_beat: f32,
    lane: u8,
    roll: bool,
    quant: u8,
}

/// A chart's notes, timed against its music by its own clock.
pub struct FieldNotes {
    rows: Vec<Row>,
    /// Ordered by head.
    holds: Vec<Hold>,
    /// The longest hold, so a walk back from now knows when to stop.
    longest: f32,
    timing: TimingData,
    tech: crate::tech::Profile,
}

impl FieldNotes {
    /// The song beat at `time` seconds into the music.
    pub(crate) fn beat_at(&self, time: f32) -> f32 {
        self.timing.get_beat_for_time(time)
    }

    pub(crate) const fn tech(&self) -> &crate::tech::Profile {
        &self.tech
    }

    fn displayed(&self, beat: f32) -> f32 {
        self.timing.get_displayed_beat(beat)
    }

    /// Read a parsed chart: every judged row of the first [`LANES`] columns,
    /// and its holds and rolls. Fakes and rows in warps are dropped, as the
    /// game never shows them as notes to hit.
    #[must_use]
    pub fn from_chart(chart: &GameplayChartData) -> Self {
        let timing = &chart.timing;
        let mut notes: Vec<_> = chart.parsed_notes.iter().collect();
        if !notes.is_sorted_by_key(|note| note.row_index) {
            notes.sort_by_key(|note| note.row_index);
        }
        let mut rows: Vec<Row> = Vec::new();
        let mut holds = Vec::new();
        let mut current = None;
        let mut open: Option<Row> = None;
        for note in notes {
            if note.note_type == NoteType::Fake || note.column >= LANES {
                continue;
            }
            if current != Some(note.row_index) {
                rows.extend(open.take());
                current = Some(note.row_index);
                open = timing.get_beat_for_row(note.row_index).filter(|beat| timing.is_judgable_at_beat(*beat)).map(
                    |beat| Row {
                        time: timing.get_time_for_beat(beat),
                        beat: timing.get_displayed_beat(beat),
                        cols: 0,
                        lifts: 0,
                        mines: 0,
                        holds: 0,
                        quant: deadsync_gameplay::quantization_index_from_beat(beat),
                    },
                );
            }
            let Some(row) = open.as_mut() else {
                continue;
            };
            let bit = 1u8 << note.column;
            row.cols |= bit;
            match note.note_type {
                NoteType::Mine => row.mines |= bit,
                NoteType::Lift => row.lifts |= bit,
                NoteType::Hold | NoteType::Roll => {
                    if let Some(tail) = note.tail_row_index.and_then(|tail| timing.get_beat_for_row(tail)) {
                        let end = timing.get_time_for_beat(tail);
                        if end > row.time {
                            row.holds |= bit;
                            holds.push(Hold {
                                start: row.time,
                                end,
                                start_beat: row.beat,
                                end_beat: timing.get_displayed_beat(tail),
                                lane: note.column as u8,
                                roll: note.note_type == NoteType::Roll,
                                quant: row.quant,
                            });
                        }
                    }
                }
                NoteType::Tap | NoteType::Fake => {}
            }
        }
        rows.extend(open);
        if !rows.is_sorted_by(|a, b| a.time <= b.time) {
            rows.sort_by(|a, b| a.time.total_cmp(&b.time));
        }
        if !holds.is_sorted_by(|a, b| a.start <= b.start) {
            holds.sort_by(|a, b| a.start.total_cmp(&b.start));
        }
        let longest = holds.iter().map(|hold| hold.end - hold.start).fold(0.0, f32::max);
        Self { rows, holds, longest, timing: timing.clone(), tech: crate::tech::Profile::of(chart) }
    }
}

/// Load the notes of the singles chart `chart_hash` of the scanned song with
/// `simfile`, timed as gameplay times them. `load` is the host's chart loader; it reads
/// the song cache (and the simfile, on a miss), so call this on a worker.
///
/// # Errors
/// When the song or chart is not in the library or the chart does not load.
pub fn load_notes(
    simfile: &Path,
    chart_hash: &str,
    load: impl FnOnce(&SongData, &[usize]) -> Result<Vec<GameplayChartData>, String>,
) -> Result<FieldNotes, String> {
    let cache = deadsync_simfile::runtime_cache::get_song_cache();
    let song = cache
        .iter()
        .flat_map(|pack| pack.songs.iter())
        .find(|song| song.simfile_path == simfile)
        .cloned()
        .ok_or_else(|| format!("'{}' is not in the library", simfile.display()))?;
    drop(cache);
    let index = song
        .charts
        .iter()
        .position(|chart| chart.short_hash == chart_hash && chart.chart_type.eq_ignore_ascii_case(CHART_TYPE))
        .ok_or_else(|| format!("chart {chart_hash} is not in '{}'", song.title))?;
    let charts = load(&song, &[index])?;
    let chart = charts.first().ok_or("no chart loaded")?;
    Ok(FieldNotes::from_chart(chart))
}

// --- drawing ----------------------------------------------------------------------

/// Everything one frame of the field needs.
pub(crate) struct View<'a> {
    pub skin: Option<&'a FieldSkin>,
    pub notes: Option<&'a FieldNotes>,
    pub travel: Travel,
    pub options: &'a FieldOptions,
    /// Seconds into the music while the preview plays.
    pub time: Option<f32>,
    /// The screen's own clock, for skin animation while nothing plays.
    pub idle_time: f32,
    /// 0 while nothing plays, easing to 1 as the preview starts.
    pub live: f32,
}

/// Field geometry inside the card.
struct Frame {
    area: Rect,
    receptor_y: f32,
    /// +1 when notes rise from below to receptors near the top, -1 on reverse.
    dir: f32,
    /// Card pixels per gameplay pixel, mini included.
    scale: f32,
    arrow: f32,
    lane_x: [f32; LANES],
}

impl Frame {
    fn new(area: Rect, skin: Option<&Noteskin>, options: &FieldOptions) -> Self {
        let scale = area.h / FIELD_H * options.zoom();
        let cy = area.y + area.h * 0.5;
        let (offset, dir) = if options.reverse { (RECEPTOR_REVERSE, -1.0) } else { (RECEPTOR_NORMAL, 1.0) };
        let cx = area.x + area.w * 0.5;
        let lane_x = std::array::from_fn(|lane| {
            let x = skin
                .and_then(|skin| skin.column_xs.get(lane).copied())
                .map_or((lane as f32 - 1.5) * ARROW, |x| x as f32);
            cx + x * scale
        });
        Self { area, receptor_y: cy + offset * scale, dir, scale, arrow: ARROW * scale, lane_x }
    }

    /// Where a note `distance` card pixels from its receptor is drawn.
    fn y(&self, distance: f32) -> f32 {
        self.receptor_y + self.dir * distance
    }

    /// How far a note may be from its receptor, towards the card's far edge,
    /// before it leaves.
    fn reach(&self) -> f32 {
        if self.dir > 0.0 { self.area.y + self.area.h - self.receptor_y } else { self.receptor_y - self.area.y }
    }

    /// Opacity at `y`: whole inside, fading to nothing over [`FADE`] at
    /// the card's top and bottom.
    fn fade(&self, y: f32) -> f32 {
        let inside = (y - self.area.y).min(self.area.y + self.area.h - y);
        let t = (inside / FADE).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

const Z_FILTER: i16 = 3;
const Z_RECEPTOR: i16 = 6;
const Z_HOLD: i16 = 8;
const Z_NOTE: i16 = 9;
const Z_EXPLOSION: i16 = 13;

/// Draw the field inside `area` at opacity `a`.
pub(crate) fn push(actors: &mut Vec<Actor>, view: &View, area: Rect, a: f32) {
    if a <= 0.0 {
        return;
    }
    let skin = view.skin.map(|field| &*field.skin);
    let frame = Frame::new(area, skin, view.options);
    // A dark lane filter, as players run in game, fading out at both ends.
    let half = frame.arrow * 2.0 + 4.0 * frame.scale.max(0.3);
    let (x, w, mid) = (area.x + area.w * 0.5 - half, half * 2.0, area.h * 0.5);
    let filter = [0.0, 0.0, 0.0, 0.3 * a];
    ds::rounded_vfade(actors, Rect::new(x, area.y, w, mid), 0.0, filter, 0.0, 1.0, Z_FILTER);
    ds::rounded_vfade(actors, Rect::new(x, area.y + mid, w, mid), 0.0, filter, 1.0, 0.0, Z_FILTER);

    let Some(field) = view.skin else {
        // Not loaded yet: quiet outlines where the receptors will be.
        for x in frame.lane_x {
            let r = Rect::new(x - frame.arrow * 0.4, frame.receptor_y - frame.arrow * 0.4, frame.arrow * 0.8, frame.arrow * 0.8);
            ds::outline(actors, r, frame.arrow * 0.22, 1.0, ds::with_alpha(ds::TEXT, 0.18 * a), Z_RECEPTOR);
        }
        return;
    };
    let skin = &*field.skin;
    let mut models = field.models.borrow_mut();
    let notes = view.notes.filter(|_| view.time.is_some());
    let now = view.time.unwrap_or(0.0);
    let anim_time = view.time.unwrap_or(view.idle_time);
    let beat = notes.map_or(0.0, |notes| notes.beat_at(now));
    let live = view.live.clamp(0.0, 1.0);

    // Per lane: the last note struck (for the receptor's press and the
    // explosion) and whether a hold is down.
    let mut struck: [Option<f32>; LANES] = [None; LANES];
    let mut held: [Option<bool>; LANES] = [None; LANES];
    if let Some(notes) = notes {
        let reach = notes.rows.partition_point(|row| row.time <= now);
        for row in notes.rows[..reach].iter().rev() {
            if now - row.time > 1.0 {
                break;
            }
            for (lane, slot) in struck.iter_mut().enumerate() {
                let bit = 1u8 << lane;
                if slot.is_none() && row.cols & bit != 0 && row.mines & bit == 0 {
                    *slot = Some(row.time);
                }
            }
        }
        let first = notes.holds.partition_point(|hold| hold.start < now - notes.longest);
        for hold in &notes.holds[first..] {
            if hold.start > now {
                break;
            }
            if hold.end > now {
                held[usize::from(hold.lane)] = Some(hold.roll);
            }
        }
    }

    // Receptors: quiet until the music plays, then pressed as notes land.
    let receptor_a = a * (0.5 + 0.5 * live);
    for lane in 0..LANES {
        let press = if held[lane].is_some() { Some(HELD_PRESS) } else { struck[lane].map(|at| now - at) };
        draw::draw_receptor(
            actors,
            skin,
            lane,
            [frame.lane_x[lane], frame.receptor_y],
            frame.arrow,
            receptor_a,
            Z_RECEPTOR,
            anim_time,
            beat,
            press.filter(|_| live > 0.0),
            Some(&mut models),
        );
    }

    let Some(notes) = notes else {
        return;
    };
    let note_a = a * live;
    let distance = |time: f32, displayed: f32| -> f32 {
        match view.travel {
            Travel::Seconds(px) => (time - now) * px * frame.scale,
            Travel::Beats(px) => (displayed - notes.displayed(beat)) * px * frame.scale,
        }
    };
    let reach = frame.reach();

    // Holds and rolls, head to tail. One being held keeps its head on the
    // receptor, its body shortening into it.
    let first = notes.holds.partition_point(|hold| hold.start < now - notes.longest);
    for hold in &notes.holds[first..] {
        if hold.end <= now {
            continue;
        }
        let down = hold.start <= now;
        let head = if down { 0.0 } else { distance(hold.start, hold.start_beat) };
        if head > reach {
            break;
        }
        let tail = distance(hold.end, hold.end_beat).max(head);
        let lane = usize::from(hold.lane);
        push_hold_body(actors, skin, &frame, hold, lane, down, head, tail, note_a, anim_time, beat);
        let y = frame.y(head);
        let fade = frame.fade(y);
        if fade > 0.0 {
            draw::draw_hold_head(
                actors,
                skin,
                lane,
                usize::from(hold.quant),
                hold.roll,
                down,
                [frame.lane_x[lane], y],
                frame.arrow,
                note_a * fade,
                Z_NOTE,
                anim_time,
                beat,
                Some(&mut models),
            );
        }
    }

    // Taps, lifts and mines on their way in; passed mines carry on past.
    let from = notes.rows.partition_point(|row| row.time < now - MINE_AFTER);
    for row in &notes.rows[from..] {
        let d = distance(row.time, row.beat);
        let passed = row.time <= now;
        if d > reach + frame.arrow {
            break;
        }
        let y = frame.y(d);
        let fade = frame.fade(y);
        if fade <= 0.0 {
            continue;
        }
        for lane in 0..LANES {
            let bit = 1u8 << lane;
            if row.cols & bit == 0 || row.holds & bit != 0 {
                continue;
            }
            let center = [frame.lane_x[lane], y];
            if row.mines & bit != 0 {
                draw::draw_mine(
                    actors, skin, lane, center, frame.arrow, note_a * fade, Z_NOTE, anim_time, beat, Some(&mut models),
                );
            } else if !passed {
                draw::draw_tap(
                    actors,
                    skin,
                    lane,
                    usize::from(row.quant),
                    row.lifts & bit != 0,
                    center,
                    frame.arrow,
                    note_a * fade,
                    Z_NOTE,
                    anim_time,
                    beat,
                    Some(&mut models),
                );
            }
        }
    }

    // What the hits set off: the skin's explosion, and its hold glow while a
    // lane is down.
    for lane in 0..LANES {
        let center = [frame.lane_x[lane], frame.receptor_y];
        if let Some(roll) = held[lane] {
            push_hold_glow(actors, skin, lane, roll, center, frame.scale, note_a, anim_time, beat);
        }
        let Some(age) = struck[lane].map(|at| now - at) else {
            continue;
        };
        if age >= 0.0 && age < draw::explosion_duration(skin, lane) {
            draw::draw_explosion(actors, skin, lane, center, frame.arrow, Z_EXPLOSION, age, beat, Some(&mut models));
        }
    }
}

/// A hold's body and cap from `head` to `tail` (distances from the
/// receptor), in bands across the card's fading edge so it fades with the
/// arrows. Drawn the upscroll way and turned over for reverse.
#[allow(clippy::too_many_arguments)]
fn push_hold_body(
    actors: &mut Vec<Actor>,
    skin: &Noteskin,
    frame: &Frame,
    hold: &Hold,
    lane: usize,
    down: bool,
    head: f32,
    tail: f32,
    alpha: f32,
    time: f32,
    beat: f32,
) {
    let reach = frame.reach();
    let solid = reach - FADE;
    let start = actors.len();
    let r = frame.receptor_y;
    let x = frame.lane_x[lane];
    // The cap hangs past the tail by up to an arrow's height.
    let end = tail + frame.arrow;
    let mut band = |from: f32, to: f32, a: f32| {
        let (from, to) = (from.max(head), to.min(end));
        if to - from <= 0.01 || a <= 0.0 {
            return;
        }
        draw::draw_hold_body_cap(
            actors,
            skin,
            lane,
            usize::from(hold.quant),
            hold.roll,
            down,
            [x, r + head],
            r + tail,
            [r + from, r + to],
            frame.arrow,
            alpha * a,
            Z_HOLD,
            time,
            beat,
        );
    };
    band(head, solid, 1.0);
    let step = FADE / FADE_BANDS as f32;
    for i in 0..FADE_BANDS {
        let from = solid + step * i as f32;
        let edge = ((reach - from - step * 0.5) / FADE).clamp(0.0, 1.0);
        band(from, from + step, edge * edge * (3.0 - 2.0 * edge));
    }
    if frame.dir < 0.0 {
        for actor in &mut actors[start..] {
            if let Actor::Sprite { offset, flip_y, .. } = actor {
                offset[1] = 2.0 * r - offset[1];
                *flip_y = !*flip_y;
            }
        }
    }
}

/// The skin's hold (or roll) explosion over a held lane's receptor.
#[allow(clippy::too_many_arguments)]
fn push_hold_glow(
    actors: &mut Vec<Actor>,
    skin: &Noteskin,
    lane: usize,
    roll: bool,
    center: [f32; 2],
    scale: f32,
    alpha: f32,
    time: f32,
    beat: f32,
) {
    let Some(slot) = skin.hold_visuals_for_col(lane, roll).explosion.as_ref() else {
        return;
    };
    let logical = slot.logical_size();
    let frame = slot.frame_index(time, beat);
    draw::draw_preview_slot(
        actors,
        slot,
        draw::preview_slot_draw(slot, time, beat),
        center,
        [logical[0] * scale, logical[1] * scale],
        slot.uv_for_frame_at(frame, time),
        -slot.def.rotation_deg as f32,
        [1.0, 1.0, 1.0, alpha],
        deadlib_render_core::BlendMode::Alpha,
        Z_EXPLOSION - 1,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(reverse: bool, mini: f32) -> Frame {
        let options = FieldOptions { reverse, mini_percent: mini, ..FieldOptions::default() };
        Frame::new(Rect::new(0.0, 0.0, 112.0, 150.0), None, &options)
    }

    /// The card stands for gameplay's 480-pixel field: receptors where the
    /// notefield puts them, arrows as big, and mini shrinking about the centre.
    #[test]
    fn the_card_is_the_gameplay_field_to_scale() {
        let normal = frame(false, 0.0);
        assert!((normal.arrow - 20.0).abs() < 1e-4);
        assert!((normal.receptor_y - (240.0 - 125.0) * 150.0 / 480.0).abs() < 1e-3);
        assert!(normal.y(10.0) > normal.receptor_y, "notes rise from below");
        let reverse = frame(true, 0.0);
        assert!((reverse.receptor_y - (240.0 + 145.0) * 150.0 / 480.0).abs() < 1e-3);
        assert!(reverse.y(10.0) < reverse.receptor_y, "and fall from above on reverse");
        let mini = frame(false, 50.0);
        assert!((mini.arrow - 15.0).abs() < 1e-4);
        assert!(mini.receptor_y > normal.receptor_y);
        assert_eq!(normal.fade(75.0), 1.0);
        assert_eq!(normal.fade(0.0), 0.0);
    }

}
