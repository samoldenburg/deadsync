//! Sync Start: the server's clock, read from here.
//!
//! Every cabinet asks the server for its time and keeps how far its own clock
//! is from it. An answer is off by at most half the time the round trip took,
//! so the quickest round trips say the most. A delay that is the same for
//! every cabinet at a venue cancels out: they only have to agree.
use std::collections::VecDeque;

const KEPT: usize = 24;
/// What two computers' clocks may drift apart, in nanoseconds a nanosecond.
/// It makes an old answer worth less than a new one.
const DRIFT: f64 = 50e-6;

#[derive(Clone, Copy, Debug)]
struct Sample {
    at: i64,
    round_trip: i64,
    offset: i64,
}

/// All times in nanoseconds.
#[derive(Clone, Debug, Default)]
pub struct ServerClock {
    samples: VecDeque<Sample>,
}

impl ServerClock {
    /// One answer: asked at `t0` and heard at `t3` by this computer's clock,
    /// received at `t1` and answered at `t2` by the server's.
    pub fn take(&mut self, t0: i64, t1: i64, t2: i64, t3: i64) {
        let round_trip = (t3 - t0) - (t2 - t1);
        if t3 < t0 || t2 < t1 {
            return;
        }
        if self.samples.len() == KEPT {
            self.samples.pop_front();
        }
        self.samples.push_back(Sample {
            at: t3,
            round_trip: round_trip.max(0),
            offset: (t1 - t0).midpoint(t2 - t3),
        });
    }

    /// What to add to this computer's clock to get the server's.
    #[must_use]
    pub fn offset(&self) -> Option<i64> {
        let newest = self.samples.back()?.at;
        let error = |sample: &Sample| {
            let age = (newest - sample.at) as f64;
            age.mul_add(DRIFT, sample.round_trip as f64 * 0.5)
        };
        self.samples
            .iter()
            .min_by(|a, b| error(a).total_cmp(&error(b)))
            .map(|sample| sample.offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = 1_000_000;

    #[test]
    fn the_quickest_round_trip_wins() {
        let mut clock = ServerClock::default();
        assert_eq!(clock.offset(), None);
        // The server is 1000 ms ahead. The first answer was held up on its way
        // back, the second went both ways in 5 ms.
        clock.take(0, 1005 * MS, 1006 * MS, 51 * MS);
        clock.take(100 * MS, 1105 * MS, 1125 * MS, 130 * MS);
        clock.take(200 * MS, 1260 * MS, 1260 * MS, 265 * MS);
        assert_eq!(clock.offset(), Some(1000 * MS));
    }

    #[test]
    fn an_old_answer_gives_way_as_the_clocks_drift() {
        let mut clock = ServerClock::default();
        clock.take(0, 10 * MS, 10 * MS, 2 * MS);
        let later = 600_000 * MS;
        clock.take(later, later + 42 * MS, later + 42 * MS, later + 4 * MS);
        assert_eq!(clock.offset(), Some(40 * MS));
    }
}
