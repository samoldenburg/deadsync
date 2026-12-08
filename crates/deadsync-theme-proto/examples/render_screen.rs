//! Render a Proto screen to a PNG with no window, display or GPU, so the
//! theme can be looked at (and diffed) from Linux, CI or an agent.
//!
//! Usage:
//!   cargo run -p deadsync-theme-proto --example render_screen -- \
//!       <screen> <out.png> [--size WxH] [--time SECONDS] [--legacy] [--cpu-frost] [--single-tier] [--no-mips] [--crop X,Y,W,H,ZOOM,OUT.png]...
//!
//! Screens: `style`, `type`, `icons` (the icon specimen), `card` (an aliasing test card built here from
//! the design primitives), `title`, `pad`, `results` (with a made-up stage),
//! `browse`, `fonts` (a comparison strip for one UI face, in the top 160
//! canvas pixels; `--tag TEXT` heads it, `--num-font NAME` adds a row of
//! figures in a `num-*` face).
//!
//! `--font KEY` draws every screen in another UI face (as `PROTO_FONT=KEY`
//! does in the game): `pretendard` (the default) or a candidate in
//! `assets/fonts/proto/candidates/`, see `design::UI_FACES`.
//!
//! `browse` scans a song folder the way the theme host does and answers the
//! theme's runtime requests synchronously: banners, softened backdrops and
//! their frosted-glass copies with their accent colour, and row thumbnails (audio is ignored). Options:
//!   `--songs DIR`   the songs folder (default: the repo's `songs/`); only read.
//!   `--cache DIR`   where the song cache goes (default `target/proto-render-cache`).
//!   `--select N`    move the wheel N rows (negative goes up), as N wheel notches.
//!   `--hover X,Y`   put the pointer at canvas (854 x 480) coordinates.
//!   `--click X,Y`   click there (a press and release), before time runs.
//!   `--press KEYS`  tap buttons in turn before time runs: a comma list of
//!                   up, down, left, right or start, each optionally `*N`.
//!   `--settle S`    run S seconds before any input (default 0), so what a
//!                   press sets moving is seen apart from the screen arriving.
//!   `--hold DIR,S`  hold up, down, left or right for S seconds as time
//!                   runs (released after S, if that is within `--time`).
//!   `--preview-time S`  stand in for the music clock: the song's preview
//!                   is heard S seconds past its sample start, so the chart
//!                   preview beside the density graph scrolls to there.
//!   `--noteskin NAME`, `--speed C600|X2.5|M650`, `--mini PERCENT`,
//!   `--reverse`     the chart preview's player options (otherwise the
//!                   default profile's).
//!   `--board-fixture NAME`  show a made-up standing board instead: `ac`
//!                   (personalised around the player, with a rival and jumps
//!                   in rank), `top` (the player holds rank one) or `gs`.
//! Online leaderboards are never fetched: no profile is signed in, so
//! without `--board-fixture` the standing pane shows its signed-out state.
//! `results` takes `--title TEXT` and `--artist TEXT` in place of its
//! made-up song's, for looking at any script in the UI faces.
//! `--size` defaults to 1920x1080; 3840x2160 shows the 4K path. `--time`
//! advances animated screens (default 1.25 s) so a frame is reproducible.
//! `--legacy` draws the `card` with the pre-antialiasing primitives (textured
//! corners, 9-slice glow/shadow, the single 132 px font sheet) for comparison.
//! Glass blurs the live scene through render targets, as on a renderer that
//! has them (`proto::live_glass`); `--cpu-frost` draws it the fallback way,
//! from the CPU-blurred art, for comparison.
//! Each `--crop` also writes a region of the output (in output pixels)
//! magnified `ZOOM` times with nearest-neighbour, for inspecting edges.
//!
//! The renderer is the engine's software backend in headless mode
//! (`deadlib_render::create_headless_software_backend`). Fonts, generated
//! textures and the compose step are loaded exactly as the theme host does
//! (`deadsync_assets::load_initial_assets` with `proto::asset_manifest()`,
//! then `proto::generated_textures()` via `update_texture_for_key`).
//!
//! `--single-tier` draws text and icons from their largest sheet only (as
//! `PROTO_SINGLE_TIER=1` does in the game), leaving minification to mip
//! chains; `--no-mips` loads every texture without one (Proto's
//! `mips::texture_mip_policy` replaced by `no_mipmaps`), for comparison.
//!
//! Fidelity: the software backend samples like the OpenGL backend for what
//! Proto uses (bilinear, clamp, and the same engine-built mip chains,
//! trilinear with the same level-of-detail bias; the level is chosen per
//! sprite or glyph triangle, which for flat 2D quads is what GL computes per
//! pixel) and, like every backend, has no MSAA, so aliasing seen here is real.
//! It samples one point per pixel centre; GL rasterisation rules can differ
//! by a pixel on exact edges.

use deadlib_assets::AssetManager;
use deadlib_present::actors::Actor;
use deadlib_present::compose::{self, ComposeScratch, TextLayoutCache};
use deadlib_present::space::{self, Metrics};
use deadsync_theme_proto::design::{self as ds, Align, Label, Rect};
use deadsync_theme::ThemeEffect;
use deadsync_theme_proto::{self as proto, Pointer, ProtoRuntimeRequest, ProtoScreen};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

macro_rules! act {
    (sprite($tex:expr): $($tail:tt)+) => {{
        ::deadlib_present::__act_from_builder!(
            ($($tail)+)
            ::deadsync_assets::present_dsl::SpriteBuilder::texture($tex)
        )
    }};
    (text: $($tail:tt)+) => {{
        ::deadlib_present::__act_from_builder!(
            ($($tail)+)
            ::deadsync_assets::present_dsl::TextBuilder::new()
        )
    }};
    (quad: $($tail:tt)+) => {{
        ::deadlib_present::__act_from_builder!(
            ($($tail)+)
            ::deadsync_assets::present_dsl::SpriteBuilder::solid()
        )
    }};
}

const BUSY: &str = "render-screen/busy";
const USAGE: &str = "usage: render_screen <style|type|icons|card|title|pad|results|browse> <out.png> \
    [--size WxH] [--time SECONDS] [--legacy] [--cpu-frost] [--single-tier] [--no-mips] [--crop X,Y,W,H,ZOOM,OUT.png]... \
    [--songs DIR] [--cache DIR] [--select N] [--hover X,Y] [--click X,Y] [--press KEYS] [--settle SECONDS] [--hold DIR,SECONDS] [--board-fixture ac|top|gs] \
    [--font KEY] [--tag TEXT] [--num-font NAME]";

struct Crop {
    rect: [u32; 4],
    zoom: u32,
    out: PathBuf,
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("crate is under crates/").to_path_buf()
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let screen = args.next().ok_or(USAGE)?;
    let out = PathBuf::from(args.next().ok_or(USAGE)?);
    if screen == "browse" {
        // Pack stages show arrowcloud's popularity; the render runs on its own
        // clock, so wait (on the wall clock, briefly) for the list first.
        deadsync_online::arrowcloud_packs::ensure();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while deadsync_online::arrowcloud_packs::snapshot().phase == deadsync_online::arrowcloud_packs::Phase::Loading
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    let (mut width, mut height, mut time) = (1920_u32, 1080_u32, 1.25_f32);
    let mut crops = Vec::new();
    let mut legacy = false;
    let mut no_mips = false;
    let mut live_glass = true;
    let (mut report_title, mut report_artist) = (None, None);
    let (mut tag, mut num_font) = (None, None);
    let mut browse = BrowseOptions::default();
    let point = |value: &str| -> Result<(f32, f32)> {
        let (x, y) = value.split_once(',').ok_or(USAGE)?;
        Ok((x.parse()?, y.parse()?))
    };
    while let Some(flag) = args.next() {
        if flag == "--legacy" {
            legacy = true;
            continue;
        }
        if flag == "--single-tier" {
            ds::set_single_tier(true);
            continue;
        }
        if flag == "--no-mips" {
            no_mips = true;
            continue;
        }
        if flag == "--no-shaders" {
            continue;
        }
        if flag == "--reverse" {
            browse.reverse = true;
            continue;
        }
        if flag == "--cpu-frost" {
            live_glass = false;
            continue;
        }
        let value = args.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--size" => {
                let (w, h) = value.split_once('x').ok_or(USAGE)?;
                (width, height) = (w.parse()?, h.parse()?);
            }
            "--time" => time = value.parse()?,
            "--songs" => browse.songs = Some(PathBuf::from(value)),
            "--cache" => browse.cache = Some(PathBuf::from(value)),
            "--select" => browse.select = value.parse()?,
            "--hover" => browse.hover = Some(point(&value)?),
            "--settle" => browse.settle = value.parse()?,
            "--click" => browse.click = Some(point(&value)?),
            "--board-fixture" => browse.board_fixture = Some(value),
            "--preview-time" => browse.preview_time = Some(value.parse()?),
            "--noteskin" => browse.noteskin = Some(value),
            "--speed" => browse.speed = Some(value.parse()?),
            "--mini" => browse.mini = Some(value.parse()?),
            "--font" => ds::select_ui_face(&value)?,
            "--tag" => tag = Some(value),
            "--num-font" => num_font = Some(&*Box::leak(value.into_boxed_str())),
            "--title" => report_title = Some(value),
            "--artist" => report_artist = Some(value),
            "--press" => {
                use deadsync_input::VirtualAction as A;
                for token in value.split(',') {
                    let (name, times) = token.split_once('*').unwrap_or((token, "1"));
                    let action = match name {
                        "up" => A::p1_menu_up,
                        "down" => A::p1_menu_down,
                        "left" => A::p1_menu_left,
                        "right" => A::p1_menu_right,
                        "start" => A::p1_start,
                        _ => return Err(USAGE.into()),
                    };
                    browse.press.extend(std::iter::repeat_n(action, times.parse()?));
                }
            }
            "--hold" => {
                let (dir, seconds) = value.split_once(',').ok_or(USAGE)?;
                use deadsync_input::VirtualAction as A;
                let action = match dir {
                    "up" => A::p1_menu_up,
                    "down" => A::p1_menu_down,
                    "left" => A::p1_menu_left,
                    "right" => A::p1_menu_right,
                    _ => return Err(USAGE.into()),
                };
                browse.hold = Some((action, seconds.parse()?));
            }
            "--crop" => {
                let parts: Vec<&str> = value.splitn(6, ',').collect();
                if parts.len() != 6 {
                    return Err(USAGE.into());
                }
                crops.push(Crop {
                    rect: [parts[0].parse()?, parts[1].parse()?, parts[2].parse()?, parts[3].parse()?],
                    zoom: parts[4].parse()?,
                    out: PathBuf::from(parts[5]),
                });
            }
            _ => return Err(USAGE.into()),
        }
    }

    let root = workspace_root();
    let data = std::env::temp_dir().join(format!("proto-render-{}", std::process::id()));
    deadsync_assets::init_paths(deadsync_config::dirs::AssetPaths {
        search_roots: vec![root.clone()],
        graphic_roots: vec![root.join("assets/graphics")],
        texture_roots: [data.join("assets"), root.join("assets")],
        noteskin_roots: vec![root.join("assets/noteskins")],
        noteskin_pack_roots: vec![root.join("assets/noteskins")],
        noteskin_cache: data.join("cache/noteskins"),
        banner_cache: data.join("cache/banners"),
        cdtitle_cache: data.join("cache/cdtitles"),
    })?;

    // The host's 16:9 canvas: 854 x 480, centred.
    let aspect = width as f32 / height as f32;
    let metrics = Metrics::centered(if aspect >= 16.0 / 9.0 { 854.0 } else { 480.0 * aspect }, 480.0);
    space::set_current_window_px(width, height);
    space::set_current_metrics(metrics);
    let mut backend = deadlib_render::create_headless_software_backend(width, height, metrics.projection());
    let mut assets = AssetManager::new();
    let mut manifest = proto::asset_manifest();
    if no_mips {
        manifest.texture_mip_policy = deadlib_assets::mipmap::no_mipmaps;
    }
    deadsync_assets::load_initial_assets(&mut assets, &mut backend, manifest)?;
    for (key, image) in proto::generated_textures() {
        assets.update_texture_for_key(&mut backend, key, &image)?;
    }
    assets.update_texture_for_key(&mut backend, BUSY, &busy_image(512, 256))?;

    let mut actors = Vec::new();
    let mut targets = Vec::new();
    let mut state = proto::init();
    proto::set_render_targets(&mut state, live_glass);
    // `--no-shaders` draws Proto's mesh fallbacks, as on a renderer without
    // theme shaders.
    let shaders = !std::env::args().any(|a| a == "--no-shaders") && backend.capabilities().custom_shaders;
    if shaders {
        for source in proto::shaders() {
            backend.register_shader(&source)?;
        }
    }
    proto::set_custom_shaders(&mut state, shaders);
    let mut host = Host { assets: &mut assets, backend: &mut backend, thumbs: 0, backdrop: 0, songs: None };
    let step = |state: &mut proto::State, screen: ProtoScreen| {
        let _ = proto::enter(state, screen);
        let mut t = 0.0;
        while t < time {
            let _ = proto::update(state, screen, 1.0 / 120.0);
            t += 1.0 / 120.0;
        }
    };
    match screen.as_str() {
        "card" => test_card(&mut actors, legacy),
        "fonts" => font_strip(&mut actors, tag.as_deref(), num_font),
        "icons" => {
            ds::rounded(&mut actors, Rect::new(0.0, 0.0, 854.0, 480.0), 0.0, [ds::BG[0], ds::BG[1], ds::BG[2], 1.0], 0);
            proto::push_icon_sheet(&mut actors);
        }
        "browse" => {
            run_browse(&mut host, &mut state, &browse, &root, &data, time)?;
            // `PROTO_BENCH=N`: time N frames of update and actor building.
            if let Some(frames) = std::env::var("PROTO_BENCH").ok().and_then(|n| n.parse::<u32>().ok()) {
                let (mut up, mut build, mut count) = (0.0_f64, 0.0_f64, 0usize);
                for _ in 0..frames {
                    let t0 = std::time::Instant::now();
                    let _ = proto::update(&mut state, ProtoScreen::Browse, 1.0 / 120.0);
                    let t1 = std::time::Instant::now();
                    let mut scratch = Vec::new();
                    proto::push_actors(&state, ProtoScreen::Browse, &mut scratch);
                    let mut targets = Vec::new();
                    proto::push_render_targets(&state, ProtoScreen::Browse, &mut targets);
                    up += (t1 - t0).as_secs_f64();
                    build += t1.elapsed().as_secs_f64();
                    count = scratch.len() + targets.iter().map(|t| t.children.len()).sum::<usize>();
                }
                let n = f64::from(frames);
                let verts = |list: &[deadlib_present::actors::Actor]| -> usize {
                    list.iter().map(|actor| match actor {
                        deadlib_present::actors::Actor::Mesh { vertices, .. } => vertices.len(),
                        deadlib_present::actors::Actor::TexturedMesh { vertices, .. } => vertices.len(),
                        _ => 0,
                    }).sum()
                };
                let mut scratch = Vec::new();
                proto::push_actors(&state, ProtoScreen::Browse, &mut scratch);
                let mut targets = Vec::new();
                proto::push_render_targets(&state, ProtoScreen::Browse, &mut targets);
                let mut big: Vec<(usize, i16, &str)> = scratch.iter().filter_map(|actor| match actor {
                    deadlib_present::actors::Actor::Mesh { vertices, z, blend, .. } => Some((vertices.len(), *z, if matches!(blend, deadlib_render_core::BlendMode::Add) { "add" } else { "alpha" })),
                    deadlib_present::actors::Actor::TexturedMesh { vertices, z, .. } => Some((vertices.len(), *z, "tex")),
                    _ => None,
                }).collect();
                big.sort_by(|a, b| b.0.cmp(&a.0));
                let mut by_z = std::collections::BTreeMap::<i16, (usize, usize)>::new();
                for (n, z, _) in &big { let e = by_z.entry(*z).or_default(); e.0 += n; e.1 += 1; }
                eprintln!("bench: top {:?}", &big[..big.len().min(12)]);
                eprintln!("bench: by z {by_z:?}");
                eprintln!("bench: main {} verts; targets {:?}", verts(&scratch), targets.iter().map(|t| verts(&t.children)).collect::<Vec<_>>());
                eprintln!("bench: update {:.3} ms, build {:.3} ms per frame, {count} actors", up / n * 1e3, build / n * 1e3);
            }
            proto::push_actors(&state, ProtoScreen::Browse, &mut actors);
            proto::push_render_targets(&state, ProtoScreen::Browse, &mut targets);
            // `DEBUG_SHOW_GLASS=1`: draw the blurred scene over everything.
            if std::env::var_os("DEBUG_SHOW_GLASS").is_some() {
                actors.push(proto::live_glass::show_output(854.0, 480.0));
            }
        }
        "results" => {
            let mut report = sample_report();
            if let Some(title) = &report_title {
                report.title.clone_from(title);
            }
            if let Some(artist) = &report_artist {
                report.artist.clone_from(artist);
            }
            let _ = proto::stage_finished(&mut state, report);
            step(&mut state, ProtoScreen::Results);
            proto::push_actors(&state, ProtoScreen::Results, &mut actors);
        }
        name => {
            let screen = match name {
                "style" => ProtoScreen::Style,
                "type" => ProtoScreen::TypeTest,
                "title" => ProtoScreen::Title,
                "pad" => ProtoScreen::PadTest,
                _ => return Err(USAGE.into()),
            };
            step(&mut state, screen);
            proto::push_actors(&state, screen, &mut actors);
        }
    }

    let Host { assets, backend, .. } = host;
    // Rasterise what the sheets lack, as the theme host's glyph cache does
    // before a frame, but wait for all of it.
    let mut glyphs = deadlib_assets::glyph_cache::GlyphCache::new(proto::glyph_cache_config());
    let started = std::time::Instant::now();
    glyphs.request_actors(assets, &actors);
    // `PROTO_PREWARM=1`: also prewarm the scanned library's characters as the
    // host does after a scan, and report the slowest pump (render thread).
    if std::env::var_os("PROTO_PREWARM").is_some() {
        glyphs.set_prewarm_text(assets, &proto::prewarm_text());
    }
    let mut slowest = std::time::Duration::ZERO;
    while glyphs.busy() {
        let pump = std::time::Instant::now();
        glyphs.pump(assets, backend, std::time::Duration::ZERO);
        slowest = slowest.max(pump.elapsed());
        std::thread::sleep(std::time::Duration::from_millis(4));
    }
    println!("glyph cache: slowest pump {:.2} ms", slowest.as_secs_f64() * 1000.0);
    let stats = glyphs.stats();
    if stats.glyphs > 0 || stats.unavailable > 0 {
        println!(
            "glyph cache: {} glyphs on {} page(s) ({:.1} MiB), {} unavailable, {:.0} ms",
            stats.glyphs,
            stats.pages,
            stats.page_bytes() as f64 / 1048576.0,
            stats.unavailable,
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
    if let Some(frames) = std::env::var("PROTO_BENCH").ok().and_then(|n| n.parse::<u32>().ok()) {
        let (mut cache, mut scratch) = (TextLayoutCache::default(), ComposeScratch::default());
        let started = std::time::Instant::now();
        let mut verts = 0;
        for _ in 0..frames {
            let frame = compose::build_passes(
                std::iter::once(compose::ActorSegment::new(&actors)),
                &targets,
                proto::CLEAR_COLOR,
                &metrics,
                assets.fonts(),
                time,
                &mut cache,
                &mut scratch,
                assets.texture_context(),
                None,
            );
            verts = frame.mesh_vertices.len();
        }
        eprintln!("bench: compose {:.3} ms per frame, {verts} frame vertices", started.elapsed().as_secs_f64() * 1e3 / f64::from(frames));
    }
    let frame = compose::build_passes(
        std::iter::once(compose::ActorSegment::new(&actors)),
        &targets,
        proto::CLEAR_COLOR,
        &metrics,
        assets.fonts(),
        time,
        &mut TextLayoutCache::default(),
        &mut ComposeScratch::default(),
        assets.texture_context(),
        None,
    );
    backend.draw(&frame, assets.textures(), false)?;
    let image = backend.capture_frame()?;
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    image.save(&out)?;
    // Mesh vertices are most of what Proto sends per frame; sprites and
    // text are counted as actors only.
    let vertices: usize = actors
        .iter()
        .map(|actor| match actor {
            Actor::Mesh { vertices, .. } => vertices.len(),
            Actor::TexturedMesh { vertices, .. } => vertices.len(),
            _ => 0,
        })
        .sum();
    println!("{} ({width}x{height}, {} actors, {vertices} mesh vertices)", out.display(), actors.len());
    for crop in crops {
        let [x, y, w, h] = crop.rect;
        let region = image::imageops::crop_imm(&image, x, y, w, h).to_image();
        let zoomed = image::imageops::resize(&region, w * crop.zoom, h * crop.zoom, image::imageops::FilterType::Nearest);
        zoomed.save(&crop.out)?;
        println!("{}", crop.out.display());
    }
    let _ = std::fs::remove_dir_all(&data);
    Ok(())
}

#[derive(Default)]
struct BrowseOptions {
    songs: Option<PathBuf>,
    cache: Option<PathBuf>,
    select: i32,
    hover: Option<(f32, f32)>,
    click: Option<(f32, f32)>,
    hold: Option<(deadsync_input::VirtualAction, f32)>,
    press: Vec<deadsync_input::VirtualAction>,
    board_fixture: Option<String>,
    /// Seconds the screen runs before any input, so motion after a press
    /// can be seen apart from the screen arriving.
    settle: f32,
    /// Where the preview's music is heard, seconds past its sample start.
    preview_time: Option<f32>,
    noteskin: Option<String>,
    speed: Option<deadsync_rules::scroll::ScrollSpeedSetting>,
    mini: Option<f32>,
    reverse: bool,
}

/// The parts of the theme host the example stands in for: texture uploads
/// for the media the theme asks for.
struct Host<'a> {
    assets: &'a mut AssetManager,
    backend: &'a mut deadlib_render::Backend,
    thumbs: usize,
    backdrop: usize,
    /// The songs folder, once `browse` knows it, for `ScanLibrary`.
    songs: Option<PathBuf>,
}

/// As the theme host's `THUMB_BOX`: thumbnails keep their aspect inside it.
const THUMB_BOX: (u32, u32) = (576, 224);
const BACKDROP_SIZE: (u32, u32) = (1280, 720);

impl Host<'_> {
    fn upload(&mut self, key: &str, image: &image::RgbaImage) -> Option<Arc<str>> {
        match self.assets.update_texture_for_key(self.backend, key, image) {
            Ok(()) => Some(Arc::from(key)),
            Err(e) => {
                eprintln!("upload {key}: {e}");
                None
            }
        }
    }

    /// Carry out `effect` at once, as the host would over a few frames.
    fn serve(&mut self, state: &mut proto::State, effect: proto::ProtoEffect) {
        match effect {
            ThemeEffect::Batch(effects) => {
                for effect in effects {
                    self.serve(state, effect);
                }
            }
            ThemeEffect::Runtime(ProtoRuntimeRequest::ShowMedia { banner, background }) => {
                let banner = banner
                    .and_then(|path| image::open(path).ok())
                    .and_then(|image| self.upload("render-screen/banner", &image.to_rgba8()));
                proto::media_ready(state, banner);
                let scene = background.as_deref().and_then(scene_art);
                let (key, glass, accent) = scene.map_or((None, None, None), |image| {
                    // As the host's `prepare_scene`: accent from the cropped
                    // art, then the softened and glass copies.
                    let accent = accent_of(&image::imageops::thumbnail(&image, 64, 36));
                    let frosted = proto::frost::frost(&image);
                    // Two slots, so the theme can crossfade from the last one.
                    self.backdrop ^= 1;
                    let key = self.upload(&format!("render-screen/backdrop/{}", self.backdrop), &frosted.calm);
                    let glass = self.upload(&format!("render-screen/backdrop-glass/{}", self.backdrop), &frosted.glass);
                    (key, glass, accent)
                });
                proto::backdrop_ready(state, key, glass, accent);
            }
            ThemeEffect::Runtime(ProtoRuntimeRequest::RowArt { paths }) => {
                for path in paths {
                    let Some(source) = image::open(&path).ok() else {
                        continue;
                    };
                    // As the host's `thumbnail`: shrink to fit, never enlarge.
                    let source = source.to_rgba8();
                    let (w, h) = source.dimensions();
                    let scale = (THUMB_BOX.0 as f32 / w as f32).min(THUMB_BOX.1 as f32 / h as f32);
                    let thumb = if scale >= 1.0 {
                        source
                    } else {
                        let size = |n: u32| ((n as f32 * scale).round() as u32).max(1);
                        image::imageops::resize(&source, size(w), size(h), image::imageops::FilterType::CatmullRom)
                    };
                    let key = format!("render-screen/thumb/{}", self.thumbs);
                    self.thumbs += 1;
                    let size = thumb.dimensions();
                    if let Some(key) = self.upload(&key, &thumb) {
                        proto::row_art_ready(state, path, key, size);
                    }
                }
            }
            ThemeEffect::Runtime(ProtoRuntimeRequest::ScanLibrary) => {
                let Some(songs) = self.songs.clone() else {
                    return;
                };
                let started = std::time::Instant::now();
                deadsync_simfile::app_runtime::scan_and_load_songs_with_progress_counts(
                    &songs,
                    deadsync_simfile::scan::SongScanMode::Startup,
                    &mut |_, _, _, _| {},
                );
                let count: usize = deadsync_simfile::runtime_cache::get_song_cache().iter().map(|p| p.songs.len()).sum();
                eprintln!("scanned {count} songs from {} in {:.1}s", songs.display(), started.elapsed().as_secs_f32());
                proto::library_ready(state);
            }
            // As the theme host's noteskin service, all at once.
            ThemeEffect::Runtime(ProtoRuntimeRequest::LoadNoteskin { name }) => {
                let mut skin = None;
                proto::field::load_skin(&name, |message| {
                    match message {
                        proto::field::SkinLoad::Skin(loaded) => skin = Some(*loaded),
                        proto::field::SkinLoad::Texture { key, image, sampler } => {
                            if !self.assets.has_uploaded_texture_key(&key)
                                && let Err(e) = self.assets.update_texture_for_key_with_sampler(self.backend, &key, &image, sampler)
                            {
                                eprintln!("upload {key}: {e}");
                            }
                        }
                        proto::field::SkinLoad::Done => {}
                        proto::field::SkinLoad::Failed(e) => eprintln!("noteskin {name}: {e}"),
                    }
                    true
                });
                proto::field_skin_ready(state, skin);
            }
            ThemeEffect::Runtime(ProtoRuntimeRequest::LoadChartNotes { simfile, chart_hash }) => {
                let notes = proto::field::load_notes(&simfile, &chart_hash, 0.0)
                    .inspect_err(|e| eprintln!("chart notes: {e}"))
                    .ok();
                proto::chart_notes_ready(state, chart_hash, notes);
            }
            // Audio, gameplay and navigation have no place in a still.
            _ => {}
        }
    }
}

/// The theme host's `scene_art`: the artwork cropped to the canvas shape,
/// or for small art a soft blurred wash of its colours.
fn scene_art(path: &Path) -> Option<image::RgbaImage> {
    let source = image::open(path).ok()?.to_rgba8();
    let (w, h) = source.dimensions();
    let (tw, th) = BACKDROP_SIZE;
    let crop_w = w.min(h * tw / th).max(1);
    let crop_h = h.min(w * th / tw).max(1);
    let cropped = image::imageops::crop_imm(&source, (w - crop_w) / 2, (h - crop_h) / 2, crop_w, crop_h).to_image();
    if crop_h < 360 || w * 20 > h * 37 {
        let small = image::imageops::resize(&cropped, 96, 54, image::imageops::FilterType::Triangle);
        return Some(image::imageops::blur(&small, 3.0));
    }
    if crop_h <= th {
        return Some(cropped);
    }
    Some(image::imageops::resize(&cropped, tw, th, image::imageops::FilterType::Triangle))
}

/// The theme host's `accent_of`: a vivid colour representative of `image`.
fn accent_of(image: &image::RgbaImage) -> Option<[f32; 3]> {
    let (mut sum, mut total) = ([0.0_f32; 3], 0.0_f32);
    for pixel in image.pixels() {
        let rgb = [0, 1, 2].map(|i| f32::from(pixel.0[i]) / 255.0);
        let max = rgb[0].max(rgb[1]).max(rgb[2]);
        let min = rgb[0].min(rgb[1]).min(rgb[2]);
        let weight = (max - min).powi(2) * max;
        for i in 0..3 {
            sum[i] += rgb[i] * weight;
        }
        total += weight;
    }
    if total / (image.width() * image.height()) as f32 <= 0.004 {
        return None;
    }
    let mean = sum.map(|c| c / total);
    let max = mean[0].max(mean[1]).max(mean[2]).max(1e-3);
    let min = mean[0].min(mean[1]).min(mean[2]) / max;
    let floor = 0.38;
    Some(mean.map(|c| {
        let unit = c / max;
        if min < floor { floor + (unit - min) / (1.0 - min).max(1e-3) * (1.0 - floor) } else { unit }
    }))
}

/// Scan the songs, open Browse, apply the pointer and wheel options and run
/// `time` seconds of frames, serving every request as it is made.
fn run_browse(host: &mut Host, state: &mut proto::State, options: &BrowseOptions, root: &Path, data: &Path, time: f32) -> Result<()> {
    let songs = options.songs.clone().unwrap_or_else(|| root.join("songs"));
    let cache = options.cache.clone().unwrap_or_else(|| root.join("target/proto-render-cache"));
    // Every service writes under `data` or `cache`, never beside the songs,
    // and no profile is active, so nothing is fetched or saved.
    deadsync_simfile::app_runtime::init_paths(deadsync_simfile::app_runtime::ScanPaths {
        song_cache: cache.join("songs"),
        extra_songs: Vec::new(),
        extra_courses: Vec::new(),
        autogen_courses: data.join("courses"),
        song_movies: Vec::new(),
        random_movies: Vec::new(),
        bg_animations: Vec::new(),
    })?;
    deadsync_profile::app_runtime::init_paths(data.join("profiles"), data.join("defaults.ini"), data.join("pad.ini"))?;
    deadsync_online::runtime::init_paths(data.join("downloads"), songs.clone(), data.join("unlocks.json"))?;

    let screen = ProtoScreen::Browse;
    if let Some(name) = &options.board_fixture
        && !proto::use_board_sample(state, name)
    {
        return Err(format!("unknown board fixture {name:?}: try ac, top or gs").into());
    }
    host.songs = Some(songs.clone());
    // The chart preview's options: the default profile's, with any given here.
    let mut field = proto::field::FieldOptions::from_profile();
    if let Some(name) = &options.noteskin {
        field.noteskin.clone_from(name);
    }
    if let Some(speed) = options.speed {
        field.speed = speed;
    }
    if let Some(mini) = options.mini {
        field.mini_percent = mini;
    }
    field.reverse |= options.reverse;
    let effect = proto::enter(state, screen);
    proto::set_field_options(state, field);
    let effect = match effect {
        // `enter` asked for the profile's skin; ask for the chosen one.
        ThemeEffect::Batch(effects) => ThemeEffect::batch(
            effects
                .into_iter()
                .filter(|effect| !matches!(effect, ThemeEffect::Runtime(ProtoRuntimeRequest::LoadNoteskin { .. })))
                .collect(),
        ),
        effect => effect,
    };
    host.serve(state, effect);
    let name = proto::field_options(state).noteskin.clone();
    host.serve(state, ThemeEffect::Runtime(ProtoRuntimeRequest::LoadNoteskin { name }));
    let dt = 1.0 / 120.0;
    let preview_time = options.preview_time;
    let frame = |state: &mut proto::State, host: &mut Host| {
        // The music clock, held at the chosen moment of the preview.
        let heard = preview_time.zip(proto::preview_window(state)).map(|(at, (start, _))| start + at);
        proto::set_music_time(state, heard);
        let effect = proto::update(state, screen, dt);
        host.serve(state, effect);
    };
    // Let the first selection's media arrive before moving anything.
    for _ in 0..30 + (options.settle / dt) as usize {
        frame(state, host);
    }
    if let Some((x, y)) = options.hover.or(options.click) {
        let _ = proto::pointer(state, screen, Pointer::Move { x, y });
    }
    if options.select != 0 {
        let _ = proto::pointer(state, screen, Pointer::Scroll(-options.select as f32));
    }
    if options.click.is_some() {
        let effect = proto::pointer(state, screen, Pointer::Press);
        host.serve(state, effect);
        let effect = proto::pointer(state, screen, Pointer::Release);
        host.serve(state, effect);
    }
    let key = |state: &mut proto::State, host: &mut Host, action, pressed| {
        let now = std::time::Instant::now();
        let source = deadsync_core::input::InputSource::Keyboard;
        let ev = deadsync_input::InputEvent::new(action, 0, pressed, source, now, 0, now, now);
        let effect = proto::handle_input(state, screen, &ev);
        host.serve(state, effect);
    };
    for action in &options.press {
        key(state, host, *action, true);
        key(state, host, *action, false);
        frame(state, host);
    }
    if let Some((action, _)) = options.hold {
        key(state, host, action, true);
    }
    let mut t = 0.0;
    while t < time {
        frame(state, host);
        t += dt;
        if let Some((action, hold)) = options.hold
            && t >= hold
            && t - dt < hold
        {
            key(state, host, action, false);
        }
    }
    Ok(())
}

/// A plausible finished stage for the Results screen.
fn sample_report() -> proto::StageReport {
    proto::StageReport {
        title: "Wavelength (Extended Mix)".to_owned(),
        artist: "Kurorak feat. Sana Ilkka".to_owned(),
        difficulty: "Challenge".to_owned(),
        meter: 13,
        score_percent: 96.42,
        ex_percent: 91.87,
        failed: false,
        counts: [1184, 212, 61, 9, 2, 1, 4],
        uploads: vec![
            ("Local profile".to_owned(), "Saved".to_owned()),
            ("GrooveStats".to_owned(), "Submitted, rank 38".to_owned()),
            ("ArrowCloud".to_owned(), "Submitted".to_owned()),
        ],
    }
}

/// A deliberately busy picture: fine stripes, a checkerboard and colour
/// ramps, the worst case for text and edges drawn over artwork.
fn busy_image(w: u32, h: u32) -> image::RgbaImage {
    image::RgbaImage::from_fn(w, h, |x, y| {
        let stripe = if (x + y) / 6 % 2 == 0 { 60 } else { 0 };
        let check = if (x / 32 + y / 32) % 2 == 0 { 40 } else { 0 };
        image::Rgba([
            (40 + x * 150 / w + stripe).min(255) as u8,
            (50 + y * 120 / h + check).min(255) as u8,
            (200 - x * 120 / w + stripe / 2).min(255) as u8,
            255,
        ])
    })
}

/// Shape primitives for the card: the current design system, or with
/// `legacy` the pre-antialiasing versions, for before/after comparisons.
#[derive(Clone, Copy)]
struct Kit {
    legacy: bool,
}

impl Kit {
    fn panel(self, actors: &mut Vec<Actor>, r: Rect, radius: f32, c: [f32; 4], z: i16) {
        if self.legacy {
            ds::panel_textured(actors, r, radius, c, z);
        } else {
            ds::panel(actors, r, radius, c, z);
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn glow(self, actors: &mut Vec<Actor>, r: Rect, radius: f32, color: ds::Rgb, spread: f32, alpha: f32, z: i16) {
        if self.legacy {
            ds::glow_textured(actors, r, color, spread, alpha, z);
        } else {
            ds::glow_rounded(actors, r, radius, color, spread, alpha, z);
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn shadow(self, actors: &mut Vec<Actor>, r: Rect, radius: f32, blur: f32, drop: f32, alpha: f32, z: i16) {
        if self.legacy {
            ds::glow_textured(actors, Rect::new(r.x, r.y + drop, r.w, r.h), [0.0; 3], blur, alpha, z);
        } else {
            ds::shadow_rounded(actors, r, radius, blur, drop, alpha, z);
        }
    }
    fn card(self, actors: &mut Vec<Actor>, r: Rect, z: i16) {
        self.shadow(actors, r, ds::RADIUS, 18.0, 6.0, 0.4, z);
        self.panel(actors, r, ds::RADIUS, ds::SURFACE, z + 1);
    }
    /// A pill with a glow, like the EX tab or a focused button.
    fn pill(self, actors: &mut Vec<Actor>, r: Rect, text: &str, z: i16) {
        let accent = [0.13, 0.8, 0.91];
        self.glow(actors, r, r.h * 0.5, accent, 10.0, 0.45, z);
        self.panel(actors, r, r.h * 0.5, ds::with_alpha(accent, 1.0), z + 1);
        self.text(actors, text, ds::BODY, ds::ink_on(accent), true, Align::Center, r.x + r.w * 0.5, r.y + r.h * 0.5, z + 2);
    }
    fn image(self, actors: &mut Vec<Actor>, r: Rect, radius: f32, z: i16) {
        if self.legacy {
            actors.push(act!(sprite(BUSY):
                align(0.0, 0.0): xy(r.x, r.y): zoomto(r.w, r.h): z(z)
            ));
        } else {
            ds::image(actors, BUSY, r, radius, [0.0, 0.0, 1.0, 1.0], 1.0, z);
        }
    }
    fn rotated(self, actors: &mut Vec<Actor>, x: f32, y: f32, size: f32, angle: f32, z: i16) {
        let c = ds::with_alpha(ds::TEXT, 1.0);
        if self.legacy {
            actors.push(act!(quad:
                align(0.5, 0.5): xy(x, y): zoomto(size, size): rotationz(angle):
                diffuse(c[0], c[1], c[2], c[3]): z(z)
            ));
        } else {
            ds::quad_rotated(actors, x, y, size, size, angle, c, z);
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn text(self, actors: &mut Vec<Actor>, text: &str, size: f32, color: ds::Rgb, bold: bool, align: Align, x: f32, y: f32, z: i16) {
        self.text_alpha(actors, text, size, color, 1.0, bold, align, x, y, z);
    }
    #[allow(clippy::too_many_arguments)]
    fn text_alpha(self, actors: &mut Vec<Actor>, text: &str, size: f32, color: ds::Rgb, alpha: f32, bold: bool, align: Align, x: f32, y: f32, z: i16) {
        if self.legacy {
            // Label as it was: the 132 px sheet, unsnapped.
            let font = if bold { ds::FONT_BOLD } else { ds::FONT_TEXT };
            let zoom = size / 44.0;
            let (ax, h) = match align {
                Align::Left => (0.0, "left"),
                Align::Center => (0.5, "center"),
                Align::Right => (1.0, "right"),
            };
            let _ = h;
            let text = text.to_owned();
            actors.push(match align {
                Align::Left => act!(text: font(font): settext(text): align(ax, 0.5): horizalign(left):
                    xy(x, y): zoom(zoom): diffuse(color[0], color[1], color[2], alpha): z(z)),
                Align::Center => act!(text: font(font): settext(text): align(ax, 0.5): horizalign(center):
                    xy(x, y): zoom(zoom): diffuse(color[0], color[1], color[2], alpha): z(z)),
                Align::Right => act!(text: font(font): settext(text): align(ax, 0.5): horizalign(right):
                    xy(x, y): zoom(zoom): diffuse(color[0], color[1], color[2], alpha): z(z)),
            });
        } else {
            let mut label = Label::new(text, size, color).alpha(alpha).align(align);
            if bold {
                label = label.bold();
            }
            label.draw(actors, x, y, z);
        }
    }
}

/// Small text, rounded panels, soft shapes, rotated quads and images: every
/// case the owner reported, side by side.
/// A comparison strip for the selected UI face (`--font`) in the top 160
/// canvas pixels: song text, a wheel row, figures in the face and in
/// `--num-font`, CJK and accented Latin from the glyph cache.
fn font_strip(actors: &mut Vec<Actor>, tag: Option<&str>, num_font: Option<&'static str>) {
    ds::rounded(actors, Rect::new(0.0, 0.0, 854.0, 480.0), 0.0, [ds::BG[0], ds::BG[1], ds::BG[2], 1.0], 0);
    let face = ds::ui_face();
    let tag = tag.map_or_else(|| face.label.to_owned(), str::to_owned);
    Label::new(&tag, ds::LABEL, ds::ACCENT).bold().draw(actors, 24.0, 14.0, 2);
    Label::new("Brain Power (Extended Mix)", ds::TITLE, ds::TEXT).bold().draw(actors, 24.0, 42.0, 2);
    Label::new("NOMA  \u{b7}  Caf\u{e9} \u{dc}ber Remix  \u{2014}  Speedcore Pack 7", ds::BODY, ds::TEXT_DIM)
        .draw(actors, 24.0, 66.0, 2);
    Label::new("\u{7389}\u{85fb}\u{524d}  \u{ff5e} \u{5343}\u{5e74}\u{5e7b}\u{60f3}\u{90f7}  \u{30c6}\u{30af}\u{30ce}", 22.0, ds::TEXT)
        .bold()
        .draw(actors, 24.0, 94.0, 2);
    ds::panel(actors, Rect::new(24.0, 110.0, 380.0, 30.0), ds::RADIUS_SMALL, ds::SURFACE_RAISED, 1);
    Label::new("Sky High", ds::BODY, ds::TEXT).bold().draw(actors, 36.0, 125.0, 2);
    Label::new("Electric Callboy  \u{b7}  174 BPM", ds::LABEL, ds::TEXT_DIM).draw(actors, 110.0, 125.5, 2);
    Label::new("12", ds::HEADING, ds::DIFFICULTY[3]).bold().align(Align::Right).draw(actors, 394.0, 125.0, 2);
    let numbers = |actors: &mut Vec<Actor>, font: Option<&'static str>, y: f32| {
        let big = Label::new("97.31", ds::TITLE, ds::TEXT).bold();
        let small = Label::new("1,284   11.9   +1.24   -0.48%", ds::HEADING, ds::TEXT_DIM).bold();
        match font {
            Some(font) => {
                big.font(font).draw(actors, 440.0, y, 2);
                small.font(font).draw(actors, 540.0, y + 3.0, 2);
            }
            None => {
                big.draw(actors, 440.0, y, 2);
                small.draw(actors, 540.0, y + 3.0, 2);
            }
        }
    };
    numbers(actors, None, 42.0);
    if let Some(font) = num_font {
        Label::new(font.trim_start_matches("num-"), ds::LABEL, ds::TEXT_FAINT).align(Align::Right).draw(actors, 830.0, 14.0, 2);
        numbers(actors, Some(font), 78.0);
    }
    Label::new("EX 93.08%   #12 of 4,812   1.10x   ITG 98.44", ds::BODY, ds::TEXT).draw(actors, 440.0, 108.0, 2);
    Label::new("RANK   PLAYER   SCORE   2026-11-20   WAFLES", 9.0, ds::TEXT_DIM).bold().draw(actors, 440.0, 130.0, 2);
}

fn test_card(actors: &mut Vec<Actor>, legacy: bool) {
    let k = Kit { legacy };
    let section = |actors: &mut Vec<Actor>, name: &str, x: f32, y: f32| {
        k.text(actors, name, ds::LABEL, ds::TEXT_FAINT, true, Align::Left, x, y, 10);
    };

    // Text over a busy image, as on banner rows, with the dark copy browse
    // draws beneath it (left) and without (right).
    section(actors, "TEXT OVER ART: 10 / 12 / 15 / 18 / 26, WITH AND WITHOUT DARK COPY", 20.0, 14.0);
    let art = Rect::new(20.0, 26.0, 420.0, 150.0);
    k.image(actors, art, ds::RADIUS, 1);
    actors.push(act!(quad:
        align(0.0, 0.0): xy(art.x, art.y): zoomto(art.w * 0.86, art.h): faderight(0.7):
        diffuse(ds::BG[0], ds::BG[1], ds::BG[2], 0.72): z(2)
    ));
    let mut y = 40.0;
    for size in [10.0, 12.0, 15.0, 18.0, 26.0] {
        k.text_alpha(actors, "Wavelength 97.31% Ag", size, [0.0; 3], 0.75, false, Align::Left, art.x + 10.7, y + 1.0, 9);
        k.text(actors, "Wavelength 97.31% Ag", size, ds::TEXT, false, Align::Left, art.x + 10.0, y, 10);
        k.text(actors, "Wavelength 97.31%", size, ds::TEXT, true, Align::Left, art.x + 250.0, y, 10);
        y += size + 9.0;
    }

    // The same sizes on a flat surface.
    section(actors, "TEXT ON SURFACE: 10 / 10.5 / 12 / 13 / 15 / 16.5", 456.0, 14.0);
    k.panel(actors, Rect::new(456.0, 26.0, 378.0, 150.0), ds::RADIUS, ds::SURFACE_RAISED, 1);
    let mut y = 40.0;
    for size in [10.0, 10.5, 12.0, 13.0, 15.0, 16.5] {
        k.text(actors, "The quick brown fox 0123456789", size, ds::TEXT_DIM, false, Align::Left, 468.0, y, 10);
        y += size + 8.0;
    }
    k.text(actors, "52", ds::DISPLAY, ds::TEXT, true, Align::Right, 822.0, 146.0, 10);

    // Rounded panels at small and typical radii; the row bar case is an
    // accent bar beside a banner.
    section(actors, "PANELS r 2 / 3 / 4 / 7 / 12 / 24", 20.0, 192.0);
    let mut x = 20.0;
    for radius in [2.0, 3.0, 4.0, 7.0, 12.0, 24.0] {
        k.panel(actors, Rect::new(x, 204.0, 52.0, 44.0), radius, ds::with_alpha(ds::ACCENT, 1.0), 4);
        k.panel(actors, Rect::new(x + 6.0, 256.0, 40.0, 22.0), radius.min(11.0), ds::with_alpha(ds::TEXT, 1.0), 4);
        x += 62.0;
    }
    section(actors, "ROW: ACCENT BAR + BANNER r 6", 400.0, 192.0);
    k.panel(actors, Rect::new(400.0, 206.0, 6.0, 34.0), 3.0, ds::with_alpha(ds::ACCENT, 1.0), 4);
    k.image(actors, Rect::new(410.0, 206.0, 180.0, 34.0), 6.0, 4);
    k.text(actors, "Song Title Here", 16.5, ds::TEXT, true, Align::Left, 420.0, 217.0, 10);
    k.text(actors, "Artist", 10.5, [0.8, 0.83, 0.9], false, Align::Left, 420.0, 232.0, 10);
    // Pills with glows over flat background and over art.
    k.pill(actors, Rect::new(400.0, 252.0, 52.0, 24.0), "EX", 5);
    k.image(actors, Rect::new(470.0, 244.0, 120.0, 40.0), 6.0, 2);
    k.pill(actors, Rect::new(490.0, 252.0, 80.0, 24.0), "Play", 5);
    ds::chip(actors, 610.0, 214.0, 70.0, "Expert 14", ds::with_alpha([1.0, 0.42, 0.42], 1.0), ds::TEXT, 5);
    ds::meter(actors, Rect::new(610.0, 240.0, 120.0, 20.0), "Stream", "84%", 0.84, ds::ACCENT, 1.0, 5);

    // Soft shapes: a translucent card with its shadow over flat and over art.
    section(actors, "CARD (TRANSLUCENT) + SHADOW, RING, BURST", 20.0, 298.0);
    k.card(actors, Rect::new(30.0, 316.0, 110.0, 66.0), 3);
    k.image(actors, Rect::new(160.0, 310.0, 150.0, 80.0), 0.0, 1);
    k.card(actors, Rect::new(180.0, 318.0, 110.0, 58.0), 3);
    let ring = if legacy {
        ds::ring_mesh_hard(28.0, 6.0, 0.72, ds::with_alpha(ds::JUDGMENTS[0], 1.0))
    } else {
        ds::ring_mesh(28.0, 6.0, 0.72, ds::with_alpha(ds::JUDGMENTS[0], 1.0))
    };
    ds::mesh(actors, &ring, 330.0, 318.0, 56.0, 56.0, 1.0, 5);
    if legacy {
        actors.push(act!(sprite(ds::TEX_SHADOW):
            align(0.5, 0.5): xy(440.0, 346.0): zoomto(80.0, 80.0): blend(add):
            diffuse(ds::ACCENT[0], ds::ACCENT[1], ds::ACCENT[2], 0.8): z(5)
        ));
    } else {
        ds::burst(actors, 440.0, 346.0, 40.0, ds::ACCENT, 0.8, 5);
    }

    // Rotated quads.
    section(actors, "ROTATED 5 / 15 / 33 / 45 deg", 520.0, 298.0);
    for (i, angle) in [5.0_f32, 15.0, 33.0, 45.0].into_iter().enumerate() {
        k.rotated(actors, (i as f32).mul_add(64.0, 550.0), 346.0, 36.0, angle, 5);
    }

    // Chevrons as browse draws them (9 px), closed and open.
    for (i, turn) in [90.0_f32, 180.0].into_iter().enumerate() {
        let x = (i as f32).mul_add(20.0, 800.0);
        if legacy {
            actors.push(act!(sprite(ds::TEX_TRIANGLE):
                align(0.5, 0.5): xy(x, 346.0): zoomto(9.0, 9.0): rotationz(turn):
                diffuse(ds::ACCENT[0], ds::ACCENT[1], ds::ACCENT[2], 1.0): z(5)
            ));
        } else {
            ds::triangle(actors, x, 346.0, 9.0, 7.0, turn, ds::with_alpha(ds::ACCENT, 1.0), 5);
        }
    }

    // Images.
    section(actors, "IMAGES r 0 / 4 / 8 / 12", 20.0, 404.0);
    for (i, radius) in [0.0, 4.0, 8.0, 12.0].into_iter().enumerate() {
        k.image(actors, Rect::new((i as f32).mul_add(92.0, 20.0), 416.0, 80.0, 52.0), radius, 5);
    }
    k.text(actors, "Back to return", ds::LABEL, ds::TEXT_DIM, false, Align::Right, 834.0, 460.0, 10);
}
