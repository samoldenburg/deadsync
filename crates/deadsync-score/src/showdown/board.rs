//! What the match looks like from this cabinet. Pure: no clock, no network.
use super::{Frame, LiveScore, Match, Player};
use std::cmp::Reverse;

/// What cost a player points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slip {
    White,
    Excellent,
    /// A great or worse, a dropped hold, a mine.
    Worse,
}

/// The moment a player's `ex_lost` changed, in this cabinet's song.
///
/// Cabinets that did not start together are at different places in the song.
/// News from another one belongs where it arrives here, so that a line always
/// ends at the gap its player has now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Drop {
    pub at_ms: u32,
    /// `ex_lost` from here on.
    pub lost: u32,
    /// `None` for a change no judgment explains, such as final rounding.
    pub slip: Option<Slip>,
}

fn slip(before: &LiveScore, after: &LiveScore) -> Option<Slip> {
    let worse = |score: &LiveScore| {
        let judgments = &score.judgments;
        judgments.great + judgments.decent + judgments.way_off + judgments.miss + judgments.mines_hit
    };
    let (old, new) = (&before.judgments, &after.judgments);
    if worse(after) > worse(before) {
        Some(Slip::Worse)
    } else if new.excellent > old.excellent {
        Some(Slip::Excellent)
    } else if new.fantastic > old.fantastic {
        Some(Slip::White)
    } else {
        // A dropped hold changes no count that says so. Rounding is 1 at most.
        (after.ex_lost > before.ex_lost + 1).then_some(Slip::Worse)
    }
}

/// One player's line on the board.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    /// The side they play here (0 for P1), or `None` on another cabinet.
    pub local: Option<usize>,
    pub connected: bool,
    pub score: LiveScore,
    /// 1 is first. Tied players share the higher place.
    pub place: usize,
    /// Hundredths behind the leader, 0 or less. The leader has their lead
    /// over second instead, 0 or more.
    pub gap: i32,
    pub points: u32,
    /// Only while the song waits for everyone to have it loaded: whether this
    /// player does.
    pub ready: Option<bool>,
}

struct Seat {
    id: String,
    run: String,
    seq: u32,
    started: bool,
    row: Row,
    drops: Vec<Drop>,
}

impl Seat {
    /// Has a score that counts against the others'. One frozen by a lost
    /// connection would seem to lead as everyone else drops points.
    const fn counts(&self) -> bool {
        self.started && (self.row.connected || self.row.score.done)
    }

    fn racing(&self) -> bool {
        self.counts() && !self.row.score.failed
    }

    fn lost_at(&self, at_ms: u32) -> u32 {
        let next = self.drops.partition_point(|drop| drop.at_ms <= at_ms);
        next.checked_sub(1).map_or(0, |index| self.drops[index].lost)
    }
}

/// 0 or less: how far a player who dropped `lost` is behind one who dropped `best`.
fn behind(lost: u32, best: u32) -> i32 {
    best as i32 - lost as i32
}

pub struct Board {
    cab_id: String,
    /// The match these seats are from, and its version.
    state: Option<(String, u32)>,
    song_ms: u32,
    now_ms: u32,
    /// In the server's order, which never changes during a song, so a seat's
    /// index is also its color.
    seats: Vec<Seat>,
}

impl Board {
    #[must_use]
    pub const fn new(cab_id: String) -> Self {
        Self {
            cab_id,
            state: None,
            song_ms: 0,
            now_ms: 0,
            seats: Vec::new(),
        }
    }

    /// Rows in seat order. Draw them by `place`.
    pub fn rows(&self) -> impl ExactSizeIterator<Item = &Row> {
        self.seats.iter().map(|seat| &seat.row)
    }

    /// The server's list of players. Scores of players who stay are kept.
    pub fn set_match(&mut self, state: Match) {
        // A reconnect may bring the same version again; only older ones are late.
        // Another match counts its own versions, and its players only share ids.
        match &self.state {
            Some((code, version)) if *code == state.code => {
                if state.version < *version {
                    return;
                }
            }
            _ => self.seats.clear(),
        }
        self.state = Some((state.code, state.version));
        let mut old = std::mem::take(&mut self.seats);
        for player in state.players {
            let local = self.local_side(&player);
            let points = state
                .points
                .iter()
                .find(|(id, _)| *id == player.id)
                .map_or(0, |(_, points)| *points);
            let mut seat = match old.iter().position(|seat| seat.id == player.id) {
                Some(index) => old.swap_remove(index),
                None => Seat {
                    id: player.id,
                    run: String::new(),
                    seq: 0,
                    started: false,
                    row: Row {
                        name: String::new(),
                        local: None,
                        connected: false,
                        score: LiveScore::default(),
                        place: 1,
                        gap: 0,
                        points: 0,
                        ready: None,
                    },
                    drops: Vec::new(),
                },
            };
            seat.row.name = player.name;
            seat.row.local = local;
            seat.row.connected = player.connected;
            seat.row.points = points;
            self.seats.push(seat);
        }
        self.rank();
    }

    /// A new song here: every score starts over.
    pub fn start_song(&mut self, song_ms: u32) {
        self.song_ms = song_ms;
        self.now_ms = 0;
        for seat in &mut self.seats {
            seat.row.score = LiveScore::default();
            seat.drops.clear();
            seat.started = false;
        }
        self.rank();
    }

    /// The side a player of the match plays here, if this is their cabinet.
    #[must_use]
    pub fn local_side(&self, player: &Player) -> Option<usize> {
        player.side.filter(|_| player.cab_id.as_deref() == Some(self.cab_id.as_str()))
    }

    /// The song waits: says for whom. `None` once it goes.
    pub fn set_waiting(&mut self, state: Option<&Match>) {
        for seat in &mut self.seats {
            seat.row.ready = state.and_then(|state| {
                let player = state.entrants().find(|player| player.id == seat.id)?;
                Some(player.ready)
            });
        }
    }

    /// Scores from another cabinet. This cabinet's own come from the game.
    pub fn apply(&mut self, frame: &Frame) {
        if frame.cab_id == self.cab_id {
            return;
        }
        for (id, score) in &frame.scores {
            let Some(index) = self.seats.iter().position(|seat| seat.id == *id) else {
                continue;
            };
            let seat = &mut self.seats[index];
            // Delivery can reorder, so an old frame must not undo a new one.
            if seat.run == frame.run && frame.seq <= seat.seq {
                continue;
            }
            if seat.run != frame.run {
                seat.run.clone_from(&frame.run);
                seat.row.score = LiveScore::default();
                seat.drops.clear();
            }
            seat.seq = frame.seq;
            self.record(index, *score);
        }
        self.rank();
    }

    /// This cabinet's own score, straight from the game.
    pub fn set_local(&mut self, side: usize, score: LiveScore, at_ms: u32) {
        self.now_ms = self.now_ms.max(at_ms);
        if let Some(index) = self
            .seats
            .iter()
            .position(|seat| seat.row.local == Some(side))
        {
            self.record(index, score);
            self.rank();
        }
    }

    fn record(&mut self, index: usize, score: LiveScore) {
        let at_ms = self.now_ms;
        let seat = &mut self.seats[index];
        // What a player loses by failing is not part of the race.
        if score.ex_lost != seat.row.score.ex_lost && !score.failed {
            seat.drops.push(Drop {
                at_ms,
                lost: score.ex_lost,
                slip: slip(&seat.row.score, &score),
            });
        }
        seat.started = true;
        seat.row.score = score;
    }

    fn rank(&mut self) {
        let lost: Vec<Option<u32>> = self
            .seats
            .iter()
            .map(|seat| seat.counts().then_some(seat.row.score.ex_lost))
            .collect();
        let best = lost.iter().flatten().min().copied().unwrap_or(0);
        for (index, seat) in self.seats.iter_mut().enumerate() {
            let Some(own) = lost[index] else {
                seat.row.place = lost.iter().flatten().count() + 1;
                seat.row.gap = 0;
                continue;
            };
            seat.row.place = lost.iter().flatten().filter(|other| **other < own).count() + 1;
            seat.row.gap = if own > best {
                behind(own, best)
            } else {
                // The leader's gap is their lead over the nearest other player.
                lost.iter()
                    .enumerate()
                    .filter(|(other, _)| *other != index)
                    .filter_map(|(_, other)| *other)
                    .min()
                    .map_or(0, |next| -behind(next, own))
            };
        }
    }

    /// The moment of the song this cabinet has reached.
    #[must_use]
    pub const fn now_ms(&self) -> u32 {
        self.now_ms
    }

    #[must_use]
    pub const fn song_ms(&self) -> u32 {
        self.song_ms
    }

    /// When and why one player dropped points, oldest first.
    #[must_use]
    pub fn drops(&self, seat: usize) -> &[Drop] {
        &self.seats[seat].drops
    }

    /// How far each player was behind the leader at one moment of the song,
    /// by seat: 0 or less. `None` for those out of the race, who are left out
    /// of its past as well.
    pub fn gaps_at(&self, at_ms: u32) -> impl Iterator<Item = Option<i32>> + '_ {
        let lost = move |seat: &Seat| seat.racing().then(|| seat.lost_at(at_ms));
        let best = self.seats.iter().filter_map(lost).min().unwrap_or(0);
        self.seats
            .iter()
            .map(move |seat| lost(seat).map(|lost| behind(lost, best)))
    }

    /// Seat indexes from first to last; ties keep seat order.
    #[must_use]
    pub fn order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.seats.len()).collect();
        order.sort_by_key(|&index| {
            let row = &self.seats[index].row;
            (row.place, Reverse(row.connected))
        });
        order
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(id: &str, cab: &str, side: usize) -> Player {
        Player {
            id: id.into(),
            name: id.to_uppercase(),
            cab_id: Some(cab.into()),
            side: Some(side),
            connected: true,
            forfeited: false,
            ready: false,
        }
    }

    fn pool() -> Board {
        let mut board = Board::new("here".into());
        board.set_match(Match {
            version: 1,
            players: vec![
                player("a", "here", 0),
                player("b", "here", 1),
                player("c", "there", 0),
                player("d", "there", 1),
            ],
            ..Match::default()
        });
        board.start_song(96_000);
        board
    }

    fn lost(ex_lost: u32) -> LiveScore {
        LiveScore {
            ex_lost,
            ..LiveScore::default()
        }
    }

    fn frame(run: &str, seq: u32, song_ms: u32, c: u32, d: u32) -> Frame {
        Frame {
            cab_id: "there".into(),
            run: run.into(),
            seq,
            song_ms,
            scores: vec![("c".into(), lost(c)), ("d".into(), lost(d))],
        }
    }

    fn standing(board: &Board) -> Vec<(usize, i32)> {
        board.rows().map(|row| (row.place, row.gap)).collect()
    }

    #[test]
    fn places_and_gaps_compare_points_dropped() {
        let mut board = pool();
        board.set_local(0, lost(120), 1000);
        board.set_local(1, lost(80), 1000);
        board.apply(&frame("r", 1, 900, 80, 300));
        assert_eq!(standing(&board), [(3, -40), (1, 0), (1, 0), (4, -220)]);
        board.set_local(1, lost(95), 1100);
        assert_eq!(standing(&board), [(3, -40), (2, -15), (1, 15), (4, -220)]);
        assert_eq!(board.order(), [2, 1, 0, 3]);
    }

    #[test]
    fn late_frames_and_own_echoes_are_ignored() {
        let mut board = pool();
        board.apply(&frame("r", 5, 5000, 50, 60));
        board.apply(&frame("r", 4, 4000, 10, 20));
        assert_eq!(board.rows().nth(2).unwrap().score.ex_lost, 50);
        let mut echo = frame("r", 9, 9000, 1, 1);
        echo.cab_id = "here".into();
        board.apply(&echo);
        assert_eq!(board.rows().nth(2).unwrap().score.ex_lost, 50);
        // A replay is a new run and counts from the start again.
        board.apply(&frame("r2", 1, 0, 0, 0));
        assert_eq!(board.rows().nth(2).unwrap().score.ex_lost, 0);
        assert!(board.drops(2).is_empty());
    }

    #[test]
    fn a_player_with_no_score_yet_is_last_and_does_not_lead() {
        let mut board = pool();
        board.set_local(0, lost(500), 1000);
        assert_eq!(standing(&board), [(1, 0), (2, 0), (2, 0), (2, 0)]);
    }

    fn gaps(board: &Board, at_ms: u32) -> Vec<Option<i32>> {
        board.gaps_at(at_ms).collect()
    }

    #[test]
    fn a_line_ends_at_the_gap_its_player_has() {
        let mut board = pool();
        board.set_local(0, lost(10), 1000);
        board.set_local(1, lost(0), 1500);
        // The other cabinet started earlier and is ahead in the song.
        board.apply(&frame("r", 1, 4000, 0, 25));
        board.set_local(0, lost(30), 2000);
        assert_eq!(gaps(&board, 999), [Some(0); 4]);
        assert_eq!(gaps(&board, 1000), [Some(-10), Some(0), Some(0), Some(0)]);
        assert_eq!(gaps(&board, 1500), [Some(-10), Some(0), Some(0), Some(-25)]);
        let now = gaps(&board, board.now_ms());
        assert_eq!(now, [Some(-30), Some(0), Some(0), Some(-25)]);
        for (row, gap) in board.rows().zip(now) {
            assert_eq!(row.gap.min(0), gap.unwrap());
        }
    }

    #[test]
    fn a_failed_player_leaves_the_race_and_its_past() {
        let mut board = pool();
        let failed = LiveScore {
            failed: true,
            done: true,
            ..lost(6000)
        };
        board.set_local(0, lost(5), 1000);
        board.set_local(1, lost(20), 1000);
        board.set_local(0, failed, 2000);
        assert_eq!(gaps(&board, 1000)[..2], [None, Some(0)]);
        assert_eq!(board.drops(0).len(), 1, "failing is not a drop");
    }

    #[test]
    fn a_player_whose_cabinet_is_offline_does_not_lead() {
        let mut board = pool();
        board.set_local(0, lost(40), 1000);
        board.apply(&frame("r", 1, 1000, 10, 90));
        assert_eq!(board.rows().next().unwrap().place, 2);
        let mut players: Vec<Player> = vec![player("a", "here", 0)];
        players.extend(["c", "d"].map(|id| Player {
            connected: false,
            ..player(id, "there", 0)
        }));
        board.set_match(Match {
            version: 2,
            players,
            ..Match::default()
        });
        assert_eq!(standing(&board), [(1, 0), (2, 0), (2, 0)]);
        assert_eq!(gaps(&board, 1000), [Some(0), None, None]);
    }

    #[test]
    fn a_drop_names_its_judgment() {
        let mut score = lost(0);
        let mut next = |change: fn(&mut LiveScore)| {
            let before = score;
            change(&mut score);
            slip(&before, &score)
        };
        assert_eq!(next(|s| (s.ex_lost, s.judgments.fantastic) = (2, 1)), Some(Slip::White));
        assert_eq!(next(|s| (s.ex_lost, s.judgments.excellent) = (7, 1)), Some(Slip::Excellent));
        assert_eq!(next(|s| (s.ex_lost, s.judgments.miss) = (18, 1)), Some(Slip::Worse));
        assert_eq!(next(|s| s.ex_lost = 21), Some(Slip::Worse), "a dropped hold");
        assert_eq!(next(|s| s.ex_lost = 22), None, "rounding");
    }

    #[test]
    fn an_older_match_is_dropped_and_scores_survive_a_newer_one() {
        let mut board = pool();
        board.set_local(0, lost(10), 1000);
        board.set_match(Match::default());
        assert_eq!(board.rows().len(), 4);
        board.set_match(Match {
            version: 2,
            players: vec![player("a", "here", 0)],
            points: vec![("a".into(), 7)],
            ..Match::default()
        });
        let row = board.rows().next().unwrap();
        assert_eq!((row.score.ex_lost, row.points), (10, 7));
    }

    #[test]
    fn the_next_match_starts_over_at_a_low_version() {
        let mut board = pool();
        board.set_local(0, lost(10), 1000);
        board.set_match(Match {
            code: "NEXT".into(),
            players: vec![player("a", "there", 0)],
            ..Match::default()
        });
        let row = board.rows().next().unwrap();
        assert_eq!((board.rows().len(), row.score.ex_lost), (1, 0));
    }

    #[test]
    fn a_failed_player_loses_everything_left() {
        let data = deadsync_rules::judgment::ExScoreData {
            total_steps: 100,
            counts: deadsync_rules::timing::WindowCounts {
                w0: 40,
                ..Default::default()
            },
            ..Default::default()
        };
        let playing = LiveScore::new(&data, 0.4, 40, 0.5, false, false);
        assert_eq!((playing.ex, playing.ex_lost, playing.done), (4000, 0, false));
        let failed = LiveScore::new(&data, 0.4, 0, 0.0, true, false);
        assert_eq!((failed.ex, failed.ex_lost, failed.done), (4000, 6000, true));
    }
}
