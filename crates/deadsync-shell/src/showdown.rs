//! App-lifetime Showdown connection and the board gameplay draws.
use deadsync_assets::gameplay_stage::GameplayCoreState;
use deadsync_audio_stream::AudioControl;
use deadsync_config::showdown::Settings;
use deadsync_gameplay::GameplayInputPlayerSide;
use deadsync_online::showdown::{self, Command, Stage, Update};
use deadsync_profile::PlayerSide;
use deadsync_score::showdown::{Board, FULL, LiveScore, Match, Phase, Status};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;
use sync::{Hold, Start};

mod sync;

struct Link {
    commands: Sender<Command>,
    updates: Receiver<Update>,
    cancel: Arc<AtomicBool>,
}

pub(crate) struct Runtime {
    /// `save/showdown.ini`.
    path: PathBuf,
    settings: Settings,
    link: Option<Link>,
    /// What to say while not connected.
    offline: Status,
    board: Board,
    state: Option<Match>,
    connected: bool,
    /// Add this to the host clock to get the server's, in nanoseconds.
    clock_offset: Option<i64>,
    /// Set while the loaded song waits for the other cabinets.
    hold: Option<Hold>,
    /// When second 0 should be heard by the host clock, until that is checked.
    second_zero: Option<i64>,
    players: [Option<String>; 2],
    /// Playing the match's chart. Any other song is not the match's business.
    playing: bool,
    /// By gameplay player: on the match's chart.
    entered: [bool; 2],
    song_ms: u32,
    scores: [Option<LiveScore>; 2],
    song_length_ms: u32,
}

fn random_id() -> String {
    format!("{:016x}", deadlib_random::random_u64())
}

fn spawn(stage: Stage, cabinet: String) -> Option<Link> {
    let (commands, inbox) = mpsc::channel();
    let (publish, updates) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    std::thread::Builder::new()
        .name("showdown".into())
        .spawn(move || {
            showdown::run(
                &stage,
                &cabinet,
                &cabinet,
                &inbox,
                &worker_cancel,
                &mut |update| {
                    let _ = publish.send(update);
                },
            );
        })
        .map_err(|error| deadlib_log::warn!("Could not start Showdown: {error}"))
        .ok()?;
    Some(Link {
        commands,
        updates,
        cancel,
    })
}

const fn profile_side(side: GameplayInputPlayerSide) -> PlayerSide {
    match side {
        GameplayInputPlayerSide::P1 => PlayerSide::P1,
        GameplayInputPlayerSide::P2 => PlayerSide::P2,
    }
}

fn live_score(game: &GameplayCoreState, player: usize, done: bool) -> LiveScore {
    let data = game.display_scored_ex_score_data(player, game.player_blue_window_ms(player));
    let runtime = &game.players()[player];
    LiveScore::new(
        &data,
        game.participant_display_itg_score_percent(player) * 100.0,
        runtime.combo,
        runtime.life,
        // Autoplay ends every song as failed, so that nothing is saved.
        runtime.fail_time.is_some()
            || (game.player_score_is_blocked(player) && !game.autoplay_used()),
        done,
    )
}

impl Runtime {
    /// Turned off, nothing here runs.
    pub(crate) fn new(path: PathBuf) -> Self {
        let settings = deadsync_config::showdown::load(&path);
        Self::start(path, settings)
    }

    fn start(path: PathBuf, settings: Settings) -> Self {
        let cabinet = settings
            .cabinet
            .clone()
            .unwrap_or_else(|| format!("cab-{}", random_id()));
        let (stage, offline) = if !settings.enabled {
            (None, Status::Off)
        } else if settings.address.is_empty() {
            (None, Status::NoAddress)
        } else {
            let key = Some(settings.key.clone()).filter(|key| !key.is_empty());
            match Stage::new(&settings.address, key) {
                Ok(stage) => (Some(stage), Status::Connecting),
                Err(error) => {
                    deadlib_log::warn!("Showdown: {error}");
                    (None, Status::BadAddress)
                }
            }
        };
        Self {
            path,
            settings,
            link: stage.and_then(|stage| spawn(stage, cabinet.clone())),
            offline,
            board: Board::new(cabinet),
            state: None,
            connected: false,
            clock_offset: None,
            hold: None,
            second_zero: None,
            players: [None, None],
            playing: false,
            entered: [false; 2],
            song_ms: 0,
            scores: [None; 2],
            song_length_ms: 0,
        }
    }

    /// From the options menu: saves, and connects again when it has to.
    pub(crate) fn configure(&mut self, settings: Settings) {
        if settings == self.settings {
            return;
        }
        if let Err(error) = deadsync_config::showdown::save(&self.path, &settings) {
            deadlib_log::warn!("Could not save {}: {error}", self.path.display());
        }
        self.shutdown();
        *self = Self::start(std::mem::take(&mut self.path), settings);
        self.sync_players();
    }

    pub(crate) const fn settings(&self) -> &Settings {
        &self.settings
    }

    pub(crate) fn status(&self) -> Status {
        match &self.state {
            Some(state) if self.connected => Status::Connected {
                code: state.code.clone(),
            },
            _ => self.offline.clone(),
        }
    }

    /// Every frame: take what the server sent. Never blocks.
    pub(crate) fn poll(&mut self) {
        let Some(link) = &self.link else {
            return;
        };
        for update in link.updates.try_iter() {
            match update {
                Update::Connected(connected) => {
                    self.connected = connected;
                    self.offline = Status::Connecting;
                    if let Some(hold) = &mut self.hold {
                        hold.offline = (!connected).then(Instant::now);
                    }
                }
                Update::Refused(status) => self.offline = status,
                Update::Match(state) => {
                    let old = self.state.as_ref();
                    if old.is_some_and(|old| old.code == state.code && old.version > state.version) {
                        continue;
                    }
                    if let Some(hold) = &mut self.hold {
                        hold.heard(&state, Instant::now());
                    }
                    self.board.set_match(state.clone());
                    self.state = Some(state);
                    if self.hold.is_some() {
                        self.board.set_waiting(self.state.as_ref());
                        self.say_ready();
                    }
                }
                Update::Frame(frame) => self.board.apply(&frame),
                Update::ClockOffset(offset) => self.clock_offset = Some(offset),
            }
        }
    }

    /// Players at this cabinet, by side, that the match's next song waits for.
    fn entrants_here(&self) -> [Option<bool>; 2] {
        let mut ready = [None; 2];
        for player in self.state.iter().flat_map(Match::entrants) {
            if let Some(side) = self.board.local_side(player) {
                ready[side] = Some(player.ready);
            }
        }
        ready
    }

    /// Tells the match this cabinet has its chart loaded, unless it knows.
    /// Picking the chart again, or a lost connection, makes it forget.
    fn say_ready(&self) {
        let (Some(link), Some(hold), Some(state)) = (&self.link, &self.hold, &self.state) else {
            return;
        };
        let here = self.entrants_here();
        let same = state.chart_hash.as_deref() == Some(hold.chart_hash.as_str());
        if same && state.phase == Phase::Ready && here.contains(&Some(false)) {
            let _ = link.commands.send(Command::Ready {
                sides: here.map(|side| side.is_some()),
                chart_hash: hold.chart_hash.clone(),
                lead_ms: (hold.lead_seconds * 1000.0) as u32,
            });
        }
    }

    /// Every gameplay frame, before the game's own: starts a waiting song when
    /// it is time.
    pub(crate) fn sync_start(&mut self, game: &mut GameplayCoreState, audio: &mut AudioControl) {
        let Some(hold) = &self.hold else {
            return;
        };
        let host_now = deadlib_platform::host_time::now_nanos() as i64;
        let start = hold.start(
            self.state.as_ref(),
            self.clock_offset,
            host_now,
            Instant::now(),
        );
        match start {
            Start::Wait => return,
            Start::At(at) => {
                audio.start_held_music(Some(at as u64));
                self.second_zero = Some(at + sync::nanos(hold.lead_seconds));
            }
            Start::Shortened { at, lead_seconds } => {
                audio.start_next_music_at(at as u64);
                game.restart_stage_music_with_lead_in(lead_seconds);
                self.second_zero = Some(at + sync::nanos(lead_seconds));
            }
            Start::Now => audio.start_held_music(None),
        }
        deadlib_log::info!("Showdown Sync Start: {start:?}, at {host_now} by this clock.");
        let Some(hold) = self.hold.take() else {
            return;
        };
        self.board.set_waiting(None);
        self.send_song_start(hold.chart_hash);
    }

    fn send_song_start(&self, chart_hash: String) {
        if let Some(link) = &self.link {
            let _ = link.commands.send(Command::SongStart {
                run: random_id(),
                chart_hash,
                seconds: self.song_length_ms.div_ceil(1000),
            });
        }
    }

    /// Tells the match who is at this cabinet, when that has changed.
    pub(crate) fn sync_players(&mut self) {
        let Some(link) = &self.link else {
            return;
        };
        let players = [PlayerSide::P1, PlayerSide::P2].map(|side| {
            deadsync_profile::runtime_session_side_joined(side)
                .then(|| deadsync_profile::runtime_display_name_for_side(side))
        });
        if players != self.players {
            self.players.clone_from(&players);
            let _ = link.commands.send(Command::Players(players));
        }
    }

    /// The board to draw while the match's song is played.
    pub(crate) fn board(&self) -> Option<&Board> {
        (self.playing && self.board.rows().len() > 0).then_some(&self.board)
    }

    /// Any start, a restart included: each is a new attempt. `true` when its
    /// music has to wait for the other cabinets, which `sync_start` ends.
    pub(crate) fn song_started<'a>(
        &mut self,
        charts: impl Iterator<Item = &'a str>,
        seconds: f32,
        lead_seconds: f32,
    ) -> bool {
        self.song_ended(true);
        self.sync_players();
        let Some(state) = self.state.as_ref() else {
            return false;
        };
        let Some(chart_hash) = state.chart_hash.clone() else {
            return false;
        };
        self.entered = [false; 2];
        for (entered, hash) in self.entered.iter_mut().zip(charts) {
            *entered = hash.trim().eq_ignore_ascii_case(&chart_hash);
        }
        if self.entered == [false; 2] || self.link.is_none() {
            return false;
        }
        self.song_length_ms = (seconds.max(0.0) * 1000.0) as u32;
        self.board.start_song(self.song_length_ms);
        self.playing = true;
        self.scores = [None; 2];

        let hold = Hold {
            chart_hash,
            lead_seconds,
            offline: (!self.connected).then(Instant::now),
            all_ready: None,
        };
        // Playing again after an equipment failure: the others are long gone.
        let host_now = deadlib_platform::host_time::now_nanos() as i64;
        let start = hold.start(Some(state), self.clock_offset, host_now, Instant::now());
        if start == Start::Now || self.entrants_here() == [None; 2] {
            self.send_song_start(hold.chart_hash);
            return false;
        }
        self.hold = Some(hold);
        self.board.set_waiting(self.state.as_ref());
        self.say_ready();
        true
    }

    /// Every gameplay frame: this cabinet's own scores, straight to the board.
    /// `clock` is a host time and the music's position then, as heard.
    pub(crate) fn observe(&mut self, game: &GameplayCoreState, clock: Option<(u64, i64)>) {
        if let (Some(second_zero), Some((host, music))) = (self.second_zero, clock)
            && music >= 1_000_000_000
        {
            self.second_zero = None;
            let heard = host as i64 - (music as f64 / f64::from(game.music_rate())) as i64;
            deadlib_log::info!(
                "Showdown Sync Start: second 0 was heard at {heard}, {:+.3} ms from the plan.",
                (heard - second_zero) as f64 / 1e6
            );
        }
        let Some(link) = &self.link else {
            return;
        };
        if !self.playing {
            return;
        }
        let song_ms = (game.current_music_time_seconds().max(0.0) * 1000.0) as u32;
        let mut scores = [None; 2];
        for player in (0..game.num_players()).filter(|&player| self.entered[player]) {
            let side = deadsync_profile::player_side_index(profile_side(
                game.runtime_player_side(player),
            ));
            // Only a practice cabinet's autoplay counts. Elsewhere the score
            // stays where it was.
            let score = if game.autoplay_used() && !self.settings.practice {
                self.scores[side].unwrap_or_default()
            } else {
                live_score(game, player, false)
            };
            scores[side] = Some(score);
            self.board.set_local(side, score, song_ms);
        }
        self.song_ms = song_ms;
        self.scores = scores;
        let _ = link.commands.send(Command::Score { song_ms, scores });
    }

    pub(crate) fn song_ended(&mut self, quit: bool) {
        self.second_zero = None;
        if !std::mem::take(&mut self.playing) {
            return;
        }
        let Some(link) = &self.link else {
            return;
        };
        if self.hold.take().is_some() {
            self.board.set_waiting(None);
            let _ = link.commands.send(Command::NotReady);
            return;
        }
        if !quit {
            // The whole chart was played, so what is not earned is lost.
            for score in self.scores.iter_mut().flatten() {
                score.done = true;
                score.ex_lost = FULL - score.ex;
            }
            let _ = link.commands.send(Command::Score {
                song_ms: self.song_ms,
                scores: self.scores,
            });
        }
        let _ = link.commands.send(Command::SongEnd { quit });
    }

    /// App exit: tells the worker to close without waiting for it.
    pub(crate) fn shutdown(&mut self) {
        if let Some(link) = self.link.take() {
            link.cancel.store(true, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_from_the_menu_are_saved_and_used_at_once() {
        let folder = std::env::temp_dir().join(format!("showdown-runtime-{}", std::process::id()));
        let path = folder.join("showdown.ini");
        let mut runtime = Runtime::new(path.clone());
        assert_eq!(runtime.status(), Status::Off);
        let set = |runtime: &mut Runtime, enabled, address: &str| {
            let settings = Settings {
                enabled,
                address: address.into(),
                ..runtime.settings().clone()
            };
            runtime.configure(settings.clone());
            assert_eq!(deadsync_config::showdown::load(&path), settings);
            runtime.status()
        };
        assert_eq!(set(&mut runtime, true, ""), Status::NoAddress);
        assert_eq!(set(&mut runtime, true, "no-stage"), Status::BadAddress);
        assert!(runtime.link.is_none());
        // Nothing listens there.
        assert_eq!(set(&mut runtime, true, "http://127.0.0.1:9/a"), Status::Connecting);
        let worker = runtime.link.as_ref().unwrap().cancel.clone();
        assert_eq!(set(&mut runtime, false, "http://127.0.0.1:9/a"), Status::Off);
        assert!(worker.load(Ordering::Acquire) && runtime.link.is_none());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
