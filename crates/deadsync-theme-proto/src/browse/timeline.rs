//! Technique along the song: a lane for each kind, under the density graph
//! and on its time axis, so a glance shows what each busy part is made of.
//! Pointing at a measure reads that measure out instead of the totals.

use super::{State, clock, tone_ink};
use crate::design::{self as ds, Align, Label, Rect, graph};
use crate::tech::Profile;
use deadlib_present::actors::Actor;

/// Lanes shown, the chart's most frequent first, and the room each has.
const LANES: usize = 6;
const LANE_H: f32 = 9.0;
/// From the density graph's baseline to the first lane.
const DROP: f32 = 7.0;
/// Height of everything under the density graph's baseline, to the axis.
pub(super) const HEIGHT: f32 = DROP + LANES as f32 * LANE_H + 1.0;
/// Rows of one technique in a measure that light its cell fully.
const FULL: f32 = 5.0;

/// The lanes' marks for a chart, ready to draw at the density graph's corner.
pub(super) fn mesh(profile: &Profile, first: f32, last: f32, plot: [f32; 2], color: ds::Rgb) -> ds::Mesh {
    let [w, h] = plot;
    let span = (last - first).max(1.0);
    let px = ds::hairline();
    let x = |time: f32| ((time - first) / span).clamp(0.0, 1.0) * w;
    let mut sketch = graph::Sketch::with_capacity(4096);
    for (n, lane) in profile.lanes.iter().take(LANES).enumerate() {
        let y = h + DROP + n as f32 * LANE_H;
        sketch.bar(Rect::new(0.0, y + 1.5, w, LANE_H - 3.0), 1.0, ds::with_alpha(ds::TEXT, 0.06));
        for &(measure, count) in &lane.cells {
            let (Some(start), Some(end)) = (profile.starts.get(measure), profile.starts.get(measure + 1)) else {
                continue;
            };
            let (x0, x1) = (x(*start), x(*end));
            let k = (count as f32 / FULL).min(1.0).sqrt();
            let c = ds::mix(color, tone_ink(color), k * 0.35);
            sketch.bar(Rect::new(x0, y + 1.0, (x1 - x0 - px).max(px * 2.0), LANE_H - 2.0), 0.0, ds::with_alpha(c, k.mul_add(0.75, 0.25)));
        }
    }
    sketch.mesh()
}

impl State {
    /// The measure under the pointer, if it is over the graph or its lanes.
    pub(super) fn pointed_measure(&self, plot: Rect, first: f32, span: f32) -> Option<usize> {
        let (x, y) = self.cursor?;
        let inside = x >= plot.x && x < plot.x + plot.w && y >= plot.y && y < plot.y + plot.h + HEIGHT;
        let time = ((x - plot.x) / plot.w).mul_add(span, first);
        self.notes().filter(|_| inside)?.tech().measure_at(time)
    }

    /// The lanes under the density graph `plot`, with their names at the
    /// left and counts at the right. `at` is the measure pointed at.
    pub(super) fn push_timeline(&self, actors: &mut Vec<Actor>, plot: Rect, at: Option<usize>, first: f32, span: f32, a: f32) {
        let Some(profile) = self.notes().map(|notes| notes.tech()) else {
            return;
        };
        let a = a * self.m.tech.pos.clamp(0.0, 1.0);
        if let Some(mesh) = &self.info.tech {
            graph::draw(actors, mesh, plot.x, plot.y, a, 6);
        }
        for (n, lane) in profile.lanes.iter().take(LANES).enumerate() {
            let y = plot.y + plot.h + DROP + (n as f32 + 0.5) * LANE_H;
            let count = at.map_or(lane.total, |measure| lane.in_measure(measure));
            let ka = if count == 0 { a * 0.35 } else { a };
            Label::new(lane.code, 9.0, ds::TEXT_DIM).bold().alpha(ka).align(Align::Right).draw(actors, plot.x - 6.0, y, 10);
            Label::new(&count.to_string(), 9.0, ds::TEXT).bold().alpha(ka).align(Align::Right)
                .draw(actors, plot.x + plot.w + 24.0, y, 10);
        }
        if let Some((start, end)) = at.and_then(|m| Some((*profile.starts.get(m)?, *profile.starts.get(m + 1)?))) {
            let x = |time: f32| ((time - first) / span).clamp(0.0, 1.0).mul_add(plot.w, plot.x);
            let column = Rect::new(x(start), plot.y, (x(end) - x(start)).max(2.0), plot.h + HEIGHT);
            ds::panel(actors, column, 1.5, [1.0, 1.0, 1.0, 0.16 * a], 8);
        }
    }

    /// What the axis says about the measure pointed at.
    pub(super) fn measure_note(&self, chart: &deadsync_chart::ChartData, measure: usize) -> Option<String> {
        let start = *self.notes()?.tech().starts.get(measure)?;
        let nps = chart.measure_nps_vec.get(measure).copied().unwrap_or(0.0);
        Some(format!("Measure {}  ·  {}  ·  {nps:.1} NPS", measure + 1, clock(start - chart.first_second)))
    }
}
