//! App-lifetime Showdown connection and the board gameplay draws.
use deadsync_assets::gameplay_stage::GameplayCoreState;
use deadsync_config::dirs::AppDirs;
use deadsync_gameplay::GameplayInputPlayerSide;
use deadsync_online::showdown::{self, Command, Stage, Update};
use deadsync_profile::PlayerSide;
use deadsync_score::showdown::{Board, FULL, LiveScore};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

mod practice;

struct Link {
    commands: Sender<Command>,
    updates: Receiver<Update>,
    cancel: Arc<AtomicBool>,
}

pub(crate) struct Runtime {
    link: Option<Link>,
    board: Board,
    /// The chart hash the match picked last, while it is to be played.
    chart_hash: Option<String>,
    players: [Option<String>; 2],
    /// Playing the match's chart. Any other song is not the match's business.
    playing: bool,
    /// By gameplay player: on the match's chart.
    entered: [bool; 2],
    song_ms: u32,
    scores: [Option<LiveScore>; 2],
    song_length_ms: u32,
    practice: bool,
    practice_seed: u64,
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
        runtime.fail_time.is_some() || game.player_score_is_blocked(player),
        done,
    )
}

impl Runtime {
    /// Without `save/showdown.ini` nothing here runs.
    pub(crate) fn new(dirs: &AppDirs) -> Self {
        let stage = deadsync_config::showdown::load(&dirs.showdown_path());
        let cabinet = stage
            .as_ref()
            .and_then(|stage| stage.cabinet.clone())
            .unwrap_or_else(|| format!("cab-{}", random_id()));
        let practice = stage.as_ref().is_some_and(|stage| stage.practice);
        let stage = stage.and_then(|stage| {
            Stage::new(&stage.address, stage.key)
                .map_err(|error| deadlib_log::warn!("showdown.ini: {error}"))
                .ok()
        });
        Self {
            link: stage.and_then(|stage| spawn(stage, cabinet.clone())),
            board: Board::new(cabinet),
            chart_hash: None,
            players: [None, None],
            playing: false,
            entered: [false; 2],
            song_ms: 0,
            scores: [None; 2],
            song_length_ms: 0,
            practice,
            practice_seed: 0,
        }
    }

    /// Every frame: take what the server sent. Never blocks.
    pub(crate) fn poll(&mut self) {
        let Some(link) = &self.link else {
            return;
        };
        for update in link.updates.try_iter() {
            match update {
                Update::Connected(_) => {}
                Update::Match(state) => {
                    self.chart_hash.clone_from(&state.chart_hash);
                    self.board.set_match(state);
                }
                Update::Frame(frame) => self.board.apply(&frame),
            }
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

    /// Any start, a restart included: each is a new attempt.
    pub(crate) fn song_started<'a>(
        &mut self,
        charts: impl Iterator<Item = &'a str>,
        seconds: f32,
    ) {
        self.song_ended(true);
        self.sync_players();
        let Some(chart_hash) = self.chart_hash.clone() else {
            return;
        };
        self.entered = [false; 2];
        for (entered, hash) in self.entered.iter_mut().zip(charts) {
            *entered = hash.trim().eq_ignore_ascii_case(&chart_hash);
        }
        if self.entered == [false; 2] {
            return;
        }
        let Some(link) = &self.link else {
            return;
        };
        let _ = link.commands.send(Command::SongStart {
            run: random_id(),
            chart_hash,
            seconds: seconds.max(0.0).ceil() as u32,
        });
        self.song_length_ms = (seconds.max(0.0) * 1000.0) as u32;
        self.practice_seed = deadlib_random::random_u64();
        self.board.start_song(self.song_length_ms);
        self.playing = true;
        self.scores = [None; 2];
    }

    /// Every gameplay frame: this cabinet's own scores, straight to the board.
    pub(crate) fn observe(&mut self, game: &GameplayCoreState) {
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
            let score = if self.practice && game.autoplay_used() {
                practice::score(
                    game.display_scored_ex_score_data(player, game.player_blue_window_ms(player)),
                    song_ms as f32 / self.song_length_ms.max(1) as f32,
                    self.practice_seed ^ side as u64,
                )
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
        if !std::mem::take(&mut self.playing) {
            return;
        }
        let Some(link) = &self.link else {
            return;
        };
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
