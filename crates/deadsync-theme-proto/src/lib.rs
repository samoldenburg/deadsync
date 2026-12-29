//! Proto: an experimental second theme.
//!
//! It shares no screens, layout, or flow with Simply Love. Everything a host
//! needs is the handful of free functions below plus [`asset_manifest`]; the
//! host owns the current screen and applies the [`ProtoEffect`]s they return.

use deadlib_assets::{FontAssetSpec, TextureAssetSpec};
use deadlib_present::actors::Actor;
use deadsync_input::InputEvent;
use deadsync_theme::{AudioCut, Theme, ThemeAssetManifest, ThemeEffect, ThemeScreenId};
use std::path::PathBuf;
use std::sync::Arc;

mod board;
pub mod field;
mod brand;
mod browse;
pub mod design;
pub mod frost;
pub mod live_glass;
pub mod shade;
mod grade;
mod icon_set;
pub mod icons;
mod library;
pub mod mips;
mod pad_test;
mod perf;
mod results;
pub mod tech;
mod style;
mod title;
mod type_test;

macro_rules! act {
    (sprite($tex:expr): $($tail:tt)+) => {{
        ::deadlib_present::__act_from_builder!(
            ($($tail)+)
            ::deadsync_assets::present_dsl::SpriteBuilder::texture($tex)
        )
    }};
    (quad: $($tail:tt)+) => {{
        ::deadlib_present::__act_from_builder!(
            ($($tail)+)
            ::deadsync_assets::present_dsl::SpriteBuilder::solid()
        )
    }};
    (text: $($tail:tt)+) => {{
        ::deadlib_present::__act_from_builder!(
            ($($tail)+)
            ::deadsync_assets::present_dsl::TextBuilder::new()
        )
    }};
}
pub(crate) use act;

pub const NAME: &str = "proto";
pub const CLEAR_COLOR: [f32; 4] = [design::BG[0], design::BG[1], design::BG[2], 1.0];

const fn baked(name: &'static str, ini_path: &'static str) -> FontAssetSpec {
    FontAssetSpec {
        name,
        ini_path,
        fallback_font_name: None,
    }
}

// The UI faces are baked with `examples/bake_font_pages.rs` from Pretendard
// JP (SIL OFL 1.1); the number candidates with `examples/bake_font.rs`.
/// Number-font candidates, for the specimen screen.
const NUMBER_FONTS: [FontAssetSpec; 18] = [
    baked("num-outfit", "assets/fonts/proto/numbers/outfit/outfit.ini"),
    baked("num-oxanium", "assets/fonts/proto/numbers/oxanium/oxanium.ini"),
    baked("num-saira-wide", "assets/fonts/proto/numbers/saira-wide/saira-wide.ini"),
    baked("num-saira-narrow", "assets/fonts/proto/numbers/saira-narrow/saira-narrow.ini"),
    baked("num-teko", "assets/fonts/proto/numbers/teko/teko.ini"),
    baked("num-bebas", "assets/fonts/proto/numbers/bebas/bebas.ini"),
    baked("num-unbounded", "assets/fonts/proto/numbers/unbounded/unbounded.ini"),
    baked("num-russo", "assets/fonts/proto/numbers/russo/russo.ini"),
    baked("num-michroma", "assets/fonts/proto/numbers/michroma/michroma.ini"),
    baked("num-tomorrow", "assets/fonts/proto/numbers/tomorrow/tomorrow.ini"),
    baked("num-exo2", "assets/fonts/proto/numbers/exo2/exo2.ini"),
    baked("num-azeret", "assets/fonts/proto/numbers/azeret/azeret.ini"),
    baked("num-archivo-wide", "assets/fonts/proto/numbers/archivo-wide/archivo-wide.ini"),
    baked("num-kanit", "assets/fonts/proto/numbers/kanit/kanit.ini"),
    baked("num-bigshoulders", "assets/fonts/proto/numbers/bigshoulders/bigshoulders.ini"),
    baked("num-chakra", "assets/fonts/proto/numbers/chakra/chakra.ini"),
    baked("num-orbitron", "assets/fonts/proto/numbers/orbitron/orbitron.ini"),
    baked("num-barlowcond", "assets/fonts/proto/numbers/barlowcond/barlowcond.ini"),
];

/// Every font the theme loads: the number candidates, then the UI face's
/// base and per-size sheets (`Label` picks between them so text is never
/// shrunk much), from whichever face [`design::ui_face`] selects.
static FONTS: std::sync::LazyLock<Vec<FontAssetSpec>> =
    std::sync::LazyLock::new(|| NUMBER_FONTS.iter().copied().chain(design::ui_fonts()).collect());

pub struct ProtoTheme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtoScreen {
    Title,
    Library,
    Browse,
    PadTest,
    TypeTest,
    Style,
    /// Development entry: asks the host to play the last played song at once.
    Gameplay,
    Results,
}

/// A finished stage as the host reports it; see [`stage_finished`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StageReport {
    pub title: String,
    pub artist: String,
    pub difficulty: String,
    pub meter: u32,
    /// ITG score, 0-100.
    pub score_percent: f64,
    /// EX score, 0-100.
    pub ex_percent: f64,
    pub failed: bool,
    /// Blue Fantastic, white Fantastic, Excellent, Great, Decent, Way Off, Miss.
    pub counts: [u32; 7],
    /// Service name and status text, one per save or upload target.
    pub uploads: Vec<(String, String)>,
}

/// Work Proto asks its host to do. Results come back through
/// [`scan_progress`], [`library_ready`], [`media_ready`] and [`stage_finished`].
#[derive(Clone, Debug, PartialEq)]
pub enum ProtoRuntimeRequest {
    /// Scan the song folders on a background thread.
    ScanLibrary,
    PlayMusic {
        path: PathBuf,
        cut: AudioCut,
    },
    StopMusic,
    /// Small versions of these images for list rows; see [`row_art_ready`].
    RowArt { paths: Vec<PathBuf> },
    /// Load artwork for the current selection; `None` releases it. Answered
    /// with [`media_ready`] (the banner) and later [`backdrop_ready`] (the
    /// background as softened scene art plus its frosted-glass copy).
    ShowMedia {
        banner: Option<PathBuf>,
        background: Option<PathBuf>,
    },
    /// Play this chart with the active profile's options. The host owns the
    /// screen until it answers with [`stage_finished`] or [`stage_cancelled`].
    StartGameplay {
        simfile: PathBuf,
        chart_hash: String,
    },
    /// Development: play the profile's last played chart, scoring nothing.
    StartLastPlayed,
    /// Make the noteskin `name` ready for the chart preview, off the game
    /// thread: load it with [`field::load_skin`] and upload its textures.
    /// Answered with [`field_skin_ready`]; a host that already has it
    /// resident may stay silent.
    LoadNoteskin { name: String },
    /// Load the notes of one chart for the chart preview with
    /// [`field::load_notes`], off the game thread. Answered with
    /// [`chart_notes_ready`].
    LoadChartNotes {
        simfile: PathBuf,
        chart_hash: String,
    },
}

pub type ProtoEffect = ThemeEffect<ProtoScreen, ProtoRuntimeRequest>;

impl Theme for ProtoTheme {
    type Screen = ProtoScreen;
    type RuntimeRequest = ProtoRuntimeRequest;

    fn screen_id(screen: Self::Screen) -> ThemeScreenId {
        ThemeScreenId::new(match screen {
            ProtoScreen::Title => "ProtoTitle",
            ProtoScreen::Library => "ProtoLibrary",
            ProtoScreen::Browse => "ProtoBrowse",
            ProtoScreen::PadTest => "ProtoPadTest",
            ProtoScreen::TypeTest => "ProtoTypeTest",
            ProtoScreen::Style => "ProtoStyle",
            ProtoScreen::Gameplay => "ProtoGameplay",
            ProtoScreen::Results => "ProtoResults",
        })
    }
}

#[must_use]
pub fn asset_manifest() -> ThemeAssetManifest<impl Iterator<Item = TextureAssetSpec>> {
    ThemeAssetManifest {
        fonts: FONTS.as_slice(),
        // Lucide icon atlases baked by `examples/bake_icons.rs`.
        textures: icons::atlas_assets(),
        embedded_pngs: &[],
        texture_needs_repeat_sampler: |_| false,
    }
}

/// Outline fonts behind the UI faces are listed with each face
/// ([`design::UiFace::runtime`]). The default, Pretendard JP, uses
/// `assets/fonts/proto/runtime/` (SIL OFL 1.1; licences alongside):
/// Pretendard JP (Latin, kana, kanji, all of Hangul) at the sheets' weights,
/// then Noto Sans CJK JP for what it lacks (Simplified and Traditional-only
/// hanzi, some symbols), then DejaVu Sans (Bitstream Vera licence) for
/// symbols neither has, such as U+263A.
/// The host's run-time glyph cache for the UI faces: the baked sheets carry
/// ASCII, and any other character is rasterised into a shared atlas the
/// first time a sheet draws it (or ahead of time, see [`prewarm_text`]), at
/// that sheet's own texel scale so it is as crisp as a baked glyph.
#[must_use]
pub fn glyph_cache_config() -> deadlib_assets::glyph_cache::GlyphCacheConfig {
    use deadlib_assets::glyph_cache::{GlyphCacheConfig, GlyphCacheFont, GlyphFace};
    let runtime = design::ui_face().runtime;
    let faces = runtime
        .iter()
        .map(|face| GlyphFace {
            path: deadsync_assets::resolve_asset_path(face.path),
            index: 0,
            variations: face.wght.map(|w| (*b"wght", w)).into_iter().collect(),
            size_scale: face.size_scale,
        })
        .collect();
    let chain = |bold: bool| (0..runtime.len()).filter(|&i| runtime[i].bold == bold).collect::<Vec<_>>();
    let fonts = design::ui_font_sheets()
        .map(|(name, texel_scale, bold)| GlyphCacheFont {
            name,
            faces: chain(bold),
            authored_px: design::UI_FONT_AUTHORED_PX,
            texel_scale,
        })
        .collect();
    GlyphCacheConfig {
        key_prefix: mips::GLYPH_KEY_PREFIX.to_owned(),
        faces,
        fonts,
        mip_levels: mips::GLYPH_MIP_LEVELS,
    }
}

/// Every character the scanned library will show (pack names, titles,
/// subtitles, artists, as [`design::display_text`] draws them), for the
/// host to rasterise ahead of need once the scan is done.
#[must_use]
pub fn prewarm_text() -> String {
    let mut chars = std::collections::BTreeSet::new();
    let mut add = |text: &str| {
        if !text.is_ascii() {
            chars.extend(design::display_text(text).chars().filter(|c| !c.is_ascii()));
        }
    };
    for pack in deadsync_simfile::runtime_cache::get_song_cache().iter() {
        add(&pack.name);
        add(&pack.series);
        for song in &pack.songs {
            add(&song.title);
            add(&song.subtitle);
            add(&song.artist);
        }
    }
    chars.into_iter().collect()
}

pub const INITIAL_SCREEN: ProtoScreen = ProtoScreen::Title;
pub const SCREENS: [ProtoScreen; 8] = [
    ProtoScreen::Browse,
    ProtoScreen::Style,
    ProtoScreen::Title,
    ProtoScreen::Library,
    ProtoScreen::PadTest,
    ProtoScreen::TypeTest,
    ProtoScreen::Gameplay,
    ProtoScreen::Results,
];

#[derive(Default)]
pub struct State {
    title: title::State,
    library: library::State,
    browse: browse::State,
    pad_test: pad_test::State,
    style: style::State,
    results: results::State,
    fps: FrameRate,
}

/// Frames counted over half-second windows, for the corner counter.
#[derive(Default)]
struct FrameRate {
    time: f32,
    frames: u32,
    shown: Option<f32>,
}

impl FrameRate {
    fn tick(&mut self, dt: f32) {
        self.time += dt;
        self.frames += 1;
        if self.time >= 0.5 {
            self.shown = Some(self.frames as f32 / self.time);
            self.time = 0.0;
            self.frames = 0;
        }
    }

    fn push(&self, actors: &mut Vec<Actor>) {
        let Some(fps) = self.shown else {
            return;
        };
        let text = format!("{fps:.0} fps");
        let w = deadlib_present::space::screen_width();
        let r = design::Rect::new(w - 58.0, 6.0, 52.0, 16.0);
        design::panel(actors, r, 8.0, [0.0, 0.0, 0.0, 0.55], 240);
        design::Label::new(&text, 10.0, design::TEXT).bold().align(design::Align::Center)
            .draw(actors, r.x + r.w * 0.5, r.y + r.h * 0.5, 241);
    }
}

#[must_use]
pub fn init() -> State {
    State::default()
}

/// Called by the host when `screen` becomes current.
pub fn enter(state: &mut State, screen: ProtoScreen) -> ProtoEffect {
    match screen {
        ProtoScreen::Title => state.title.enter(),
        ProtoScreen::Library => return state.library.enter(),
        ProtoScreen::Browse => return state.browse.enter(),
        ProtoScreen::PadTest => state.pad_test = pad_test::State::default(),
        ProtoScreen::Gameplay => {
            return ThemeEffect::Runtime(ProtoRuntimeRequest::StartLastPlayed);
        }
        ProtoScreen::Results => state.results.enter(),
        ProtoScreen::TypeTest | ProtoScreen::Style => {}
    }
    ThemeEffect::None
}

/// Host report: the library scan has reached `done` of `total` songs.
pub fn scan_progress(state: &mut State, done: usize, total: usize, label: String) {
    state.browse.scan_progress(done, total);
    state.library.scan_progress(done, total, label);
}

/// Host report: the scan finished and the song cache can be read.
pub fn library_ready(state: &mut State) {
    state.browse.library_ready();
    state.library.library_ready();
}

/// Host report: the banner texture for the artwork last requested with `ShowMedia`.
pub fn media_ready(state: &mut State, banner: Option<Arc<str>>) {
    state.browse.media_ready(banner.clone());
    state.library.media_ready(banner);
}

/// Host report: scene art for the artwork last requested with `ShowMedia`.
///
/// The host decodes the background off-thread, crops it to the screen's
/// shape and runs it through [`frost::frost`], then uploads both results to
/// their own textures (two slots each, alternating, so the previous pair
/// stays valid for a crossfade):
/// - `key`: the softened scene ([`frost::Frosted::calm`]), shown full-bleed;
/// - `glass`: the heavily blurred copy ([`frost::Frosted::glass`]) with the
///   same framing, which glass panels sample at their screen position.
///
/// `accent` is a vivid colour taken from the art. All three are `None` when
/// there is no usable image.
pub fn backdrop_ready(state: &mut State, key: Option<Arc<str>>, glass: Option<Arc<str>>, accent: Option<[f32; 3]>) {
    state.browse.backdrop_ready(key.clone(), glass, accent);
    state.library.backdrop_ready(key, accent);
}

/// Host report: the stage asked for with `StartGameplay` ended, passed or failed.
pub fn stage_finished(state: &mut State, report: StageReport) -> ProtoEffect {
    state.results.set_report(report);
    ThemeEffect::Navigate(ProtoScreen::Results)
}

/// Host report: the stage was backed out of, or could not be started.
pub fn stage_cancelled(_state: &mut State) -> ProtoEffect {
    ThemeEffect::Navigate(ProtoScreen::Browse)
}

/// Host report: save and upload status for the stage on the Results screen changed.
pub fn upload_status(state: &mut State, uploads: Vec<(String, String)>) {
    state.results.set_uploads(uploads);
}

/// Host report: a row thumbnail for `path` is ready under `key`, `size`
/// pixels (the source's aspect). The host reuses keys, so this replaces
/// whatever `key` showed before.
pub fn row_art_ready(state: &mut State, path: PathBuf, key: Arc<str>, size: (u32, u32)) {
    state.browse.row_art_ready(path, key, size);
}

/// Host report: the noteskin asked for with `LoadNoteskin`, every texture
/// it draws with uploaded; `None` if it would not load.
pub fn field_skin_ready(state: &mut State, skin: Option<field::FieldSkin>) {
    state.browse.field_skin_ready(skin);
}

/// Host report: the notes of `chart_hash` asked for with `LoadChartNotes`;
/// `None` if they would not load.
pub fn chart_notes_ready(state: &mut State, chart_hash: String, notes: Option<field::FieldNotes>) {
    state.browse.chart_notes_ready(chart_hash, notes);
}

/// Host report, before every update: where the music is, in seconds into
/// the playing file (`None` without audio). Song select times its chart
/// preview and playhead by it.
pub fn set_music_time(state: &mut State, seconds: Option<f32>) {
    state.browse.set_music_time(seconds);
}

/// The selected song's preview window as `(start, length)` seconds of its
/// music, for an offline render to stand in for the music clock.
#[doc(hidden)]
#[must_use]
pub fn preview_window(state: &State) -> Option<(f32, f32)> {
    state.browse.preview_window()
}

/// The chart preview's player options, read from the profile on entering
/// song select.
#[doc(hidden)]
#[must_use]
pub fn field_options(state: &State) -> &field::FieldOptions {
    state.browse.field_options()
}

/// Replace the chart preview's player options, for offline renders.
#[doc(hidden)]
pub fn set_field_options(state: &mut State, options: field::FieldOptions) {
    state.browse.set_field_options(options);
}

/// Show a made-up standing board (`ac`, `top` or `gs`) on Browse in place
/// of the online ones, for offline renders. False for an unknown name.
#[doc(hidden)]
pub fn use_board_sample(state: &mut State, name: &str) -> bool {
    board::sample(name).map(|sample| state.browse.use_board_sample(sample)).is_some()
}

/// Textures the host must create before the first frame.
#[must_use]
pub fn generated_textures() -> Vec<(&'static str, deadlib_image::RgbaImage)> {
    let mut textures = design::generated_textures();
    textures.extend(brand::textures());
    textures
}

pub fn update(state: &mut State, screen: ProtoScreen, dt: f32) -> ProtoEffect {
    state.fps.tick(dt);
    match screen {
        ProtoScreen::Title => state.title.update(dt),
        ProtoScreen::Library => return state.library.update(dt),
        ProtoScreen::Browse => return state.browse.update(dt),
        ProtoScreen::PadTest => state.pad_test.update(dt),
        ProtoScreen::Results => state.results.update(dt),
        ProtoScreen::TypeTest | ProtoScreen::Gameplay => {}
        ProtoScreen::Style => state.style.update(dt),
    }
    ThemeEffect::None
}

pub fn handle_input(state: &mut State, screen: ProtoScreen, ev: &InputEvent) -> ProtoEffect {
    match screen {
        ProtoScreen::Title => state.title.handle_input(ev),
        ProtoScreen::Library => state.library.handle_input(ev),
        ProtoScreen::Browse => state.browse.handle_input(ev),
        ProtoScreen::PadTest => state.pad_test.handle_input(ev),
        ProtoScreen::Results | ProtoScreen::Gameplay => results::handle_input(ev),
        ProtoScreen::TypeTest | ProtoScreen::Style => type_test::handle_input(ev),
    }
}

/// Mouse input, with positions in canvas pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Move { x: f32, y: f32 },
    Press,
    Release,
    /// Wheel movement in lines; positive is away from the user.
    Scroll(f32),
}

pub fn pointer(state: &mut State, screen: ProtoScreen, event: Pointer) -> ProtoEffect {
    match screen {
        ProtoScreen::Library => state.library.pointer(event),
        ProtoScreen::Browse => state.browse.pointer(event),
        ProtoScreen::Title => state.title.pointer(event),
        _ => ThemeEffect::None,
    }
}

/// Show difficulty selector design `n`, for comparison renders.
#[doc(hidden)]
pub fn set_steps_look(state: &mut State, n: usize) {
    state.browse.set_steps_look(n);
}

/// Shaders Proto draws with; the host registers them before the first frame.
pub fn shaders() -> Vec<deadlib_render_core::shader::ShaderSource> {
    shade::sources()
}

/// Host report: whether the shaders are live (see [`shade::enabled`]).
pub fn set_custom_shaders(_state: &mut State, supported: bool) {
    shade::set_enabled(supported);
}

/// Host report: whether the renderer draws offscreen render targets. With
/// them, glass blurs the live scene behind it on the GPU
/// ([`live_glass`]); without, it samples the CPU-blurred art
/// ([`frost::Frosted::glass`]), which the host keeps preparing either way.
pub fn set_render_targets(state: &mut State, supported: bool) {
    state.browse.set_live_glass(supported);
}

/// Offscreen passes to draw before this frame's actors, in order; empty
/// unless [`set_render_targets`] enabled them and the screen uses them.
pub fn push_render_targets(state: &State, screen: ProtoScreen, out: &mut Vec<deadlib_present::actors::RenderTarget>) {
    if screen == ProtoScreen::Browse {
        state.browse.push_render_targets(out);
    }
}

pub fn push_actors(state: &State, screen: ProtoScreen, actors: &mut Vec<Actor>) {
    match screen {
        ProtoScreen::Title => state.title.push_actors(actors),
        ProtoScreen::Library => state.library.push_actors(actors),
        ProtoScreen::Browse => state.browse.push_actors(actors),
        ProtoScreen::PadTest => state.pad_test.push_actors(actors),
        ProtoScreen::TypeTest => type_test::push_actors(actors),
        ProtoScreen::Style => state.style.push_actors(actors),
        ProtoScreen::Gameplay => results::push_starting(actors),
        ProtoScreen::Results => state.results.push_actors(actors),
    }
    state.fps.push(actors);
}

pub(crate) use design::approach;
pub use type_test::push_icon_sheet;
