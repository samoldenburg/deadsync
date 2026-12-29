//! Glyphs rasterised at run time for bitmap fonts.
//!
//! A bitmap font holds the glyphs it was baked with. For scripts too large to
//! bake at every size (CJK, Hangul) a [`GlyphCache`] fills fonts in as text
//! needs them: it finds characters a font lacks in the text actors about to
//! be drawn, rasterises them from outline fonts on a worker thread, packs
//! them into shared atlas pages, uploads the pages and adds the glyphs to
//! the fonts with [`AssetManager::add_font_glyphs`]. Fonts without a cache
//! entry, and every font when no cache exists, behave exactly as before.
//!
//! Glyphs use the bitmap font's own metrics: an outline font is drawn at the
//! size the sheet was authored at (`authored_px`, in `ab_glyph` pixel height
//! units like the baking tools), with its baseline on the sheet's baseline,
//! at `texel_scale` atlas texels per authored unit, so a cached glyph is
//! exactly as sharp as one baked into that sheet. Faces are tried in order;
//! the first with the character supplies it.

use crate::AssetManager;
use ab_glyph::{Font as _, FontRef, PxScale, ScaleFont as _, VariableFont as _, point};
use deadlib_present::actors::Actor;
use deadlib_present::font::Glyph;
use deadlib_render_core::TextureBackend;
use deadlib_image::{Rgba, RgbaImage};
use deadlib_log::warn;
use deadlib_hash::{FxHashMap, FxHashSet};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Atlas pages are square; a page is re-uploaded whole when glyphs land on
/// it, so it stays small (1 MiB of RGBA).
const PAGE_SIZE: u32 = 512;
/// Transparent texels around every glyph so bilinear sampling never bleeds;
/// more when pages are mipmapped ([`GlyphCacheConfig::mip_levels`]).
const PAD: u32 = 1;
/// A page upload (with its mip chain) costs a good part of a millisecond, so
/// there is one per [`GlyphCache::pump`] at most, this far apart. Glyphs that
/// land on the page meanwhile share the next one.
const UPLOAD_SPACING: Duration = Duration::from_millis(8);
/// Time per [`GlyphCache::pump`] spent packing prewarmed glyphs.
const PREWARM_PACK_BUDGET: Duration = Duration::from_micros(500);
/// A page holding only prewarmed glyphs is uploaded at most this often.
const PREWARM_UPLOAD_INTERVAL: Duration = Duration::from_millis(200);

/// One outline font a cached glyph can come from.
#[derive(Clone, Debug)]
pub struct GlyphFace {
    pub path: PathBuf,
    /// Index in a font collection; 0 for a single font.
    pub index: u32,
    /// Variation axis settings, such as `(*b"wght", 500.0)`.
    pub variations: Vec<([u8; 4], f32)>,
    /// Drawn at this multiple of the bitmap font's authored size, to balance
    /// a fallback face against the primary one.
    pub size_scale: f32,
}

/// A bitmap font the cache fills in.
#[derive(Clone, Debug)]
pub struct GlyphCacheFont {
    /// The registered font's name.
    pub name: &'static str,
    /// Indices into [`GlyphCacheConfig::faces`], in fallback order.
    pub faces: Vec<usize>,
    /// The size (`ab_glyph` pixel height) the bitmap font was baked at.
    pub authored_px: f32,
    /// Atlas texels per authored unit; the sheet's own texel scale.
    pub texel_scale: f32,
}

#[derive(Clone, Debug, Default)]
pub struct GlyphCacheConfig {
    /// Texture keys of the atlas pages start with this.
    pub key_prefix: String,
    pub faces: Vec<GlyphFace>,
    pub fonts: Vec<GlyphCacheFont>,
    /// Mip levels (base included) the pages may be drawn with. Glyphs get
    /// [`crate::mipmap::atlas_padding_for_levels`] clear texels each side so
    /// no level blends in a neighbour; the owner's mip policy for keys under
    /// `key_prefix` must not ask for more. 0 or 1: unmipped, 1 texel.
    pub mip_levels: u8,
}

impl GlyphCacheConfig {
    /// Clear texels around each glyph on the pages.
    #[must_use]
    pub const fn padding(&self) -> u32 {
        let pad = crate::mipmap::atlas_padding_for_levels(self.mip_levels);
        if pad > PAD { pad } else { PAD }
    }
}

/// Statistics for logging and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlyphCacheStats {
    pub glyphs: usize,
    pub pages: usize,
    /// Characters none of the faces have.
    pub unavailable: usize,
    pub pending: usize,
}

impl GlyphCacheStats {
    /// GPU (and mirrored CPU) bytes of the atlas pages.
    #[must_use]
    pub const fn page_bytes(&self) -> usize {
        self.pages * (PAGE_SIZE * PAGE_SIZE * 4) as usize
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Job {
    font: u16,
    ch: char,
}

struct Raster {
    job: Job,
    urgent: bool,
    shape: Option<Shape>,
}

/// A rasterised glyph, in atlas texels relative to the pen on the baseline.
struct Shape {
    advance: f32,
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    coverage: Vec<u8>,
}

#[derive(Default)]
struct Queues {
    urgent: VecDeque<Job>,
    prewarm: VecDeque<Job>,
    closed: bool,
}

struct Shared {
    queues: Mutex<Queues>,
    ready: Condvar,
}

struct Shelf {
    y: u32,
    height: u32,
    x: u32,
}

struct Page {
    key: Arc<str>,
    image: RgbaImage,
    shelves: Vec<Shelf>,
    /// Glyphs packed here but not yet visible: added once the page is uploaded.
    waiting: Vec<(u16, char, Glyph)>,
    urgent: bool,
    dirty_since: Option<Instant>,
}

impl Page {
    fn new(key: String) -> Self {
        Self {
            key: Arc::from(key),
            image: RgbaImage::from_pixel(PAGE_SIZE, PAGE_SIZE, Rgba([255, 255, 255, 0])),
            shelves: Vec::new(),
            waiting: Vec::new(),
            urgent: false,
            dirty_since: None,
        }
    }

    /// Room for a `w` x `h` box, shelf by shelf.
    fn allocate(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if w > PAGE_SIZE || h > PAGE_SIZE {
            return None;
        }
        let best = self
            .shelves
            .iter_mut()
            .filter(|s| s.height >= h && s.height <= h + h / 3 + 2 && s.x + w <= PAGE_SIZE)
            .min_by_key(|s| s.height);
        if let Some(shelf) = best {
            let at = (shelf.x, shelf.y);
            shelf.x += w;
            return Some(at);
        }
        let y = self.shelves.last().map_or(0, |s| s.y + s.height);
        if y + h > PAGE_SIZE {
            return None;
        }
        self.shelves.push(Shelf { y, height: h, x: w });
        Some((0, y))
    }
}

/// See the module docs.
pub struct GlyphCache {
    /// Clear texels around each glyph ([`GlyphCacheConfig::padding`]).
    pad: u32,
    fonts: Vec<GlyphCacheFont>,
    by_name: FxHashMap<&'static str, u16>,
    key_prefix: String,
    shared: Arc<Shared>,
    /// Glyphs text on screen needs, apart from the prewarmed ones so they
    /// never queue behind them.
    urgent_results: Receiver<Raster>,
    prewarm_results: Receiver<Raster>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// Requested, packed or known to be unavailable: never asked for again.
    known: FxHashSet<Job>,
    /// The part of `known` only asked for as prewarming and not packed yet:
    /// text that needs one of these asks again, urgently.
    prewarming: FxHashSet<Job>,
    last_upload: Option<Instant>,
    /// Requested urgently and not yet back from the worker.
    urgent_outstanding: usize,
    /// Characters to prewarm each font with once it is first used.
    prewarm_chars: Vec<char>,
    prewarmed: Vec<bool>,
    /// Fonts text has been requested from.
    used: Vec<bool>,
    pages: Vec<Page>,
    glyphs: usize,
    unavailable: usize,
}

impl GlyphCache {
    /// Start the worker. Face files are read on the worker when first needed.
    #[must_use]
    pub fn new(config: GlyphCacheConfig) -> Self {
        let pad = config.padding();
        let shared = Arc::new(Shared {
            queues: Mutex::new(Queues::default()),
            ready: Condvar::new(),
        });
        let (urgent_tx, urgent_results) = channel();
        let (prewarm_tx, prewarm_results) = channel();
        let worker_shared = Arc::clone(&shared);
        let faces = config.faces.clone();
        let fonts = config.fonts.clone();
        let worker = std::thread::Builder::new()
            .name("glyph-cache".into())
            .spawn(move || run_worker(&worker_shared, &faces, &fonts, &urgent_tx, &prewarm_tx))
            .map_err(|e| warn!("Glyph cache worker failed to start: {e}"))
            .ok();
        let by_name = config
            .fonts
            .iter()
            .enumerate()
            .map(|(i, font)| (font.name, i as u16))
            .collect();
        Self {
            pad,
            prewarmed: vec![false; config.fonts.len()],
            used: vec![false; config.fonts.len()],
            fonts: config.fonts,
            by_name,
            key_prefix: config.key_prefix,
            shared,
            urgent_results,
            prewarm_results,
            worker,
            known: FxHashSet::default(),
            prewarming: FxHashSet::default(),
            last_upload: None,
            urgent_outstanding: 0,
            prewarm_chars: Vec::new(),
            pages: Vec::new(),
            glyphs: 0,
            unavailable: 0,
        }
    }

    #[must_use]
    pub fn stats(&self) -> GlyphCacheStats {
        let queued = self.shared.queues.lock().map_or(0, |q| q.urgent.len() + q.prewarm.len());
        GlyphCacheStats {
            glyphs: self.glyphs,
            pages: self.pages.len(),
            unavailable: self.unavailable,
            pending: queued + self.pages.iter().map(|p| p.waiting.len()).sum::<usize>(),
        }
    }

    /// Whether glyphs are still being made or waiting for their page upload;
    /// the caller should keep drawing frames until this is false.
    #[must_use]
    pub fn busy(&self) -> bool {
        self.urgent_outstanding > 0
            || self.pages.iter().any(|p| !p.waiting.is_empty())
            || self.shared.queues.lock().is_ok_and(|q| !q.prewarm.is_empty())
    }

    /// Characters to rasterise ahead of need, at low priority, for every font
    /// as soon as it is first drawn (and now for fonts already drawn).
    pub fn set_prewarm_text<T>(&mut self, assets: &AssetManager<T>, text: &str) {
        let mut seen = FxHashSet::default();
        self.prewarm_chars = text.chars().filter(|&c| wanted(c) && seen.insert(c)).collect();
        self.prewarm_chars.sort_unstable();
        self.prewarmed.fill(false);
        for font in 0..self.fonts.len() {
            if self.used[font] {
                self.prewarm_font(assets, font as u16);
            }
        }
    }

    /// Ask for every character of `text` that `font` lacks.
    pub fn request_text<T>(&mut self, assets: &AssetManager<T>, font: &str, text: &str) {
        let Some(&index) = self.by_name.get(font) else {
            return;
        };
        let Some(bitmap) = assets.fonts().get(font) else {
            return;
        };
        let mut jobs = Vec::new();
        for ch in text.chars() {
            if !wanted(ch) || bitmap.glyph_map.contains_key(&ch) {
                continue;
            }
            let job = Job { font: index, ch };
            // `|`, not `||`: a prewarmed glyph is promoted once, by leaving the set.
            if self.known.insert(job) | self.prewarming.remove(&job) {
                jobs.push(job);
            }
        }
        self.used[usize::from(index)] = true;
        if !self.prewarmed[usize::from(index)] {
            self.prewarm_font(assets, index);
        }
        if jobs.is_empty() {
            return;
        }
        self.urgent_outstanding += jobs.len();
        if let Ok(mut queues) = self.shared.queues.lock() {
            queues.urgent.extend(jobs);
        }
        self.shared.ready.notify_one();
    }

    /// [`Self::request_text`] for every text actor in `actors`, nested ones too.
    pub fn request_actors<T>(&mut self, assets: &AssetManager<T>, actors: &[Actor]) {
        for actor in actors {
            match actor {
                Actor::Text { font, content, .. } => {
                    let text = content.as_str();
                    if !text.is_ascii() {
                        self.request_text(assets, font, text);
                    }
                }
                Actor::Frame { children, .. } | Actor::Camera { children, .. } => {
                    self.request_actors(assets, children);
                }
                Actor::SharedFrame { children, .. }
                | Actor::SharedTransform { children, .. }
                | Actor::SharedCamera { children, .. } => self.request_actors(assets, children),
                Actor::RetainedFrame { frame, .. } => {
                    self.request_actors(assets, frame.children());
                }
                Actor::Shadow { child, .. } => {
                    self.request_actors(assets, std::slice::from_ref(child));
                }
                _ => {}
            }
        }
    }

    /// Take finished glyphs, pack them and upload their pages, adding the
    /// glyphs to their fonts once visible. Waits up to `wait` for glyphs
    /// requested by [`Self::request_text`] so new text rarely shows a gap;
    /// prewarmed glyphs never wait. Returns whether any font changed.
    pub fn pump<T>(&mut self, assets: &mut AssetManager<T>, backend: &mut impl TextureBackend<Texture = T, RgbaImage = RgbaImage>, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        while self.urgent_outstanding > 0 && self.worker.is_some() {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.urgent_results.recv_timeout(left) {
                Ok(raster) => self.place(raster),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => self.worker = None,
            }
            // Checked after a glyph as well: a full queue is not a reason to
            // hold up the frame.
            if left.is_zero() {
                break;
            }
        }
        // Prewarmed glyphs are packed a slice of time per frame.
        let start = Instant::now();
        while start.elapsed() < PREWARM_PACK_BUDGET {
            let Ok(raster) = self.prewarm_results.try_recv() else {
                break;
            };
            // Not in the set: text needed it first and it came urgently.
            if self.prewarming.remove(&raster.job) {
                self.place(raster);
            }
        }
        self.upload(assets, backend)
    }

    fn prewarm_font<T>(&mut self, assets: &AssetManager<T>, index: u16) {
        if self.prewarm_chars.is_empty() {
            return;
        }
        self.prewarmed[usize::from(index)] = true;
        let Some(bitmap) = assets.fonts().get(self.fonts[usize::from(index)].name) else {
            return;
        };
        let mut jobs = Vec::new();
        for &ch in &self.prewarm_chars {
            let job = Job { font: index, ch };
            if !bitmap.glyph_map.contains_key(&ch) && self.known.insert(job) {
                self.prewarming.insert(job);
                jobs.push(job);
            }
        }
        if jobs.is_empty() {
            return;
        }
        if let Ok(mut queues) = self.shared.queues.lock() {
            queues.prewarm.extend(jobs);
        }
        self.shared.ready.notify_one();
    }

    fn place(&mut self, raster: Raster) {
        if raster.urgent {
            self.urgent_outstanding = self.urgent_outstanding.saturating_sub(1);
        }
        let Some(shape) = raster.shape else {
            self.unavailable += 1;
            return;
        };
        let font = &self.fonts[usize::from(raster.job.font)];
        let s = font.texel_scale;
        let pad = self.pad;
        let (w, h) = (shape.width + 2 * pad, shape.height + 2 * pad);
        let slot = self.pages.iter_mut().enumerate().rev().find_map(|(i, page)| {
            page.allocate(w, h).map(|at| (i, at))
        });
        let (index, (x, y)) = match slot {
            Some(slot) => slot,
            None => {
                let key = format!("{}/page{}", self.key_prefix, self.pages.len());
                self.pages.push(Page::new(key));
                let index = self.pages.len() - 1;
                let Some(at) = self.pages[index].allocate(w, h) else {
                    warn!("Glyph {:?} is too large for the glyph cache", raster.job.ch);
                    self.unavailable += 1;
                    return;
                };
                (index, at)
            }
        };
        let page = &mut self.pages[index];
        let stride = PAGE_SIZE as usize * 4;
        // The buffer moves out and back; nothing is copied.
        let mut pixels = std::mem::replace(&mut page.image, RgbaImage::new(0, 0)).into_raw();
        for (row, line) in shape.coverage.chunks_exact(shape.width.max(1) as usize).enumerate() {
            let start = (y + pad) as usize * stride + row * stride + (x + pad) as usize * 4;
            for (texel, &alpha) in pixels[start..].as_chunks_mut::<4>().0.iter_mut().zip(line) {
                texel[3] = alpha;
            }
        }
        page.image = RgbaImage::from_raw(PAGE_SIZE, PAGE_SIZE, pixels).expect("page keeps its size");
        let size = PAGE_SIZE as f32;
        let tex_rect = [x as f32, y as f32, (x + w) as f32, (y + h) as f32];
        let glyph = Glyph {
            texture_key: Arc::clone(&page.key),
            stroke_texture_key: None,
            tex_rect,
            uv_scale: [w as f32 / size, h as f32 / size],
            uv_offset: [x as f32 / size, y as f32 / size],
            size: if shape.width == 0 { [0.0, 0.0] } else { [w as f32 / s, h as f32 / s] },
            offset: [
                (shape.left - pad as i32) as f32 / s,
                (shape.top - pad as i32) as f32 / s,
            ],
            advance: shape.advance,
            advance_i32: shape.advance.round_ties_even() as i32,
        };
        page.waiting.push((raster.job.font, raster.job.ch, glyph));
        page.urgent |= raster.urgent;
        page.dirty_since.get_or_insert_with(Instant::now);
    }

    fn upload<T>(&mut self, assets: &mut AssetManager<T>, backend: &mut impl TextureBackend<Texture = T, RgbaImage = RgbaImage>) -> bool {
        let now = Instant::now();
        if self.last_upload.is_some_and(|t| now - t < UPLOAD_SPACING) {
            return false;
        }
        let due = (0..self.pages.len())
            .filter(|&i| {
                let page = &self.pages[i];
                !page.waiting.is_empty()
                    && (page.urgent
                        || page.dirty_since.is_some_and(|t| now - t >= PREWARM_UPLOAD_INTERVAL))
            })
            // Urgent pages first, then whichever has waited longest.
            .min_by_key(|&i| (!self.pages[i].urgent, self.pages[i].dirty_since));
        if due.is_some() {
            self.last_upload = Some(now);
        }
        let mut glyphs = Vec::new();
        if let Some(i) = due {
            let page = &mut self.pages[i];
            if let Err(e) = assets.update_texture_for_key(backend, &page.key, &page.image) {
                warn!("Failed to upload glyph cache page '{}': {e}", page.key);
                return false;
            }
            page.urgent = false;
            page.dirty_since = None;
            glyphs.append(&mut page.waiting);
        }
        if glyphs.is_empty() {
            return false;
        }
        self.glyphs += glyphs.len();
        let fonts = &self.fonts;
        assets.add_font_glyphs(
            glyphs
                .into_iter()
                .map(|(font, ch, glyph)| (fonts[usize::from(font)].name, ch, glyph)),
        ) > 0
    }
}

impl Drop for GlyphCache {
    fn drop(&mut self) {
        if let Ok(mut queues) = self.shared.queues.lock() {
            queues.closed = true;
            queues.urgent.clear();
            queues.prewarm.clear();
        }
        self.shared.ready.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Characters worth a glyph: not controls, not ASCII (bitmap sheets carry
/// that), not private-use (engine markers and aliases), not format
/// characters such as zero-width spaces and joiners.
fn wanted(c: char) -> bool {
    !c.is_ascii()
        && !c.is_control()
        && !matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{200B}'..='\u{200F}' | '\u{2060}'..='\u{206F}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}')
}

/// Face files, read once per process and kept for its lifetime, so faces
/// with different variation settings share one copy.
fn face_bytes(path: &Path) -> Option<&'static [u8]> {
    static FILES: OnceLock<Mutex<HashMap<PathBuf, &'static [u8]>>> = OnceLock::new();
    let mut files = FILES.get_or_init(Mutex::default).lock().ok()?;
    if let Some(bytes) = files.get(path) {
        return Some(bytes);
    }
    let bytes: &'static [u8] = match std::fs::read(path) {
        Ok(bytes) => Box::leak(bytes.into_boxed_slice()),
        Err(e) => {
            warn!("Glyph cache cannot read font '{}': {e}", path.display());
            return None;
        }
    };
    files.insert(path.to_path_buf(), bytes);
    Some(bytes)
}

fn load_face(face: &GlyphFace) -> Option<FontRef<'static>> {
    let bytes = face_bytes(&face.path)?;
    let mut font = FontRef::try_from_slice_and_index(bytes, face.index)
        .map_err(|e| warn!("Glyph cache cannot parse font '{}': {e}", face.path.display()))
        .ok()?;
    for (axis, value) in &face.variations {
        font.set_variation(axis, *value);
    }
    Some(font)
}

fn run_worker(shared: &Shared, faces: &[GlyphFace], fonts: &[GlyphCacheFont], urgent_tx: &Sender<Raster>, prewarm_tx: &Sender<Raster>) {
    let mut loaded: Vec<Option<Option<FontRef<'static>>>> = vec![None; faces.len()];
    // Read the primary faces now, off the render thread, so the first text
    // that needs them does not wait on the disk. Fallback faces load lazily.
    for font in fonts {
        if let Some(&first) = font.faces.first() {
            loaded[first].get_or_insert_with(|| load_face(&faces[first]));
        }
    }
    loop {
        let (job, urgent) = {
            let Ok(mut queues) = shared.queues.lock() else {
                return;
            };
            loop {
                if queues.closed {
                    return;
                }
                if let Some(job) = queues.urgent.pop_front() {
                    break (job, true);
                }
                if let Some(job) = queues.prewarm.pop_front() {
                    break (job, false);
                }
                queues = match shared.ready.wait(queues) {
                    Ok(queues) => queues,
                    Err(_) => return,
                };
            }
        };
        let font = &fonts[usize::from(job.font)];
        let mut shape = None;
        for &face_index in &font.faces {
            let face = loaded[face_index].get_or_insert_with(|| load_face(&faces[face_index]));
            if let Some(face) = face
                && face.glyph_id(job.ch).0 != 0
            {
                shape = Some(rasterise(face, job.ch, font, faces[face_index].size_scale));
                break;
            }
        }
        let tx = if urgent { urgent_tx } else { prewarm_tx };
        if tx.send(Raster { job, urgent, shape }).is_err() {
            return;
        }
    }
}

/// Draw `ch` as `bake_font_pages` would: advance rounded to whole authored
/// units, outline centred in that advance, baseline on a texel edge.
fn rasterise(face: &FontRef<'static>, ch: char, font: &GlyphCacheFont, size_scale: f32) -> Shape {
    let id = face.glyph_id(ch);
    let authored = face.as_scaled(PxScale::from(font.authored_px * size_scale));
    let natural = authored.h_advance(id);
    let advance = natural.round();
    let s = font.texel_scale;
    let pen = (advance - natural) * 0.5 * s;
    let glyph = id.with_scale_and_position(PxScale::from(font.authored_px * size_scale * s), point(pen, 0.0));
    let Some(outline) = face.outline_glyph(glyph) else {
        return Shape { advance, left: 0, top: 0, width: 0, height: 0, coverage: Vec::new() };
    };
    let bounds = outline.px_bounds();
    let (left, top) = (bounds.min.x as i32, bounds.min.y as i32);
    let width = (bounds.max.x - bounds.min.x).max(0.0) as u32;
    let height = (bounds.max.y - bounds.min.y).max(0.0) as u32;
    let mut coverage = vec![0_u8; (width * height) as usize];
    outline.draw(|x, y, c| {
        if x < width && y < height {
            coverage[(y * width + x) as usize] = (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    });
    Shape { advance, left, top, width, height, coverage }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelves_pack_without_overlap() {
        let mut page = Page::new("t".into());
        let mut boxes = Vec::new();
        for i in 0..400_u32 {
            let (w, h) = (10 + i % 23, 12 + i % 17);
            let Some((x, y)) = page.allocate(w, h) else { break };
            assert!(x + w <= PAGE_SIZE && y + h <= PAGE_SIZE);
            for &(bx, by, bw, bh) in &boxes {
                let apart = x >= bx + bw || bx >= x + w || y >= by + bh || by >= y + h;
                assert!(apart, "({x},{y},{w},{h}) overlaps ({bx},{by},{bw},{bh})");
            }
            boxes.push((x, y, w, h));
        }
        assert!(boxes.len() > 300);
        assert!(page.allocate(PAGE_SIZE + 1, 4).is_none());
    }

    #[test]
    fn only_drawable_non_ascii_characters_are_wanted() {
        assert!(wanted('\u{65e5}'));
        assert!(wanted('\u{e9}'));
        assert!(!wanted('a'));
        assert!(!wanted('\u{200b}'));
        assert!(!wanted('\u{f8ff}'));
        assert!(!wanted('\u{85}'));
    }
}
