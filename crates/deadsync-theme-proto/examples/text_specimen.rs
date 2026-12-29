//! Render numbered type specimens offscreen through the engine's own text
//! path (font fallback chains, per-size sheets, the headless software
//! backend), one 854 x 480 canvas panel per candidate, to compare UI faces
//! on real song titles.
//!
//! Usage:
//!   cargo run --release -p deadsync-theme-proto --example text_specimen -- \
//!       <manifest> <out-dir> [--size WxH] [--tiers 30,40,74]
//!
//! Each manifest line is `N|title|note|chain 500|chain 700|lines file`,
//! where a chain is a comma-separated list of `.ini` paths, first font
//! first, with `{em}` standing for the sheet em; every chain needs a sheet
//! at every `--tiers` em. A lines file has `size|weight|y|text` lines (canvas
//! pixels, weight 500 or 700). Each label is drawn as `design::Label` draws
//! it: from the smallest sheet at least as large as the label on screen, at
//! `zoom = size / 44`, its baseline snapped to a device pixel. Headers use
//! Outfit 700. Characters no font in a chain has are listed under the panel
//! (the engine draws them as the `Common default` placeholder glyph).
//!
//! Writes `panel-N.png` per candidate.

use deadlib_assets::{AssetManager, FontAssetSpec};
use deadlib_present::compose::{self, ComposeScratch, TextLayoutCache};
use deadlib_present::space::{self, Metrics};
use std::collections::HashSet;
use std::error::Error;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

macro_rules! act {
    (text: $($tail:tt)+) => {{
        ::deadlib_present::__act_from_builder!(
            ($($tail)+)
            ::deadsync_assets::present_dsl::TextBuilder::new()
        )
    }};
}

const USAGE: &str = "usage: text_specimen <manifest> <out-dir> [--size WxH] [--tiers 30,40,74]";
const AUTHORED: f32 = 44.0;
const OUTFIT_700: &str = "assets/fonts/proto/outfit-700-{em}/outfit 700 {em}.ini";
const BG: [f32; 4] = [0.043, 0.051, 0.071, 1.0];
const TEXT: [f32; 3] = [0.95, 0.96, 0.98];
const MUTED: [f32; 3] = [0.58, 0.62, 0.70];
const ACCENT: [f32; 3] = [1.0, 0.82, 0.3];

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

/// Metrics of the first font of a chain, for baseline snapping.
struct Sheet {
    baseline: f32,
    top: f32,
    /// Texels per authored pixel.
    scale: f32,
}

fn read_sheet(ini: &Path) -> Result<Sheet> {
    let text = std::fs::read_to_string(ini)?;
    let value = |key: &str| -> Result<f32> {
        let line = text.lines().find(|l| l.starts_with(key)).ok_or("missing metric")?;
        Ok(line[key.len()..].trim().parse()?)
    };
    let dir = ini.parent().ok_or("no dir")?;
    let stem = ini.file_stem().and_then(|s| s.to_str()).ok_or("bad name")?;
    let png = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(stem) && n.ends_with(".png"))
        })
        .min()
        .ok_or("no page")?;
    let name = png.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
    let res = name.split("(res ").nth(1).and_then(|r| r.split(')').next()).ok_or("no res")?;
    let res_w: f32 = res.split('x').next().ok_or("bad res")?.parse()?;
    let (w, _) = deadlib_image_io::dimensions(&png)?;
    Ok(Sheet { baseline: value("Baseline=")?, top: value("Top=")?, scale: w as f32 / res_w })
}

struct Chain {
    /// Font name per tier.
    names: Vec<&'static str>,
    sheets: Vec<Sheet>,
    paths: Vec<Vec<PathBuf>>,
}

fn device_scale(width: u32, height: u32) -> f32 {
    (width as f32 / space::screen_width()).min(height as f32 / space::screen_height())
}

fn tier_for(tiers: &[u16], size: f32, scale: f32) -> usize {
    let em = size * scale * 0.97;
    tiers.iter().position(|&t| f32::from(t) >= em).unwrap_or(tiers.len() - 1)
}

#[allow(clippy::too_many_arguments)]
fn label(
    actors: &mut Vec<deadlib_present::actors::Actor>,
    chain: &Chain,
    tiers: &[u16],
    dev: f32,
    text: &str,
    size: f32,
    x: f32,
    y: f32,
    color: [f32; 3],
) {
    let t = tier_for(tiers, size, dev);
    let sheet = &chain.sheets[t];
    // As `crisp::text_origin`: the engine centres a line on `Baseline - Top`
    // and rounds half of it to even.
    let height = sheet.baseline - sheet.top;
    let below_centre = height - (height * 0.5).round_ties_even();
    let texel_baseline = (sheet.baseline * sheet.scale).round() / sheet.scale;
    let zoom = size / AUTHORED;
    let x = (x * dev).round() / dev;
    let baseline = (y + (below_centre + texel_baseline - sheet.baseline) * zoom) * dev;
    let y = y + (baseline.round() - baseline) / dev;
    let font = chain.names[t];
    let [r, g, b] = color;
    actors.push(act!(text:
        font(font): settext(text.to_owned()): align(0.0, 0.5): horizalign(left):
        xy(x, y): zoom(zoom): diffuse(r, g, b, 1.0): z(1)
    ));
}

/// Characters of `text` that no font of the chain maps.
fn missing(chain_paths: &[PathBuf], text: &str) -> Result<HashSet<char>> {
    let mut have = HashSet::new();
    for path in chain_paths {
        let ini = std::fs::read_to_string(path)?;
        for line in ini.lines() {
            if let Some(rest) = line.strip_prefix("map U+") {
                if let Some(c) = rest.split('=').next().and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32) {
                    have.insert(c);
                }
            } else if line.starts_with("range unicode #0020-007E") {
                have.extend(' '..='~');
            }
        }
    }
    Ok(text.chars().filter(|c| !have.contains(c)).collect())
}

#[allow(clippy::too_many_lines)]
fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let manifest = PathBuf::from(args.next().ok_or(USAGE)?);
    let out_dir = PathBuf::from(args.next().ok_or(USAGE)?);
    let (mut width, mut height) = (1920_u32, 1080_u32);
    let mut tiers: Vec<u16> = vec![30, 40, 74];
    while let Some(flag) = args.next() {
        let value = args.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--size" => {
                let (w, h) = value.split_once('x').ok_or(USAGE)?;
                (width, height) = (w.parse()?, h.parse()?);
            }
            "--tiers" => tiers = value.split(',').map(str::parse).collect::<std::result::Result<_, _>>()?,
            _ => return Err(USAGE.into()),
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).ok_or("no root")?.to_path_buf();
    let data = std::env::temp_dir().join(format!("proto-specimen-{}", std::process::id()));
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
    let aspect = width as f32 / height as f32;
    let metrics = Metrics::centered(if aspect >= 16.0 / 9.0 { 854.0 } else { 480.0 * aspect }, 480.0);
    space::set_current_window_px(width, height);
    space::set_current_metrics(metrics);
    let dev = device_scale(width, height);
    let mut backend = deadlib_render::create_headless_software_backend(width, height, metrics.projection());
    let mut assets = AssetManager::new();

    // Every chain at every tier, each font under its own name so its
    // fallback can differ per chain.
    let mut specs: Vec<FontAssetSpec> = Vec::new();
    let resolve = |template: &str, em: u16| -> PathBuf {
        let p = PathBuf::from(template.trim().replace("{em}", &em.to_string()));
        if p.is_absolute() { p } else { root.join(p) }
    };
    let mut chain_for = |id: &str, templates: &[&str]| -> Result<Chain> {
        let mut chain = Chain { names: Vec::new(), sheets: Vec::new(), paths: Vec::new() };
        for &em in &tiers {
            let paths: Vec<PathBuf> = templates.iter().map(|t| resolve(t, em)).collect();
            let names: Vec<&'static str> = (0..paths.len()).map(|i| leak(format!("{id}-{em}-{i}"))).collect();
            for (i, path) in paths.iter().enumerate() {
                specs.push(FontAssetSpec {
                    name: names[i],
                    ini_path: leak(path.to_string_lossy().into_owned()),
                    fallback_font_name: names.get(i + 1).copied(),
                });
            }
            chain.sheets.push(read_sheet(&paths[0])?);
            chain.names.push(names[0]);
            chain.paths.push(paths);
        }
        Ok(chain)
    };
    let header = chain_for("header", &[OUTFIT_700])?;
    struct Candidate {
        number: String,
        title: String,
        note: String,
        regular: Chain,
        bold: Chain,
        lines: Vec<(f32, u16, f32, String)>,
    }
    let mut candidates = Vec::new();
    for line in std::fs::read_to_string(&manifest)?.lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split('|').collect();
        let [number, title, note, regular, bold, lines] = parts[..] else {
            return Err(format!("bad manifest line: {line}").into());
        };
        let regular = chain_for(&format!("c{number}-500"), &regular.split(',').collect::<Vec<_>>())?;
        let bold = chain_for(&format!("c{number}-700"), &bold.split(',').collect::<Vec<_>>())?;
        let lines = std::fs::read_to_string(lines.trim())?
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| -> Result<_> {
                let mut f = l.splitn(4, '|');
                let mut next = || f.next().ok_or("bad line");
                Ok((next()?.parse()?, next()?.parse()?, next()?.parse()?, next()?.to_owned()))
            })
            .collect::<Result<Vec<_>>>()?;
        candidates.push(Candidate {
            number: number.to_owned(),
            title: title.to_owned(),
            note: note.to_owned(),
            regular,
            bold,
            lines,
        });
    }
    let specs: &'static [FontAssetSpec] = Box::leak(specs.into_boxed_slice());
    deadsync_assets::fonts::load_initial_fonts(&mut assets, &mut backend, specs)?;

    std::fs::create_dir_all(&out_dir)?;
    for c in &candidates {
        let mut actors = Vec::new();
        let x = 28.0;
        label(&mut actors, &header, &tiers, dev, &c.number, 30.0, x - 2.0, 26.0, ACCENT);
        let number_w = 20.0 * c.number.len() as f32;
        label(&mut actors, &header, &tiers, dev, &c.title, 18.0, x + number_w + 6.0, 22.0, TEXT);
        label(&mut actors, &c.regular, &tiers, dev, &c.note, 12.0, x + number_w + 6.0, 42.0, MUTED);
        let mut lacking: Vec<char> = Vec::new();
        for (size, weight, y, text) in &c.lines {
            let chain = if *weight >= 600 { &c.bold } else { &c.regular };
            label(&mut actors, chain, &tiers, dev, text, *size, x, *y, TEXT);
            let t = tier_for(&tiers, *size, dev);
            for ch in missing(&chain.paths[t], text)? {
                if !lacking.contains(&ch) {
                    lacking.push(ch);
                }
            }
        }
        let note = if lacking.is_empty() {
            "every character above has a glyph in this chain".to_owned()
        } else {
            let codes: Vec<String> = lacking.iter().take(12).map(|&ch| format!("U+{:04X}", ch as u32)).collect();
            let more = if lacking.len() > 12 { " ..." } else { "" };
            format!("{} chars with no glyph (drawn as the engine's x placeholder): {}{more}", lacking.len(), codes.join(" "))
        };
        label(&mut actors, &header, &tiers, dev, &note, 12.0, x, 440.0, MUTED);
        let frame = compose::build_screen_cached_with_scratch_and_texture_context(
            &actors,
            BG,
            &metrics,
            assets.fonts(),
            0.0,
            &mut TextLayoutCache::default(),
            &mut ComposeScratch::default(),
            assets.texture_context(),
        );
        backend.draw(&frame, assets.textures(), false)?;
        let image = backend.capture_frame()?;
        let out = out_dir.join(format!("panel-{}.png", c.number));
        deadlib_image_io::save_png(&out, &image)?;
        println!("{} {}", out.display(), if lacking.is_empty() { String::new() } else { lacking.iter().collect() });
    }
    let _ = std::fs::remove_dir_all(&data);
    Ok(())
}
