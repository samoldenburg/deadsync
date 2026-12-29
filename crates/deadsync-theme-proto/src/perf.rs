//! A per-section frame profiler: wrap work in [`section`], and every few
//! seconds the average time per frame in each section goes to the log.

use std::cell::RefCell;
use std::time::Instant;

struct Profile {
    since: Option<Instant>,
    frames: u32,
    sections: Vec<(&'static str, f64)>,
}

thread_local! {
    static PROFILE: RefCell<Profile> = const { RefCell::new(Profile { since: None, frames: 0, sections: Vec::new() }) };
}

/// Time `work` under `name`.
pub fn section<R>(name: &'static str, work: impl FnOnce() -> R) -> R {
    let started = Instant::now();
    let out = work();
    let spent = started.elapsed().as_secs_f64();
    PROFILE.with_borrow_mut(|p| match p.sections.iter_mut().find(|(n, _)| *n == name) {
        Some((_, total)) => *total += spent,
        None => p.sections.push((name, spent)),
    });
    out
}

/// Count a frame; logs and resets every five seconds.
pub fn frame() {
    PROFILE.with_borrow_mut(|p| {
        let now = Instant::now();
        let since = *p.since.get_or_insert(now);
        p.frames += 1;
        if now.duration_since(since).as_secs_f64() < 5.0 {
            return;
        }
        let n = f64::from(p.frames.max(1));
        let mut parts: Vec<String> = p.sections.iter().map(|(name, total)| format!("{name} {:.2}", total / n * 1e3)).collect();
        parts.sort();
        deadlib_log::debug!("Proto sections (ms/frame): {}", parts.join(", "));
        *p = Profile { since: Some(now), frames: 0, sections: Vec::new() };
    });
}
