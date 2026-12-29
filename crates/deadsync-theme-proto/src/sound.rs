//! What the preview music sounds like from moment to moment, for visuals that
//! move with it.
//!
//! The mixer does not expose what it plays, so instead of listening live the
//! preview clip is decoded once, off the game thread, and cut into short
//! frames; each frame's spectrum is summed into a few bands spaced evenly in
//! pitch. Played back against the music clock, that is indistinguishable from
//! listening, and costs nothing per frame.

use deadlib_audio_decode as decode;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

/// Bands from the lowest to the highest pitch.
pub const BANDS: usize = 12;
/// Frames per second of music.
const FPS: f32 = 60.0;
/// Analysis window, in samples at 44.1 kHz-ish rates (a power of two).
const WINDOW: usize = 2048;
/// The bands' edges, in Hz.
const LOW_HZ: f32 = 40.0;
const HIGH_HZ: f32 = 14_000.0;
/// Margin analysed either side of the clip, seconds.
const MARGIN: f32 = 0.5;
/// Longest clip analysed, seconds.
const MAX_SECONDS: f32 = 40.0;

/// A clip's bands over time, each 0-1 against the clip's own range.
pub struct Bands {
    /// Song seconds at frame 0.
    start: f32,
    frames: Vec<[f32; BANDS]>,
    /// Overall loudness per frame, 0-1 against the clip's own range.
    level: Vec<f32>,
}

impl Bands {
    /// The bands at `second` of the song, interpolated between frames.
    #[must_use]
    pub fn at(&self, second: f32) -> ([f32; BANDS], f32) {
        if self.frames.is_empty() {
            return ([0.0; BANDS], 0.0);
        }
        let f = ((second - self.start) * FPS).max(0.0);
        let i = (f as usize).min(self.frames.len() - 1);
        let j = (i + 1).min(self.frames.len() - 1);
        let t = f.fract();
        let bands = std::array::from_fn(|b| (self.frames[j][b] - self.frames[i][b]).mul_add(t, self.frames[i][b]));
        (bands, (self.level[j] - self.level[i]).mul_add(t, self.level[i]))
    }
}

type Key = (PathBuf, u32);

#[derive(Default)]
struct Store {
    done: HashMap<Key, Arc<Bands>>,
    pending: HashSet<Key>,
}

static STORE: LazyLock<Mutex<Store>> = LazyLock::new(Mutex::default);

fn key(path: &Path, start: f32) -> Key {
    (path.to_path_buf(), (start * 1000.0).round() as u32)
}

/// The clip of `path` from `start` for `length` seconds, if analysed; asks
/// for it otherwise. Safe to call every frame.
pub fn bands(path: &Path, start: f32, length: f32) -> Option<Arc<Bands>> {
    let k = key(path, start);
    let mut store = STORE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(found) = store.done.get(&k) {
        return Some(Arc::clone(found));
    }
    // Offscreen renders run on their own clock and cannot wait for a worker.
    if std::env::var_os("PROTO_SOUND_SYNC").is_some() && !store.pending.contains(&k) {
        store.pending.insert(k.clone());
        if let Ok(bands) = analyse(path, start, length) {
            let bands = Arc::new(bands);
            store.done.insert(k, Arc::clone(&bands));
            return Some(bands);
        }
        return None;
    }
    if store.pending.insert(k.clone()) {
        let path = path.to_path_buf();
        let spawned = std::thread::Builder::new().name("proto-sound".to_owned()).spawn(move || {
            let result = analyse(&path, start, length);
            let mut store = STORE.lock().unwrap_or_else(|e| e.into_inner());
            match result {
                Ok(bands) => {
                    store.done.insert(k, Arc::new(bands));
                }
                // Left pending, so a clip that cannot be read is not retried.
                Err(message) => deadlib_log::debug!("proto sound: {}: {message}", path.display()),
            }
        });
        if let Err(error) = spawned {
            deadlib_log::warn!("proto sound: could not start the worker: {error}");
        }
    }
    None
}

fn analyse(path: &Path, start: f32, length: f32) -> Result<Bands, String> {
    let opened = decode::open_file(path, decode::DecodeOptions { mp3_gapless: false, mp3_info_silence: true })
        .map_err(|e| e.to_string())?;
    let channels = opened.channels.max(1);
    let rate = opened.sample_rate_hz.max(1) as f32;
    let from = (start - MARGIN).max(0.0);
    let seconds = (length + MARGIN * 2.0).min(MAX_SECONDS);
    let mut reader = opened.reader;
    reader.seek_frame((from * rate) as u64).map_err(|e| e.to_string())?;
    // Mono, as floats.
    let wanted = (seconds * rate) as usize;
    let mut mono: Vec<f32> = Vec::with_capacity(wanted + WINDOW);
    let mut buf: Vec<i16> = Vec::with_capacity(8192);
    while mono.len() < wanted {
        buf.clear();
        match reader.read_dec_packet_into(&mut buf) {
            Ok(false) => break,
            Ok(true) => {}
            Err(e) => return Err(e.to_string()),
        }
        for frame in buf.chunks_exact(channels) {
            let sum: i32 = frame.iter().map(|s| i32::from(*s)).sum();
            mono.push(sum as f32 / (channels as f32 * 32768.0));
        }
    }
    if mono.len() < WINDOW {
        return Err("clip too short".to_owned());
    }

    // Each band's FFT bins, spaced evenly in pitch.
    let bin_hz = rate / WINDOW as f32;
    let edges: [f32; BANDS + 1] = std::array::from_fn(|i| LOW_HZ * (HIGH_HZ / LOW_HZ).powf(i as f32 / BANDS as f32));
    let ranges: [(usize, usize); BANDS] = std::array::from_fn(|b| {
        let lo = ((edges[b] / bin_hz) as usize).max(1);
        let hi = ((edges[b + 1] / bin_hz) as usize).max(lo + 1).min(WINDOW / 2);
        (lo, hi)
    });
    let hann: Vec<f32> = (0..WINDOW)
        .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / (WINDOW - 1) as f32).cos())
        .collect();
    let hop = rate / FPS;
    let count = ((mono.len() - WINDOW) as f32 / hop) as usize;
    let mut raw: Vec<[f32; BANDS]> = Vec::with_capacity(count);
    let mut loud: Vec<f32> = Vec::with_capacity(count);
    let (mut re, mut im) = (vec![0.0_f32; WINDOW], vec![0.0_f32; WINDOW]);
    for n in 0..count {
        let at = (n as f32 * hop) as usize;
        let mut energy = 0.0;
        for i in 0..WINDOW {
            let s = mono[at + i];
            energy += s * s;
            re[i] = s * hann[i];
            im[i] = 0.0;
        }
        fft(&mut re, &mut im);
        let bands = std::array::from_fn(|b| {
            let (lo, hi) = ranges[b];
            let power: f32 = (lo..hi).map(|k| re[k].mul_add(re[k], im[k] * im[k])).sum::<f32>() / (hi - lo) as f32;
            10.0 * (power + 1e-9).log10()
        });
        raw.push(bands);
        loud.push(10.0 * (energy / WINDOW as f32 + 1e-9).log10());
    }

    // Each band against its own range in this clip, so quiet treble moves
    // as much as loud bass; the top and bottom few percent are clipped.
    let normalise = |values: &mut dyn Iterator<Item = f32>| -> (f32, f32) {
        let mut v: Vec<f32> = values.collect();
        v.sort_by(f32::total_cmp);
        let at = |q: f32| v[((v.len() - 1) as f32 * q) as usize];
        (at(0.1), at(0.98).max(at(0.1) + 6.0))
    };
    let mut frames = raw.clone();
    for b in 0..BANDS {
        let (lo, hi) = normalise(&mut raw.iter().map(|f| f[b]));
        for (out, f) in frames.iter_mut().zip(&raw) {
            out[b] = ((f[b] - lo) / (hi - lo)).clamp(0.0, 1.0);
        }
    }
    let (lo, hi) = normalise(&mut loud.iter().copied());
    let level = loud.iter().map(|l| ((l - lo) / (hi - lo)).clamp(0.0, 1.0)).collect();
    // Frame n's window is centred half a window after its start.
    Ok(Bands { start: from + WINDOW as f32 * 0.5 / rate, frames, level })
}

/// In-place radix-2 FFT; `re` and `im` have a power-of-two length.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let angle = -std::f32::consts::TAU / len as f32;
        let (ws, wc) = angle.sin_cos();
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0_f32, 0.0_f32);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b].mul_add(cr, -im[b] * ci), re[b].mul_add(ci, im[b] * cr));
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                (cr, ci) = (cr.mul_add(wc, -ci * ws), cr.mul_add(ws, ci * wc));
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_finds_a_tone() {
        let n = 256;
        let mut re: Vec<f32> = (0..n).map(|i| (std::f32::consts::TAU * 8.0 * i as f32 / n as f32).sin()).collect();
        let mut im = vec![0.0; n];
        fft(&mut re, &mut im);
        let peak = (0..n / 2).max_by(|a, b| {
            let m = |k: usize| re[k].hypot(im[k]);
            m(*a).total_cmp(&m(*b))
        });
        assert_eq!(peak, Some(8));
    }
}
