//! Showdown: cabinets at one venue play one match and see each other's score
//! live. This is what a match and its scores are, how they compare and how
//! they travel; the connection itself is in `deadsync-online`.
//!
//! Every score is an integer in hundredths of a percent, so ties are exact.
//! Players are compared by `ex_lost`, the EX already dropped, never by the
//! EX earned so far: that climbs with every note, so two cabinets a few
//! milliseconds apart would show a gap nobody made.
mod board;
mod clock;
mod wire;

pub use board::{Board, Drop, Row, Slip};
pub use clock::ServerClock;
pub use wire::{Incoming, Outgoing};

use deadsync_rules::judgment::{ExScoreData, ex_score_percent, predictive_ex_score_percents};

/// How this cabinet stands with its stage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Off,
    /// On, but no stage was entered.
    NoAddress,
    /// The address doesn't name a stage.
    BadAddress,
    Connecting,
    /// On the stage, in the match with this code.
    Connected { code: String },
    BadKey,
    NoStage,
    Unreachable,
}

/// 100.00%.
pub const FULL: u32 = 10_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Judgments {
    pub fantastic_plus: u32,
    pub fantastic: u32,
    pub excellent: u32,
    pub great: u32,
    pub decent: u32,
    pub way_off: u32,
    pub miss: u32,
    pub holds_held: u32,
    pub holds_total: u32,
    pub rolls_held: u32,
    pub rolls_total: u32,
    pub mines_hit: u32,
    pub mines_total: u32,
    pub total_steps: u32,
}

/// One player's score at one moment of the song.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LiveScore {
    pub ex: u32,
    pub ex_lost: u32,
    pub itg: u32,
    pub combo: u32,
    /// 0 to 1000.
    pub life: u32,
    pub failed: bool,
    pub done: bool,
    pub judgments: Judgments,
}

fn hundredths(percent: f64) -> u32 {
    (percent.clamp(0.0, 100.0) * 100.0).round() as u32
}

impl LiveScore {
    #[must_use]
    pub fn new(
        data: &ExScoreData,
        itg_percent: f64,
        combo: u32,
        life: f32,
        failed: bool,
        done: bool,
    ) -> Self {
        let ex = hundredths(ex_score_percent(data));
        // A failed score is frozen: every point still to come is lost.
        let ex_lost = if failed || done {
            FULL - ex
        } else {
            FULL - hundredths(predictive_ex_score_percents(data).0)
        };
        Self {
            ex,
            ex_lost,
            itg: hundredths(itg_percent),
            combo,
            life: (life.clamp(0.0, 1.0) * 1000.0).round() as u32,
            failed,
            done: done || failed,
            judgments: Judgments {
                fantastic_plus: data.counts.w0,
                fantastic: data.counts.w1,
                excellent: data.counts.w2,
                great: data.counts.w3,
                decent: data.counts.w4,
                way_off: data.counts.w5,
                miss: data.counts.miss,
                holds_held: data.holds_held,
                holds_total: data.holds_total,
                rolls_held: data.rolls_held,
                rolls_total: data.rolls_total,
                mines_hit: data.mines_hit,
                mines_total: data.mines_total,
                total_steps: data.total_steps,
            },
        }
    }
}

/// A player in the match, as the server lists them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Player {
    pub id: String,
    pub name: String,
    pub cab_id: Option<String>,
    /// The side they play, 0 for P1 and 1 for P2.
    pub side: Option<usize>,
    pub connected: bool,
    pub forfeited: bool,
    /// Has the match's chart loaded, and waits for it to start.
    pub ready: bool,
}

/// What the match is doing, as far as a cabinet needs to know.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// A chart is picked and waits to be played.
    Ready,
    Playing,
    #[default]
    Between,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Match {
    pub code: String,
    pub version: u32,
    pub title: String,
    pub phase: Phase,
    /// The chart waiting to be played or being played.
    pub chart_hash: Option<String>,
    /// Sync Start: when second 0 of the song is heard, in nanoseconds on the
    /// server's clock.
    pub start_at: Option<i64>,
    /// Who plays a tiebreaker. Empty for a normal song, which everyone plays.
    pub tiebreak: Vec<String>,
    pub players: Vec<Player>,
    /// Match points so far, by player id.
    pub points: Vec<(String, u32)>,
}

impl Match {
    /// Those the song waits for.
    pub fn entrants(&self) -> impl Iterator<Item = &Player> {
        self.players.iter().filter(|player| {
            !player.forfeited && (self.tiebreak.is_empty() || self.tiebreak.contains(&player.id))
        })
    }
}

/// Scores from one cabinet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub cab_id: String,
    pub run: String,
    pub seq: u32,
    pub song_ms: u32,
    pub scores: Vec<(String, LiveScore)>,
}
