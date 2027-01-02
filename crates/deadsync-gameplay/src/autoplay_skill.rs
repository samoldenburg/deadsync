//! Realistic autoplay: steps land early and late the way a strong player's do,
//! and are scored for real. Nothing is saved, as with any autoplay.
use crate::*;
use deadsync_core::input::MAX_PLAYERS;
use deadsync_rules::timing::TimingProfileNs;
use std::hash::{BuildHasher, Hasher, RandomState};

/// A good run and a rough patch are both this many beats long.
const PATCH_ROWS: usize = 16 * 48;
/// How often a step is an excellent, by any player.
const EXCELLENTS: f32 = 0.002;

/// One step of a mistake, or of getting back into the song after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slip {
    Miss,
    Great,
    Excellent,
    White,
}

use Slip::{Excellent, Great, Miss, White};

/// Each costs about 1% in a chart of 350 steps.
const MISTAKES: [&[Slip]; 4] = [
    // Read it wrong: a step is gone, and the next ones are a scramble.
    &[Miss, Great, Excellent, Great, White, Excellent, White],
    &[Great, Miss, Excellent, Great, Excellent, White, White],
    // Lost the timing, and found it again bit by bit.
    &[
        Excellent, Great, Great, Great, Excellent, Excellent, White, White,
    ],
    // Tangled feet.
    &[
        Great, Excellent, Miss, Great, White, Great, Excellent, White,
    ],
];
const LONGEST_MISTAKE: usize = 8;
const MAX_SLIPS: usize = 2 * LONGEST_MISTAKE;

/// How well each player plays this song. New for every song, so that no
/// cabinet and no side always wins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoplaySkill {
    seeds: [u64; MAX_PLAYERS],
    /// How often a step is a white fantastic.
    whites: [f32; MAX_PLAYERS],
    /// The rows each player gets wrong.
    pub(crate) slips: [[Option<(usize, Slip)>; MAX_SLIPS]; MAX_PLAYERS],
}

impl AutoplaySkill {
    #[must_use]
    pub fn random() -> Self {
        // Two cabinets must differ, so the song can't be the seed.
        Self::from_seed(RandomState::new().build_hasher().finish())
    }

    #[must_use]
    pub fn from_seed(seed: u64) -> Self {
        let seeds: [u64; MAX_PLAYERS] =
            std::array::from_fn(|player| hash(seed ^ hash(player as u64)));
        Self {
            seeds,
            whites: seeds.map(|seed| 0.03 + 0.09 * unit(hash(seed))),
            slips: [[None; MAX_SLIPS]; MAX_PLAYERS],
        }
    }

    /// Half the time, `player` makes one or two real mistakes. `rows` are the
    /// rows with steps still to come, in order.
    pub fn plan_mistakes(&mut self, player: usize, rows: &[usize]) {
        let Some(&seed) = self.seeds.get(player) else {
            return;
        };
        let roll = |salt: u64| hash(seed ^ hash(salt | 1 << 40));
        let count = match roll(0) % 4 {
            0 => 1,
            1 => 2,
            _ => 0,
        };
        // Not in the first steps or the last, and two never run together.
        let (first, last) = (rows.len() / 10, rows.len() * 9 / 10);
        let part = (last - first) / count.max(1);
        if part < 2 * LONGEST_MISTAKE {
            return;
        }
        let mut slips = self.slips[player].iter_mut();
        for mistake in 0..count {
            let from = first + part * mistake;
            let salt = 10 * (mistake as u64 + 1);
            // Mistakes come where it's hard: the busiest of a few places.
            let start = (1..=3)
                .map(|place| from + (roll(salt + place) % (part - LONGEST_MISTAKE) as u64) as usize)
                .min_by_key(|&at| rows[at + LONGEST_MISTAKE - 1] - rows[at])
                .unwrap_or(from);
            let kind = MISTAKES[(roll(salt) % MISTAKES.len() as u64) as usize];
            for ((&row, &slip), place) in rows[start..].iter().zip(kind).zip(&mut slips) {
                *place = Some((row, slip));
            }
        }
    }

    /// How late (or early, below 0) `player` steps on a row, or nothing for a
    /// step they miss. Every arrow of a jump lands at the same moment.
    #[must_use]
    pub fn offset_music_ns(
        &self,
        player: usize,
        row: usize,
        profile: &TimingProfileNs,
    ) -> Option<SongTimeNs> {
        let &seed = self.seeds.get(player)?;
        let roll = |salt: u64, at: usize| unit(hash(seed ^ hash(at as u64 ^ (salt << 56))));
        // From 0.3 to 1.7 times the usual whites.
        let form = 0.3 + 1.4 * roll(1, row / PATCH_ROWS);
        let kind = roll(2, row);
        let size = roll(3, row);
        let white = profile.windows_ns[0] as f32;
        let blue = profile
            .fa_plus_window_ns
            .map_or(white * 0.65, |ns| ns as f32);
        let [_, excellent, great, ..] = profile.windows_ns.map(|ns| ns as f32);
        let slip = self.slips[player]
            .iter()
            .flatten()
            .find(|&&(at, _)| at == row)
            .map(|&(_, slip)| slip);
        // Inside the edges, where rounding can't move it to the next window.
        let offset = if slip == Some(Miss) {
            return None;
        } else if slip == Some(Great) {
            excellent + (great - excellent) * (0.05 + 0.5 * size)
        } else if slip == Some(Excellent) {
            white + (excellent - white) * (0.05 + 0.9 * size)
        } else if slip.is_none() && kind < EXCELLENTS {
            white * (1.1 + 0.3 * size)
        } else if slip.is_some() || kind < EXCELLENTS + self.whites[player] * form {
            blue + (white - blue) * (0.05 + 0.9 * size)
        } else {
            // Mostly near the middle.
            blue * 0.95 * size * roll(4, row)
        };
        // In trouble, a player stays behind the music or ahead of it.
        let early = roll(5, if slip.is_some() { usize::MAX >> 8 } else { row }) < 0.5;
        Some((if early { -offset } else { offset }) as SongTimeNs)
    }
}

fn unit(value: u64) -> f32 {
    (value >> 40) as f32 / (1u64 << 24) as f32
}

/// `SplitMix64`'s mixing step.
const fn hash(value: u64) -> u64 {
    let z = value.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> TimingProfileNs {
        TimingProfileNs {
            windows_ns: [
                23_000_000,
                44_500_000,
                103_500_000,
                136_500_000,
                181_500_000,
            ],
            fa_plus_window_ns: Some(15_000_000),
            ..TimingProfileNs::from_profile_scaled(&TimingProfile::default_itg_with_fa_plus(), 1.0)
        }
    }

    #[test]
    fn half_the_players_make_one_or_two_mistakes() {
        let rows: Vec<usize> = (0..340).map(|step| step * 12).collect();
        let profile = profile();
        let mut with = [0; 3];
        for seed in 0..1000 {
            let mut skill = AutoplaySkill::from_seed(seed);
            skill.plan_mistakes(0, &rows);
            let slips: Vec<_> = skill.slips[0].iter().flatten().collect();
            let mistakes = match slips.len() {
                0 => 0,
                1..=LONGEST_MISTAKE => 1,
                _ => 2,
            };
            with[mistakes] += 1;
            assert!(slips.is_sorted_by(|a, b| a.0 < b.0));
            for (row, slip) in slips {
                let late = skill
                    .offset_music_ns(0, *row, &profile)
                    .map(SongTimeNs::abs);
                let window = match slip {
                    Miss => {
                        assert!(late.is_none());
                        continue;
                    }
                    Great => 44_500_001..103_500_000,
                    Excellent => 23_000_001..44_500_000,
                    White => 15_000_001..23_000_000,
                };
                assert!(window.contains(&late.expect("a step")), "{slip:?} {late:?}");
            }
        }
        assert!((430..570).contains(&with[0]), "{with:?}");
        assert!(with[1] > 180 && with[2] > 180, "{with:?}");

        let mut short = AutoplaySkill::from_seed(1);
        for length in 0..40 {
            short.plan_mistakes(0, &rows[..length]);
        }
    }

    #[test]
    fn every_player_is_strong_and_none_the_same() {
        let profile = profile();
        let mut seen = Vec::new();
        for seed in 0..50 {
            let skill = AutoplaySkill::from_seed(seed);
            for player in 0..2 {
                let (mut whites, mut excellents) = (0, 0);
                for row in (0..2000).map(|step| step * 12) {
                    let ns = skill.offset_music_ns(player, row, &profile).unwrap().abs();
                    assert!(ns < 44_500_000);
                    excellents += u32::from(ns > 23_000_000);
                    whites += u32::from((15_000_001..=23_000_000).contains(&ns));
                }
                assert!((30..340).contains(&whites), "{whites} whites in 2000");
                assert!(excellents < 16, "{excellents} excellents in 2000");
                seen.push(whites);
            }
        }
        seen.sort_unstable();
        assert!(seen[90] > seen[10] + 60, "{seen:?}");
    }
}
