//! Showdown protocol 1, without the transport. Every message is one JSON text
//! frame with a `type`; unknown types and fields are ignored.
use super::{Frame, Judgments, LiveScore, Match, Phase, Player};
use deadlib_serialize::{
    json::{self, Encode, OrderedValue, ValueDecode, ValueDecodeError, Writer},
    json_decode_value_struct, json_field,
};

pub const PROTOCOL: u32 = 1;

/// Times travel in milliseconds with a fraction.
const NANOS_PER_MS: f64 = 1e6;

fn nanos(ms: f64) -> i64 {
    (ms * NANOS_PER_MS).round() as i64
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outgoing {
    Hello { cab_id: String, cab_name: String },
    Players([Option<String>; 2]),
    Ping,
    /// A probe of the server's clock, sent at `t0` by this computer's.
    Clock { t0: i64 },
    /// One side has the chart loaded, and scrolls for `lead_ms` before second 0.
    Ready { side: usize, ready: bool, chart_hash: String, lead_ms: u32 },
    SongStart { run: String, chart_hash: String, seconds: u32 },
    Frame { run: String, seq: u32, song_ms: u32, scores: [Option<LiveScore>; 2] },
    SongEnd { run: String, scores: [Option<LiveScore>; 2], quit: bool },
}

struct Sides<'a>(&'a [Option<LiveScore>; 2]);

impl Encode for Sides<'_> {
    fn encode<const PRETTY: bool>(&self, writer: &mut Writer<'_, PRETTY>) {
        writer.object(|object| {
            if let Some(score) = &self.0[0] {
                object.field_name(json_field!("P1"), score);
            }
            if let Some(score) = &self.0[1] {
                object.field_name(json_field!("P2"), score);
            }
        });
    }
}

struct Seated<'a>(&'a [Option<String>; 2]);

impl Encode for Seated<'_> {
    fn encode<const PRETTY: bool>(&self, writer: &mut Writer<'_, PRETTY>) {
        writer.array(|array| {
            for (side, name) in ["P1", "P2"].into_iter().zip(self.0) {
                if let Some(name) = name {
                    array.element(&SeatedPlayer { side, name });
                }
            }
        });
    }
}

struct SeatedPlayer<'a> {
    side: &'a str,
    name: &'a str,
}

impl Encode for SeatedPlayer<'_> {
    fn encode<const PRETTY: bool>(&self, writer: &mut Writer<'_, PRETTY>) {
        writer.object(|object| {
            object.field_name(json_field!("side"), self.side);
            object.field_name(json_field!("name"), self.name);
        });
    }
}

impl Encode for Judgments {
    fn encode<const PRETTY: bool>(&self, writer: &mut Writer<'_, PRETTY>) {
        writer.object(|object| {
            object.field_name(json_field!("fantasticPlus"), &self.fantastic_plus);
            object.field_name(json_field!("fantastic"), &self.fantastic);
            object.field_name(json_field!("excellent"), &self.excellent);
            object.field_name(json_field!("great"), &self.great);
            object.field_name(json_field!("decent"), &self.decent);
            object.field_name(json_field!("wayOff"), &self.way_off);
            object.field_name(json_field!("miss"), &self.miss);
            object.field_name(json_field!("holdsHeld"), &self.holds_held);
            object.field_name(json_field!("holdsTotal"), &self.holds_total);
            object.field_name(json_field!("rollsHeld"), &self.rolls_held);
            object.field_name(json_field!("rollsTotal"), &self.rolls_total);
            object.field_name(json_field!("minesHit"), &self.mines_hit);
            object.field_name(json_field!("minesTotal"), &self.mines_total);
            object.field_name(json_field!("totalSteps"), &self.total_steps);
        });
    }
}

impl Encode for LiveScore {
    fn encode<const PRETTY: bool>(&self, writer: &mut Writer<'_, PRETTY>) {
        writer.object(|object| {
            object.field_name(json_field!("ex"), &self.ex);
            object.field_name(json_field!("exLost"), &self.ex_lost);
            object.field_name(json_field!("itg"), &self.itg);
            object.field_name(json_field!("combo"), &self.combo);
            object.field_name(json_field!("life"), &self.life);
            object.field_name(json_field!("failed"), &self.failed);
            object.field_name(json_field!("done"), &self.done);
            object.field_name(json_field!("judgments"), &self.judgments);
        });
    }
}

impl Encode for Outgoing {
    fn encode<const PRETTY: bool>(&self, writer: &mut Writer<'_, PRETTY>) {
        writer.object(|object| match self {
            Self::Hello { cab_id, cab_name } => {
                object.field_name(json_field!("type"), "hello");
                object.field_name(json_field!("protocol"), &PROTOCOL);
                object.field_name(json_field!("cabId"), cab_id);
                object.field_name(json_field!("cabName"), cab_name);
            }
            Self::Players(names) => {
                object.field_name(json_field!("type"), "players");
                object.field_name(json_field!("players"), &Seated(names));
            }
            Self::Ping => object.field_name(json_field!("type"), "ping"),
            Self::Clock { t0 } => {
                object.field_name(json_field!("type"), "clock");
                object.field_name(json_field!("t0"), &(*t0 as f64 / NANOS_PER_MS));
            }
            Self::Ready { side, ready, chart_hash, lead_ms } => {
                object.field_name(json_field!("type"), "ready");
                object.field_name(json_field!("side"), ["P1", "P2"][*side]);
                object.field_name(json_field!("ready"), ready);
                object.field_name(json_field!("chartHash"), chart_hash);
                object.field_name(json_field!("leadMs"), lead_ms);
            }
            Self::SongStart { run, chart_hash, seconds } => {
                object.field_name(json_field!("type"), "song-start");
                object.field_name(json_field!("run"), run);
                object.field_name(json_field!("chartHash"), chart_hash);
                object.field_name(json_field!("seconds"), seconds);
            }
            Self::Frame { run, seq, song_ms, scores } => {
                object.field_name(json_field!("type"), "frame");
                object.field_name(json_field!("run"), run);
                object.field_name(json_field!("seq"), seq);
                object.field_name(json_field!("songMs"), song_ms);
                object.field_name(json_field!("scores"), &Sides(scores));
            }
            Self::SongEnd { run, scores, quit } => {
                object.field_name(json_field!("type"), "song-end");
                object.field_name(json_field!("run"), run);
                object.field_name(json_field!("scores"), &Sides(scores));
                object.field_name(json_field!("quit"), quit);
            }
        });
    }
}

impl Outgoing {
    pub fn to_text(&self) -> String {
        json::to_string(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Incoming {
    Hello { state: Match, frames: Vec<Frame> },
    Match(Match),
    Frame(Frame),
    /// `t0` as it was sent; `t1` and `t2` are the server's clock as the probe
    /// came in and as this left. Nanoseconds.
    Clock { t0: i64, t1: i64, t2: i64 },
    Error { code: String, message: String },
    Other,
}

json_decode_value_struct!(Judgments, "Judgments", {
    fantastic_plus: default => "fantasticPlus",
    fantastic: default => "fantastic",
    excellent: default => "excellent",
    great: default => "great",
    decent: default => "decent",
    way_off: default => "wayOff",
    miss: default => "miss",
    holds_held: default => "holdsHeld",
    holds_total: default => "holdsTotal",
    rolls_held: default => "rollsHeld",
    rolls_total: default => "rollsTotal",
    mines_hit: default => "minesHit",
    mines_total: default => "minesTotal",
    total_steps: default => "totalSteps",
});

json_decode_value_struct!(LiveScore, "LiveScore", {
    ex: required => "ex",
    ex_lost: required => "exLost",
    itg: default => "itg",
    combo: default => "combo",
    life: default => "life",
    failed: default => "failed",
    done: default => "done",
    judgments: default => "judgments",
});

/// An object read as `(key, value)` pairs.
#[derive(Default)]
struct Entries(Vec<(String, LiveScore)>);

impl ValueDecode for Entries {
    fn decode_value(value: OrderedValue<'_>) -> Result<Self, ValueDecodeError> {
        let OrderedValue::Object(fields) = value else {
            return Ok(Self::default());
        };
        fields
            .into_iter()
            .map(|(key, value)| Ok((key.to_string(), LiveScore::decode_value(value)?)))
            .collect::<Result<_, _>>()
            .map(Self)
    }
}

struct FrameWire {
    cab_id: String,
    run: String,
    seq: u32,
    song_ms: u32,
    scores: Entries,
}

json_decode_value_struct!(FrameWire, "Frame", {
    cab_id: required => "cabId",
    run: required => "run",
    seq: required => "seq",
    song_ms: default => "songMs",
    scores: default => "scores",
});

impl ValueDecode for Frame {
    fn decode_value(value: OrderedValue<'_>) -> Result<Self, ValueDecodeError> {
        let wire = FrameWire::decode_value(value)?;
        Ok(Self {
            cab_id: wire.cab_id,
            run: wire.run,
            seq: wire.seq,
            song_ms: wire.song_ms,
            scores: wire.scores.0,
        })
    }
}

struct PlayerWire {
    id: String,
    name: String,
    cab_id: Option<String>,
    side: Option<String>,
    connected: bool,
    forfeited: bool,
    ready: bool,
}

json_decode_value_struct!(PlayerWire, "Player", {
    id: required => "id",
    name: default => "name",
    cab_id: default => "cabId",
    side: default => "side",
    connected: default => "connected",
    forfeited: default => "forfeited",
    ready: default => "ready",
});

struct StandingWire {
    id: String,
    points: u32,
}

json_decode_value_struct!(StandingWire, "Standing", {
    id: required => "id",
    points: default => "points",
});

struct ChartWire {
    hash: String,
}

json_decode_value_struct!(ChartWire, "Chart", {
    hash: required => "hash",
});

struct MatchWire {
    code: String,
    version: u32,
    title: String,
    phase: String,
    current: Option<ChartWire>,
    start_at: Option<f64>,
    tiebreak: Vec<String>,
    players: Vec<PlayerWire>,
    standings: Vec<StandingWire>,
}

json_decode_value_struct!(MatchWire, "Match", {
    code: default => "code",
    version: required => "version",
    title: default => "title",
    phase: default => "phase",
    current: default => "current",
    start_at: default => "startAt",
    tiebreak: default => "tiebreak",
    players: default => "players",
    standings: default => "standings",
});

impl ValueDecode for Match {
    fn decode_value(value: OrderedValue<'_>) -> Result<Self, ValueDecodeError> {
        let wire = MatchWire::decode_value(value)?;
        let phase = match wire.phase.as_str() {
            "ready" => Phase::Ready,
            "playing" => Phase::Playing,
            _ => Phase::Between,
        };
        Ok(Self {
            phase,
            start_at: wire.start_at.map(nanos),
            tiebreak: wire.tiebreak,
            code: wire.code,
            version: wire.version,
            title: wire.title,
            chart_hash: wire
                .current
                .filter(|_| phase != Phase::Between)
                .map(|chart| chart.hash),
            players: wire
                .players
                .into_iter()
                .map(|player| Player {
                    id: player.id,
                    name: player.name,
                    cab_id: player.cab_id,
                    side: match player.side.as_deref() {
                        Some("P1") => Some(0),
                        Some("P2") => Some(1),
                        _ => None,
                    },
                    connected: player.connected,
                    forfeited: player.forfeited,
                    ready: player.ready,
                })
                .collect(),
            points: wire
                .standings
                .into_iter()
                .map(|standing| (standing.id, standing.points))
                .collect(),
        })
    }
}

struct HelloWire {
    state: Match,
    frames: Vec<Frame>,
}

json_decode_value_struct!(HelloWire, "Hello", {
    state: required => "match",
    frames: default => "frames",
});

struct MatchMessage {
    state: Match,
}

json_decode_value_struct!(MatchMessage, "MatchMessage", {
    state: required => "match",
});

struct ClockWire {
    t0: f64,
    t1: f64,
    t2: f64,
}

json_decode_value_struct!(ClockWire, "Clock", {
    t0: required => "t0",
    t1: required => "t1",
    t2: required => "t2",
});

struct ErrorWire {
    code: String,
    message: String,
}

json_decode_value_struct!(ErrorWire, "Error", {
    code: default => "code",
    message: default => "message",
});

impl Incoming {
    /// `None` for text that isn't a message with a `type`, or a known message
    /// whose fields have the wrong types.
    pub fn parse(text: &str) -> Option<Self> {
        let message: OrderedValue<'_> = json::decode_str(text).ok()?;
        let OrderedValue::Object(fields) = &message else {
            return None;
        };
        let kind = match fields.iter().find(|(key, _)| key == "type")? {
            (_, OrderedValue::String(kind)) => kind.to_string(),
            _ => return None,
        };
        Some(match kind.as_str() {
            "hello" => {
                let hello = HelloWire::decode_value(message).ok()?;
                Self::Hello { state: hello.state, frames: hello.frames }
            }
            "match" => Self::Match(MatchMessage::decode_value(message).ok()?.state),
            "frame" => Self::Frame(Frame::decode_value(message).ok()?),
            "clock" => {
                let clock = ClockWire::decode_value(message).ok()?;
                Self::Clock { t0: nanos(clock.t0), t1: nanos(clock.t1), t2: nanos(clock.t2) }
            }
            "error" => {
                let error = ErrorWire::decode_value(message).ok()?;
                Self::Error { code: error.code, message: error.message }
            }
            _ => Self::Other,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cabinet_frame_matches_the_contract() {
        let score = LiveScore { ex: 4000, ex_lost: 12, life: 500, ..LiveScore::default() };
        let text = Outgoing::Frame {
            run: "r1".into(),
            seq: 3,
            song_ms: 1500,
            scores: [None, Some(score)],
        }
        .to_text();
        assert!(
            text.starts_with(
                r#"{"type":"frame","run":"r1","seq":3,"songMs":1500,"scores":{"P2":{"ex":4000,"exLost":12,"#
            ),
            "{text}"
        );
        assert!(!text.contains("P1"));
    }

    #[test]
    fn a_chart_counts_only_while_it_is_to_be_played() {
        let text = r#"{"type":"match","match":{"version":1,"phase":"results","current":{"hash":"ab"}}}"#;
        let Some(Incoming::Match(state)) = Incoming::parse(text) else {
            panic!("not a match");
        };
        assert_eq!(state.chart_hash, None);
    }

    #[test]
    fn sync_start_matches_the_contract() {
        let ready = Outgoing::Ready { side: 1, ready: true, chart_hash: "ab".into(), lead_ms: 5200 };
        assert_eq!(
            ready.to_text(),
            r#"{"type":"ready","side":"P2","ready":true,"chartHash":"ab","leadMs":5200}"#
        );
        assert_eq!(Outgoing::Clock { t0: 1_500_000 }.to_text(), r#"{"type":"clock","t0":1.5}"#);
        // The cloud's times are whole, a relay's have a fraction.
        assert_eq!(
            Incoming::parse(r#"{"type":"clock","t0":1.5,"t1":1798700000000,"t2":1798700000000.25}"#),
            Some(Incoming::Clock {
                t0: 1_500_000,
                t1: 1_798_700_000_000_000_000,
                t2: 1_798_700_000_000_250_112,
            })
        );
        let text = r#"{"type":"match","match":{"version":1,"phase":"ready","current":{"hash":"ab"},"startAt":2000.5,
            "tiebreak":["p2"],"players":[{"id":"p1"},{"id":"p2","ready":true}]}}"#;
        let Some(Incoming::Match(state)) = Incoming::parse(text) else {
            panic!("not a match");
        };
        assert_eq!((state.phase, state.start_at), (Phase::Ready, Some(2_000_500_000)));
        assert_eq!(state.entrants().map(|p| p.ready).collect::<Vec<_>>(), [true]);
    }

    #[test]
    fn seated_players_match_the_contract() {
        assert_eq!(
            Outgoing::Players([None, Some("dimo".into())]).to_text(),
            r#"{"type":"players","players":[{"side":"P2","name":"dimo"}]}"#
        );
    }

    #[test]
    fn match_and_frames_decode_and_ignore_what_is_new() {
        let text = r#"{"type":"hello","protocol":1,"role":"cab","match":{"code":"K7","version":4,"title":"Pool B",
            "phase":"playing","current":{"hash":"ab12","title":"X"},"players":[{"id":"p1","name":"箱崎","cabId":"c1","side":"P2","connected":true},{"id":"p2","name":"B"}],
            "standings":[{"id":"p1","points":7}],"later":[1]},
            "frames":[{"type":"frame","cabId":"c2","run":"r","seq":9,"songMs":10,"scores":{"p2":{"ex":1,"exLost":2}}}]}"#;
        let Some(Incoming::Hello { state, frames }) = Incoming::parse(text) else {
            panic!("not a hello");
        };
        assert_eq!((state.version, state.players.len()), (4, 2));
        assert_eq!(state.players[0].side, Some(1));
        assert_eq!(state.players[1].side, None);
        assert_eq!(state.chart_hash.as_deref(), Some("ab12"));
        assert_eq!(state.points, [("p1".to_owned(), 7)]);
        assert_eq!(frames[0].scores[0].1.ex_lost, 2);
        assert_eq!(Incoming::parse(r#"{"type":"sync-start"}"#), Some(Incoming::Other));
        assert_eq!(Incoming::parse(r#"{"type":"match"}"#), None);
        assert_eq!(Incoming::parse("nope"), None);
    }
}
