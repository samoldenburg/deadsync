//! Host-owned gameplay for themes other than Simply Love.
//!
//! The playfield must match Simply Love exactly, so this runs Simply Love's
//! whole gameplay screen through the same shell helpers `app::App` uses. The
//! hosted theme only chooses the chart and renders the result.

use std::collections::HashSet;
use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use deadlib_assets::{AssetManager, TextureAssetSpec, TextureDecodeJob};
use deadlib_present::actors::Actor;
use deadlib_present::font::Font;
use deadlib_present::{compose, space};
use deadlib_render::Backend;
use deadlib_render_core::SamplerDesc;
use deadsync_audio_stream::{AudioControl, MusicClock};
use deadsync_chart::SongData;
use deadsync_config as config;
use deadsync_config::dirs::AssetPaths;
use deadsync_core::input::MAX_PLAYERS;
use deadsync_input::{InputEvent, PhysicalInput};
use deadsync_online::score_compat as scores;
use deadsync_profile as profile_data;
use deadsync_profile::compat as profile;
use deadsync_theme::ThemeAssetManifest;
use deadsync_theme_simply_love::SimplyLoveEffect;
use deadsync_theme_simply_love::screens::SimplyLoveScreen;
use deadsync_theme_simply_love::screens::{gameplay, player_options as sl_options};
use log::{error, info, warn};

use crate::app::App;
use crate::dynamic_media::DynamicMedia;
use crate::gameplay_prewarm::{GameplaySfx, prewarm_gameplay_assets, prewarm_gameplay_sfx};
use crate::gameplay_runtime::{self, ScoreRuntimeCursor};

const UPLOAD_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// What a finished stage looked like, as plain data for any theme.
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
    pub uploads: Vec<UploadLine>,
}

/// One line of save or upload status: service name, then status text.
pub type UploadLine = (String, String);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Running,
    /// The song ended or the player failed; there is a result to show.
    Finished,
    /// The player backed out; Simply Love records nothing for this.
    Cancelled,
}

/// Simply Love textures a hosted theme draws itself. They load before the
/// first frame; the rest of Simply Love's assets load in the background.
const FIRST_FRAME_KEYS: [&str; 3] = ["arrowcloud.png", "GrooveStats.png", "crown.png"];

/// Decoded images waiting for upload; bounds the memory a slow main thread
/// lets the decoders hold.
const UPLOAD_QUEUE: usize = 8;

/// Load a hosted theme's own textures and fonts plus [`FIRST_FRAME_KEYS`].
/// Unlike `deadsync_assets::load_initial_assets` this leaves out the judgment
/// and step-statistics graphics, which only gameplay draws.
pub(crate) fn load_first_frame_assets(
    assets: &mut AssetManager,
    backend: &mut Backend,
    paths: &AssetPaths,
    theme: ThemeAssetManifest<impl IntoIterator<Item = TextureAssetSpec>>,
) -> Result<(), deadlib_assets::AssetError> {
    // The hosted theme decides which of its textures get mip chains; Simply
    // Love's keys (loaded here and for gameplay) are left to its predicate.
    assets.set_mip_policy(theme.texture_mip_policy);
    let specs: Vec<TextureAssetSpec> = theme.textures.into_iter().collect();
    let keys: HashSet<&str> = specs.iter().map(|spec| spec.key).chain(FIRST_FRAME_KEYS).collect();
    let mut jobs = deadsync_assets::textures::initial_texture_jobs(
        specs,
        paths,
        theme.texture_needs_repeat_sampler,
    );
    let simply_love = deadsync_theme_simply_love::asset_manifest();
    jobs.extend(deadsync_assets::textures::initial_texture_jobs(
        simply_love.textures.filter(|spec| FIRST_FRAME_KEYS.contains(&spec.key)),
        paths,
        simply_love.texture_needs_repeat_sampler,
    ));
    // Both lists end with every discovered judgment graphic; drop those.
    jobs.retain(|job| keys.contains(job.key.as_str()));
    assets.load_textures(backend, jobs)?;
    deadsync_assets::fonts::load_initial_fonts(assets, backend, theme.fonts)
}

enum SimplyLoveAsset {
    Texture {
        key: String,
        image: image::RgbaImage,
        sampler: SamplerDesc,
    },
    /// Decoding resized this image. Only `AssetManager::load_textures`
    /// records the source size its sprites are measured by, so it is loaded
    /// that way when the rest is complete.
    Resized(TextureDecodeJob),
    Fonts(Vec<(&'static str, Font)>),
}

/// The rest of Simply Love's startup assets (everything `App` loads before
/// its first frame), decoded on worker threads and uploaded a few at a time
/// between frames. Gameplay needs all of it, so starting gameplay waits for
/// whatever is left with [`SimplyLoveAssets::finish`].
pub(crate) struct SimplyLoveAssets {
    rx: Receiver<SimplyLoveAsset>,
    resized: Vec<TextureDecodeJob>,
    started: Instant,
    uploaded: usize,
    drained: bool,
}

impl SimplyLoveAssets {
    pub(crate) fn spawn(paths: AssetPaths) -> Self {
        let (tx, rx) = sync_channel(UPLOAD_QUEUE);
        let spawned = std::thread::Builder::new()
            .name("theme-host-assets".to_owned())
            .spawn(move || decode_simply_love_assets(&paths, &tx));
        if let Err(e) = spawned {
            error!("Theme host: cannot start the asset loader: {e}");
        }
        Self {
            rx,
            resized: Vec::new(),
            started: Instant::now(),
            uploaded: 0,
            drained: false,
        }
    }

    /// Upload decoded assets until `budget` is spent or none are ready.
    pub(crate) fn pump(
        &mut self,
        assets: &mut AssetManager,
        backend: &mut Backend,
        budget: Duration,
    ) {
        if self.drained {
            return;
        }
        let deadline = Instant::now() + budget;
        loop {
            match self.rx.try_recv() {
                Ok(asset) => self.apply(asset, assets, backend),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.drained = true;
                    crate::theme_host::host_log(format_args!(
                        "Theme host: Simply Love assets uploaded in the background: {} in {:.0} ms",
                        self.uploaded,
                        self.started.elapsed().as_secs_f64() * 1000.0
                    ));
                    return;
                }
            }
            if Instant::now() >= deadline {
                return;
            }
        }
    }

    /// Wait for and upload everything still outstanding.
    pub(crate) fn finish(
        mut self,
        assets: &mut AssetManager,
        backend: &mut Backend,
        media: &mut DynamicMedia,
    ) {
        let waited = Instant::now();
        while let Ok(asset) = self.rx.recv() {
            self.apply(asset, assets, backend);
        }
        let resized = std::mem::take(&mut self.resized);
        let resized_count = resized.len();
        if let Err(e) = assets.load_textures(backend, resized) {
            error!("Theme host: failed to load Simply Love textures: {e}");
        }
        // `App` loads these with its startup assets for the gameplay HUD.
        media.preload_profile_avatars(assets, backend);
        crate::theme_host::host_log(format_args!(
            "Theme host: Simply Love assets ready: {} uploaded, {resized_count} resized, waited {:.0} ms, {:.0} ms since start",
            self.uploaded,
            waited.elapsed().as_secs_f64() * 1000.0,
            self.started.elapsed().as_secs_f64() * 1000.0
        ));
    }

    fn apply(&mut self, asset: SimplyLoveAsset, assets: &mut AssetManager, backend: &mut Backend) {
        match asset {
            SimplyLoveAsset::Texture { key, image, sampler } => {
                match assets.update_texture_for_key_with_sampler(backend, &key, &image, sampler) {
                    Ok(()) => self.uploaded += 1,
                    Err(e) => warn!("Theme host: failed to upload texture '{key}': {e}"),
                }
            }
            SimplyLoveAsset::Resized(job) => self.resized.push(job),
            SimplyLoveAsset::Fonts(fonts) => assets.register_fonts(fonts),
        }
    }
}

/// Worker side of [`SimplyLoveAssets`]: the same textures and fonts
/// `deadsync_assets::load_initial_assets` loads for Simply Love, less
/// [`FIRST_FRAME_KEYS`], as upload-ready images.
fn decode_simply_love_assets(paths: &AssetPaths, tx: &SyncSender<SimplyLoveAsset>) {
    let manifest = deadsync_theme_simply_love::asset_manifest();
    let jobs = Mutex::new(
        deadsync_assets::textures::initial_texture_jobs(
            manifest.textures.filter(|spec| !FIRST_FRAME_KEYS.contains(&spec.key)),
            paths,
            manifest.texture_needs_repeat_sampler,
        )
        .into_iter(),
    );
    // Leave a core for the frame loop and one for the song scan.
    let workers = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .saturating_sub(2)
        .clamp(1, 4);
    std::thread::scope(|scope| {
        scope.spawn(|| decode_simply_love_fonts(paths, manifest.fonts, tx));
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let Some(job) = jobs.lock().ok().and_then(|mut jobs| jobs.next()) else {
                        return;
                    };
                    if tx.send(decode_job(job)).is_err() {
                        return;
                    }
                }
            });
        }
    });
}

fn decode_job(job: TextureDecodeJob) -> SimplyLoveAsset {
    match deadlib_assets::decode_texture(&job.path, &job.hints) {
        Ok(decoded) if decoded.source_size == [decoded.image.width(), decoded.image.height()] => {
            SimplyLoveAsset::Texture {
                key: job.key,
                image: decoded.image,
                sampler: job.sampler,
            }
        }
        Ok(_) => SimplyLoveAsset::Resized(job),
        Err(e) => {
            // As `AssetManager::load_textures` does for an unreadable image.
            warn!("Failed to load texture for key '{}': {e}. Using fallback.", job.key);
            SimplyLoveAsset::Texture {
                key: job.key,
                image: deadlib_assets::fallback_texture_image(),
                sampler: job.sampler,
            }
        }
    }
}

/// As `deadsync_assets::fonts::load_initial_fonts`, with the GPU upload left
/// to the main thread.
fn decode_simply_love_fonts(
    paths: &AssetPaths,
    fonts: &'static [deadlib_assets::FontAssetSpec],
    tx: &SyncSender<SimplyLoveAsset>,
) {
    let roots = &paths.texture_roots;
    let parsed = match deadlib_assets::parse_font_asset_specs(fonts.iter().copied(), roots, |path| {
        paths.resolve_asset_path(path)
    }) {
        Ok(parsed) => parsed,
        Err(e) => {
            error!("Theme host: cannot read Simply Love fonts: {e}");
            return;
        }
    };
    let mut loaded = HashSet::new();
    let mut batch = Vec::with_capacity(parsed.len());
    for asset in parsed {
        let textures = match deadlib_assets::prepare_required_font_textures(
            &asset.font,
            &asset.required_textures,
            roots,
            |key| loaded.contains(key),
        ) {
            Ok(textures) => textures,
            Err(e) => {
                error!("Theme host: cannot load font '{}': {e}", asset.name);
                continue;
            }
        };
        for texture in textures {
            loaded.insert(texture.key.clone());
            let sampler = texture.hints.sampler_desc();
            let asset = SimplyLoveAsset::Texture {
                key: texture.key,
                image: texture.image,
                sampler,
            };
            if tx.send(asset).is_err() {
                return;
            }
        }
        batch.push((asset.name, asset.font));
    }
    let _ = tx.send(SimplyLoveAsset::Fonts(batch));
}

/// The song with this simfile, from the scanned library.
pub(crate) fn find_song(simfile: &Path) -> Option<Arc<SongData>> {
    let cache = deadsync_simfile::runtime_cache::get_song_cache();
    cache
        .iter()
        .flat_map(|pack| pack.songs.iter())
        .find(|song| song.simfile_path == simfile)
        .cloned()
}

/// The active profile's last played song and chart for the session style, or
/// failing that the first chart of that style in the library.
pub(crate) fn last_played_or_first() -> Option<(Arc<SongData>, String)> {
    let play_style = profile::get_session_play_style();
    let chart_type = play_style.chart_type();
    let last = profile::get().last_played(play_style).clone();
    let cache = deadsync_simfile::runtime_cache::get_song_cache();
    let songs = || cache.iter().flat_map(|pack| pack.songs.iter());
    if let (Some(path), Some(hash)) = (&last.song_music_path, &last.chart_hash)
        && let Some(song) = songs().find(|song| {
            song.music_path.as_deref().is_some_and(|music| music.to_string_lossy() == *path)
                && song.steps_index_for_chart_hash(chart_type, hash).is_some()
        })
    {
        return Some((song.clone(), hash.clone()));
    }
    songs().find_map(|song| {
        let chart = song.charts.iter().find(|chart| chart.chart_type == chart_type)?;
        Some((song.clone(), chart.short_hash.clone()))
    })
}

/// The fades `App` runs around its Gameplay screen.
#[derive(Clone, Copy)]
enum Phase {
    /// Simply Love's intro plays over the start of the stage; input is live.
    Entering { elapsed: f32, duration: f32 },
    Playing,
    /// A fade to black before `outcome` is reported. Input is closed. A
    /// finished stage keeps updating under it so the last judgments settle.
    Leaving {
        elapsed: f32,
        duration: f32,
        outcome: Outcome,
    },
}

pub(crate) struct GameplaySession {
    state: gameplay::State,
    phase: Phase,
    sfx: GameplaySfx,
    score_cursor: ScoreRuntimeCursor,
    text_cache: compose::TextLayoutCache,
    scratch: compose::ComposeScratch,
    actors: Vec<Actor>,
    effects: Vec<SimplyLoveEffect>,
    /// Decided once at start: true only for a song the player started from
    /// the theme's song list. A developer auto-start must never save a score
    /// or submit one to GrooveStats or ArrowCloud.
    submit_scores: bool,
    /// Whether any arrow press reached this stage. A stage nobody played is
    /// treated like a developer auto-start even if `submit_scores` is set.
    real_input: bool,
}

impl GameplaySession {
    /// Build gameplay for `chart_hash` of `song` with the active profile's
    /// saved player options and start it. Follows the Gameplay entry in
    /// `App::handle_screen_entry_on_fade` and `App::finish_gameplay_init`,
    /// without courses, replays, restarts, cabinet lights or video.
    #[expect(clippy::too_many_arguments, reason = "host services stay explicit")]
    pub(crate) fn start(
        song: &Arc<SongData>,
        chart_hash: &str,
        submit_scores: bool,
        metrics: &space::Metrics,
        assets: &mut AssetManager,
        backend: &mut Backend,
        media: &mut DynamicMedia,
        audio: &mut AudioControl,
        music_clock: &mut MusicClock,
    ) -> Result<Self, String> {
        let cfg = config::runtime::get();
        let session = profile::get_session_snapshot();
        let (play_style, player_side) = (session.play_style, session.player_side);
        let steps = song
            .steps_index_for_chart_hash(play_style.chart_type(), chart_hash)
            .ok_or_else(|| format!("chart {chart_hash} is not in '{}'", song.title))?;
        let plan = crate::gameplay_entry::gameplay_chart_entry_plan(
            song,
            [steps; MAX_PLAYERS],
            [steps; MAX_PLAYERS],
            play_style,
            player_side,
        );
        if submit_scores {
            // As `gameplay_entry::gameplay_last_played_commands` for one player.
            profile::update_last_played_for_side(
                player_side,
                play_style,
                song.music_path.as_deref(),
                Some(chart_hash),
                steps.min(deadsync_chart::STANDARD_DIFFICULTY_COUNT - 1),
            );
        }
        let mut charts = plan.charts;
        let mut gameplay_charts = crate::gameplay_entry::take_player_charts(
            deadsync_simfile::app_runtime::load_gameplay_charts(
                song,
                &plan.chart_indices,
                cfg.global_offset_seconds,
            )?,
        );

        let options_view = crate::player_options::init_view();
        let music_rate = options_view.music_rate;
        let [p1, p2] = options_view.players;
        let judgment_palette_ids = [p1.judgment_palette_id, p2.judgment_palette_id];
        let heart_rate_device_ids = [p1.heart_rate_device_id, p2.heart_rate_device_id];
        let mut options = [p1.options, p2.options];
        // Same substitution as `player_options::apply_no_cmod_alternative`,
        // which needs a Player Options screen state this host does not have.
        let reference_bpm = song
            .chart_display_bpm_range(Some(&*charts[0]))
            .map_or(song.max_bpm as f32, |(_, hi)| hi as f32);
        let reference_bpm =
            if reference_bpm.is_finite() && reference_bpm > 0.0 { reference_bpm } else { 120.0 };
        let rate = if music_rate.is_finite() && music_rate > 0.0 { music_rate } else { 1.0 };
        let force_mmod = cfg.tournament.enabled && cfg.tournament.enforce_no_cmod;
        let mut scroll_speeds = std::array::from_fn(|player| {
            let options = &mut options[player];
            profile_data::migrate_noteskin_parts(options);
            let alternative = if force_mmod {
                profile_data::NoCmodAlternative::MMod
            } else {
                options.no_cmod_alternative
            };
            options.scroll_speed = sl_options::effective_scroll_speed_with_alt(
                &sl_options::SpeedMod::from(options.scroll_speed),
                alternative,
                song.is_no_cmod(),
                reference_bpm,
                rate,
            );
            options.scroll_speed
        });
        let player_profiles = crate::player_options::gameplay_profiles(
            &options,
            &judgment_palette_ids,
            &heart_rate_device_ids,
            cfg.tournament,
            play_style,
            &mut scroll_speeds,
            true,
        );

        let mut score_cursor = ScoreRuntimeCursor::default();
        let mut gameplay_session = crate::app::gameplay_session();
        let mut init_view = gameplay_runtime::init_view(
            &cfg,
            Default::default(),
            song,
            &charts,
            &gameplay_charts,
            &player_profiles,
            &gameplay_session,
            &mut score_cursor,
        );
        let viewport = crate::app::gameplay_viewport(*metrics);
        let gameplay_config = deadsync_profile_gameplay::gameplay_config_from_config(&cfg);
        // Prepared here rather than on a worker, so a song with Lua holds
        // the frame until its scene is ready.
        let song_lua = crate::gameplay_entry::prepare_song_lua(
            song,
            &charts,
            std::array::from_fn(|player| &gameplay_charts[player].timing),
            &player_profiles,
            &scroll_speeds,
            music_rate,
            viewport,
            space::current_window_px(),
            cfg.display_aspect_ratio,
            0.0,
            &gameplay_session,
            &gameplay_config,
            &cfg.video_renderer.to_string(),
            crate::app::song_lua_seed(),
            cfg.song_lua_mode,
            None,
        );
        if crate::gameplay_entry::apply_song_lua_reload(
            song,
            &mut charts,
            &mut gameplay_charts,
            &song_lua,
            &mut gameplay_session,
            gameplay_config.global_offset_seconds,
        )? {
            gameplay_runtime::refresh_chart_view(
                &mut init_view,
                &cfg,
                song,
                &charts,
                &gameplay_charts,
                &player_profiles,
                &gameplay_session,
            );
        }
        let mut state = gameplay::init(
            Arc::clone(song),
            charts,
            gameplay_charts,
            viewport,
            gameplay_session,
            gameplay_config,
            cfg.simply_love_color,
            music_rate,
            scroll_speeds,
            player_profiles,
            None,
            None,
            None,
            deadsync_simfile::event_intro::gameplay_event_intro_text(song),
            None,
            None,
            None,
            None,
            None,
            [deadsync_gameplay::CourseLifeConfig::Bar; MAX_PLAYERS],
            false,
            None,
            None,
            [0; MAX_PLAYERS],
            song_lua,
            init_view,
        );

        audio.stop_music();
        gameplay_runtime::sync_initial_scores(&mut state);
        let sfx = prewarm_gameplay_sfx(audio, state.song_lua_visuals(), &state.song_media.sound_paths);
        // Stills only: this host does not drive video decoding, nor the
        // per-frame background changes `App::sync_gameplay_background` applies.
        let background = App::refresh_gameplay_background_path(&mut state, false);
        prewarm_gameplay_assets(
            assets,
            backend,
            [
                &state.noteskin_assets.noteskin,
                &state.noteskin_assets.mine_noteskin,
                &state.noteskin_assets.receptor_noteskin,
                &state.noteskin_assets.tap_explosion_noteskin,
            ],
            state.song(),
            &state.background_changes,
            state.song_lua_visuals(),
        );
        media.set_gameplay_background_paths(assets, backend, state.song(), &state.background_changes);
        for path in gameplay::visible_banner_paths(&state).into_iter().flatten() {
            if !deadlib_assets::dynamic::is_dynamic_video_path(path) {
                deadsync_assets::media_cache::ensure_banner_texture(assets, backend, path);
            }
        }
        state.background_texture_key =
            Arc::from(media.set_background(assets, backend, background, 0.0, false));

        // The prewarm below sizes this cache for the song.
        let mut text_cache = compose::TextLayoutCache::new(1);
        let mut scratch = compose::ComposeScratch::default();
        let mut actors = Vec::with_capacity(1024);
        crate::app::prewarm_gameplay_text_layout_cache(
            assets,
            metrics,
            &mut text_cache,
            &mut scratch,
            &mut actors,
            &mut state,
            &cfg,
            false,
        );
        let start_sfx = gameplay::start_sfx(0).and_then(|path| {
            audio.prepare_sfx(&deadsync_assets::resolve_asset_path(path.to_string_lossy().as_ref()))
        });
        let (_, in_duration) = gameplay::in_transition(
            Some(&state),
            assets,
            false,
            crate::app::simply_love_visual_policy(&cfg),
        );
        // A new screen's tweens start from their first step, as `App`
        // clears them when it changes screens.
        deadlib_present::runtime::clear_all();
        gameplay_runtime::enter(&mut state, cfg.smx_input, audio, &sfx, music_clock);
        if let Some(sound) = start_sfx {
            audio.play_sfx(&sound);
        }
        info!(
            "Theme host: gameplay '{}' chart {chart_hash} submit_scores={submit_scores}",
            song.title
        );
        Ok(Self {
            state,
            phase: Phase::Entering {
                elapsed: 0.0,
                duration: in_duration,
            },
            sfx,
            score_cursor,
            text_cache,
            scratch,
            actors,
            effects: Vec::with_capacity(gameplay_runtime::MAX_UPDATE_EFFECTS),
            submit_scores,
            real_input: false,
        })
    }

    pub(crate) fn handle_input(
        &mut self,
        ev: &InputEvent,
        physical: Option<PhysicalInput>,
        audio: &mut AudioControl,
        music_clock: &mut MusicClock,
    ) -> Outcome {
        // `App` stops routing input to gameplay once its fade out begins.
        if matches!(self.phase, Phase::Leaving { .. }) {
            return Outcome::Running;
        }
        self.real_input |= ev.pressed && ev.action.is_gameplay_arrow();
        gameplay_runtime::handle_input(
            &mut self.state,
            ev,
            physical,
            audio,
            &self.sfx,
            music_clock,
            &mut self.effects,
        );
        self.take_outcome()
    }

    /// Advance by `delta_time`, the wall-clock time since the last update.
    /// `App` does not clamp it for gameplay; song time itself comes from the
    /// audio clock, so a long frame skips ahead rather than slowing the song.
    pub(crate) fn update(
        &mut self,
        delta_time: f32,
        audio: &mut AudioControl,
        music_clock: &mut MusicClock,
    ) -> Outcome {
        // `App` only keeps gameplay ticking under a fade to Evaluation.
        let settling = match self.phase {
            Phase::Leaving { outcome, .. } => outcome == Outcome::Finished,
            _ => true,
        };
        if settling {
            gameplay_runtime::update(
                &mut self.state,
                delta_time,
                config::runtime::get().smx_input,
                audio,
                &self.sfx,
                music_clock,
                &mut self.score_cursor,
                &mut self.effects,
            );
        }
        match &mut self.phase {
            Phase::Leaving {
                elapsed,
                duration,
                outcome,
            } => {
                // The exit is decided; later requests are dropped.
                self.effects.clear();
                *elapsed += delta_time;
                return if *elapsed >= *duration { *outcome } else { Outcome::Running };
            }
            Phase::Entering { elapsed, duration } => {
                *elapsed += delta_time;
                if *elapsed >= *duration {
                    self.phase = Phase::Playing;
                }
            }
            Phase::Playing => {}
        }
        self.take_outcome()
    }

    /// Simply Love's gameplay asks to leave by navigating: Evaluation after a
    /// completed or failed song, anything else when the player backs out.
    /// `Navigate` fades out first, as `App` runs it; `NavigateNoFade` follows
    /// gameplay's own exit animation and ends at once.
    fn take_outcome(&mut self) -> Outcome {
        let mut exit = None;
        for effect in self.effects.drain(..) {
            let (screen, fade) = match effect {
                SimplyLoveEffect::Navigate(screen) => (screen, true),
                SimplyLoveEffect::NavigateNoFade(screen) => (screen, false),
                SimplyLoveEffect::None => continue,
                other => {
                    warn!("Theme host: unsupported gameplay effect {other:?}");
                    continue;
                }
            };
            let outcome = if screen == SimplyLoveScreen::Evaluation {
                Outcome::Finished
            } else {
                Outcome::Cancelled
            };
            exit.get_or_insert((outcome, fade));
        }
        match exit {
            None => Outcome::Running,
            Some((outcome, false)) => outcome,
            Some((outcome, true)) => {
                self.phase = Phase::Leaving {
                    elapsed: 0.0,
                    duration: gameplay::out_transition().1,
                    outcome,
                };
                Outcome::Running
            }
        }
    }

    /// One line of timing state for the `DEADSYNC_HOST_TRACE` log.
    pub(crate) fn trace_line(&self, music_clock: &mut MusicClock) -> String {
        let clock = music_clock.snapshot();
        let seconds = deadsync_core::song_time::song_time_ns_to_seconds;
        let phase = match self.phase {
            Phase::Entering { .. } => "entering",
            Phase::Playing => "playing",
            Phase::Leaving { .. } => "leaving",
        };
        format!(
            "song={:.3}s display={:.3}s audio_music={:.3}s audio_stream={:.3}s mapped={} failed={} phase={phase}",
            seconds(self.state.current_music_time_ns()),
            self.state.current_music_time_display(),
            clock.music_nanos as f64 / 1e9,
            clock.stream_seconds,
            clock.has_music_mapping,
            self.state.players().iter().any(|player| player.fail_time.is_some()),
        )
    }

    /// Compose and draw one frame the way `App` does for its Gameplay screen.
    pub(crate) fn draw(
        &mut self,
        assets: &AssetManager,
        backend: &mut Backend,
        metrics: &space::Metrics,
        total_elapsed: f32,
        present_back_pressure: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let now = Instant::now();
        deadsync_theme_simply_love::screens::components::gameplay::gameplay_stats::refresh_density_graph_meshes(
            &mut self.state,
        );
        self.actors.clear();
        let segments = gameplay_runtime::push_actors(
            &mut self.actors,
            &mut self.state,
            assets,
            gameplay::ActorViewOverride::default(),
            crate::app::arrow_effect_time_seconds(now),
            crate::app::simply_love_visual_policy(&config::runtime::get()),
        );
        // On top of the screen, as `App` draws its transition actors.
        match self.phase {
            Phase::Entering { .. } => self.actors.extend(
                gameplay::in_transition(
                    Some(&self.state),
                    assets,
                    false,
                    crate::app::simply_love_visual_policy(&config::runtime::get()),
                )
                .0,
            ),
            Phase::Leaving { .. } => self.actors.extend(gameplay::out_transition().0),
            Phase::Playing => {}
        }
        self.text_cache.begin_frame_stats(false);
        self.scratch.begin_frame_stats(false);
        let mut frame = compose::build_passes(
            segments.segments(self.state.song_frame(), &self.actors),
            self.state.render_targets(),
            [0.03, 0.03, 0.03, 1.0],
            metrics,
            assets.fonts(),
            total_elapsed,
            &mut self.text_cache,
            &mut self.scratch,
            assets.texture_context(),
            Some(self.state.actor_resources()),
        );
        let drawn = backend.draw(&frame, assets.textures(), present_back_pressure);
        self.scratch.recycle_frame(&mut frame);
        drawn?;
        Ok(())
    }

    /// Leave gameplay. For a finished stage this saves the local score and
    /// submits it online, both only if the stage was really played, and
    /// returns the result; a cancelled stage records nothing.
    pub(crate) fn finish(
        mut self,
        outcome: Outcome,
        assets: &mut AssetManager,
        backend: &mut Backend,
        media: &mut DynamicMedia,
        audio: &mut AudioControl,
    ) -> Option<(StageReport, UploadWatch)> {
        gameplay_runtime::exit(&mut self.state);
        audio.stop_music();
        media.clear_gameplay_backgrounds(assets, backend);
        deadlib_present::runtime::clear_all();
        if outcome != Outcome::Finished {
            return None;
        }
        let record = self.submit_scores && self.real_input;
        if record {
            App::execute_evaluation_score_runtime(&self.state);
        } else {
            info!(
                "Theme host: not saving or submitting this score (started from the song list: {}, input received: {})",
                self.submit_scores, self.real_input
            );
        }
        let stage = App::gameplay_stage_result(&self.state);
        let (side, player) = stage.players.iter().enumerate().find_map(|(index, player)| {
            Some((profile_data::player_side_for_index(index), player.as_ref()?))
        })?;
        let mut uploads = UploadWatch {
            side,
            chart_hash: player.chart.short_hash.clone(),
            recorded: record,
            // The engine keeps no local score for an autoplayed stage.
            local: if player.disqualified { "Not saved (autoplay)" } else { "Saved" },
            lines: Vec::new(),
            next_poll: Instant::now(),
        };
        let _ = uploads.poll(Instant::now());
        let counts = player.window_counts;
        let report = StageReport {
            title: stage.song.title.clone(),
            artist: stage.song.artist.clone(),
            difficulty: player.chart.difficulty.clone(),
            meter: player.chart.meter,
            score_percent: player.score_percent * 100.0,
            ex_percent: player.ex_score_percent,
            failed: player.grade == scores::Grade::Failed,
            counts: [
                counts.w0, counts.w1, counts.w2, counts.w3, counts.w4, counts.w5, counts.miss,
            ],
            uploads: uploads.lines.clone(),
        };
        Some((report, uploads))
    }
}

macro_rules! submit_status_text {
    ($status:ident, $value:expr) => {
        match $value {
            deadsync_score::$status::Submitting => "Submitting".to_owned(),
            deadsync_score::$status::Submitted => "Submitted".to_owned(),
            deadsync_score::$status::TimedOut => "Timed out".to_owned(),
            deadsync_score::$status::NetworkError => "Network error".to_owned(),
            deadsync_score::$status::ServerError { http_status } => {
                format!("Server error {http_status}")
            }
            deadsync_score::$status::Rejected { reason } => format!("Rejected: {reason:?}"),
        }
    };
}

/// Follows one finished stage's save and submission status for a results screen.
pub(crate) struct UploadWatch {
    side: profile_data::PlayerSide,
    chart_hash: String,
    recorded: bool,
    local: &'static str,
    lines: Vec<UploadLine>,
    next_poll: Instant,
}

impl UploadWatch {
    /// The current status lines, if they changed since the last call.
    pub(crate) fn poll(&mut self, now: Instant) -> Option<Vec<UploadLine>> {
        if now < self.next_poll {
            return None;
        }
        self.next_poll = now + UPLOAD_POLL_INTERVAL;
        let cfg = config::runtime::get();
        let lines = if self.recorded {
            let queries = [Some((self.side, self.chart_hash.as_str())), None];
            let mut refresh = scores::evaluation_submission_refresh(&queries);
            // Automatic retries as in `app::evaluation_views::refresh_submissions`.
            let retry_at = [
                cfg.enable_groovestats.then_some(refresh.groovestats_next_auto_retry_at).flatten(),
                cfg.enable_arrowcloud.then_some(refresh.arrowcloud_next_auto_retry_at).flatten(),
            ]
            .into_iter()
            .flatten()
            .min();
            if retry_at.is_some_and(|retry_at| now >= retry_at) {
                let _ = scores::tick_evaluation_auto_retries(
                    cfg.enable_groovestats,
                    cfg.enable_boogiestats,
                    cfg.enable_arrowcloud,
                );
                refresh = scores::evaluation_submission_refresh(&queries);
            }
            let [snapshot, _] = refresh.snapshots;
            let line = |enabled: bool, status: Option<String>| match status {
                Some(status) => status,
                None if enabled => "Not submitted".to_owned(),
                None => "Disabled".to_owned(),
            };
            vec![
                ("Local score".to_owned(), self.local.to_owned()),
                (
                    "GrooveStats".to_owned(),
                    line(
                        cfg.enable_groovestats,
                        snapshot
                            .groovestats_status
                            .map(|status| submit_status_text!(GrooveStatsSubmitUiStatus, status)),
                    ),
                ),
                (
                    "ArrowCloud".to_owned(),
                    line(
                        cfg.enable_arrowcloud,
                        snapshot
                            .arrowcloud_status
                            .map(|status| submit_status_text!(ArrowCloudSubmitUiStatus, status)),
                    ),
                ),
            ]
        } else {
            let skipped = "Skipped (not a played stage)";
            ["Local score", "GrooveStats", "ArrowCloud"]
                .map(|service| (service.to_owned(), skipped.to_owned()))
                .to_vec()
        };
        (lines != self.lines).then(|| {
            self.lines.clone_from(&lines);
            lines
        })
    }
}
