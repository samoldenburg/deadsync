//! The Lucide icons Proto ships and how their atlases are laid out. Shared by
//! `icons.rs` (drawing) and `examples/bake_icons.rs` (baking), so the two can
//! never disagree about which cell holds which icon.
//!
//! Names follow the ArrowCloud site where it has a mark for the same idea:
//! `User` for your own row, `Swords` for a rival, `Crown` for most wins,
//! `Trophy` for leaderboards, `Package` for packs, `Footprints` for steps,
//! `Timer` for durations, `Activity` for timing, `ChartColumn` (`BarChart3`)
//! for difficulty, `Loader2` (`LoaderCircle`) for loading.

/// The `lucide-static` release the SVGs in `icons/lucide/` come from.
pub const LUCIDE_VERSION: &str = "1.77.0";

/// Atlas cell sizes in device pixels. Like the font tiers, consecutive sizes
/// differ by at most 1.4x, so an icon drawn from the tier at or above its
/// size on screen is never minified far enough to alias.
pub const TIERS: [u32; 10] = [12, 16, 22, 30, 40, 54, 74, 100, 136, 184];

/// Atlas textures, one per tier, as asset keys under `assets/graphics/`.
pub const TEXTURES: [&str; 10] = [
    "proto/icons/lucide-12.png",
    "proto/icons/lucide-16.png",
    "proto/icons/lucide-22.png",
    "proto/icons/lucide-30.png",
    "proto/icons/lucide-40.png",
    "proto/icons/lucide-54.png",
    "proto/icons/lucide-74.png",
    "proto/icons/lucide-100.png",
    "proto/icons/lucide-136.png",
    "proto/icons/lucide-184.png",
];

/// Icons per atlas row.
pub const COLUMNS: u32 = 8;
/// Transparent texels around each cell, so bilinear taps never reach a neighbour.
pub const PAD: u32 = 2;

pub const PERSON: &str = "proto/icon/person";
pub const USERS: &str = "proto/icon/users";
pub const SWORDS: &str = "proto/icon/swords";
pub const CROWN: &str = "proto/icon/crown";
pub const TROPHY: &str = "proto/icon/trophy";
pub const AWARD: &str = "proto/icon/award";
pub const STAR: &str = "proto/icon/star";
pub const FLAME: &str = "proto/icon/flame";
pub const SPARKLES: &str = "proto/icon/sparkles";
pub const MUSIC: &str = "proto/icon/music";
pub const DISC: &str = "proto/icon/disc";
pub const PACK: &str = "proto/icon/pack";
pub const FOLDER: &str = "proto/icon/folder";
pub const SERIES: &str = "proto/icon/series";
pub const CLOCK: &str = "proto/icon/clock";
pub const TIMER: &str = "proto/icon/timer";
pub const BPM: &str = "proto/icon/bpm";
pub const NPS: &str = "proto/icon/nps";
pub const STEPS: &str = "proto/icon/steps";
pub const CHART: &str = "proto/icon/chart";
pub const HISTORY: &str = "proto/icon/history";
pub const CALENDAR: &str = "proto/icon/calendar";
pub const UP: &str = "proto/icon/up";
pub const DOWN: &str = "proto/icon/down";
pub const LEFT: &str = "proto/icon/left";
pub const RIGHT: &str = "proto/icon/right";
pub const FAIL: &str = "proto/icon/fail";
pub const CHECK: &str = "proto/icon/check";
pub const ALERT: &str = "proto/icon/alert";
pub const WARNING: &str = "proto/icon/warning";
pub const OFFLINE: &str = "proto/icon/offline";
pub const CLOUD_OFF: &str = "proto/icon/cloud-off";
pub const LOADER: &str = "proto/icon/loader";
pub const PLAY: &str = "proto/icon/play";
pub const SEARCH: &str = "proto/icon/search";
pub const SETTINGS: &str = "proto/icon/settings";
pub const HEART: &str = "proto/icon/heart";
pub const RETRY: &str = "proto/icon/retry";
pub const INFO: &str = "proto/icon/info";

/// Every icon as (key, Lucide name), in atlas order.
pub const SET: [(&str, &str); 39] = [
    (PERSON, "user"),
    (USERS, "users"),
    (SWORDS, "swords"),
    (CROWN, "crown"),
    (TROPHY, "trophy"),
    (AWARD, "award"),
    (STAR, "star"),
    (FLAME, "flame"),
    (SPARKLES, "sparkles"),
    (MUSIC, "music"),
    (DISC, "disc-3"),
    (PACK, "package"),
    (FOLDER, "folder-open"),
    (SERIES, "layers"),
    (CLOCK, "clock"),
    (TIMER, "timer"),
    (BPM, "activity"),
    (NPS, "gauge"),
    (STEPS, "footprints"),
    (CHART, "chart-column"),
    (HISTORY, "history"),
    (CALENDAR, "calendar"),
    (UP, "chevron-up"),
    (DOWN, "chevron-down"),
    (LEFT, "chevron-left"),
    (RIGHT, "chevron-right"),
    (FAIL, "x"),
    (CHECK, "check"),
    (ALERT, "circle-alert"),
    (WARNING, "triangle-alert"),
    (OFFLINE, "wifi-off"),
    (CLOUD_OFF, "cloud-off"),
    (LOADER, "loader-circle"),
    (PLAY, "play"),
    (SEARCH, "search"),
    (SETTINGS, "settings"),
    (HEART, "heart"),
    (RETRY, "rotate-ccw"),
    (INFO, "info"),
];

/// Atlas rows.
pub const ROWS: u32 = (SET.len() as u32).div_ceil(COLUMNS);

/// Side of one atlas cell, padding included, for tier size `tier`.
pub const fn cell(tier: u32) -> u32 {
    tier + 2 * PAD
}
