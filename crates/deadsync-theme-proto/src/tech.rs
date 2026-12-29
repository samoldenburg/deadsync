//! Where a chart's techniques are: how many of each kind fall in every
//! measure. Found by libparity, the engine behind ArrowCloud's chart pages,
//! so the game names and counts them as the site does.

use deadsync_chart::GameplayChartData;
use deadsync_core::note::NoteType;
use libparity::{NoteType as Kind, NotedataEntry, TECH_INFO};

/// Past this many notes the analysis takes too long to wait for.
const MOST_NOTES: usize = 20_000;
const BEATS: f64 = 4.0;

pub struct Lane {
    /// The community's short name: `XO`, `BR`, ...
    pub code: &'static str,
    pub total: u32,
    /// (measure, rows in it with this technique), in order.
    pub cells: Vec<(usize, u32)>,
}

impl Lane {
    pub fn in_measure(&self, measure: usize) -> u32 {
        self.cells.binary_search_by_key(&measure, |c| c.0).map_or(0, |i| self.cells[i].1)
    }
}

#[derive(Default)]
pub struct Profile {
    /// Most frequent first; only techniques the chart has.
    pub lanes: Vec<Lane>,
    /// When each measure starts, in song seconds, and when the last one ends.
    pub starts: Vec<f32>,
}

impl Profile {
    /// Analyse a singles chart. Slow (milliseconds to a second): call it on
    /// a worker. Empty for a chart it cannot read.
    pub fn of(chart: &GameplayChartData) -> Self {
        let timing = &chart.timing;
        if chart.parsed_notes.len() > MOST_NOTES {
            return Self::default();
        }
        let mut notes: Vec<NotedataEntry> = chart
            .parsed_notes
            .iter()
            .filter(|note| note.column < 4)
            .filter_map(|note| {
                let beat = timing.get_beat_for_row(note.row_index)?;
                let tail = note.tail_row_index.and_then(|row| timing.get_beat_for_row(row)).unwrap_or(beat);
                let note_type = match note.note_type {
                    NoteType::Tap => Kind::Tap,
                    NoteType::Hold => Kind::Hold,
                    NoteType::Roll => Kind::Roll,
                    NoteType::Mine => Kind::Mine,
                    NoteType::Lift => Kind::Lift,
                    NoteType::Fake => Kind::Fake,
                };
                Some(NotedataEntry {
                    beat: f64::from(beat),
                    col: note.column,
                    second: f64::from(timing.get_time_for_beat(beat)),
                    warped: false,
                    fake: note_type == Kind::Fake || !timing.is_judgable_at_beat(beat),
                    parity: None,
                    note_type,
                    hold: f64::from(tail - beat),
                })
            })
            .collect();
        notes.sort_by(|a, b| a.beat.total_cmp(&b.beat).then(a.col.cmp(&b.col)));
        let Some(found) = libparity::analyze("dance-single", &notes) else {
            return Self::default();
        };
        let rows = found.rows.iter().map(|r| (r.beat, r.techs)).chain(found.mine_rows.iter().map(|r| (r.beat, r.techs)));
        let mut hits: Vec<Vec<usize>> = vec![Vec::new(); TECH_INFO.len()];
        for (beat, techs) in rows {
            for tech in techs.values() {
                hits[usize::from(tech)].push((beat / BEATS).max(0.0) as usize);
            }
        }
        let last = notes.last().map_or(0, |note| (note.beat / BEATS).max(0.0) as usize);
        let mut lanes: Vec<Lane> = hits
            .into_iter()
            .enumerate()
            .filter(|(_, at)| !at.is_empty())
            .map(|(tech, mut at)| {
                at.sort_unstable();
                let cells = at.chunk_by(|a, b| a == b).map(|run| (run[0], run.len() as u32)).collect();
                Lane { code: TECH_INFO[tech].code, total: found.tech_counts[tech], cells }
            })
            .collect();
        lanes.sort_by_key(|lane| std::cmp::Reverse(lane.total));
        let starts = (0..=last + 1).map(|m| timing.get_time_for_beat(m as f32 * BEATS as f32)).collect();
        Self { lanes, starts }
    }

    /// The measure playing at `time`.
    pub fn measure_at(&self, time: f32) -> Option<usize> {
        let next = self.starts.partition_point(|start| *start <= time);
        (next > 0 && next < self.starts.len()).then(|| next - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sixteenths at 150 BPM on `columns`, analysed as [`Profile::of`] does.
    fn techs(columns: &[usize]) -> Vec<&'static str> {
        let notes: Vec<NotedataEntry> = columns
            .iter()
            .enumerate()
            .map(|(i, &col)| NotedataEntry {
                beat: i as f64 * 0.25, col, second: i as f64 * 0.1, warped: false, fake: false, parity: None, note_type: Kind::Tap, hold: 0.0,
            })
            .collect();
        let found = libparity::analyze("dance-single", &notes).expect("singles are supported");
        (0..TECH_INFO.len()).filter(|t| found.tech_counts[*t] > 0).map(|t| TECH_INFO[t].code).collect()
    }

    #[test]
    fn known_patterns_get_their_community_names() {
        // Left, down, up, right.
        assert!(techs(&[0, 1, 3, 2, 0, 1, 3, 2]).iter().all(|code| !["BR", "FS", "JA", "JU"].contains(code)));
        assert!(techs(&[0, 1, 3, 1, 0, 2, 3, 1, 0]).contains(&"XO"));
        assert!(techs(&[0, 1, 1, 3, 2, 2, 0]).contains(&"FS"));
    }

    #[test]
    fn measures_are_found_by_time() {
        let lane = Lane { code: "XO", total: 5, cells: vec![(1, 2), (4, 3)] };
        assert_eq!((lane.in_measure(1), lane.in_measure(2), lane.in_measure(4)), (2, 0, 3));
        let profile = Profile { lanes: vec![lane], starts: vec![0.0, 2.0, 4.0] };
        assert_eq!(profile.measure_at(-0.1), None);
        assert_eq!(profile.measure_at(0.0), Some(0));
        assert_eq!(profile.measure_at(2.5), Some(1));
        assert_eq!(profile.measure_at(4.0), None);
    }
}
