//! Every pack's popularity on arrowcloud.dance: its rank, and how many
//! players and plays it had in each of the last twelve weeks.
//!
//! The public `/packs` list carries all of it on each entry (the trend is
//! worked out server side every six hours), so one walk of the list, four
//! pages today, answers for every pack at once. Packs are matched to the
//! local library by name. Fetched once per run, off the game thread.

use crate::network;
use deadlib_serialize::{json, json_decode_struct};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::thread;

const PACKS_URL: &str = "https://api.arrowcloud.dance/packs";
/// The API clamps anything larger to 100.
const PAGE_LIMIT: usize = 100;
const MAX_PAGES: usize = 16;
const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

/// One pack's standing on arrowcloud.
#[derive(Clone, Debug, PartialEq)]
pub struct PackStats {
    pub id: u64,
    pub name: String,
    /// 1 is the most popular.
    pub rank: u32,
    pub popularity: f64,
    pub simfile_count: u32,
    /// Different players in each of the last weeks, oldest first. Empty
    /// until the service has worked the trend out.
    pub players: Vec<u32>,
    /// Plays in each of the same weeks.
    pub plays: Vec<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Loading,
    Ready,
    Error,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub phase: Phase,
    /// By normalised name (see [`key`]).
    by_name: HashMap<String, Arc<PackStats>>,
    /// The most players any pack had in one week: one scale for every trend.
    pub max_week_players: u32,
    /// How many packs are ranked.
    pub ranked: u32,
}

impl Snapshot {
    /// The pack called `name`, if arrowcloud has it.
    #[must_use]
    pub fn find(&self, name: &str) -> Option<&Arc<PackStats>> {
        self.by_name.get(&key(name))
    }
}

/// Names compare without case or surrounding space.
fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

static RUNTIME: LazyLock<Mutex<Arc<Snapshot>>> = LazyLock::new(|| Mutex::new(Arc::default()));

fn lock() -> MutexGuard<'static, Arc<Snapshot>> {
    RUNTIME.lock().unwrap_or_else(|error| error.into_inner())
}

#[must_use]
pub fn snapshot() -> Arc<Snapshot> {
    Arc::clone(&lock())
}

/// Fetch the list once per run; repeat calls do nothing, so a screen may call
/// this every frame. A failed fetch is not retried.
pub fn ensure() {
    {
        let mut current = lock();
        if current.phase != Phase::Idle {
            return;
        }
        *current = Arc::new(Snapshot { phase: Phase::Loading, ..Snapshot::default() });
    }
    let spawn = thread::Builder::new().name("arrowcloud-packs".to_owned()).spawn(|| {
        let result = fetch_all();
        let mut current = lock();
        *current = Arc::new(match result {
            Ok(snapshot) => {
                deadlib_log::info!("Loaded popularity for {} arrowcloud packs.", snapshot.ranked);
                snapshot
            }
            Err(message) => {
                deadlib_log::warn!("Could not load arrowcloud pack popularity: {message}");
                Snapshot { phase: Phase::Error, ..Snapshot::default() }
            }
        });
    });
    if let Err(error) = spawn {
        deadlib_log::warn!("Could not start the arrowcloud packs worker: {error}");
        *lock() = Arc::new(Snapshot { phase: Phase::Error, ..Snapshot::default() });
    }
}

fn fetch_all() -> Result<Snapshot, String> {
    let agent = network::get_agent();
    let mut entries: Vec<Entry> = Vec::new();
    let mut max_week_players = 0;
    for page in 1..=MAX_PAGES {
        let url = format!("{PACKS_URL}?page={page}&limit={PAGE_LIMIT}&orderBy=popularity&orderDirection=desc");
        let response = agent.get(url).call().map_err(|error| format!("{:?}", network::error_from_http(error)))?;
        let body = network::read_text_body_bounded(response, MAX_BODY_BYTES).map_err(|error| format!("{error:?}"))?;
        let parsed: Response = json::decode_str(body.as_str()).map_err(|error| format!("packs: {error}"))?;
        max_week_players = max_week_players.max(parsed.meta.max_trend_players);
        let count = parsed.data.len();
        entries.extend(parsed.data);
        if count == 0 || !parsed.meta.has_next_page {
            break;
        }
    }
    if entries.is_empty() {
        return Err("the list returned no packs".to_owned());
    }
    Ok(build(entries, max_week_players))
}

fn build(mut entries: Vec<Entry>, max_week_players: u32) -> Snapshot {
    entries.sort_by(|a, b| b.popularity.total_cmp(&a.popularity).then_with(|| a.id.cmp(&b.id)));
    let ranked = entries.len() as u32;
    let mut by_name = HashMap::with_capacity(entries.len());
    let mut max_seen = 0;
    for (n, entry) in entries.into_iter().enumerate() {
        let (players, plays) = entry.popularity_trend.map_or((Vec::new(), Vec::new()), |t| (t.players, t.plays));
        max_seen = players.iter().copied().fold(max_seen, u32::max);
        let stats = PackStats {
            id: entry.id,
            rank: n as u32 + 1,
            popularity: entry.popularity,
            simfile_count: entry.simfile_count,
            players,
            plays,
            name: entry.name,
        };
        // The more popular of two same-named packs keeps the name.
        by_name.entry(key(&stats.name)).or_insert_with(|| Arc::new(stats));
    }
    Snapshot { phase: Phase::Ready, by_name, max_week_players: max_week_players.max(max_seen), ranked }
}

// --- the response -------------------------------------------------------------

struct Response {
    data: Vec<Entry>,
    meta: Meta,
}

#[derive(Default)]
struct Meta {
    has_next_page: bool,
    max_trend_players: u32,
}

struct Entry {
    id: u64,
    name: String,
    popularity: f64,
    simfile_count: u32,
    popularity_trend: Option<Trend>,
}

struct Trend {
    plays: Vec<u32>,
    players: Vec<u32>,
}

json_decode_struct!(impl<'de> Response, "Response", {
    data: default => "data",
    meta: default => "meta",
});

json_decode_struct!(impl<'de> Meta, "Meta", {
    has_next_page: default => "hasNextPage",
    max_trend_players: default => "maxTrendPlayers",
});

json_decode_struct!(impl<'de> Entry, "Entry", {
    id: default => "id",
    name: required => "name",
    popularity: default => "popularity",
    simfile_count: default => "simfileCount",
    popularity_trend: default => "popularityTrend",
});

json_decode_struct!(impl<'de> Trend, "Trend", {
    plays: default => "plays",
    players: default => "players",
});

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"{
      "data": [
        {"id": 7, "name": "Quiet Pack", "popularity": 3.5, "simfileCount": 20, "popularityTrend": null},
        {"id": 64, "name": "9guys1pack", "popularity": 790.37, "simfileCount": 100,
         "popularityTrend": {"bucketDays": 7, "endsAt": "2026-11-21T00:00:15Z",
           "plays": [104, 216, 112], "players": [46, 63, 50]}}
      ],
      "meta": {"page": 1, "hasNextPage": false, "maxPopularity": 790.37, "maxTrendPlayers": 130}
    }"#;

    #[test]
    fn ranks_by_popularity_and_finds_by_name() {
        let parsed: Response = json::decode_str(PAGE).expect("parse");
        let snapshot = build(parsed.data, parsed.meta.max_trend_players);
        let top = snapshot.find(" 9GUYS1PACK ").expect("found");
        assert_eq!(top.rank, 1);
        assert_eq!(top.players, vec![46, 63, 50]);
        let quiet = snapshot.find("quiet pack").expect("found");
        assert_eq!(quiet.rank, 2);
        assert!(quiet.players.is_empty());
        assert_eq!(snapshot.max_week_players, 130);
        assert_eq!(snapshot.ranked, 2);
        assert!(snapshot.find("nope").is_none());
    }

    /// Reaches the live service; run by hand.
    #[test]
    #[ignore = "network"]
    fn live_list_loads() {
        let snapshot = fetch_all().expect("fetch");
        let pack = snapshot.find("9guys1pack").expect("9guys1pack is ranked");
        assert!(pack.players.len() >= 2, "{pack:?}");
        println!("{} ranked; 9guys1pack #{} players {:?}", snapshot.ranked, pack.rank, pack.players);
    }
}
