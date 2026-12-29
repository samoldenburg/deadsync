//! The difficulty selector. Four designs on trial; clicking the difficulty
//! already chosen moves on to the next. Each is a row of places, one per
//! chart, that open and close on springs.

use super::{CHART_TYPE, FOLDS, FOLD_Y, STAGE_X, State, difficulty_color, steps_available};
use crate::design::{self as ds, Align, Label, Rect, graph};
use deadlib_present::actors::Actor;
use deadsync_chart::{ChartData, SongData};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    /// Each chart's own density, all to one scale.
    #[default]
    Peaks,
    /// Solid tiles, the same mark that leads each song in the list.
    Tiles,
    /// Type alone: the chosen level set large, the rest small beside it.
    Numerals,
    /// The charts at their places on a line of levels.
    Scale,
}

impl Look {
    pub const ALL: [Self; 4] = [Self::Peaks, Self::Tiles, Self::Numerals, Self::Scale];

    pub fn next(self) -> Self {
        Self::ALL[(self as usize + 1) % Self::ALL.len()]
    }
}

/// The most room the selector takes; who made the chart goes beside it.
const ROOM: f32 = 344.0;
const TILE: f32 = 32.0;

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    (b - a).mul_add(t, a)
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// A chart's density as heights in `columns` equal slices of its length.
fn outline_of(chart: &ChartData, last: f32, columns: usize) -> Vec<f32> {
    let (first, span) = (chart.first_second, (last - chart.first_second).max(1.0));
    let mut out = vec![0.0_f32; columns];
    for (time, nps) in chart.measure_seconds_vec.iter().zip(&chart.measure_nps_vec) {
        let at = ((time - first) / span * columns as f32).clamp(0.0, columns as f32 - 1.0) as usize;
        out[at] = out[at].max(*nps as f32);
    }
    // Slices between long measures take their neighbours' height.
    for i in 1..columns - 1 {
        if out[i] == 0.0 {
            out[i] = out[i - 1].min(out[i + 1]);
        }
    }
    out
}

impl State {
    /// The selector's places as (steps slot, box, openness 0-1).
    pub(super) fn difficulty_blocks(&self) -> Vec<(usize, Rect, f32)> {
        let Some((song, _, _)) = self.chart() else {
            return Vec::new();
        };
        let slots = steps_available(song);
        let open = |slot: usize| self.fold[slot.min(FOLDS - 1)];
        let others = slots.len().saturating_sub(1).max(1) as f32;
        let (closed, opened, gap) = match self.look_steps {
            Look::Tiles => ([TILE, TILE], [112.0, TILE + 4.0], 5.0),
            Look::Numerals => ([27.0, 40.0], [116.0, 40.0], 2.0),
            Look::Peaks => ([((ROOM - 104.0) / others - 5.0).min(56.0), 44.0], [104.0, 44.0], 5.0),
            Look::Scale => return self.scale_places(song, &slots),
        };
        let mut x = STAGE_X;
        slots
            .into_iter()
            .map(|slot| {
                let k = open(slot);
                let (w, h) = (lerp(closed[0], opened[0], k), lerp(closed[1], opened[1], k));
                let place = Rect::new(x, FOLD_Y - h * 0.5, w, h);
                x += w + gap;
                (slot, place, k)
            })
            .collect()
    }

    /// Places on a line of levels; charts of nearly the same level are kept
    /// from covering each other.
    fn scale_places(&self, song: &SongData, slots: &[usize]) -> Vec<(usize, Rect, f32)> {
        const APART: f32 = 31.0;
        let meter = |slot: usize| song.chart_for_steps_index(CHART_TYPE, slot).map_or(1, |c| c.meter) as f32;
        let top = slots.iter().map(|s| meter(*s)).fold(12.0, f32::max);
        let (from, to) = (STAGE_X + 16.0, STAGE_X + ROOM - 40.0);
        let mut at: Vec<f32> = slots.iter().map(|s| lerp(from, to, (meter(*s) - 1.0).max(0.0) / (top - 1.0))).collect();
        for i in 1..at.len() {
            at[i] = at[i].max(at[i - 1] + APART);
        }
        for i in (0..at.len()).rev() {
            let limit = at.get(i + 1).map_or(to, |next| next - APART);
            at[i] = at[i].min(limit);
        }
        slots
            .iter()
            .zip(at)
            .map(|(slot, x)| {
                let k = self.fold[(*slot).min(FOLDS - 1)];
                let d = lerp(23.0, 34.0, k);
                (*slot, Rect::new(x - d * 0.5, FOLD_Y - 5.0 - d * 0.5, d, d), k)
            })
            .collect()
    }

    /// Draw the selector `dy` below its place; returns its right end.
    pub(super) fn push_steps(&self, actors: &mut Vec<Actor>, song: &SongData, dy: f32, a: f32) -> f32 {
        let places: Vec<(usize, &ChartData, Rect, f32)> = self
            .difficulty_blocks()
            .into_iter()
            .filter_map(|(slot, r, open)| {
                Some((slot, song.chart_for_steps_index(CHART_TYPE, slot)?, Rect::new(r.x, r.y + dy, r.w, r.h), open))
            })
            .collect();
        let (Some(first), Some(last)) = (places.first(), places.last()) else {
            return STAGE_X;
        };
        let bounds = Rect::new(first.2.x, FOLD_Y - 22.0 + dy, last.2.x + last.2.w - first.2.x, 44.0);
        if self.ring[0] > 0.01 {
            let ring = Rect::new(bounds.x - 5.0, bounds.y - 1.0, bounds.w + 10.0, bounds.h + 2.0);
            let k = self.ring[0] * a;
            ds::glow_rounded(actors, ring, 10.0, ds::TEXT, 6.0, 0.18 * k, 3);
            ds::outline(actors, ring, 10.0, 1.5, ds::with_alpha(ds::TEXT, 0.85 * k), 9);
        }
        match self.look_steps {
            Look::Tiles => Self::push_tiles(actors, &places, a),
            Look::Numerals => Self::push_numerals(actors, &places, a),
            Look::Peaks => Self::push_peaks(actors, &places, song.precise_last_second(), a),
            Look::Scale => Self::push_scale(actors, &places, dy, a),
        }
        bounds.x + bounds.w
    }

    fn push_tiles(actors: &mut Vec<Actor>, places: &[(usize, &ChartData, Rect, f32)], a: f32) {
        for (slot, chart, r, open) in places {
            let (own, lit) = (difficulty_color(*slot), smooth(*open));
            let ink = ds::ink_on(own);
            let fill = ds::mix(ds::mix(ds::BG, own, 0.22), own, lit);
            ds::panel(actors, *r, ds::RADIUS_SMALL, ds::with_alpha(fill, a * lerp(0.86, 1.0, lit)), 5);
            ds::rim(actors, *r, ds::RADIUS_SMALL, ds::hairline(), ds::with_alpha(ds::mix(own, ds::TEXT, 0.4), a), 0.55, 0.12, 6);
            let cy = r.y + r.h * 0.5;
            let mx = r.x + lerp(TILE * 0.5, 21.0, lit);
            Label::new(&chart.meter.to_string(), lerp(16.0, 21.0, lit), ds::mix(own, ink, lit)).bold().alpha(a).align(Align::Center)
                .draw(actors, mx, cy, 10);
            let name = lit.powi(3);
            if name > 0.02 {
                Label::new(&ds::difficulty_name(&chart.difficulty), 13.0, ink).bold().alpha(name * a).fit(r.w - 46.0)
                    .draw(actors, r.x + 41.0, cy, 10);
            }
        }
    }

    fn push_numerals(actors: &mut Vec<Actor>, places: &[(usize, &ChartData, Rect, f32)], a: f32) {
        for (slot, chart, r, open) in places {
            let (own, lit) = (difficulty_color(*slot), smooth(*open));
            let cy = r.y + r.h * 0.5;
            let text = chart.meter.to_string();
            let size = lerp(18.0, 42.0, lit);
            let half = text.len() as f32 * size * 0.3;
            let mx = lerp(r.x + r.w * 0.5, r.x + half, lit);
            Label::new(&text, size, own).bold().alpha(a * lerp(0.62, 1.0, lit)).align(Align::Center).draw(actors, mx, cy, 10);
            let name = lit.powi(3);
            if name > 0.02 {
                let x = half.mul_add(2.0, r.x) + 8.0;
                Label::new(&ds::difficulty_name(&chart.difficulty), 15.0, ds::TEXT).bold().alpha(name * a).fit(r.x + r.w - x)
                    .draw(actors, x, cy, 10);
            }
        }
    }

    fn push_peaks(actors: &mut Vec<Actor>, places: &[(usize, &ChartData, Rect, f32)], last: f32, a: f32) {
        // One scale for all, so a harder chart is seen to be denser.
        let top = places.iter().map(|p| p.1.max_nps as f32).fold(1.0, f32::max);
        let mut graphs = graph::Sketch::with_capacity(places.len() * 700);
        for (slot, chart, r, open) in places {
            let (own, lit) = (difficulty_color(*slot), smooth(*open));
            let edge = ds::mix(own, ds::TEXT, lit * 0.35);
            ds::panel(actors, *r, ds::RADIUS_SMALL, ds::with_alpha(ds::mix(ds::BG, own, lit * 0.16), 0.72 * a), 4);
            ds::outline(actors, *r, ds::RADIUS_SMALL, lerp(1.0, 1.5, lit), ds::with_alpha(edge, a * lerp(0.28, 1.0, lit)), 8);
            let (x0, w, base) = (r.x + 4.0, r.w - 8.0, r.y + r.h - 4.0);
            let heights = outline_of(chart, last, 26);
            let points: Vec<[f32; 2]> = heights
                .iter()
                .enumerate()
                .map(|(i, nps)| [x0 + w * i as f32 / 25.0, base - (nps / top).min(1.0) * 20.0 - 0.5])
                .collect();
            graphs.area(&points, base, base - 20.0, ds::with_alpha(own, a * lerp(0.6, 1.0, lit)), ds::with_alpha(own, a * lerp(0.22, 0.45, lit)), true);
            let cy = r.y + 10.5;
            Label::new(&chart.meter.to_string(), lerp(13.0, 16.0, lit), ds::mix(own, ds::TEXT, lit)).bold().alpha(a)
                .draw(actors, r.x + 7.0, cy, 10);
            let name = lit.powi(3);
            if name > 0.02 {
                Label::new(&ds::difficulty_name(&chart.difficulty), 11.0, own).bold().alpha(name * a).align(Align::Right).fit(r.w - 38.0)
                    .draw(actors, r.x + r.w - 7.0, cy, 10);
            }
        }
        graphs.draw(actors, 6);
    }

    fn push_scale(actors: &mut Vec<Actor>, places: &[(usize, &ChartData, Rect, f32)], dy: f32, a: f32) {
        let (y, from, to) = (FOLD_Y - 5.0 + dy, STAGE_X, STAGE_X + ROOM - 24.0);
        // The line is lit as far as the choice, wherever it is on its way.
        let total: f32 = places.iter().map(|p| p.3).sum::<f32>().max(1e-3);
        let mut reach = 0.0;
        let mut color = [0.0; 3];
        for (slot, _, r, open) in places {
            let k = open / total;
            reach += (r.x + r.w * 0.5) * k;
            for (c, own) in color.iter_mut().zip(difficulty_color(*slot)) {
                *c += own * k;
            }
        }
        ds::panel(actors, Rect::new(from, y - 1.5, to - from, 3.0), 1.5, ds::with_alpha(ds::TEXT, 0.2 * a), 4);
        ds::panel(actors, Rect::new(from, y - 1.5, reach - from, 3.0), 1.5, ds::with_alpha(color, a), 5);
        for (slot, chart, r, open) in places {
            let (own, lit) = (difficulty_color(*slot), smooth(*open));
            let z = if lit > 0.5 { 8 } else { 6 };
            let fill = ds::mix(ds::mix(ds::BG, own, 0.18), own, lit);
            ds::panel(actors, *r, r.w * 0.5, ds::with_alpha(fill, a), z);
            ds::outline(actors, *r, r.w * 0.5, 1.25, ds::with_alpha(own, a), z + 1);
            let (cx, cy) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
            Label::new(&chart.meter.to_string(), lerp(12.0, 18.0, lit), ds::mix(own, ds::ink_on(own), lit)).bold().alpha(a)
                .align(Align::Center).draw(actors, cx, cy, 10);
            let name = lit.powi(3);
            if name > 0.02 {
                Label::new(&ds::difficulty_name(&chart.difficulty), 11.0, own).bold().alpha(name * a).align(Align::Center)
                    .draw(actors, cx.max(STAGE_X + 24.0), y + 24.0, 10);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicking_through_the_looks_visits_each_once() {
        let mut look = Look::default();
        for expected in Look::ALL {
            assert_eq!(look, expected);
            look = look.next();
        }
        assert_eq!(look, Look::default());
    }
}
