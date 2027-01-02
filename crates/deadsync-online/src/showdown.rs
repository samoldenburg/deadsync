//! The Showdown worker: one websocket, reconnects, and at most ten score frames a
//! second. Commands arrive on a channel; what the server says leaves through
//! `publish`.
use crate::smo_search::percent_encode;
use crate::{network, requestline};
use deadlib_log::{debug, info, warn};
use deadlib_net::websocket::{self, Limits, Message, Socket};
use deadlib_os::host_time::now_nanos;
use deadsync_score::showdown::{
    Frame, Incoming, LiveScore, Match, Outgoing, ServerClock, Status,
};
use std::io::{self, ErrorKind};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

const MAX_MESSAGE_BYTES: usize = 1 << 20;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// Short, because a read is also what holds a new score back.
const READ_WAIT: Duration = Duration::from_millis(10);
const FRAME_EVERY: Duration = Duration::from_millis(100);
const HEARTBEAT_EVERY: Duration = Duration::from_secs(1);
/// Probes of the server's clock: a burst when it is about to matter, then a few
/// to keep up. None during a song.
const PROBE_BURST: u32 = 12;
const PROBE_BURST_EVERY: Duration = Duration::from_millis(150);
const PROBE_EVERY: Duration = Duration::from_secs(10);
const PING_EVERY: Duration = Duration::from_secs(60);
/// A match is live: come back quickly, and keep trying.
const RETRY_EVERY: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Who is at this cabinet, by side.
    Players([Option<String>; 2]),
    /// The match's chart is loaded for these sides, and waits for its start.
    Ready {
        sides: [bool; 2],
        chart_hash: String,
        lead_ms: u32,
    },
    /// It was left before it started.
    NotReady,
    SongStart {
        run: String,
        chart_hash: String,
        seconds: u32,
    },
    Score {
        song_ms: u32,
        scores: [Option<LiveScore>; 2],
    },
    SongEnd {
        quit: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    Connected(bool),
    /// Could not connect; it keeps trying.
    Refused(Status),
    Match(Match),
    Frame(Frame),
    /// Add this to the host clock to get the server's, in nanoseconds.
    ClockOffset(i64),
}

/// The song being played, kept across reconnects so a cabinet that drops out
/// mid-song comes back with its score.
struct Song {
    start: Outgoing,
    run: String,
    seq: u32,
    song_ms: u32,
    scores: [Option<LiveScore>; 2],
    sent: Option<(Instant, [Option<LiveScore>; 2])>,
}

#[derive(Default)]
struct Session {
    players: Option<[Option<String>; 2]>,
    ready: Vec<Outgoing>,
    song: Option<Song>,
    /// The last result, until the server has it.
    end: Option<(Outgoing, Outgoing)>,
}

impl Session {
    fn take(&mut self, command: Command) {
        match command {
            Command::Players(players) => self.players = Some(players),
            Command::Ready {
                sides,
                chart_hash,
                lead_ms,
            } => {
                self.ready = (0..2)
                    .filter(|&side| sides[side])
                    .map(|side| Outgoing::Ready {
                        side,
                        ready: true,
                        chart_hash: chart_hash.clone(),
                        lead_ms,
                    })
                    .collect();
            }
            Command::NotReady => self.ready.clear(),
            Command::SongStart {
                run,
                chart_hash,
                seconds,
            } => {
                self.ready.clear();
                self.end = None;
                self.song = Some(Song {
                    start: Outgoing::SongStart {
                        run: run.clone(),
                        chart_hash,
                        seconds,
                    },
                    run,
                    seq: 0,
                    song_ms: 0,
                    scores: [None; 2],
                    sent: None,
                });
            }
            Command::Score { song_ms, scores } => {
                if let Some(song) = &mut self.song {
                    song.song_ms = song_ms;
                    song.scores = scores;
                }
            }
            Command::SongEnd { quit } => {
                if let Some(song) = self.song.take() {
                    self.end = Some((
                        song.start,
                        Outgoing::SongEnd {
                            run: song.run,
                            scores: song.scores,
                            quit,
                        },
                    ));
                }
            }
        }
    }

    /// What a server that has just said hello needs to know, in order.
    fn introduction(&mut self) -> Vec<Outgoing> {
        if let Some(song) = &mut self.song {
            song.sent = None;
        }
        let players = self.players.clone().map(Outgoing::Players);
        players
            .into_iter()
            .chain(self.ready.iter().cloned())
            .chain(self.song.as_ref().map(|song| song.start.clone()))
            .collect()
    }

    /// Takes a command, and gives what to tell the server now. Without a
    /// connection that is lost, and `introduction` says it later.
    fn news(&mut self, command: Command) -> Vec<Outgoing> {
        let mut news = Vec::new();
        match &command {
            Command::Players(players) => news.push(Outgoing::Players(players.clone())),
            Command::NotReady => {
                news.append(&mut self.ready);
                for message in &mut news {
                    if let Outgoing::Ready { ready, .. } = message {
                        *ready = false;
                    }
                }
            }
            _ => {}
        }
        let (readied, started) = (
            matches!(command, Command::Ready { .. }),
            matches!(command, Command::SongStart { .. }),
        );
        self.take(command);
        if readied {
            news.extend(self.ready.iter().cloned());
        }
        if started {
            news.extend(self.song.as_ref().map(|song| song.start.clone()));
        }
        news
    }

    /// The next score frame, when one is due.
    fn frame(&mut self, now: Instant) -> Option<Outgoing> {
        let song = self.song.as_mut()?;
        if song.scores == [None; 2] {
            return None;
        }
        if let Some((at, scores)) = &song.sent {
            let wait = if *scores == song.scores {
                HEARTBEAT_EVERY
            } else {
                FRAME_EVERY
            };
            if now.duration_since(*at) < wait {
                return None;
            }
        }
        song.seq += 1;
        song.sent = Some((now, song.scores));
        Some(Outgoing::Frame {
            run: song.run.clone(),
            seq: song.seq,
            song_ms: song.song_ms,
            scores: song.scores,
        })
    }
}

/// How a cabinet reaches its stage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage {
    ticket_url: String,
    key: Option<String>,
}

impl Stage {
    /// `address` is the stage's page, as opened in a browser; without a
    /// scheme it is `https`. The page, its API and its websocket are always on
    /// the same server, so one address is enough for the hosted server and for
    /// one at the venue.
    pub fn new(address: &str, key: Option<String>) -> Result<Self, &'static str> {
        let (scheme, rest) = match address.trim().split_once("://") {
            Some((scheme @ ("https" | "http"), rest)) => (scheme, rest),
            Some(_) => return Err("the address must start with https:// or http://"),
            None => ("https", address.trim()),
        };
        let mut parts = rest.split(['/', '?', '#']);
        let host = parts.next().unwrap_or_default();
        let name = parts.next().unwrap_or_default();
        if host.is_empty() || name.is_empty() {
            return Err(
                "the address must name a stage, as in showdown.arrowcloud.dance/saltysummit",
            );
        }
        let name = percent_encode(name);
        Ok(Self {
            ticket_url: format!("{scheme}://{host}/api/v1/stages/{name}/cab-ticket"),
            key,
        })
    }

    /// Trades the key for a ticket, good for one connection. As with
    /// Requestline, a key that lasts never goes into a websocket's URL.
    fn socket_url(&self) -> Result<String, (Status, String)> {
        let unreachable = |error: String| (Status::Unreachable, error);
        let bearer = format!("Bearer {}", self.key.as_deref().unwrap_or_default());
        let response = network::get_agent()
            .post(&self.ticket_url)
            .header("Authorization", &bearer)
            .http_status_as_error(false)
            .send([])
            .map_err(|error| unreachable(error.to_string()))?;
        let status = response.status().as_u16();
        let body = network::read_text_body_or_empty(response);
        match status {
            200 => requestline::decode_ticket(&body)
                .map(|ticket| requestline::socket_url(&ticket))
                .map_err(|error| unreachable(error.to_string())),
            401 => Err((Status::BadKey, "the stage does not accept this key".into())),
            404 => Err((Status::NoStage, "there is no such stage".into())),
            _ => Err(unreachable(format!(
                "the ticket call answered {status}: {}",
                network::log_body_snippet(&body)
            ))),
        }
    }
}

/// Blocks its own thread until `cancel` is set or `commands` disconnects.
pub fn run(
    stage: &Stage,
    cab_id: &str,
    cab_name: &str,
    commands: &Receiver<Command>,
    cancel: &AtomicBool,
    publish: &mut dyn FnMut(Update),
) {
    let hello = Outgoing::Hello {
        cab_id: cab_id.to_owned(),
        cab_name: cab_name.to_owned(),
    };
    let mut session = Session::default();
    let mut warned = false;
    while !cancel.load(Ordering::Acquire) {
        let opened = stage
            .socket_url()
            .and_then(|url| connect(&url).map_err(|error| (Status::Unreachable, error)));
        match opened {
            Ok(mut socket) => {
                warned = false;
                let stop = serve(&mut socket, &hello, &mut session, commands, cancel, publish);
                publish(Update::Connected(false));
                if stop {
                    let _ = socket.close();
                    return;
                }
                info!("Showdown connection lost; reconnecting.");
            }
            Err((status, error)) => {
                if !std::mem::replace(&mut warned, true) {
                    warn!("Could not connect to Showdown: {error}");
                }
                publish(Update::Refused(status));
            }
        }
        let retry_at = Instant::now() + RETRY_EVERY;
        while let Some(left) = retry_at.checked_duration_since(Instant::now()) {
            if cancel.load(Ordering::Acquire) {
                return;
            }
            match commands.recv_timeout(left.min(Duration::from_millis(100))) {
                Ok(command) => session.take(command),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

/// `true` = stop for good, `false` = reconnect.
fn serve(
    socket: &mut Socket,
    hello: &Outgoing,
    session: &mut Session,
    commands: &Receiver<Command>,
    cancel: &AtomicBool,
    publish: &mut dyn FnMut(Update),
) -> bool {
    let send = |socket: &mut Socket, message: &Outgoing| {
        socket
            .send_text(&message.to_text())
            .map_err(|error| debug!("Could not send to Showdown: {error}"))
            .is_ok()
    };
    if !send(socket, hello) {
        return false;
    }
    // The server answers hello with its own, and takes nothing before that.
    let mut joined = false;
    let mut last_sent = Instant::now();
    let mut clock = ServerClock::default();
    let (mut probes, mut probe_at) = (0, Instant::now());
    loop {
        if cancel.load(Ordering::Acquire) {
            return true;
        }
        // One read gives everything else a turn; frames are small and few.
        let read = socket.read();
        let heard_at = now_nanos() as i64;
        match read {
            Ok(Message::Text(text)) => match Incoming::parse(text) {
                Some(Incoming::Hello { state, frames }) => {
                    info!("Showdown connected to match {}.", state.code);
                    publish(Update::Connected(true));
                    publish(Update::Match(state));
                    for frame in frames {
                        publish(Update::Frame(frame));
                    }
                    joined = true;
                    (probes, probe_at) = (PROBE_BURST, Instant::now());
                    if !session.introduction().iter().all(|m| send(socket, m)) {
                        return false;
                    }
                }
                Some(Incoming::Match(state)) => publish(Update::Match(state)),
                Some(Incoming::Frame(frame)) => publish(Update::Frame(frame)),
                Some(Incoming::Clock { t0, t1, t2 }) => {
                    clock.take(t0, t1, t2, heard_at);
                    if let Some(offset) = clock.offset() {
                        publish(Update::ClockOffset(offset));
                    }
                }
                Some(Incoming::Error { code, message }) => {
                    warn!("Showdown error {code}: {message}");
                }
                Some(Incoming::Other) => {}
                None => debug!("Ignored an unreadable Showdown message."),
            },
            Ok(Message::Close(_)) => return false,
            Ok(Message::Ping(_)) => {
                if socket.flush().is_err() {
                    return false;
                }
            }
            Ok(_) => {}
            Err(websocket::Error::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(error) => {
                debug!("Showdown websocket read failed: {error}");
                return false;
            }
        }
        loop {
            match commands.try_recv() {
                Ok(command) => {
                    if matches!(command, Command::Ready { .. }) {
                        (probes, probe_at) = (PROBE_BURST, Instant::now());
                    }
                    let news = session.news(command);
                    if joined && !news.iter().all(|message| send(socket, message)) {
                        return false;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return true,
            }
        }
        if !joined {
            if last_sent.elapsed() >= HELLO_TIMEOUT {
                return false;
            }
            continue;
        }
        // Kept until sent, so a result earned while offline still arrives. The
        // start goes first: the server may never have heard of this run.
        if let Some((start, end)) = &session.end {
            if !send(socket, start) || !send(socket, end) {
                return false;
            }
            session.end = None;
        }
        let now = Instant::now();
        if session.song.is_none() && now >= probe_at {
            let t0 = now_nanos() as i64;
            if !send(socket, &Outgoing::Clock { t0 }) {
                return false;
            }
            last_sent = now;
            probes = u32::saturating_sub(probes, 1);
            probe_at = now + if probes > 0 { PROBE_BURST_EVERY } else { PROBE_EVERY };
        }
        let due = session
            .frame(now)
            .or_else(|| (now.duration_since(last_sent) >= PING_EVERY).then_some(Outgoing::Ping));
        if let Some(message) = due {
            if !send(socket, &message) {
                return false;
            }
            last_sent = now;
        }
    }
}

fn connect(url: &str) -> Result<Socket, String> {
    let stream = open_stream(url).map_err(|error| error.to_string())?;
    let limits = Limits {
        frame: MAX_MESSAGE_BYTES,
        message: MAX_MESSAGE_BYTES,
    };
    let socket = websocket::client(url, stream, limits).map_err(|error| error.to_string())?;
    let stream = socket.get_ref().tcp();
    stream
        .set_read_timeout(Some(READ_WAIT))
        .and_then(|()| stream.set_write_timeout(Some(WRITE_TIMEOUT)))
        .and_then(|()| stream.set_nodelay(true))
        .map_err(|error| error.to_string())?;
    Ok(socket)
}

fn open_stream(url: &str) -> io::Result<TcpStream> {
    let (host, port) = crate::requestline::host_port(url)?;
    let mut error = io::Error::new(ErrorKind::NotFound, "no address");
    for address in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(stream) => {
                stream.set_read_timeout(Some(CONNECT_TIMEOUT))?;
                stream.set_write_timeout(Some(CONNECT_TIMEOUT))?;
                return Ok(stream);
            }
            Err(failed) => error = failed,
        }
    }
    Err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start() -> Command {
        Command::SongStart {
            run: "r".into(),
            chart_hash: "ab".into(),
            seconds: 90,
        }
    }

    fn score(ex_lost: u32) -> Command {
        let score = LiveScore {
            ex_lost,
            ..LiveScore::default()
        };
        Command::Score {
            song_ms: 5,
            scores: [Some(score), None],
        }
    }

    #[test]
    fn a_stage_is_found_from_its_page_address() {
        let url = |address: &str| Stage::new(address, None).map(|stage| stage.ticket_url);
        let hosted = "https://showdown.arrowcloud.dance/api/v1/stages/saltysummit/cab-ticket";
        for address in [
            "showdown.arrowcloud.dance/saltysummit",
            "https://showdown.arrowcloud.dance/saltysummit",
            " https://showdown.arrowcloud.dance/saltysummit/control ",
        ] {
            assert_eq!(url(address).as_deref(), Ok(hosted), "{address}");
        }
        assert_eq!(
            url("http://192.168.1.50:8787/saltysummit?theme=x").as_deref(),
            Ok("http://192.168.1.50:8787/api/v1/stages/saltysummit/cab-ticket")
        );
        for bad in ["", "showdown.arrowcloud.dance", "ftp://a/b", "https:///b"] {
            assert!(url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn frames_are_limited_while_changing_and_slow_while_not() {
        let mut session = Session::default();
        let t = Instant::now();
        session.take(start());
        assert_eq!(session.frame(t), None, "nothing scored yet");
        session.take(score(0));
        assert!(session.frame(t).is_some());
        session.take(score(1));
        assert_eq!(session.frame(t + FRAME_EVERY / 2), None);
        assert!(session.frame(t + FRAME_EVERY).is_some());
        assert_eq!(session.frame(t + FRAME_EVERY * 3), None, "unchanged");
        assert!(session.frame(t + FRAME_EVERY + HEARTBEAT_EVERY).is_some());
    }

    #[test]
    fn a_reconnect_introduces_the_players_before_the_song() {
        let mut session = Session::default();
        assert!(session.introduction().is_empty());
        session.take(start());
        session.take(Command::Players([Some("a".into()), None]));
        session.take(score(3));
        let t = Instant::now();
        assert!(session.frame(t).is_some());
        assert!(matches!(
            session.introduction()[..],
            [Outgoing::Players(_), Outgoing::SongStart { .. }]
        ));
        assert!(session.frame(t).is_some(), "the score goes again at once");
    }

    #[test]
    fn a_cabinet_is_ready_until_it_starts_or_backs_out() {
        let ready = || Command::Ready {
            sides: [false, true],
            chart_hash: "ab".into(),
            lead_ms: 5000,
        };
        let mut session = Session::default();
        assert!(matches!(
            session.news(ready())[..],
            [Outgoing::Ready { side: 1, ready: true, .. }]
        ));
        assert_eq!(session.introduction().len(), 1, "said again after a reconnect");
        assert!(matches!(
            session.news(Command::NotReady)[..],
            [Outgoing::Ready { side: 1, ready: false, .. }]
        ));
        assert!(session.introduction().is_empty());
        session.news(ready());
        assert!(matches!(session.news(start())[..], [Outgoing::SongStart { .. }]));
        assert!(matches!(session.introduction()[..], [Outgoing::SongStart { .. }]));
    }

    #[test]
    fn the_result_carries_the_last_score() {
        let mut session = Session::default();
        session.take(start());
        session.take(score(7));
        session.take(Command::SongEnd { quit: false });
        let Some((_, Outgoing::SongEnd { scores, quit, .. })) = session.end else {
            panic!("no result");
        };
        assert_eq!((scores[0].unwrap().ex_lost, quit), (7, false));
        assert!(session.song.is_none());
    }
}
