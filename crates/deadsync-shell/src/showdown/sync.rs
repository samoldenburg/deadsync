//! Sync Start: a loaded song waits here until every cabinet has it, and all of
//! them start it at the same moment.
//!
//! Its music is decoded and held. The server names the moment second 0 of the
//! song is heard; this turns it into this computer's clock, and the audio
//! engine opens on the exact sample.
use deadsync_score::showdown::{Match, Phase};
use std::time::{Duration, Instant};

const NANOS: f64 = 1e9;
/// Without a connection for this long, the song starts alone.
const OFFLINE_WAIT: Duration = Duration::from_secs(15);
/// Everyone is ready and no start has come for this long: the server is one that
/// does not name it.
const START_WAIT: Duration = Duration::from_secs(5);
/// What the audio device needs between hearing of a start and playing it.
const DEVICE_NANOS: i64 = 300_000_000;
/// The least scroll worth starting in time with the others. Later than this,
/// it is fairer to give the player a normal start.
const LEAST_LEAD_NANOS: i64 = 1_500_000_000;

pub(super) fn nanos(seconds: f32) -> i64 {
    (f64::from(seconds) * NANOS).round() as i64
}

/// The song this cabinet has loaded and is not playing yet.
pub(super) struct Hold {
    pub(super) chart_hash: String,
    pub(super) lead_seconds: f32,
    /// Since when there has been no connection.
    pub(super) offline: Option<Instant>,
    /// Since when everyone has the song loaded.
    pub(super) all_ready: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Start {
    Wait,
    /// The first sample is heard at this host time.
    At(i64),
    /// The news came late: scroll for less, so second 0 is still in time.
    Shortened { at: i64, lead_seconds: f32 },
    /// Not together with the others: they are gone, or cannot be heard.
    Now,
}

impl Hold {
    pub(super) fn heard(&mut self, state: &Match, now: Instant) {
        let ready = state.entrants().all(|player| player.ready);
        self.all_ready = if ready { self.all_ready.or(Some(now)) } else { None };
    }

    pub(super) fn start(
        &self,
        state: Option<&Match>,
        clock_offset: Option<i64>,
        host_now: i64,
        now: Instant,
    ) -> Start {
        let over = |since: Option<Instant>, wait| since.is_some_and(|at| now.duration_since(at) >= wait);
        if over(self.offline, OFFLINE_WAIT) {
            return Start::Now;
        }
        let Some(state) = state else {
            return Start::Wait;
        };
        if state.chart_hash.as_deref() != Some(self.chart_hash.as_str()) {
            return Start::Now;
        }
        match (state.start_at, clock_offset) {
            (Some(start_at), Some(offset)) => self.at(start_at - offset, host_now),
            // A cabinet that does not wait has begun.
            (None, _) if state.phase == Phase::Playing => Start::Now,
            (None, _) if over(self.all_ready, START_WAIT) => Start::Now,
            _ => Start::Wait,
        }
    }

    fn at(&self, second_zero: i64, host_now: i64) -> Start {
        let lead = nanos(self.lead_seconds);
        let soonest = host_now + DEVICE_NANOS;
        if second_zero - lead >= soonest {
            Start::At(second_zero - lead)
        } else if second_zero - soonest >= LEAST_LEAD_NANOS.min(lead) {
            Start::Shortened {
                at: soonest,
                lead_seconds: ((second_zero - soonest) as f64 / NANOS) as f32,
            }
        } else {
            Start::Now
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i64 = 1_000_000_000;

    fn hold() -> Hold {
        Hold { chart_hash: "ab".into(), lead_seconds: 6.0, offline: None, all_ready: None }
    }

    fn state(phase: Phase, start_at: Option<i64>) -> Match {
        Match { chart_hash: Some("ab".into()), phase, start_at, ..Match::default() }
    }

    #[test]
    fn every_cabinet_reaches_second_zero_together() {
        // The server's clock is 100 s ahead of this one. Second 0 is at 50 s here.
        let state = state(Phase::Ready, Some(150 * S));
        let start = |host_now| hold().start(Some(&state), Some(100 * S), host_now, Instant::now());
        assert_eq!(start(40 * S), Start::At(44 * S));
        let Start::Shortened { at, lead_seconds } = start(46 * S) else {
            panic!("there are 4 s left");
        };
        // To the microsecond: the lead-in is an f32.
        assert!((at + nanos(lead_seconds) - 50 * S).abs() < 1000);
        assert_eq!(start(49 * S), Start::Now, "too late to be fair");
        assert_eq!(start(80 * S), Start::Now, "a restart, long after");
    }

    #[test]
    fn it_waits_only_while_there_is_someone_to_wait_for() {
        let now = Instant::now();
        let start = |hold: &Hold, state: &Match| hold.start(Some(state), Some(0), S, now);
        assert_eq!(start(&hold(), &state(Phase::Ready, None)), Start::Wait);
        assert_eq!(start(&hold(), &state(Phase::Playing, None)), Start::Now);
        let other = Match { chart_hash: Some("cd".into()), ..state(Phase::Ready, None) };
        assert_eq!(start(&hold(), &other), Start::Now);
        // The start is known, but not yet what time it is.
        let known = state(Phase::Ready, Some(50 * S));
        assert_eq!(hold().start(Some(&known), None, S, now), Start::Wait);

        let mut ready = hold();
        ready.heard(&state(Phase::Ready, None), now);
        assert_eq!(start(&ready, &state(Phase::Ready, None)), Start::Wait);
        let old_server = ready.start(Some(&state(Phase::Ready, None)), Some(0), S, now + START_WAIT);
        assert_eq!(old_server, Start::Now);

        let mut offline = hold();
        offline.offline = Some(now);
        assert_eq!(start(&offline, &state(Phase::Ready, None)), Start::Wait);
        let later = now + OFFLINE_WAIT;
        assert_eq!(offline.start(None, None, S, later), Start::Now);
    }
}
