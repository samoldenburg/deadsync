//! `Practice=1` in `save/showdown.ini`: a song on autoplay gets a pretend
//! score, to try Showdown without playing. Autoplay itself scores nothing.
use deadsync_rules::judgment::ExScoreData;
use deadsync_score::showdown::LiveScore;

/// What a strong player would have at `progress` (0 to 1) of the song. The same
/// `seed` always judges a step the same way, so a score only ever grows.
pub(super) fn score(mut data: ExScoreData, progress: f32, seed: u64) -> LiveScore {
    let progress = progress.clamp(0.0, 1.0);
    let so_far = |total: u32| (total as f32 * progress) as u32;
    let steps = so_far(data.total_steps);
    let (mut whites, mut excellents) = (0, 0);
    for step in 0..u64::from(steps) {
        match hash(seed ^ step) % 1000 {
            0..2 => excellents += 1,
            2..82 => whites += 1,
            _ => {}
        }
    }
    data.counts = Default::default();
    data.counts.w0 = steps - whites - excellents;
    data.counts.w1 = whites;
    data.counts.w2 = excellents;
    data.counts_10ms = data.counts;
    (data.holds_held, data.rolls_held) = (so_far(data.holds_total), so_far(data.rolls_total));
    (data.holds_resolved, data.rolls_resolved) = (data.holds_held, data.rolls_held);
    data.mines_hit = 0;

    let held = data.holds_held + data.rolls_held;
    let points = 5 * (steps + held) - excellents;
    let possible = 5 * (data.total_steps + data.holds_total + data.rolls_total).max(1);
    let itg = f64::from(points) / f64::from(possible) * 100.0;
    LiveScore::new(&data, itg, steps, 1.0, false, progress >= 1.0)
}

/// SplitMix64's mixing step.
const fn hash(value: u64) -> u64 {
    let z = value.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pretend_score_grows_to_a_strong_finish() {
        let data = ExScoreData {
            total_steps: 600,
            holds_total: 30,
            ..ExScoreData::default()
        };
        let mut last = score(data, 0.0, 7);
        assert_eq!((last.ex, last.ex_lost), (0, 0));
        for part in 1..=100 {
            let now = score(data, part as f32 / 100.0, 7);
            assert!(now.ex >= last.ex && now.ex_lost >= last.ex_lost);
            last = now;
        }
        assert!(last.done && !last.failed);
        assert!((9_700..10_000).contains(&last.ex), "{}", last.ex);
        assert_eq!(last.ex + last.ex_lost, 10_000);
    }
}
