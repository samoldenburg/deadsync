//! Experimental host for themes other than Simply Love.
//!
//! `app::App` is written against the concrete Simply Love crate. This host is
//! the minimum a different theme needs from the shell: a window, a renderer,
//! the theme's asset manifest, logical input, and a frame loop that applies
//! the theme's effects. Gameplay is the one screen the host owns itself
//! (see `theme_host_gameplay`): a theme asks for a chart to be played and is
//! told how the stage ended.

use std::error::Error;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel, sync_channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use deadlib_assets::glyph_cache::{GlyphCache, GlyphCacheConfig};
use deadlib_assets::TextureAssetSpec;
use deadlib_assets::mipmap::{MipPolicyFn, no_mipmaps};
use deadlib_platform::frame_pacing::FrameWaitControl;
use deadlib_platform::input::RawKeyboardEvent;
use deadlib_present::actors::{Actor, RenderTarget};
use deadlib_present::{compose, space};
use deadlib_render::{Backend, create_backend, render_size_for_physical, render_size_for_window};
use deadlib_render_core::{BackendType, PresentModePolicy};
use deadsync_config as config;
use deadsync_config::dirs::{AppDirs, AssetPaths};
use deadsync_input::InputEvent;
use deadsync_input::keymap::InputState;
use deadsync_audio_stream::{AudioControl, MusicClock};
use deadsync_profile::compat as profile;
use deadsync_theme::{AudioCut, Theme, ThemeAssetManifest, ThemeEffect};
use deadsync_theme_proto as proto;
use deadlib_log::{debug, error, info, warn};
use deadlib_window::application::ApplicationHandler;
use deadlib_window::event::{MouseEvent, WindowEvent};
use deadlib_window::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use deadlib_window::window::Window;

use crate::dynamic_media::DynamicMedia;
use crate::graphics::{RenderAssets, RendererStartupSettings, metrics_for_aspect, renderer_startup_config};
use crate::input_backend::{InputBackendConfig, launch_input_backends};
use crate::input_delivery::{InputBoundary, PendingInputs};
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use crate::keyboard_handover::KeyboardHandover;
use crate::theme_host_gameplay::{
    self as host_gameplay, GameplaySession, Outcome, SimplyLoveAssets,
};
pub use crate::theme_host_gameplay::{StageReport, UploadLine};
#[cfg(target_os = "windows")]
use crate::window_state::{WindowMinimizePlan, exclusive_fullscreen_focus_plan};
use crate::window_state::{
    apply_shell_surface_active, apply_shell_window_focus, apply_shell_window_occlusion,
};
use crate::{ShellState, UserEvent};

const TEXT_LAYOUT_CACHE_LIMIT: usize = 1_024;
/// Menu frames are clamped to this step; gameplay takes wall-clock time as `App` does.
const MAX_MENU_FRAME_SECONDS: f32 = 0.1;
/// Upload time per menu frame for Simply Love assets loading in the background.
const ASSET_UPLOAD_BUDGET: Duration = Duration::from_millis(2);
/// How long a menu frame may wait for glyphs its text needs from the glyph
/// cache's worker. Glyphs not ready by then appear a frame or two later.
const GLYPH_WAIT: Duration = Duration::from_millis(1);
/// Set this environment variable (to anything but `0`) to log startup phases
/// and, once a second during gameplay, frame timing against the song and
/// audio clocks. Lines are logged as warnings so the default log level shows them.
const TRACE_ENV: &str = "DEADSYNC_HOST_TRACE";

fn trace_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os(TRACE_ENV).is_some_and(|value| value != "0"))
}

/// Log at warn level under [`TRACE_ENV`], at info level otherwise.
pub(crate) fn host_log(args: std::fmt::Arguments<'_>) {
    if trace_enabled() {
        warn!("{args}");
    } else {
        info!("{args}");
    }
}

/// Frame timing gathered for one [`TRACE_ENV`] line.
struct GameplayTrace {
    started: Instant,
    window_start: Instant,
    frames: u32,
    dt_sum: f32,
    dt_max: f32,
}

type Effect<T> = ThemeEffect<<T as Theme>::Screen, <T as Theme>::RuntimeRequest>;

/// Services the host can perform for a theme.
pub enum HostRequest {
    ScanLibrary,
    PlayMusic { path: PathBuf, cut: AudioCut },
    StopMusic,
    ShowMedia {
        banner: Option<PathBuf>,
        background: Option<PathBuf>,
    },
    /// Small versions of these images, for list rows. Answered one by one
    /// with [`HostEvent::RowArt`] as each is ready.
    RowArt { paths: Vec<PathBuf> },
    /// Play one chart of a scanned song with the active profile's options.
    StartGameplay { simfile: PathBuf, chart_hash: String },
    /// Development: play the profile's last played chart. Never saves or
    /// submits a score.
    StartLastPlayed,
    /// Have the noteskin `name` ready for the theme's chart preview: loaded
    /// off-thread, its textures uploaded a few a frame, then
    /// [`HostEvent::FieldSkin`]. Silent if it is already resident.
    LoadNoteskin { name: String },
    /// The notes of one chart for the theme's chart preview, loaded
    /// off-thread and answered with [`HostEvent::ChartNotes`].
    LoadChartNotes { simfile: PathBuf, chart_hash: String },
}

/// Results the host reports back to a theme.
pub enum HostEvent {
    ScanProgress {
        done: usize,
        total: usize,
        label: String,
    },
    LibraryReady,
    /// Banner texture for the artwork last requested; `None` when absent or unreadable.
    Media { banner: Option<Arc<str>> },
    /// Scene art made from the requested artwork, with an accent colour
    /// taken from it. Arrives later than `Media`; all `None` if unusable.
    /// `key` is the softened full-bleed backdrop and `glass` a heavily
    /// blurred copy with the same framing for frosted panels (see
    /// [`proto::frost`]); each alternates between two textures so a theme
    /// can crossfade from the previous pair.
    Backdrop {
        key: Option<Arc<str>>,
        glass: Option<Arc<str>>,
        accent: Option<[f32; 3]>,
    },
    /// A row thumbnail is ready under `key`. Keys are reused, so a later
    /// event with the same key replaces what it showed. `size` is the
    /// thumbnail's size in pixels: the source's aspect, at no more than
    /// its own resolution, so a theme can lay it out without stretching.
    RowArt { path: PathBuf, key: Arc<str>, size: (u32, u32) },
    /// Host-owned gameplay ended with a result, passed or failed.
    StageFinished(StageReport),
    /// Host-owned gameplay was backed out of or could not start.
    StageCancelled,
    /// Save and upload status of the last finished stage changed.
    UploadStatus(Vec<UploadLine>),
    /// The noteskin asked for with `LoadNoteskin`, every texture it draws
    /// with resident; `None` if it would not load.
    FieldSkin(Option<Box<proto::field::FieldSkin>>),
    /// The notes asked for with `LoadChartNotes`; `None` if they would not load.
    ChartNotes { chart_hash: String, notes: Option<Box<proto::field::FieldNotes>> },
}

/// Row thumbnails live in a fixed ring of textures; the oldest is reused.
const THUMB_SLOTS: usize = 48;
/// Thumbnails keep their source's aspect and fit inside this box, which is
/// about a selected list row's height in device pixels at 4K. A standard
/// banner (2.56:1) fills it: 48 slots of these are about 25 MB.
const THUMB_BOX: (u32, u32) = (576, 224);

/// A decoded row thumbnail and the image it was made from.
/// Row art at [`THUMB_BOX`]'s size, and the size it should be seen at.
type Thumb = (PathBuf, deadlib_image::RgbaImage, (u32, u32));

/// Scene art alternates between two textures so a theme can crossfade.
const BACKDROP_KEYS: [&str; 2] = ["host/backdrop/0", "host/backdrop/1"];
/// The frosted-glass copy of the scene art, in the same slot as its backdrop.
const GLASS_KEYS: [&str; 2] = ["host/backdrop-glass/0", "host/backdrop-glass/1"];
/// The selection's banner alternates between two textures as well.
const BANNER_KEYS: [&str; 2] = ["host/banner/0", "host/banner/1"];

/// A decoded banner for the numbered `ShowMedia` request, and how long its
/// worker took over it.
type BannerLoaded = (u64, Option<deadlib_image::RgbaImage>, Duration);

/// Thumbnails stop uploading for this frame once they have taken this long.
const THUMB_UPLOAD_BUDGET: Duration = Duration::from_micros(1000);
/// Under [`TRACE_ENV`], a menu frame longer than this is logged by phase.
const HITCH: Duration = Duration::from_millis(8);

/// Scene art ready to upload: softened and glass copies, and its accent.
struct SceneArt {
    frosted: proto::frost::Frosted,
    accent: Option<[f32; 3]>,
}

/// Everything done to a background before it reaches the main thread:
/// decode, crop, accent and both blurs. Tens of milliseconds; off-thread.
fn prepare_scene(path: &std::path::Path) -> Option<SceneArt> {
    let scene = proto::frost::scene_art(path)?;
    let accent = proto::frost::accent_of(&scene);
    Some(SceneArt { frosted: proto::frost::frost(&scene), accent })
}

/// Chart notes for the theme's preview, by chart hash.
type NotesLoaded = (String, Option<Box<proto::field::FieldNotes>>);

/// Decoded textures the noteskin worker may hold ready ahead of the uploads.
const SKIN_DECODED_AHEAD: usize = 2;

/// The noteskin the theme's chart preview draws with, as Simply Love's
/// browser loads its own (`app::browser_skin`): compiled, its geometry
/// built and its textures decoded on a worker, uploaded here one a frame.
#[derive(Default)]
struct FieldSkinService {
    /// The skin loading or loaded.
    name: Option<String>,
    loading: Option<Receiver<proto::field::SkinLoad>>,
    skin: Option<Box<proto::field::FieldSkin>>,
    /// Every texture it draws with, as uploaded.
    keys: Vec<String>,
}

impl FieldSkinService {
    /// Have `name` ready. Loads again for a different skin, or when a
    /// texture it draws with is gone (gameplay or a renderer switch may
    /// have dropped it); otherwise nothing to do.
    fn want(&mut self, name: String, assets: &RenderAssets) {
        let same = self.name.as_deref() == Some(name.as_str());
        if same && (self.loading.is_some() || self.keys.iter().all(|key| assets.has_uploaded_texture_key(key))) {
            return;
        }
        let (tx, rx) = sync_channel(SKIN_DECODED_AHEAD);
        let metrics = space::Metrics::centered(space::screen_width(), space::screen_height());
        let worker_name = name.clone();
        let spawned = std::thread::Builder::new().name("proto-noteskin".to_owned()).spawn(move || {
            space::set_current_metrics(metrics);
            proto::field::load_skin(&worker_name, |message| tx.send(message).is_ok());
        });
        // Dropping an older receiver ends its worker at its next send.
        *self = Self { name: Some(name), loading: spawned.ok().map(|_| rx), skin: None, keys: Vec::new() };
    }

    /// Take one message from the worker. Returns the skin once every
    /// texture is up (or `Some(None)` if it failed), else `None`.
    fn pump(
        &mut self,
        assets: &mut RenderAssets,
        backend: &mut Backend,
    ) -> Option<Option<Box<proto::field::FieldSkin>>> {
        use proto::field::SkinLoad;
        let message = match self.loading.as_ref()?.try_recv() {
            Ok(message) => message,
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.loading = None;
                return None;
            }
        };
        match message {
            SkinLoad::Skin(skin) => self.skin = Some(skin),
            SkinLoad::Texture { key, image, sampler } => {
                // Up already -- gameplay's, with gameplay's sampler -- stays.
                if !assets.has_uploaded_texture_key(&key)
                    && let Err(e) = assets.update_texture_for_key_with_sampler(backend, &key, &image, sampler)
                {
                    warn!("Theme host: noteskin texture '{key}' did not upload: {e}");
                }
                self.keys.push(key);
            }
            SkinLoad::Done => {
                self.loading = None;
                return Some(self.skin.take());
            }
            SkinLoad::Failed(e) => {
                warn!("Theme host: noteskin '{}' did not load: {e}", self.name.as_deref().unwrap_or_default());
                self.loading = None;
                return Some(None);
            }
        }
        None
    }
}

enum ScanMessage {
    Progress {
        done: usize,
        total: usize,
        label: String,
    },
    Done,
}

/// What the shell needs from a theme in order to run it.
pub trait HostedTheme: Theme {
    type State;

    const CLEAR_COLOR: [f32; 4];
    const INITIAL_SCREEN: Self::Screen;

    /// Resolve a screen id (see [`Theme::screen_id`]) for `--theme name:Screen`.
    fn screen_named(id: &str) -> Option<Self::Screen>;
    fn asset_manifest() -> ThemeAssetManifest<impl Iterator<Item = TextureAssetSpec>>;
    /// Textures the theme draws in code; uploaded before the first frame.
    fn generated_textures() -> Vec<(&'static str, deadlib_image::RgbaImage)>;
    fn init() -> Self::State;
    fn enter(state: &mut Self::State, screen: Self::Screen) -> Effect<Self>;
    fn host_request(request: Self::RuntimeRequest) -> HostRequest;
    fn host_event(state: &mut Self::State, event: HostEvent) -> Effect<Self>;
    fn update(state: &mut Self::State, screen: Self::Screen, dt: f32) -> Effect<Self>;
    fn handle_input(state: &mut Self::State, screen: Self::Screen, ev: &InputEvent)
    -> Effect<Self>;
    fn pointer(state: &mut Self::State, screen: Self::Screen, event: PointerEvent)
    -> Effect<Self>;
    fn push_actors(state: &Self::State, screen: Self::Screen, actors: &mut Vec<Actor>);
    /// Whether the renderer draws offscreen render targets for this theme
    /// (see [`theme_render_targets_supported`]); told once graphics are up.
    fn set_render_targets(_state: &mut Self::State, _supported: bool) {}
    /// Offscreen passes drawn before the frame's actors, in order. Only
    /// asked for once [`Self::set_render_targets`] reported support.
    fn push_render_targets(_state: &Self::State, _screen: Self::Screen, _out: &mut Vec<RenderTarget>) {}
    /// Shaders the theme draws with (`Actor::Shaded`); registered with the
    /// renderer before the first frame.
    fn shaders() -> Vec<deadlib_render_core::shader::ShaderSource> {
        Vec::new()
    }
    /// Whether `Actor::Shaded` draws: the renderer supports theme shaders
    /// and every one in [`Self::shaders`] compiled. Told once at startup.
    fn set_custom_shaders(_state: &mut Self::State, _supported: bool) {}
    /// Fonts to fill in at run time with glyphs their sheets lack; see
    /// [`deadlib_assets::glyph_cache`].
    fn glyph_cache() -> Option<GlyphCacheConfig> {
        None
    }
    /// Which textures get a mip chain, asked for every one the host creates,
    /// Simply Love's gameplay textures included.
    fn texture_mip_policy() -> MipPolicyFn {
        no_mipmaps
    }
    /// Text to rasterise ahead of need once the library scan is done.
    fn prewarm_text(_state: &Self::State) -> String {
        String::new()
    }
    /// Where the music is, in seconds into the playing file, told before
    /// every menu update; `None` without audio.
    fn music_time(_state: &mut Self::State, _seconds: Option<f32>) {}
}

/// Mouse input for a theme, with positions in canvas pixels.
#[derive(Clone, Copy)]
pub enum PointerEvent {
    Move { x: f32, y: f32 },
    Press,
    Release,
    Scroll(f32),
}

impl HostedTheme for proto::ProtoTheme {
    type State = proto::State;

    const CLEAR_COLOR: [f32; 4] = proto::CLEAR_COLOR;
    const INITIAL_SCREEN: Self::Screen = proto::INITIAL_SCREEN;

    fn screen_named(id: &str) -> Option<Self::Screen> {
        proto::SCREENS
            .into_iter()
            .find(|screen| Self::screen_id(*screen).as_str().eq_ignore_ascii_case(id))
    }
    fn asset_manifest() -> ThemeAssetManifest<impl Iterator<Item = TextureAssetSpec>> {
        proto::asset_manifest()
    }
    fn generated_textures() -> Vec<(&'static str, deadlib_image::RgbaImage)> {
        proto::generated_textures()
    }
    fn glyph_cache() -> Option<GlyphCacheConfig> {
        Some(proto::glyph_cache_config())
    }
    fn texture_mip_policy() -> MipPolicyFn {
        proto::mips::texture_mip_policy
    }
    fn prewarm_text(_state: &Self::State) -> String {
        proto::prewarm_text()
    }
    fn init() -> Self::State {
        proto::init()
    }
    fn enter(state: &mut Self::State, screen: Self::Screen) -> Effect<Self> {
        proto::enter(state, screen)
    }
    fn host_request(request: Self::RuntimeRequest) -> HostRequest {
        use proto::ProtoRuntimeRequest as R;
        match request {
            R::ScanLibrary => HostRequest::ScanLibrary,
            R::PlayMusic { path, cut } => HostRequest::PlayMusic { path, cut },
            R::StopMusic => HostRequest::StopMusic,
            R::ShowMedia { banner, background } => HostRequest::ShowMedia { banner, background },
            R::RowArt { paths } => HostRequest::RowArt { paths },
            R::StartGameplay { simfile, chart_hash } => {
                HostRequest::StartGameplay { simfile, chart_hash }
            }
            R::StartLastPlayed => HostRequest::StartLastPlayed,
            R::LoadNoteskin { name } => HostRequest::LoadNoteskin { name },
            R::LoadChartNotes { simfile, chart_hash } => HostRequest::LoadChartNotes { simfile, chart_hash },
        }
    }
    fn host_event(state: &mut Self::State, event: HostEvent) -> Effect<Self> {
        match event {
            HostEvent::ScanProgress { done, total, label } => {
                proto::scan_progress(state, done, total, label);
            }
            HostEvent::LibraryReady => proto::library_ready(state),
            HostEvent::Media { banner } => proto::media_ready(state, banner),
            HostEvent::Backdrop { key, glass, accent } => {
                proto::backdrop_ready(state, key, glass, accent);
            }
            HostEvent::RowArt { path, key, size } => proto::row_art_ready(state, path, key, size),
            HostEvent::StageFinished(report) => {
                return proto::stage_finished(
                    state,
                    proto::StageReport {
                        title: report.title,
                        artist: report.artist,
                        difficulty: report.difficulty,
                        meter: report.meter,
                        score_percent: report.score_percent,
                        ex_percent: report.ex_percent,
                        failed: report.failed,
                        counts: report.counts,
                        uploads: report.uploads,
                    },
                );
            }
            HostEvent::StageCancelled => return proto::stage_cancelled(state),
            HostEvent::UploadStatus(uploads) => proto::upload_status(state, uploads),
            HostEvent::FieldSkin(skin) => proto::field_skin_ready(state, skin.map(|skin| *skin)),
            HostEvent::ChartNotes { chart_hash, notes } => {
                proto::chart_notes_ready(state, chart_hash, notes.map(|notes| *notes));
            }
        }
        ThemeEffect::None
    }
    fn update(state: &mut Self::State, screen: Self::Screen, dt: f32) -> Effect<Self> {
        proto::update(state, screen, dt)
    }
    fn music_time(state: &mut Self::State, seconds: Option<f32>) {
        proto::set_music_time(state, seconds);
    }
    fn handle_input(
        state: &mut Self::State,
        screen: Self::Screen,
        ev: &InputEvent,
    ) -> Effect<Self> {
        proto::handle_input(state, screen, ev)
    }
    fn pointer(
        state: &mut Self::State,
        screen: Self::Screen,
        event: PointerEvent,
    ) -> Effect<Self> {
        let event = match event {
            PointerEvent::Move { x, y } => proto::Pointer::Move { x, y },
            PointerEvent::Press => proto::Pointer::Press,
            PointerEvent::Release => proto::Pointer::Release,
            PointerEvent::Scroll(lines) => proto::Pointer::Scroll(lines),
        };
        proto::pointer(state, screen, event)
    }
    fn push_actors(state: &Self::State, screen: Self::Screen, actors: &mut Vec<Actor>) {
        proto::push_actors(state, screen, actors);
    }
    fn shaders() -> Vec<deadlib_render_core::shader::ShaderSource> {
        proto::shaders()
    }
    fn set_custom_shaders(state: &mut Self::State, supported: bool) {
        proto::set_custom_shaders(state, supported);
    }
    fn set_render_targets(state: &mut Self::State, supported: bool) {
        proto::set_render_targets(state, supported);
    }
    fn push_render_targets(state: &Self::State, screen: Self::Screen, out: &mut Vec<RenderTarget>) {
        proto::push_render_targets(state, screen, out);
    }
}

/// Whether hosted themes get offscreen render targets on `backend`.
///
/// Every backend draws them (song Lua's ActorFrameTextures), but themes'
/// menu targets (RGBA16F, rebuilt every frame) are only verified on OpenGL
/// and the software renderer so far; elsewhere themes keep their fallbacks.
/// To be replaced by the backend's capability query once it exists.
#[must_use]
pub const fn theme_render_targets_supported(backend: BackendType) -> bool {
    matches!(backend, BackendType::OpenGL | BackendType::Software)
}

/// The theme named by `--theme <name>` or `--theme=<name>`, if any.
#[must_use]
pub fn requested_theme(args: &[String]) -> Option<&str> {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--theme" {
            return args.next().map(String::as_str);
        }
        if let Some(name) = arg.strip_prefix("--theme=") {
            return Some(name);
        }
    }
    None
}

/// Run the named theme in place of the default application.
///
/// # Errors
/// Returns an error for an unknown theme name or if the window, renderer, or
/// event loop fails.
pub fn run(
    name: &str,
    dirs: &AppDirs,
    audio: AudioControl,
    music_clock: MusicClock,
) -> Result<(), Box<dyn Error>> {
    // `name:Screen` starts on a specific screen, for development.
    let (name, screen) = name.split_once(':').map_or((name, None), |(n, s)| (n, Some(s)));
    if name.eq_ignore_ascii_case(proto::NAME) {
        run_theme::<proto::ProtoTheme>(dirs, audio, music_clock, screen)
    } else {
        Err(format!("unknown theme '{name}' (available: {})", proto::NAME).into())
    }
}

/// Start a one-player singles session on the machine's default P1 profile.
/// Local score saving and online submission both key off this activation.
fn activate_default_profile() {
    profile::set_session_play_style(deadsync_profile::PlayStyle::Single);
    profile::set_session_player_side(deadsync_profile::PlayerSide::P1);
    profile::set_session_joined(true, false);
    let (p1, _) = config::runtime::default_profiles();
    let [active, _] =
        deadsync_profile::app_runtime::load_default_profiles_for_joined_sides_with_defaults([
            p1, None,
        ]);
    info!("Theme host: active profile '{}'", active.display_name);
}

fn run_theme<T: HostedTheme>(
    dirs: &AppDirs,
    audio: AudioControl,
    music_clock: MusicClock,
    start_screen: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    let cfg = config::runtime::get();
    activate_default_profile();
    let screen = match start_screen {
        Some(id) => T::screen_named(id).ok_or_else(|| format!("unknown screen '{id}'"))?,
        None => T::INITIAL_SCREEN,
    };
    let event_loop: EventLoop<UserEvent> = EventLoop::<UserEvent>::with_user_event().build()?;
    let (smx_p1_serial, smx_p2_serial) = config::runtime::smx_pad_assignment();
    let pending_inputs = PendingInputs::default();
    launch_input_backends(
        event_loop.create_proxy(),
        pending_inputs.clone(),
        InputBackendConfig {
            data_dir: dirs.data_dir.clone(),
            #[cfg(target_os = "windows")]
            windows_pad_backend: cfg.windows_gamepad_backend,
            smx_input: cfg.smx_input,
            smx_p1_serial,
            smx_p2_serial,
        },
    );
    // Themes on this host are used with the mouse.
    deadlib_window::event::set_mouse_events(true);
    let mut assets = RenderAssets::new();
    assets.set_mip_policy(T::texture_mip_policy());
    let now = Instant::now();
    let (backdrop_tx, backdrop_rx) = channel();
    // The same roots `app::init_paths` installed for `deadsync_assets`.
    let asset_paths = dirs.asset_paths(std::env::current_dir().ok().as_deref());
    let mut host = Host::<T> {
        shell: ShellState::new(&cfg, 0),
        input: deadsync_input::with_keymap(|km| InputState::new(km, cfg.input_debounce_seconds)),
        pending_inputs,
        settled_input: InputBoundary::capture(),
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        keyboard_handover: KeyboardHandover::default(),
        assets,
        glyphs: None,
        media: DynamicMedia::new(),
        audio,
        music_clock,
        gameplay: None,
        trace: None,
        menu_timing: MenuTiming::default(),
        simply_love: None,
        simply_love_paths: Some(asset_paths),
        uploads: None,
        songs_root: dirs.songs_dir(),
        scan: None,
        library_loaded: false,
        last_played_pending: false,
        backdrop_tx,
        backdrop_rx,
        backdrop_request: 0,
        backdrop_slot: 0,
        thumb_channel: channel(),
        banner_channel: channel(),
        banner_slot: 0,
        hitch: HitchTrace::default(),
        thumb_next: 0,
            thumbs_made: 0,
        field_skin: FieldSkinService::default(),
        notes_channel: channel(),
        window: None,
        backend: None,
        backend_type: cfg.video_renderer,
        focused: false,
        screen,
        state: T::init(),
        actors: Vec::with_capacity(256),
        text_cache: compose::TextLayoutCache::new(TEXT_LAYOUT_CACHE_LIMIT),
        scratch: compose::ComposeScratch::default(),
        render_targets: Vec::new(),
        launched: now,
        first_frame_drawn: false,
        started: now,
        last_frame: now,
    };
    event_loop.run_app(&mut host)?;
    Ok(())
}

struct Host<T: HostedTheme> {
    shell: ShellState,
    input: InputState,
    /// Input posted by the native backends and not handled yet.
    pending_inputs: PendingInputs,
    /// Debounce may settle up to here, as in `App::flush_due_input_events`.
    settled_input: InputBoundary,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    keyboard_handover: KeyboardHandover,
    assets: RenderAssets,
    /// Glyphs the theme's font sheets lack, made as its text needs them.
    glyphs: Option<GlyphCache>,
    media: DynamicMedia,
    audio: AudioControl,
    music_clock: MusicClock,
    /// While set, gameplay replaces the theme's screen for input, update and draw.
    gameplay: Option<GameplaySession>,
    trace: Option<GameplayTrace>,
    /// Menu frame costs, logged every few seconds.
    menu_timing: MenuTiming,
    /// Simply Love's gameplay assets, loading in the background.
    simply_love: Option<SimplyLoveAssets>,
    /// Where to load them from, until that load starts after the first frame.
    simply_love_paths: Option<AssetPaths>,
    /// Save and upload status of the last finished stage, until the theme navigates on.
    uploads: Option<host_gameplay::UploadWatch>,
    songs_root: PathBuf,
    scan: Option<Receiver<ScanMessage>>,
    library_loaded: bool,
    /// A `StartLastPlayed` request is waiting for the library scan.
    last_played_pending: bool,
    backdrop_tx: Sender<(u64, Option<SceneArt>)>,
    backdrop_rx: Receiver<(u64, Option<SceneArt>)>,
    /// Identifies the newest backdrop request; older results are dropped.
    backdrop_request: u64,
    backdrop_slot: usize,
    thumb_channel: (Sender<Thumb>, Receiver<Thumb>),
    banner_channel: (Sender<BannerLoaded>, Receiver<BannerLoaded>),
    banner_slot: usize,
    hitch: HitchTrace,
    thumb_next: usize,
    /// Row-art textures that exist so far; see `reserve_thumb`.
    thumbs_made: usize,
    /// The chart preview's noteskin, loading or resident.
    field_skin: FieldSkinService,
    /// Chart notes loaded for the theme's preview, by chart hash.
    notes_channel: (Sender<NotesLoaded>, Receiver<NotesLoaded>),
    window: Option<Arc<Window>>,
    backend: Option<Backend>,
    backend_type: BackendType,
    focused: bool,
    screen: T::Screen,
    state: T::State,
    actors: Vec<Actor>,
    render_targets: Vec<RenderTarget>,
    text_cache: compose::TextLayoutCache,
    scratch: compose::ComposeScratch,
    launched: Instant,
    first_frame_drawn: bool,
    started: Instant,
    last_frame: Instant,
}

impl<T: HostedTheme> Host<T> {
    fn init_graphics(&mut self, event_loop: &ActiveEventLoop) -> Result<(), Box<dyn Error>> {
        let cfg = config::runtime::get();
        let startup = renderer_startup_config(
            &mut self.shell,
            RendererStartupSettings {
                backend_type: cfg.video_renderer,
                high_dpi: cfg.high_dpi,
                fallback_fullscreen_type: cfg.fullscreen_type,
                // Themes on this host take mouse input, so the pointer stays visible.
                hide_cursor: false,
                gfx_debug_enabled: cfg.gfx_debug,
                software_renderer_threads: cfg.software_renderer_threads,
            },
        );
        let setup = crate::window::create_app_window(
            event_loop,
            startup.window,
            &mut self.shell.fullscreen_state,
        )?;
        self.shell.display_monitor = setup.monitor;
        let window = setup.window;
        let renderer = startup.renderer;
        self.backend_type = renderer.backend_type;
        T::set_render_targets(&mut self.state, theme_render_targets_supported(self.backend_type));
        let phase = Instant::now();

        let size = render_size_for_window(&window, renderer.backend_type, renderer.high_dpi);
        let metrics = metrics_for_aspect(renderer.display_aspect_ratio);
        space::set_current_window_px(size.width, size.height);
        space::set_current_metrics(metrics);
        let mut backend = create_backend(
            renderer.backend_type,
            window.clone(),
            metrics.projection(),
            renderer.vsync_enabled,
            renderer.present_mode_policy,
            renderer.gfx_debug_enabled,
            renderer.high_dpi,
        )?;
        let window_ms = phase.elapsed().as_secs_f64() * 1000.0;
        let phase = Instant::now();
        // Only what the theme's first frame draws; Simply Love's gameplay
        // assets follow in the background once that frame is up.
        if let Some(paths) = &self.simply_love_paths {
            host_gameplay::load_first_frame_assets(
                &mut self.assets,
                &mut backend,
                paths,
                T::asset_manifest(),
            )?;
        }
        let assets_ms = phase.elapsed().as_secs_f64() * 1000.0;
        let phase = Instant::now();
        for (key, image) in T::generated_textures() {
            self.assets.update_texture_for_key(&mut backend, key, &image)?;
        }
        let mut shaders_ok = backend.capabilities().custom_shaders;
        if shaders_ok {
            for source in T::shaders() {
                if let Err(error) = backend.register_shader(&source) {
                    error!("Theme shader {} failed: {error}", source.name);
                    shaders_ok = false;
                }
            }
        }
        info!(target: "startup", "Theme shaders: {}", if shaders_ok { "on" } else { "off" });
        T::set_custom_shaders(&mut self.state, shaders_ok);
        host_log(format_args!(
            "Theme host startup: window+renderer {window_ms:.0} ms, theme assets {assets_ms:.0} ms, generated textures {:.0} ms, {:.0} ms since launch",
            phase.elapsed().as_secs_f64() * 1000.0,
            self.launched.elapsed().as_secs_f64() * 1000.0
        ));
        self.shell.metrics = metrics;
        self.glyphs = T::glyph_cache().map(GlyphCache::new);

        window.set_visible(true);
        let focused = window.has_focus()
            || deadlib_window::window_focus::focus_unmanaged_startup_window(&window);
        self.set_focused(focused);
        let now = Instant::now();
        self.started = now;
        self.last_frame = now;
        self.shell.reset_frame_clock(now);
        self.shell.note_redraw_requested(now, "startup");
        window.request_redraw();
        self.window = Some(window);
        self.backend = Some(backend);
        let effect = T::enter(&mut self.state, self.screen);
        self.apply(effect, event_loop);
        info!(
            "Theme host started on screen {}",
            T::screen_id(self.screen).as_str()
        );
        Ok(())
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        if let Err(e) = self.shell.fullscreen_state.set_focused(focused) {
            warn!("Failed to change fullscreen focus: {e}");
        }
        deadlib_input_native::set_raw_keyboard_window_focused(focused);
        let plan = apply_shell_window_focus(&mut self.shell, focused, Instant::now());
        if !focused {
            self.input.clear();
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            self.keyboard_handover.clear();
        }
        self.sync_input_capture();
        if let Some(reason) = plan.redraw_reason {
            self.request_redraw(reason);
        }
    }

    fn request_redraw(&mut self, reason: &'static str) {
        if let Some(window) = &self.window
            && !self.shell.redraw_pending()
        {
            self.shell.note_redraw_requested(Instant::now(), reason);
            window.request_redraw();
        }
    }

    /// As `App::apply_present_back_pressure`.
    fn present_back_pressure(&self) -> bool {
        if self.shell.vsync_enabled {
            return false;
        }
        if cfg!(target_os = "macos") && self.backend_type == BackendType::OpenGL {
            return true;
        }
        self.shell.present_mode_policy == PresentModePolicy::Mailbox
    }

    /// Gameplay keeps foreground pacing while unfocused, as in `App`; menus
    /// and an occluded or minimised window drop to the background rate.
    fn frame_interval_state(&self) -> deadlib_platform::frame_pacing::FrameIntervalState {
        self.shell
            .frame_loop
            .interval_state(self.shell.vsync_enabled, self.gameplay.is_none())
    }

    /// Windows only suppresses legacy key messages during gameplay, as
    /// `App::sync_gameplay_input_capture` does; elsewhere capture is untouched.
    fn sync_input_capture(&self) {
        if cfg!(windows) {
            deadlib_input_native::set_raw_keyboard_capture_enabled(
                self.focused && self.gameplay.is_some(),
            );
        }
    }

    fn apply(&mut self, effect: Effect<T>, event_loop: &ActiveEventLoop) {
        match effect {
            ThemeEffect::None => {}
            ThemeEffect::Batch(effects) => {
                for effect in effects {
                    self.apply(effect, event_loop);
                }
            }
            ThemeEffect::Navigate(screen) | ThemeEffect::NavigateNoFade(screen) => {
                info!(
                    "Theme host: {} -> {}",
                    T::screen_id(self.screen).as_str(),
                    T::screen_id(screen).as_str()
                );
                self.uploads = None;
                self.last_played_pending = false;
                self.screen = screen;
                let effect = T::enter(&mut self.state, screen);
                self.apply(effect, event_loop);
            }
            // Screens and sounds of the main app; hosted themes run their own.
            ThemeEffect::LeaveEvaluation | ThemeEffect::UiCue(_) => {
                warn!("Theme host: unsupported effect from the theme");
            }
            ThemeEffect::Exit | ThemeEffect::Shutdown => {
                self.audio.stop_music();
                event_loop.exit();
            }
            ThemeEffect::Runtime(request) => self.serve(T::host_request(request), event_loop),
        }
    }

    fn notify(&mut self, event: HostEvent, event_loop: &ActiveEventLoop) {
        let effect = T::host_event(&mut self.state, event);
        self.apply(effect, event_loop);
    }

    fn serve(&mut self, request: HostRequest, event_loop: &ActiveEventLoop) {
        match request {
            HostRequest::ScanLibrary => self.start_scan(),
            HostRequest::PlayMusic { path, cut } => self.audio.play_music(
                path,
                deadlib_audio::stream::Cut {
                    start_sec: cut.start_sec,
                    length_sec: cut.length_sec,
                    fade_in_sec: cut.fade_in_sec,
                    fade_out_sec: cut.fade_out_sec,
                },
                true,
                1.0,
            ),
            HostRequest::StopMusic => self.audio.stop_music(),
            HostRequest::ShowMedia { banner, background } => {
                // Decoding a banner, and decoding and blurring a full-size
                // background, take long enough to hitch a frame, so both
                // happen off-thread. The banner has a thread of its own: it
                // is ready well before the backdrop.
                self.backdrop_request += 1;
                let request = self.backdrop_request;
                match banner {
                    Some(path) => {
                        let tx = self.banner_channel.0.clone();
                        let options = crate::dynamic_media::banner_cache_options();
                        std::thread::spawn(move || {
                            let started = Instant::now();
                            let image = deadsync_assets::media_cache::load_banner_source_rgba(&path, options)
                                .inspect_err(|e| warn!("Theme host: banner '{}': {e}", path.display()))
                                .ok();
                            let _ = tx.send((request, image, started.elapsed()));
                        });
                    }
                    None => self.notify(HostEvent::Media { banner: None }, event_loop),
                }
                let tx = self.backdrop_tx.clone();
                match background {
                    Some(path) => {
                        std::thread::spawn(move || {
                            let _ = tx.send((request, prepare_scene(&path)));
                        });
                    }
                    None => {
                        let _ = tx.send((request, None));
                    }
                }
            }
            HostRequest::RowArt { paths } => {
                let tx = self.thumb_channel.0.clone();
                std::thread::spawn(move || {
                    for path in paths {
                        if let Some(image) = proto::frost::thumbnail(&path, THUMB_BOX)
                            && tx.send((path, proto::frost::stretched(&image, THUMB_BOX), image.dimensions())).is_err()
                        {
                            return;
                        }
                    }
                });
            }
            HostRequest::StartGameplay { simfile, chart_hash } => {
                match host_gameplay::find_song(&simfile) {
                    // The only place a score may be recorded from: a song
                    // the player chose and started.
                    Some(song) => self.start_gameplay(&song, &chart_hash, true, event_loop),
                    None => {
                        error!("Theme host: '{}' is not in the library", simfile.display());
                        self.cancel_stage(event_loop);
                    }
                }
            }
            HostRequest::LoadNoteskin { name } => self.field_skin.want(name, &self.assets),
            HostRequest::LoadChartNotes { simfile, chart_hash } => {
                let tx = self.notes_channel.0.clone();
                let offset = config::runtime::get().global_offset_seconds;
                std::thread::spawn(move || {
                    let notes = proto::field::load_notes(&simfile, &chart_hash, |song, charts| {
                        crate::song_loading::load_gameplay_charts(song, charts, offset)
                    })
                        .inspect_err(|e| warn!("Theme host: chart preview notes: {e}"))
                        .ok()
                        .map(Box::new);
                    let _ = tx.send((chart_hash, notes));
                });
            }
            HostRequest::StartLastPlayed => {
                if self.library_loaded {
                    self.start_last_played(event_loop);
                } else {
                    self.last_played_pending = true;
                    self.start_scan();
                }
            }
        }
    }

    fn start_last_played(&mut self, event_loop: &ActiveEventLoop) {
        match host_gameplay::last_played_or_first() {
            Some((song, chart_hash)) => self.start_gameplay(&song, &chart_hash, false, event_loop),
            None => {
                error!("Theme host: the library has no chart to play");
                self.cancel_stage(event_loop);
            }
        }
    }

    /// A stage could not start: leave audio stopped and tell the theme.
    fn cancel_stage(&mut self, event_loop: &ActiveEventLoop) {
        self.audio.stop_music();
        self.notify(HostEvent::StageCancelled, event_loop);
    }

    fn start_gameplay(
        &mut self,
        song: &Arc<deadsync_chart::SongData>,
        chart_hash: &str,
        submit_scores: bool,
        event_loop: &ActiveEventLoop,
    ) {
        let Some(backend) = self.backend.as_mut() else {
            self.cancel_stage(event_loop);
            return;
        };
        // Gameplay draws with Simply Love's assets; wait for any still loading.
        if let Some(loader) = self
            .simply_love
            .take()
            .or_else(|| self.simply_love_paths.take().map(SimplyLoveAssets::spawn))
        {
            loader.finish(&mut self.assets, backend, &mut self.media);
        }
        self.uploads = None;
        let started = Instant::now();
        match GameplaySession::start(
            song,
            chart_hash,
            submit_scores,
            &self.shell.metrics,
            &mut self.assets,
            backend,
            &mut self.media,
            &mut self.audio,
            &mut self.music_clock,
        ) {
            Ok(session) => {
                self.gameplay = Some(session);
                self.sync_input_capture();
                if let Some(window) = &self.window {
                    window.set_cursor_visible(false);
                }
                let now = Instant::now();
                host_log(format_args!(
                    "Theme host: gameplay ready in {:.0} ms",
                    now.duration_since(started).as_secs_f64() * 1000.0
                ));
                self.trace = trace_enabled().then_some(GameplayTrace {
                    started: now,
                    window_start: now,
                    frames: 0,
                    dt_sum: 0.0,
                    dt_max: 0.0,
                });
                // Loading time is not gameplay time, as in `App::poll_pending_gameplay_init`.
                self.last_frame = now;
            }
            Err(e) => {
                error!("Theme host: cannot start '{}': {e}", song.title);
                self.cancel_stage(event_loop);
            }
        }
    }

    /// Close gameplay after it reported `outcome` and tell the theme.
    fn end_gameplay(&mut self, outcome: Outcome, event_loop: &ActiveEventLoop) {
        let (Some(session), Some(backend)) = (self.gameplay.take(), self.backend.as_mut()) else {
            return;
        };
        let finished =
            session.finish(outcome, &mut self.assets, backend, &mut self.media, &mut self.audio);
        self.sync_input_capture();
        self.trace = None;
        if let Some(window) = &self.window {
            window.set_cursor_visible(true);
        }
        match finished {
            Some((report, uploads)) => {
                self.notify(HostEvent::StageFinished(report), event_loop);
                self.uploads = Some(uploads);
            }
            None => self.notify(HostEvent::StageCancelled, event_loop),
        }
    }

    fn poll_uploads(&mut self, now: Instant, event_loop: &ActiveEventLoop) {
        if let Some(lines) = self.uploads.as_mut().and_then(|uploads| uploads.poll(now)) {
            self.notify(HostEvent::UploadStatus(lines), event_loop);
        }
    }

    fn poll_banner(&mut self, event_loop: &ActiveEventLoop) {
        while let Ok((request, image, took)) = self.banner_channel.1.try_recv() {
            // The selection has moved on; its own banner is on the way.
            if request != self.backdrop_request {
                continue;
            }
            if trace_enabled() {
                warn!("Theme host: banner decoded off-thread in {:.1} ms", took.as_secs_f64() * 1e3);
            }
            let banner = image.zip(self.backend.as_mut()).and_then(|(image, backend)| {
                self.banner_slot ^= 1;
                let key = BANNER_KEYS[self.banner_slot];
                self.assets
                    .update_texture_for_key(backend, key, &image)
                    .inspect_err(|e| error!("Failed to upload banner: {e}"))
                    .ok()
                    .map(|()| Arc::from(key))
            });
            self.notify(HostEvent::Media { banner }, event_loop);
        }
    }

    fn poll_thumbs(&mut self, event_loop: &ActiveEventLoop) {
        // A time limit per frame keeps a burst of arrivals from hitching.
        let started = Instant::now();
        while started.elapsed() < THUMB_UPLOAD_BUDGET {
            let Ok((path, image, size)) = self.thumb_channel.1.try_recv() else {
                self.reserve_thumb();
                return;
            };
            let Some(backend) = self.backend.as_mut() else {
                return;
            };
            let key = format!("host/thumb/{}", self.thumb_next);
            self.thumb_next = (self.thumb_next + 1) % THUMB_SLOTS;
            if self.assets.update_texture_for_key(backend, &key, &image).is_ok() {
                self.notify(HostEvent::RowArt { path, key: Arc::from(key), size }, event_loop);
            }
        }
    }

    /// Make one row-art texture ahead of need, in an idle frame. All are the
    /// same size, so art arriving mid-scroll only fills one: replacing a
    /// texture outright can stall the driver for tens of milliseconds.
    fn reserve_thumb(&mut self) {
        let Some(backend) = self.backend.as_mut().filter(|_| self.thumbs_made < THUMB_SLOTS) else {
            return;
        };
        let key = format!("host/thumb/{}", self.thumbs_made);
        self.thumbs_made += 1;
        if !self.assets.has_uploaded_texture_key(&key) {
            let blank = deadlib_image::RgbaImage::new(THUMB_BOX.0, THUMB_BOX.1);
            if let Err(e) = self.assets.update_texture_for_key(backend, &key, &blank) {
                warn!("Theme host: row art texture: {e}");
            }
        }
    }

    /// Hand over chart notes as they load, and keep the preview's noteskin
    /// uploading: one texture a frame, so a heavy skin never stalls one.
    fn poll_field(&mut self, event_loop: &ActiveEventLoop) {
        while let Ok((chart_hash, notes)) = self.notes_channel.1.try_recv() {
            self.notify(HostEvent::ChartNotes { chart_hash, notes }, event_loop);
        }
        let Some(backend) = self.backend.as_mut() else {
            return;
        };
        if let Some(skin) = self.field_skin.pump(&mut self.assets, backend) {
            self.notify(HostEvent::FieldSkin(skin), event_loop);
        }
    }

    fn poll_backdrop(&mut self, event_loop: &ActiveEventLoop) {
        while let Ok((request, art)) = self.backdrop_rx.try_recv() {
            if request != self.backdrop_request {
                continue;
            }
            let (Some(art), Some(backend)) = (art, self.backend.as_mut()) else {
                self.notify(HostEvent::Backdrop { key: None, glass: None, accent: None }, event_loop);
                continue;
            };
            // Both images are small (at most 640x360 and 160x90), so the
            // uploads cost well under a millisecond.
            self.backdrop_slot ^= 1;
            let (key, glass_key) = (BACKDROP_KEYS[self.backdrop_slot], GLASS_KEYS[self.backdrop_slot]);
            if let Err(e) = self.assets.update_texture_for_key(backend, key, &art.frosted.calm) {
                error!("Failed to upload backdrop: {e}");
                continue;
            }
            let glass = match self.assets.update_texture_for_key(backend, glass_key, &art.frosted.glass) {
                Ok(()) => Some(Arc::from(glass_key)),
                Err(e) => {
                    error!("Failed to upload backdrop glass: {e}");
                    None
                }
            };
            self.notify(
                HostEvent::Backdrop { key: Some(Arc::from(key)), glass, accent: art.accent },
                event_loop,
            );
        }
    }

    fn start_scan(&mut self) {
        if self.scan.is_some() {
            return;
        }
        let (tx, rx) = sync_channel(64);
        let songs_root = self.songs_root.clone();
        std::thread::spawn(move || {
            let mut last_sent = Instant::now();
            let mut on_song = |done: usize, total: usize, pack: &str, song: &str| {
                if done != total && last_sent.elapsed() < Duration::from_millis(33) {
                    return;
                }
                last_sent = Instant::now();
                let _ = tx.try_send(ScanMessage::Progress {
                    done,
                    total,
                    label: format!("{pack} / {song}"),
                });
            };
            deadsync_simfile::app_runtime::scan_and_load_songs_with_progress_counts(
                &songs_root,
                crate::song_loading::additional_song_roots(),
                crate::song_loading::scan_options(),
                deadsync_simfile::scan::SongScanMode::Startup,
                &mut on_song,
                config::runtime::group_is_never_cached,
            );
            let _ = tx.send(ScanMessage::Done);
        });
        self.scan = Some(rx);
    }

    fn poll_scan(&mut self, event_loop: &ActiveEventLoop) {
        let mut done = false;
        while let Some(message) = self.scan.as_ref().and_then(|rx| rx.try_recv().ok()) {
            match message {
                ScanMessage::Progress { done, total, label } => {
                    self.notify(HostEvent::ScanProgress { done, total, label }, event_loop);
                }
                ScanMessage::Done => done = true,
            }
        }
        if done {
            self.scan = None;
            self.library_loaded = true;
            self.notify(HostEvent::LibraryReady, event_loop);
            if let Some(glyphs) = &mut self.glyphs {
                let text = T::prewarm_text(&self.state);
                glyphs.set_prewarm_text(&self.assets, &text);
            }
            if std::mem::take(&mut self.last_played_pending) {
                self.start_last_played(event_loop);
            }
        }
    }

    /// Themes get the mouse on their own screens; gameplay ignores it.
    fn pointer(&mut self, event: PointerEvent, event_loop: &ActiveEventLoop) {
        if self.gameplay.is_none() {
            let effect = T::pointer(&mut self.state, self.screen, event);
            self.apply(effect, event_loop);
        }
    }

    fn dispatch(&mut self, events: impl Iterator<Item = InputEvent>, event_loop: &ActiveEventLoop) {
        for ev in events {
            let in_gameplay = self.gameplay.is_some();
            if let Some(session) = &mut self.gameplay {
                let physical = self.input.physical_input(&ev);
                let outcome =
                    session.handle_input(&ev, physical, &mut self.audio, &mut self.music_clock);
                if outcome != Outcome::Running {
                    self.end_gameplay(outcome, event_loop);
                }
            } else {
                let effect = T::handle_input(&mut self.state, self.screen, &ev);
                self.apply(effect, event_loop);
            }
            // One physical press must not act on both gameplay and the theme.
            if in_gameplay != self.gameplay.is_some() {
                break;
            }
        }
    }

    fn key(&mut self, raw: RawKeyboardEvent, event_loop: &ActiveEventLoop) {
        if !self.focused {
            return;
        }
        let key = self.input.key_event(raw);
        let events = self.input.map_key(key, Instant::now);
        self.dispatch(events, event_loop);
    }

    /// One update and, unless the window cannot be seen, one draw. Like
    /// `App::run_frame`, this runs once per delivered redraw.
    fn frame(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;
        self.poll_scan(event_loop);
        self.hitch.begin(now);
        self.poll_backdrop(event_loop);
        self.hitch.mark("backdrop");
        self.poll_banner(event_loop);
        self.hitch.mark("banner");
        self.poll_thumbs(event_loop);
        self.hitch.mark("thumbs");
        self.poll_field(event_loop);
        self.hitch.mark("noteskin+notes");
        self.poll_uploads(now, event_loop);
        if self.gameplay.is_none()
            && let (Some(loader), Some(backend)) = (&mut self.simply_love, &mut self.backend)
        {
            loader.pump(&mut self.assets, backend, ASSET_UPLOAD_BUDGET);
        }
        // Captured before looking at the queue, so debounce never settles past
        // input that is posted but not handled yet.
        let candidate = InputBoundary::capture();
        self.settled_input.advance_if_drained(&self.pending_inputs, candidate);
        while let Some(events) = self.input.next_due(self.settled_input.instant, Instant::now()) {
            self.dispatch(events, event_loop);
        }
        let polled = Instant::now();
        self.hitch.mark("assets+input");
        // Gameplay takes wall-clock time like `App` (its song position comes
        // from the audio clock regardless); menus keep a bounded step.
        let dt = if self.gameplay.is_some() {
            elapsed
        } else {
            elapsed.min(MAX_MENU_FRAME_SECONDS)
        };
        // Advance `act!` tweens, as `App::run_frame` does before its updates.
        deadlib_present::runtime::tick(dt);
        if let Some(session) = &mut self.gameplay {
            let outcome = session.update(dt, &mut self.audio, &mut self.music_clock);
            self.trace_gameplay_frame(dt);
            if outcome != Outcome::Running {
                self.end_gameplay(outcome, event_loop);
            }
        } else {
            let music = self
                .audio
                .is_available()
                .then(|| self.music_clock.snapshot())
                .filter(|clock| clock.has_music_mapping)
                .map(|clock| (clock.music_nanos as f64 * 1e-9) as f32);
            T::music_time(&mut self.state, music);
            let effect = T::update(&mut self.state, self.screen, dt);
            self.hitch.mark("update");
            self.apply(effect, event_loop);
            self.hitch.mark("requests");
            let updated = Instant::now();
            self.menu_timing.pre[0] += polled.duration_since(now).as_secs_f64();
            self.menu_timing.pre[1] += updated.duration_since(polled).as_secs_f64();
        }
        if !self.shell.should_skip_compose_and_draw() {
            self.draw(now, event_loop);
        }
        if self.gameplay.is_none() {
            self.hitch.end();
        }
        if !self.first_frame_drawn {
            self.first_frame_drawn = true;
            host_log(format_args!(
                "Theme host: first frame {:.0} ms after launch",
                self.launched.elapsed().as_secs_f64() * 1000.0
            ));
        }
        if let Some(paths) = self.simply_love_paths.take() {
            self.simply_love = Some(SimplyLoveAssets::spawn(paths));
        }
        // Uncapped modes chain the next frame, as `App::chain_continuous_redraw`.
        if self.frame_interval_state().interval.is_none()
            && !self.shell.should_skip_compose_and_draw()
        {
            self.request_redraw("chain");
        }
    }

    fn trace_gameplay_frame(&mut self, dt: f32) {
        let Some(trace) = &mut self.trace else {
            return;
        };
        trace.frames += 1;
        trace.dt_sum += dt;
        trace.dt_max = trace.dt_max.max(dt);
        let now = Instant::now();
        let window = now.duration_since(trace.window_start).as_secs_f32();
        if window < 1.0 {
            return;
        }
        let line = self
            .gameplay
            .as_ref()
            .map(|session| session.trace_line(&mut self.music_clock))
            .unwrap_or_default();
        warn!(
            "Theme host trace: wall={:.1}s window={window:.2}s frames={} dt_sum={:.3}s dt_max={:.3}s focused={} occluded={} surface={} {line}",
            now.duration_since(trace.started).as_secs_f32(),
            trace.frames,
            trace.dt_sum,
            trace.dt_max,
            self.shell.frame_loop.window_focused(),
            self.shell.frame_loop.window_occluded(),
            self.shell.frame_loop.surface_active(),
        );
        trace.window_start = now;
        trace.frames = 0;
        trace.dt_sum = 0.0;
        trace.dt_max = 0.0;
    }

    fn draw(&mut self, now: Instant, event_loop: &ActiveEventLoop) {
        let back_pressure = self.present_back_pressure();
        if let (Some(session), Some(backend)) = (&mut self.gameplay, &mut self.backend) {
            if let Err(e) = session.draw(
                &self.assets,
                backend,
                &self.shell.metrics,
                now.duration_since(self.started).as_secs_f32(),
                back_pressure,
            ) {
                error!("Failed to draw gameplay frame: {e}");
                event_loop.exit();
            }
            return;
        }

        let t_build = Instant::now();
        self.actors.clear();
        T::push_actors(&self.state, self.screen, &mut self.actors);
        self.render_targets.clear();
        T::push_render_targets(&self.state, self.screen, &mut self.render_targets);
        let t_glyphs = Instant::now();
        self.hitch.mark("actors");
        if let (Some(glyphs), Some(backend)) = (&mut self.glyphs, &mut self.backend) {
            glyphs.request_actors(&self.assets, &self.actors);
            for target in &self.render_targets {
                glyphs.request_actors(&self.assets, &target.children);
            }
            glyphs.pump(&mut self.assets, backend, GLYPH_WAIT);
            if glyphs.busy() {
                self.request_redraw("glyph cache");
            }
        }
        let t_compose = Instant::now();
        self.hitch.mark("glyphs");
        self.text_cache.begin_frame_stats(false);
        self.scratch.begin_frame_stats(false);
        // With no targets this is exactly the single-pass screen build.
        let mut frame = compose::build_passes(
            std::iter::once(compose::ActorSegment::new(&self.actors)),
            &self.render_targets,
            T::CLEAR_COLOR,
            &self.shell.metrics,
            self.assets.fonts(),
            now.duration_since(self.started).as_secs_f32(),
            &mut self.text_cache,
            &mut self.scratch,
            self.assets.texture_context(),
            None,
        );
        let t_draw = Instant::now();
        self.hitch.mark("passes");
        if let Some(backend) = &mut self.backend
            && let Err(e) = backend.draw(&frame, self.assets.textures(), back_pressure)
        {
            error!("Failed to draw frame: {e}");
            event_loop.exit();
        }
        let t_end = Instant::now();
        self.hitch.mark("draw");
        let vertices = frame.mesh_vertices.len() + frame.render_targets.iter().map(|t| t.mesh_vertices.len()).sum::<usize>();
        self.menu_timing.note([t_build, t_glyphs, t_compose, t_draw, t_end], vertices);
        self.scratch.recycle_frame(&mut frame);
    }
}

/// Under [`TRACE_ENV`], names the phases of any menu frame slower than
/// [`HITCH`], including time spent outside the frame since the last one.
#[derive(Default)]
struct HitchTrace {
    last_end: Option<Instant>,
    at: Option<Instant>,
    total: Duration,
    phases: Vec<(&'static str, Duration)>,
}

impl HitchTrace {
    fn begin(&mut self, now: Instant) {
        if !trace_enabled() {
            return;
        }
        self.phases.clear();
        self.total = Duration::ZERO;
        if let Some(end) = self.last_end {
            self.push("between frames", now.saturating_duration_since(end));
        }
        self.at = Some(now);
    }

    fn push(&mut self, name: &'static str, took: Duration) {
        self.total += took;
        self.phases.push((name, took));
    }

    fn mark(&mut self, name: &'static str) {
        if let Some(at) = self.at {
            let now = Instant::now();
            self.push(name, now - at);
            self.at = Some(now);
        }
    }

    fn end(&mut self) {
        self.mark("rest");
        self.last_end = self.at;
        if self.total < HITCH {
            return;
        }
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        let parts: Vec<String> = self
            .phases
            .iter()
            .filter(|(_, took)| ms(*took) >= 0.5)
            .map(|(name, took)| format!("{name} {:.1}", ms(*took)))
            .collect();
        warn!("Theme host: slow frame {:.1} ms: {}", ms(self.total), parts.join(", "));
    }
}

/// What menu frames cost, summed over a few seconds and logged.
#[derive(Default)]
struct MenuTiming {
    since: Option<Instant>,
    last: Option<Instant>,
    frames: u32,
    /// Seconds in: theme actors, glyph cache, pass building, backend draw.
    parts: [f64; 4],
    worst: f64,
    vertices: usize,
    /// Seconds in: polling workers and input, the theme's update.
    pre: [f64; 2],
}

impl MenuTiming {
    fn note(&mut self, t: [Instant; 5], vertices: usize) {
        let since = *self.since.get_or_insert(t[0]);
        if let Some(last) = self.last {
            self.worst = self.worst.max(t[4].duration_since(last).as_secs_f64());
        }
        self.last = Some(t[4]);
        self.frames += 1;
        for (i, part) in self.parts.iter_mut().enumerate() {
            *part += t[i + 1].duration_since(t[i]).as_secs_f64();
        }
        self.vertices = vertices;
        let window = t[4].duration_since(since).as_secs_f64();
        if window < 5.0 {
            return;
        }
        let n = f64::from(self.frames.max(1));
        let ms = |s: f64| s / n * 1e3;
        debug!(
            "Menu frames: {:.0} fps, worst {:.1} ms; per frame: polls {:.2} ms, update {:.2} ms, theme {:.2} ms, glyphs {:.2} ms, passes {:.2} ms, draw {:.2} ms; {} vertices",
            n / window,
            self.worst * 1e3,
            ms(self.pre[0]),
            ms(self.pre[1]),
            ms(self.parts[0]),
            ms(self.parts[1]),
            ms(self.parts[2]),
            ms(self.parts[3]),
            self.vertices,
        );
        *self = Self { last: self.last, ..Self::default() };
    }
}

impl<T: HostedTheme> ApplicationHandler<UserEvent> for Host<T> {
    fn new_events(&mut self, _event_loop: &ActiveEventLoop) {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        self.keyboard_handover.begin_batch(deadlib_input_native::unix_raw_keyboard_owner());
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        if let Err(e) = self.init_graphics(event_loop) {
            error!("Failed to initialize graphics: {e}");
            event_loop.exit();
            return;
        }
        // Score submission needs the online services' startup checks, which
        // the main app also starts once graphics are up.
        deadsync_online::runtime::init();
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Key(raw, _delivery) => {
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                if !self.keyboard_handover.evdev_key(&raw) {
                    return;
                }
                self.key(raw, event_loop);
            }
            UserEvent::Pad(ev, _delivery) => {
                if self.focused {
                    let events = self.input.map_pad(&ev, Instant::now);
                    self.dispatch(events, event_loop);
                }
            }
            UserEvent::GamepadSystem(_) => {}
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: deadlib_window::window::WindowId,
        event: WindowEvent,
    ) {
        let Some(window) = self.window.clone() else {
            return;
        };
        if window_id != window.id() {
            return;
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Focused(focused) => {
                // Exclusive fullscreen minimises while unfocused, as in `App`.
                #[cfg(target_os = "windows")]
                match exclusive_fullscreen_focus_plan(
                    self.shell.display_mode,
                    focused,
                    window.is_minimized().unwrap_or(false),
                ) {
                    WindowMinimizePlan::Minimize => window.set_minimized(true),
                    WindowMinimizePlan::Restore => window.set_minimized(false),
                    WindowMinimizePlan::None => {}
                }
                self.set_focused(focused);
            }
            WindowEvent::Occluded(occluded) => {
                let plan = apply_shell_window_occlusion(&mut self.shell, occluded, Instant::now());
                if let Some(reason) = plan.redraw_reason {
                    self.request_redraw(reason);
                }
            }
            WindowEvent::Resized(size) => {
                let plan = apply_shell_surface_active(
                    &mut self.shell,
                    size.width > 0 && size.height > 0,
                    Instant::now(),
                );
                if let Some(reason) = plan.redraw_reason {
                    self.request_redraw(reason);
                }
                let cfg = config::runtime::get();
                let size =
                    render_size_for_physical(&window, cfg.video_renderer, cfg.high_dpi, size);
                if size.width > 0 && size.height > 0 {
                    space::set_current_window_px(size.width, size.height);
                    space::set_current_metrics(self.shell.metrics);
                    if let Some(backend) = &mut self.backend {
                        backend.resize(size.width, size.height);
                    }
                }
            }
            WindowEvent::KeyboardInput { event: key_event } => {
                // Used when no raw keyboard backend owns the key, as in `App`.
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                if self.focused
                    && let Some(raw) = crate::input::window_keyboard_event(
                        &key_event,
                        Instant::now(),
                        deadlib_platform::host_time::now_nanos(),
                    )
                    && self.keyboard_handover.window_key(&raw)
                {
                    self.key(raw, event_loop);
                }
                #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
                let _ = key_event;
            }
            WindowEvent::Mouse(mouse) => {
                let event = match mouse {
                    MouseEvent::Moved(position) => {
                        let size = window.inner_size();
                        if size.width == 0 || size.height == 0 {
                            return;
                        }
                        PointerEvent::Move {
                            x: position.x as f32 / size.width as f32 * space::screen_width(),
                            y: position.y as f32 / size.height as f32 * space::screen_height(),
                        }
                    }
                    MouseEvent::Button { pressed: true } => PointerEvent::Press,
                    MouseEvent::Button { pressed: false } => PointerEvent::Release,
                    MouseEvent::Wheel(notches) => PointerEvent::Scroll(notches),
                };
                self.pointer(event, event_loop);
            }
            WindowEvent::RedrawRequested => {
                let _ = self.shell.take_redraw_request_timing(Instant::now());
                self.frame(event_loop);
            }
        }
    }

    /// Pace redraws with `App`'s scheduler: the max-FPS cap when vsync is
    /// off, background throttling, and no new request while one is pending.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        self.keyboard_handover.pump_starting(deadlib_platform::host_time::now_nanos());
        if self.window.is_none() {
            return;
        }
        let interval = self.frame_interval_state();
        let plan = self.shell.frame_loop.plan_wait(Instant::now(), interval);
        if let Some(reason) = plan.redraw_reason {
            self.request_redraw(reason);
        }
        event_loop.set_control_flow(match plan.control {
            FrameWaitControl::Poll => ControlFlow::Poll,
            FrameWaitControl::Wait => ControlFlow::Wait,
            FrameWaitControl::WaitUntil(deadline) => ControlFlow::WaitUntil(deadline),
        });
    }
}
