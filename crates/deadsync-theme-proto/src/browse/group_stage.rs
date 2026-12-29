//! The stage for a pack or series: what is in it, drawn from the local
//! library, and how much it is played, from arrowcloud.dance's pack list.

use super::{CHART_TYPE, Row, STAGE_W, STAGE_X, State};
use crate::brand;
use crate::design::{self as ds, Align, Label, Rect, graph};
use crate::icons;
use deadlib_present::actors::Actor;
use deadsync_online::arrowcloud_packs::{self as ac, Phase};

/// The highest meter with its own bar; harder charts join the last one.
const MAX_METER: usize = 20;
/// Difficulty slots with a colour of their own; edits and beyond share the last.
const SLOTS: usize = 6;
/// ArrowCloud's blue, as on the leaderboard.
const AC_BLUE: ds::Rgb = [0.0, 0.36, 0.93];
/// ArrowCloud's difficulty slot colours (its DifficultyChip / chart),
/// beginner to edit.
const AC_SLOTS: [ds::Rgb; SLOTS] = [
    [0x25 as f32 / 255.0, 0x63 as f32 / 255.0, 0xEB as f32 / 255.0],
    [0x16 as f32 / 255.0, 0xA3 as f32 / 255.0, 0x4A as f32 / 255.0],
    [0xCA as f32 / 255.0, 0x8A as f32 / 255.0, 0x04 as f32 / 255.0],
    [0xEA as f32 / 255.0, 0x58 as f32 / 255.0, 0x0C as f32 / 255.0],
    [0xDC as f32 / 255.0, 0x26 as f32 / 255.0, 0x26 as f32 / 255.0],
    [0x7C as f32 / 255.0, 0x3A as f32 / 255.0, 0xED as f32 / 255.0],
];
const SLOT_NAMES: [&str; SLOTS] = ["Beginner", "Easy", "Medium", "Hard", "Expert", "Edit"];
/// ArrowCloud's trend colours: rising, falling.
const TREND_UP: ds::Rgb = [0x4A as f32 / 255.0, 0xDE as f32 / 255.0, 0x80 as f32 / 255.0];
const TREND_DOWN: ds::Rgb = [0xF8 as f32 / 255.0, 0x71 as f32 / 255.0, 0x71 as f32 / 255.0];

/// Which way a pack is going, by ArrowCloud's rule: players a week over the
/// last four weeks against the four before; a change of a quarter either way
/// counts, and only once a side has five players a week.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Direction {
    Rising,
    Falling,
    Steady,
}

fn summarize(players: &[u32]) -> (Direction, f32, Option<f32>) {
    let average = |v: &[u32]| if v.is_empty() { 0.0 } else { v.iter().sum::<u32>() as f32 / v.len() as f32 };
    let n = players.len();
    let recent = average(&players[n.saturating_sub(4)..]);
    let prior = average(&players[n.saturating_sub(8)..n.saturating_sub(4)]);
    let change = (prior > 0.0).then(|| (recent - prior) / prior);
    let direction = if recent.max(prior) < 5.0 {
        Direction::Steady
    } else {
        match change {
            None => Direction::Rising,
            Some(c) if c >= 0.25 => Direction::Rising,
            Some(c) if c <= -0.25 => Direction::Falling,
            _ => Direction::Steady,
        }
    };
    (direction, recent, change)
}

/// Each two weeks averaged, grouped from the newest back, as ArrowCloud's
/// line is drawn.
fn smooth_weeks(values: &[u32]) -> Vec<f32> {
    let mut out = Vec::new();
    let mut end = values.len();
    while end > 0 {
        let group = &values[end.saturating_sub(2)..end];
        out.insert(0, group.iter().sum::<u32>() as f32 / group.len() as f32);
        end = end.saturating_sub(2);
    }
    out
}

/// What a pack or series holds, counted from the library.
struct Contents {
    songs: usize,
    charts: usize,
    /// Charts at each meter (index 0 is meter 1), by difficulty slot.
    meters: [[u32; SLOTS]; MAX_METER],
    bpm: Option<(f64, f64)>,
    seconds: f32,
    year: Option<i32>,
}

/// How much a pack or series is played, from arrowcloud.
enum Standing {
    Loading,
    Unavailable,
    Missing,
    Found {
        /// Best rank among the packs found, and how many packs are ranked.
        rank: u32,
        of: u32,
        /// Packs found, of those asked about.
        found: usize,
        asked: usize,
        /// Weekly players, oldest first, summed over the packs.
        players: Vec<u32>,
        /// The most players any pack had in a week: every trend's scale.
        scale: u32,
    },
}

impl State {
    fn group_packs(&self, row: Row) -> Vec<usize> {
        match row {
            Row::Series(s) => self.series[s].packs.clone(),
            Row::Pack(p) => vec![p],
            Row::Song { .. } => Vec::new(),
        }
    }

    fn contents(&self, packs: &[usize]) -> Contents {
        let mut c = Contents { songs: 0, charts: 0, meters: [[0; SLOTS]; MAX_METER], bpm: None, seconds: 0.0, year: None };
        for &p in packs {
            let pack = &self.packs[p];
            if pack.year > 0 {
                c.year = Some(c.year.map_or(pack.year, |y| y.max(pack.year)));
            }
            for &s in &self.playable[p] {
                let song = &pack.songs[s];
                c.songs += 1;
                c.seconds += song.music_length_seconds.max(0.0);
                if song.max_bpm > 0.0 {
                    let (lo, hi) = c.bpm.unwrap_or((f64::MAX, 0.0));
                    c.bpm = Some((lo.min(song.min_bpm.max(1.0)), hi.max(song.max_bpm)));
                }
                for slot in 0..song.steps_len(CHART_TYPE) {
                    let Some(chart) = song.chart_for_steps_index(CHART_TYPE, slot) else {
                        continue;
                    };
                    c.charts += 1;
                    let meter = (chart.meter as usize).clamp(1, MAX_METER) - 1;
                    c.meters[meter][slot.min(SLOTS - 1)] += 1;
                }
            }
        }
        c
    }

    fn standing(&self, packs: &[usize]) -> Standing {
        ac::ensure();
        let snapshot = ac::snapshot();
        match snapshot.phase {
            Phase::Idle | Phase::Loading => return Standing::Loading,
            Phase::Error => return Standing::Unavailable,
            Phase::Ready => {}
        }
        let mut found = 0;
        let mut rank = u32::MAX;
        let mut players: Vec<u32> = Vec::new();
        for &p in packs {
            let pack = &self.packs[p];
            let Some(stats) = snapshot.find(&pack.name).or_else(|| snapshot.find(&pack.group_name)) else {
                continue;
            };
            found += 1;
            rank = rank.min(stats.rank);
            if players.len() < stats.players.len() {
                players.resize(stats.players.len(), 0);
            }
            for (s, a) in players.iter_mut().zip(&stats.players) {
                *s += a;
            }
        }
        if found == 0 {
            return Standing::Missing;
        }
        let scale = snapshot.max_week_players.max(players.iter().copied().max().unwrap_or(0));
        Standing::Found { rank, of: snapshot.ranked, found, asked: packs.len(), players, scale }
    }

    /// The stage for a pack or series.
    pub(super) fn push_group(&self, actors: &mut Vec<Actor>, frost: &ds::Frost, row: Row) {
        let part = |index: usize| self.m.parts[index].pos.clamp(0.0, 1.0) * self.intro;
        let lift = |index: usize| (1.0 - self.m.parts[index].pos) * 22.0;
        let (kind, name) = match row {
            Row::Series(s) => ("SERIES", self.series[s].name.as_str()),
            Row::Pack(p) => ("PACK", self.packs[p].name.as_str()),
            Row::Song { .. } => return,
        };
        let packs = self.group_packs(row);
        let contents = self.contents(&packs);

        // Header: art, what it is, its name and the headline counts.
        let a = part(0);
        let banner = Rect::new(STAGE_X, 18.0 + lift(0), 204.0, 80.0);
        self.push_banner(actors, frost, banner, a);
        let tx = banner.x + banner.w + 16.0;
        let tw = STAGE_X + STAGE_W - tx;
        Label::new(kind, ds::LABEL, self.accent).bold().alpha(a).draw(actors, tx, 30.0 + lift(0), 10);
        Label::new(name, 26.0, ds::TEXT).bold().alpha(a).fit(tw).draw(actors, tx, 54.0 + lift(0), 10);
        let mut facts = vec![format!("{} songs", contents.songs), format!("{} charts", contents.charts)];
        if matches!(row, Row::Series(_)) {
            facts.insert(0, format!("{} packs", packs.len()));
        }
        if let Some(year) = contents.year {
            facts.push(year.to_string());
        }
        let mut fx = tx;
        for fact in &facts {
            let w = fact.chars().count() as f32 * 7.4 + 22.0;
            if fx + w > STAGE_X + STAGE_W {
                break;
            }
            ds::chip(actors, fx, 86.0 + lift(0), w, fact, ds::with_alpha([0.0; 3], 0.45 * a), ds::TEXT, 6);
            fx += w + 6.0;
        }

        let popularity = Rect::new(STAGE_X, 112.0 + lift(1), STAGE_W, 126.0);
        self.push_popularity(actors, frost, popularity, &self.standing(&packs), part(1));
        let spread = Rect::new(STAGE_X, 112.0 + 126.0 + ds::GAP + lift(2), STAGE_W, 452.0 - (112.0 + 126.0 + ds::GAP));
        self.push_spread(actors, frost, spread, &contents, part(2));
    }

    /// ArrowCloud's popularity, the way its packs list shows it: this week's
    /// players, which way the pack is going, its rank, and twelve weeks of
    /// players as one smooth line on the scale every pack shares.
    fn push_popularity(&self, actors: &mut Vec<Actor>, frost: &ds::Frost, area: Rect, standing: &Standing, a: f32) {
        ds::glass_card(actors, frost, area, a, 2);
        ds::rounded_fade(actors, area, ds::RADIUS, ds::with_alpha(AC_BLUE, 0.14 * a), [0.0, 1.0, area.w * 0.6, 0.0], 3);
        let (left, top) = (area.x + ds::PAD, area.y + 18.0);
        let h = 11.0;
        brand::arrowcloud_mark(actors, left + h * brand::ASPECT * 0.5, top, h, ds::TEXT, a, 6);
        Label::new("Popularity", ds::LABEL, ds::TEXT).bold().alpha(a).draw(actors, left + h * brand::ASPECT + 6.0, top, 10);

        let (rank, of, found, asked, players, scale) = match standing {
            Standing::Found { rank, of, found, asked, players, scale, .. } => (*rank, *of, *found, *asked, players, *scale),
            other => {
                let (icon, text) = match other {
                    Standing::Loading => (icons::LOADER, ""),
                    Standing::Unavailable => (icons::CLOUD_OFF, "Unavailable"),
                    _ => (icons::CLOUD_OFF, "Not on ArrowCloud"),
                };
                let cy = area.y + area.h * 0.55;
                icons::icon(actors, icon, area.x + area.w * 0.5, cy - 9.0, 16.0, ds::TEXT_DIM, a * 0.8, 11);
                Label::new(text, ds::LABEL, ds::TEXT_DIM).alpha(a).align(Align::Center).draw(actors, area.x + area.w * 0.5, cy + 12.0, 10);
                return;
            }
        };
        let (direction, recent, change) = summarize(players);
        let color = match direction {
            Direction::Rising => TREND_UP,
            Direction::Falling => TREND_DOWN,
            Direction::Steady => ds::TEXT,
        };

        // Rank, top right.
        let of_text = if asked > 1 { format!("best of {found} · {of} ranked") } else { format!("of {of}") };
        Label::new(&of_text, ds::LABEL, ds::TEXT_DIM).alpha(a).align(Align::Right).draw(actors, area.x + area.w - ds::PAD, top, 10);
        let of_w = of_text.chars().count() as f32 * 6.2;
        Label::new(&format!("#{rank}"), ds::HEADING, ds::TEXT).bold().alpha(a).align(Align::Right)
            .draw(actors, area.x + area.w - ds::PAD - of_w - 6.0, top, 10);

        // Last week's players, big; under it which way the pack is going.
        let rise = self.m.parts[1].pos.clamp(0.0, 1.0);
        let now = players.last().copied().unwrap_or(0);
        let fy = area.y + 60.0;
        Label::new(&format!("{:.0}", now as f32 * rise), 34.0, ds::TEXT).bold().alpha(a).draw(actors, left, fy, 10);
        Label::new("players last week", ds::LABEL, ds::TEXT_DIM).alpha(a).draw(actors, left, fy + 26.0, 10);
        let (icon, word) = match direction {
            Direction::Rising => (Some(icons::UP), "Rising"),
            Direction::Falling => (Some(icons::DOWN), "Falling"),
            Direction::Steady => (None, "Steady"),
        };
        let mut wx = left;
        if let Some(icon) = icon {
            icons::icon(actors, icon, wx + 5.0, fy + 44.0, 10.0, color, a, 11);
            wx += 13.0;
        }
        let trend = match (direction, change) {
            (Direction::Steady, _) => format!("{word} · {recent:.0} a week"),
            (_, Some(c)) => format!("{word} {:+.0}% · {recent:.0} a week", c * 100.0),
            (_, None) => format!("{word} · new"),
        };
        Label::new(&trend, ds::LABEL, if direction == Direction::Steady { ds::TEXT_DIM } else { color }).bold().alpha(a)
            .draw(actors, wx, fy + 44.0, 10);

        // The line: two weeks to a point, smooth, faint twelve weeks ago and
        // full now; every pack on one scale, so a high line is a big pack.
        let plot = Rect::new(area.x + 186.0, area.y + 38.0, area.w - 186.0 - ds::PAD, area.h - 50.0);
        let weeks = smooth_weeks(players);
        if weeks.len() >= 2 {
            let max = scale.max(1) as f32;
            let last = (weeks.len() - 1) as f32;
            let points: Vec<[f32; 2]> = weeks
                .iter()
                .enumerate()
                .map(|(i, v)| [plot.x + i as f32 / last * plot.w, plot.y + plot.h - (v.min(max) / max) * plot.h * rise])
                .collect();
            let curve = graph::monotone(&points, 14);
            let mut sketch = graph::Sketch::with_capacity(curve.len() * 18 + 160);
            for f in [0.0, 0.5, 1.0] {
                sketch.hline(plot.x, plot.x + plot.w, plot.y + plot.h * f, 0.0, ds::with_alpha(ds::TEXT, 0.1 * a));
            }
            let full: f32 = if direction == Direction::Steady { 0.7 } else { 1.0 };
            let ink: Vec<ds::Ink> = curve
                .iter()
                .map(|p| {
                    let u = ((p[0] - plot.x) / plot.w).clamp(0.0, 1.0);
                    ds::Ink { pos: *p, color: ds::with_alpha(color, (full - 0.15).mul_add(u, 0.15) * a) }
                })
                .collect();
            sketch.line(&ink, 2.0, graph::Cap::Round);
            sketch.draw(actors, 6);
        }
    }

    /// The pack's charts by meter, stacked by difficulty in ArrowCloud's
    /// colours, beside the headline figures.
    fn push_spread(&self, actors: &mut Vec<Actor>, frost: &ds::Frost, area: Rect, c: &Contents, a: f32) {
        ds::glass_card(actors, frost, area, a, 2);
        let rise = self.m.parts[2].pos.clamp(0.0, 1.0);
        let (left, top) = (area.x + ds::PAD, area.y + 18.0);
        icons::icon(actors, icons::CHART, left + 6.0, top, 12.0, self.accent, a, 11);
        Label::new("Difficulty Distribution", ds::LABEL, ds::TEXT).bold().alpha(a).draw(actors, left + 17.0, top, 10);

        // Figures down the left.
        let hours = (c.seconds / 3600.0).floor();
        let minutes = ((c.seconds - hours * 3600.0) / 60.0).round();
        let length = if hours > 0.0 { format!("{hours:.0}h {minutes:.0}m") } else { format!("{minutes:.0}m") };
        let bpm = c.bpm.map_or_else(|| "-".to_owned(), |(lo, hi)| {
            if (hi - lo).abs() < 1.0 { format!("{hi:.0}") } else { format!("{lo:.0}-{hi:.0}") }
        });
        let meters: Vec<usize> = (0..MAX_METER).filter(|m| c.meters[*m].iter().any(|n| *n > 0)).collect();
        let range = match (meters.first(), meters.last()) {
            (Some(lo), Some(hi)) if lo != hi => format!("{}-{}", lo + 1, hi + 1),
            (Some(lo), _) => (lo + 1).to_string(),
            _ => "-".to_owned(),
        };
        for (n, (label, value)) in [("Songs", c.songs.to_string()), ("Charts", c.charts.to_string()), ("Ratings", range), ("BPM", bpm), ("Length", length)]
            .into_iter()
            .enumerate()
        {
            let y = top + 32.0 + n as f32 * 24.0;
            Label::new(label, 10.5, ds::TEXT_DIM).alpha(a).draw(actors, left, y, 10);
            Label::new(&value, 13.0, ds::TEXT).bold().alpha(a).align(Align::Right).fit(70.0).draw(actors, left + 112.0, y, 10);
        }

        // The chart: gridlines and counts up the side, ratings along the foot.
        let (Some(&lo), Some(&hi)) = (meters.first(), meters.last()) else {
            return;
        };
        let axis_w = 20.0;
        let plot = Rect::new(left + 134.0 + axis_w, top + 20.0, area.x + area.w - ds::PAD - (left + 134.0 + axis_w), area.h - 68.0);
        let count = hi - lo + 1;
        let tallest = (lo..=hi).map(|m| c.meters[m].iter().sum::<u32>()).max().unwrap_or(1).max(1);
        // A round ceiling, as a chart axis would choose.
        let scale = graph::Scale::fit(tallest as f32, 4, true);
        let frame = graph::Plot::new(plot, (0.0, count as f32), (0.0, scale.top));
        let mut sketch = graph::Sketch::with_capacity(count * 160 + 400);
        frame.grid(&mut sketch, &scale, ds::with_alpha(ds::TEXT, 0.12 * a), ds::with_alpha(ds::TEXT, 0.2 * a));
        frame.y_labels(actors, &scale, 9.5, ds::TEXT_FAINT, a, 5.0, 10);
        let pitch = plot.w / count as f32;
        let bar_w = (pitch * 0.78).min(20.0);
        for (n, m) in (lo..=hi).enumerate() {
            let cx = frame.px(n as f32 + 0.5);
            // Bars rise one after another as the card arrives.
            let grow = ((rise * 1.6 - n as f32 / count as f32 * 0.6).clamp(0.0, 1.0)).powf(0.8);
            let mut total = 0;
            for (slot, &k) in c.meters[m].iter().enumerate() {
                if k == 0 {
                    continue;
                }
                let (y0, y1) = (frame.py((total + k) as f32 * grow), frame.py(total as f32 * grow));
                sketch.bar(Rect::new(cx - bar_w * 0.5, y0, bar_w, y1 - y0), 2.0, ds::with_alpha(AC_SLOTS[slot], a));
                total += k;
            }
            // Every rating while they fit; else every other, and always the last.
            let shown = count <= 14 || n == count - 1 || (n % 2 == 0 && count - 1 - n >= 2);
            if shown {
                let label = if m + 1 == MAX_METER { format!("{MAX_METER}+") } else { (m + 1).to_string() };
                Label::new(&label, 9.5, ds::TEXT_FAINT).alpha(a).align(Align::Center).draw(actors, cx, plot.y + plot.h + 9.0, 10);
            }
        }
        // The slots present, as ArrowCloud's legend: a dot and a name each,
        // centred under the chart.
        let present: Vec<usize> = (0..SLOTS).filter(|slot| c.meters.iter().any(|m| m[*slot] > 0)).collect();
        let widths: Vec<f32> = present.iter().map(|s| SLOT_NAMES[*s].len() as f32 * 5.4 + 16.0).collect();
        let mut lx = plot.x + (plot.w - widths.iter().sum::<f32>()) * 0.5;
        let ly = plot.y + plot.h + 25.0;
        for (&slot, w) in present.iter().zip(&widths) {
            sketch.dot(lx + 3.0, ly, 3.0, ds::with_alpha(AC_SLOTS[slot], a));
            Label::new(SLOT_NAMES[slot], 9.5, ds::TEXT_DIM).alpha(a).draw(actors, lx + 9.0, ly, 10);
            lx += w;
        }
        sketch.draw(actors, 6);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direction_follows_arrowcloud() {
        assert_eq!(summarize(&[10, 10, 10, 10, 20, 20, 20, 20]).0, Direction::Rising);
        assert_eq!(summarize(&[20, 20, 20, 20, 10, 10, 10, 10]).0, Direction::Falling);
        assert_eq!(summarize(&[2, 2, 2, 2, 4, 4, 4, 4]).0, Direction::Steady, "small packs stay steady");
        assert_eq!(summarize(&[0, 0, 0, 0, 6, 6, 6, 6]).0, Direction::Rising, "new and big enough");
        assert_eq!(smooth_weeks(&[1, 3, 5, 7, 9]), vec![1.0, 4.0, 8.0]);
    }
}
