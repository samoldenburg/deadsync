//! The Showdown race: a live graph of how far each player is behind the
//! leader, with their name and gap riding on the end of their line.
//!
//! Height is points behind, so a gap can be seen without being read. The last
//! seconds scroll past at frame rate, the scale follows how close the match
//! is, and a strip below holds the whole song. A score change is drawn as the
//! step it is, at the moment of the song it happened, with a mark on the line
//! of the player who made it: the others' lines move with the leader's too.
use crate::act;
use deadlib_present::actors::{Actor, SizeSpec};
use deadlib_present::space::{screen_center_x, screen_height, screen_width};
use deadlib_render_core::{BlendMode, MeshVertex};
use deadsync_score::showdown::{Board, Drop, FULL, Row, Slip};
use deadsync_theme::color::{JudgmentColorRole, JudgmentPalette};
use std::cell::RefCell;
use std::f32::consts::FRAC_PI_2;
use std::fmt::Write as _;
use std::sync::Arc;

const SMALL: &str = "showdown_small";
const BIG: &str = "showdown_big";

/// One color per seat. Never the only cue: every line carries a name.
const SEAT_COLORS: [[f32; 3]; 4] = [
    [0.247, 0.663, 0.961],
    [1.0, 0.549, 0.102],
    [0.961, 0.902, 0.388],
    [0.878, 0.251, 0.624],
];
const INK: [f32; 3] = [0.03, 0.04, 0.06];

const RACE_TOP: f32 = 108.0;
const RACE_HEIGHT: f32 = 266.0;
const STRIP_TOP: f32 = 408.0;
const STRIP_HEIGHT: f32 = 26.0;
const TAG_HEIGHT: f32 = 46.0;
const TAG_SPACING: f32 = 50.0;
const TAG_RADIUS: f32 = 5.0;
/// Room between the end of a line and its tag, for the connector.
const HEAD_ROOM: f32 = 10.0;

/// Seconds of the race on screen. Fewer in the column between two fields, so
/// a second stays wide enough to follow.
const WINDOW: f32 = 12.0;
const NARROW_WINDOW: f32 = 7.0;
/// Points across the strip that holds the whole song.
const STORY_COLUMNS: u32 = 120;

/// Time constants, in seconds. Only the view moves smoothly, never a score.
const TAG_EASE: f32 = 0.07;
const SCALE_EASE: f32 = 0.30;
/// Tags trade places once a pass has held this long. In a race this close,
/// places can change with every note.
const PASS_HOLDS: f32 = 0.4;
/// The closest zoom, in hundredths of a percent from top to bottom.
const CLOSEST: f32 = 12.0;

const Z: i16 = 110;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Layout {
    center_x: f32,
    width: f32,
    tag_width: f32,
    window: f32,
}

/// Between two fields, or beside the only one.
pub(crate) fn layout(players: usize, wide_field: bool, field_center_x: f32) -> Layout {
    let center = screen_center_x();
    let offset = field_center_x - center;
    if players > 1 {
        return Layout {
            center_x: center,
            width: 168.0,
            tag_width: 86.0,
            window: NARROW_WINDOW,
        };
    }
    let screen = screen_width().clamp(640.0, 854.0);
    if wide_field || offset.abs() < 1.0 {
        // The field is in the middle: use the right edge.
        let field_half = if wide_field { 256.0 } else { 128.0 };
        let room = screen.mul_add(0.5, -field_half);
        return Layout {
            center_x: room.mul_add(0.5, center + field_half),
            width: (room - 6.0).min(240.0),
            tag_width: 86.0,
            window: NARROW_WINDOW,
        };
    }
    Layout {
        center_x: center - offset.signum() * screen * 0.25,
        width: 330.0,
        tag_width: 104.0,
        window: WINDOW,
    }
}

struct Racer {
    row: Row,
    color: [f32; 3],
    /// Drops on screen, by the clock of the song.
    drops: Vec<Drop>,
    /// Tag center, below the leader's line.
    tag_y: f32,
}

impl Racer {
    fn new(row: Row, seat: usize) -> Self {
        Self {
            row,
            color: SEAT_COLORS[seat % SEAT_COLORS.len()],
            drops: Vec::new(),
            tag_y: 0.0,
        }
    }

    /// Players here get a solid tag, so they find themselves at a glance.
    const fn solid(&self) -> bool {
        self.row.local.is_some() && !self.row.score.failed
    }

    const fn alpha(&self) -> f32 {
        if self.row.score.failed || !self.row.connected { 0.55 } else { 1.0 }
    }
}

/// Gaps behind the leader at a list of moments.
#[derive(Default)]
struct Trace {
    at_ms: Vec<u32>,
    /// One for each player at the first moment, then at the second, ...
    gaps: Vec<Option<i32>>,
}

impl Trace {
    fn clear(&mut self) {
        self.at_ms.clear();
        self.gaps.clear();
    }

    fn push(&mut self, board: &Board, at_ms: u32) {
        self.at_ms.push(at_ms);
        self.gaps.extend(board.gaps_at(at_ms));
    }

    /// One player's gaps, for as long as they are in the race.
    fn of(&self, seat: usize) -> impl Iterator<Item = (u32, f32)> + '_ {
        let seats = self.gaps.len() / self.at_ms.len().max(1);
        self.at_ms
            .iter()
            .enumerate()
            .filter_map(move |(index, at_ms)| {
                self.gaps[index * seats + seat].map(|gap| (*at_ms, -gap as f32))
            })
    }

    fn gap(&self, seat: usize, at_ms: u32) -> Option<f32> {
        let index = self.at_ms.binary_search(&at_ms).ok()?;
        let seats = self.gaps.len() / self.at_ms.len();
        self.gaps[index * seats + seat].map(|gap| -gap as f32)
    }

    fn widest(&self) -> f32 {
        let most = self.gaps.iter().flatten().min().copied().unwrap_or(0);
        CLOSEST.max(-most as f32)
    }
}

/// Vertices from the last frame, reused unless something still holds them.
#[derive(Default)]
struct MeshStorage(RefCell<Arc<Vec<MeshVertex>>>);

impl MeshStorage {
    fn actor(&self, z: i16, build: impl FnOnce(&mut Vec<MeshVertex>)) -> Actor {
        let mut mesh = self.0.take();
        if Arc::get_mut(&mut mesh).is_none() {
            mesh = Arc::default();
        }
        if let Some(out) = Arc::get_mut(&mut mesh) {
            out.clear();
            build(out);
        }
        self.0.replace(Arc::clone(&mesh));
        Actor::ReusableMesh {
            align: [0.0, 0.0],
            offset: [0.0, 0.0],
            size: [SizeSpec::Px(screen_width()), SizeSpec::Px(screen_height())],
            tint: [1.0; 4],
            vertex_color_encoding: Default::default(),
            vertices: mesh,
            vertex_range: None,
            visible: true,
            blend: BlendMode::Alpha,
            z,
        }
    }
}

/// The game thread owns one for each song. Everything it holds is bounded by
/// the time on screen and the number of players.
#[derive(Default)]
pub(crate) struct ShowdownHud {
    /// In seat order.
    racers: Vec<Racer>,
    now_ms: u32,
    song_ms: u32,
    /// The time on screen, a moment for every change.
    race: Trace,
    /// The song so far, a moment for every column of the strip.
    story: Trace,
    /// Seats from the top tag to the bottom one.
    order: Vec<usize>,
    /// How long the real order has been another one.
    passed_for: f32,
    /// Hundredths from the top of the race to the bottom.
    scale: f32,
    mesh: MeshStorage,
    /// One for each player: a passing tag covers the other whole.
    tag_meshes: Vec<MeshStorage>,
}

/// Exponential approach: fast, smooth and unable to overshoot.
fn ease(value: &mut f32, target: f32, delta_time: f32, constant: f32) {
    *value = (*value - target).mul_add((-delta_time / constant).exp(), target);
}

/// Moves tags apart until none overlap, as little as possible, keeping order.
fn spread(centers: &mut [f32], order: &[usize], bottom: f32) {
    let mut free = f32::NEG_INFINITY;
    for &index in order {
        centers[index] = centers[index].max(free);
        free = centers[index] + TAG_SPACING;
    }
    let mut limit = bottom;
    for &index in order.iter().rev() {
        centers[index] = centers[index].min(limit);
        limit = centers[index] - TAG_SPACING;
    }
}

const fn worse_than_excellent(row: &Row) -> u32 {
    let judgments = &row.score.judgments;
    judgments.great + judgments.decent + judgments.way_off + judgments.miss
}

fn percent(out: &mut String, hundredths: u32) {
    let _ = write!(out, "{}.{:02}", hundredths / 100, hundredths % 100);
}

fn gap_text(row: &Row) -> String {
    if row.score.failed {
        return "FAILED".to_owned();
    }
    if !row.connected && !row.score.done {
        return "OFFLINE".to_owned();
    }
    if let Some(ready) = row.ready {
        return if ready { "READY" } else { "WAITING" }.to_owned();
    }
    let mut text = String::with_capacity(8);
    if row.gap != 0 {
        text.push(if row.place == 1 { '+' } else { '-' });
    }
    percent(&mut text, row.gap.unsigned_abs());
    text
}

impl ShowdownHud {
    pub(crate) const fn active(&self) -> bool {
        !self.racers.is_empty()
    }

    pub(crate) fn update(&mut self, board: &Board, delta_time: f32) {
        self.take(board);
        self.trace(board);
        self.advance(delta_time.max(0.0), &board.order());
    }

    fn take(&mut self, board: &Board) {
        if self.racers.len() != board.rows().len() {
            self.order = board.order();
            self.racers.clear();
            self.tag_meshes
                .resize_with(board.rows().len(), Default::default);
        }
        self.now_ms = board.now_ms();
        self.song_ms = board.song_ms().max(1);
        let from = self.now_ms.saturating_sub((WINDOW * 1000.0) as u32);
        for (seat, row) in board.rows().enumerate() {
            if self.racers.len() == seat {
                self.racers.push(Racer::new(row.clone(), seat));
            }
            let racer = &mut self.racers[seat];
            if racer.row != *row {
                racer.row.clone_from(row);
            }
            let drops = board.drops(seat);
            let first = drops.partition_point(|drop| drop.at_ms <= from);
            let last = drops.partition_point(|drop| drop.at_ms <= self.now_ms);
            racer.drops.clear();
            racer.drops.extend_from_slice(&drops[first..last]);
        }
    }

    fn trace(&mut self, board: &Board) {
        self.race.clear();
        let from = self.now_ms.saturating_sub((WINDOW * 1000.0) as u32);
        let mut moments: Vec<u32> = self
            .racers
            .iter()
            .flat_map(|racer| racer.drops.iter().map(|drop| drop.at_ms))
            .chain([from, self.now_ms])
            .collect();
        moments.sort_unstable();
        moments.dedup();
        for at_ms in moments {
            self.race.push(board, at_ms);
        }
        self.story.clear();
        let column = |index: u32| {
            (u64::from(self.song_ms) * u64::from(index) / u64::from(STORY_COLUMNS)) as u32
        };
        for at_ms in (0..=STORY_COLUMNS)
            .map(column)
            .take_while(|at_ms| *at_ms < self.now_ms)
            .chain([self.now_ms])
        {
            self.story.push(board, at_ms);
        }
    }

    fn advance(&mut self, delta_time: f32, order: &[usize]) {
        // In logarithms, so every zoom looks equally fast.
        let mut zoom = self.scale.max(CLOSEST).ln();
        ease(&mut zoom, (self.race.widest() * 1.12).ln(), delta_time, SCALE_EASE);
        self.scale = zoom.exp();
        if self.order == order {
            self.passed_for = 0.0;
        } else {
            self.passed_for += delta_time;
            if self.passed_for >= PASS_HOLDS {
                self.passed_for = 0.0;
                self.order = order.to_vec();
            }
        }
        let mut targets: Vec<f32> = (0..self.racers.len())
            .map(|seat| match self.race.of(seat).last() {
                Some((_, gap)) => self.depth(gap),
                None => RACE_HEIGHT,
            })
            .collect();
        spread(&mut targets, &self.order, RACE_HEIGHT);
        for (racer, target) in self.racers.iter_mut().zip(targets) {
            ease(&mut racer.tag_y, target, delta_time, TAG_EASE);
        }
    }

    fn depth(&self, gap: f32) -> f32 {
        (gap / self.scale).clamp(0.0, 1.0) * RACE_HEIGHT
    }

    pub(crate) fn push(&self, actors: &mut Vec<Actor>, layout: Layout, palette: JudgmentPalette) {
        let left = layout.width.mul_add(-0.5, layout.center_x);
        let tag_left = left + layout.width - layout.tag_width - 3.0;
        let head = tag_left - HEAD_ROOM;
        actors.push(act!(quad:
            align(0.0, 0.0): xy(left, 0.0): zoomto(layout.width, screen_height()):
            diffuse(INK[0], INK[1], INK[2], 0.92): z(Z - 30)
        ));
        self.push_grid(actors, left, head);

        actors.push(self.mesh.actor(Z + 1, |out| {
            self.draw_race(out, left, head, layout.window, &palette);
            self.draw_story(out, left + 4.0, layout.width - 8.0);
        }));
        for (rank, &seat) in self.order.iter().rev().enumerate() {
            let racer = &self.racers[seat];
            let z = Z + 2 + 2 * rank as i16;
            actors.push(self.tag_meshes[seat].actor(z, |out| {
                draw_tag(out, racer, tag_left, layout.tag_width);
            }));
            push_tag_text(actors, racer, tag_left, layout.tag_width, z + 1, &palette);
        }
    }

    /// Lines at round gaps. They fade as they crowd or spread, so the ruler
    /// changes with the zoom without a jump.
    fn push_grid(&self, actors: &mut Vec<Actor>, left: f32, head: f32) {
        for step in [2_u32, 5, 10, 25, 50, 100, 250, 500, 1000, 2500, 5000] {
            let spacing = step as f32 / self.scale * RACE_HEIGHT;
            let strength = ((spacing - 50.0) / 14.0).clamp(0.0, 1.0)
                * ((150.0 - spacing) / 25.0).clamp(0.0, 1.0);
            if strength <= 0.01 {
                continue;
            }
            for index in 1..=(RACE_HEIGHT / spacing) as u32 {
                let y = spacing.mul_add(index as f32, RACE_TOP);
                actors.push(act!(quad:
                    align(0.0, 0.5): xy(left, y): zoomto(head - left, 0.75):
                    diffuse(1.0, 1.0, 1.0, 0.13 * strength): z(Z)
                ));
                let mut label = "-".to_owned();
                percent(&mut label, step * index);
                actors.push(act!(text:
                    font(SMALL): settext(label):
                    align(0.0, 1.0): xy(left + 3.0, y + 1.0): horizalign(left):
                    zoom(0.15): diffuse(1.0, 1.0, 1.0, 0.45 * strength): z(Z)
                ));
            }
        }
    }

    fn draw_race(
        &self,
        out: &mut Vec<MeshVertex>,
        left: f32,
        head: f32,
        window: f32,
        palette: &JudgmentPalette,
    ) {
        let x_at = |at_ms: u32| {
            let age = (self.now_ms - at_ms) as f32 / 1000.0;
            (age / window).mul_add(left - head, head)
        };
        // The oldest stretch dissolves instead of being cut off.
        let fade = |x: f32| ((x - left) / 14.0).clamp(0.0, 1.0);
        let mut points: Vec<[f32; 2]> = Vec::with_capacity(self.race.at_ms.len() * 2);
        // Players here last, so their lines are on top.
        for local in [false, true] {
            for (seat, racer) in self.racers.iter().enumerate() {
                if racer.row.local.is_some() != local {
                    continue;
                }
                points.clear();
                for (at_ms, gap) in self.race.of(seat) {
                    let to = [x_at(at_ms), RACE_TOP + self.depth(gap)];
                    // Flat until the change, then straight to the new gap.
                    let from = points.last().map_or(to[1], |last| last[1]);
                    if to[0] <= left {
                        points.clear();
                        points.push([left, to[1]]);
                        continue;
                    }
                    if points.is_empty() {
                        points.push([left, to[1]]);
                    }
                    if (from - to[1]).abs() > 0.01 {
                        points.push([to[0], from]);
                        points.push(to);
                    }
                    if at_ms == self.now_ms {
                        points.push(to);
                    }
                }
                points.dedup();
                let Some(&end) = points.last() else {
                    continue;
                };
                let weight = if local { 1.3 } else { 0.8 };
                line(out, &points, weight, racer.color, 1.0, fade);
                let tag = [head + HEAD_ROOM, RACE_TOP + racer.tag_y];
                line(out, &[end, tag], 0.6, racer.color, 0.8, |_| 1.0);
                disc(out, end, if local { 3.0 } else { 2.3 }, racer.color, 1.0);
                self.draw_slips(out, seat, x_at, fade, palette);
            }
        }
    }

    /// A mark wherever this player dropped points, in the judgment's color.
    fn draw_slips(
        &self,
        out: &mut Vec<MeshVertex>,
        seat: usize,
        x_at: impl Fn(u32) -> f32,
        fade: impl Fn(f32) -> f32,
        palette: &JudgmentPalette,
    ) {
        for drop in &self.racers[seat].drops {
            let Some(slip) = drop.slip else {
                continue;
            };
            let Some(gap) = self.race.gap(seat, drop.at_ms) else {
                continue;
            };
            let (role, radius) = match slip {
                Slip::White => (JudgmentColorRole::FantasticWhite, 1.5),
                Slip::Excellent => (JudgmentColorRole::Excellent, 2.8),
                Slip::Worse => (JudgmentColorRole::Miss, 3.2),
            };
            let at = [x_at(drop.at_ms), RACE_TOP + self.depth(gap)];
            let alpha = fade(at[0]);
            if alpha <= 0.0 {
                continue;
            }
            let [r, g, b, _] = palette.color(role);
            disc(out, at, radius + 0.8, INK, alpha);
            disc(out, at, radius, [r, g, b], alpha);
        }
    }

    fn draw_story(&self, out: &mut Vec<MeshVertex>, x: f32, width: f32) {
        rounded(out, [x, STRIP_TOP], [width, STRIP_HEIGHT], 3.0, [1.0; 3], 0.06);
        let widest = self.story.widest();
        for (seat, racer) in self.racers.iter().enumerate() {
            let points: Vec<[f32; 2]> = self
                .story
                .of(seat)
                .map(|(at_ms, gap)| {
                    [
                        width.mul_add((at_ms as f32 / self.song_ms as f32).min(1.0), x),
                        (STRIP_HEIGHT - 6.0).mul_add(gap / widest, STRIP_TOP + 3.0),
                    ]
                })
                .collect();
            line(out, &points, 0.6, racer.color, 0.9, |_| 1.0);
        }
    }
}

const fn vertex(pos: [f32; 2], [r, g, b]: [f32; 3], alpha: f32) -> MeshVertex {
    MeshVertex {
        pos,
        color: [r, g, b, alpha],
    }
}

fn quad(out: &mut Vec<MeshVertex>, [a, b, c, d]: [MeshVertex; 4]) {
    out.extend([a, b, c, b, d, c]);
}

/// Width of the soft edge that stands in for antialiasing.
const SOFT: f32 = 0.55;

/// A soft-edged line. `fade` gives the opacity at each x.
fn line(
    out: &mut Vec<MeshVertex>,
    points: &[[f32; 2]],
    half: f32,
    color: [f32; 3],
    alpha: f32,
    fade: impl Fn(f32) -> f32,
) {
    let direction = |a: [f32; 2], b: [f32; 2]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let length = dx.hypot(dy).max(1e-4);
        [dx / length, dy / length]
    };
    let across = |index: usize| {
        let at = points[index];
        let before = if index > 0 { direction(points[index - 1], at) } else { [0.0; 2] };
        let after = points.get(index + 1).map_or([0.0; 2], |next| direction(at, *next));
        let [dx, dy] = direction([0.0; 2], [before[0] + after[0], before[1] + after[1]]);
        // Out to the corner, so a line is as thick through a turn.
        let along = if index > 0 { before } else { after };
        let reach = 1.0 / dx.mul_add(along[0], dy * along[1]).max(0.5);
        let opacity = alpha * fade(at[0]);
        let edge = |offset: f32, opacity| {
            let offset = offset * reach;
            vertex([(-dy).mul_add(offset, at[0]), dx.mul_add(offset, at[1])], color, opacity)
        };
        [
            edge(-half - SOFT, 0.0),
            edge(-half, opacity),
            edge(half, opacity),
            edge(half + SOFT, 0.0),
        ]
    };
    if points.len() < 2 {
        return;
    }
    let mut from = across(0);
    for index in 1..points.len() {
        let to = across(index);
        for side in 0..3 {
            quad(out, [from[side], from[side + 1], to[side], to[side + 1]]);
        }
        from = to;
    }
}

fn disc(out: &mut Vec<MeshVertex>, [x, y]: [f32; 2], radius: f32, color: [f32; 3], alpha: f32) {
    let size = radius * 2.0;
    rounded(out, [x - radius, y - radius], [size, size], radius, color, alpha);
}

/// A soft-edged rounded rectangle.
fn rounded(
    out: &mut Vec<MeshVertex>,
    [x, y]: [f32; 2],
    [w, h]: [f32; 2],
    radius: f32,
    color: [f32; 3],
    alpha: f32,
) {
    const ARC: usize = 6;
    const POINTS: usize = (ARC + 1) * 4;
    let ring = |grow: f32, opacity: f32| -> [MeshVertex; POINTS] {
        std::array::from_fn(|index| {
            let corner = index / (ARC + 1);
            let angle = FRAC_PI_2
                .mul_add(corner as f32, FRAC_PI_2 * (index % (ARC + 1)) as f32 / ARC as f32);
            let center = [
                if corner == 1 || corner == 2 { x + radius } else { x + w - radius },
                if corner < 2 { y + h - radius } else { y + radius },
            ];
            vertex(
                [
                    angle.cos().mul_add(radius + grow, center[0]),
                    angle.sin().mul_add(radius + grow, center[1]),
                ],
                color,
                opacity,
            )
        })
    };
    let inner = ring(0.0, alpha);
    let outer = ring(SOFT, 0.0);
    let middle = vertex([w.mul_add(0.5, x), h.mul_add(0.5, y)], color, alpha);
    for index in 0..POINTS {
        let next = (index + 1) % POINTS;
        out.extend([middle, inner[index], inner[next]]);
        quad(out, [inner[index], outer[index], inner[next], outer[next]]);
    }
}

fn draw_tag(out: &mut Vec<MeshVertex>, racer: &Racer, x: f32, width: f32) {
    let y = TAG_HEIGHT.mul_add(-0.5, RACE_TOP + racer.tag_y);
    let size = [width, TAG_HEIGHT];
    let alpha = racer.alpha();
    if racer.solid() {
        rounded(out, [x, y], size, TAG_RADIUS, racer.color, alpha);
    } else {
        rounded(out, [x, y], size, TAG_RADIUS, racer.color, 0.75 * alpha);
        let inset = [width - 2.0, TAG_HEIGHT - 2.0];
        rounded(out, [x + 1.0, y + 1.0], inset, TAG_RADIUS - 1.0, INK, 1.0);
        rounded(out, [x + 1.0, y + 1.0], inset, TAG_RADIUS - 1.0, racer.color, 0.14 * alpha);
    }
}

fn push_tag_text(
    actors: &mut Vec<Actor>,
    racer: &Racer,
    x: f32,
    width: f32,
    z: i16,
    palette: &JudgmentPalette,
) {
    let row = &racer.row;
    let y = RACE_TOP + racer.tag_y;
    let solid = racer.solid();
    let alpha = racer.alpha();
    let [r, g, b] = if solid { INK } else { [1.0; 3] };
    let right = x + width - 6.0;
    // Geologica here is ASCII only. Other names use the font that has them.
    let (font, zoom) = if row.name.is_ascii() { (SMALL, 0.22) } else { ("miso", 0.62) };
    actors.push(act!(text:
        font(font): settext(row.name.clone()):
        align(0.0, 0.5): xy(x + 6.0, y - 14.5): horizalign(left):
        maxwidth((width - 40.0) / zoom): zoom(zoom):
        diffuse(r, g, b, 0.9 * alpha): z(z)
    ));
    actors.push(act!(text:
        font(BIG): settext(gap_text(row)):
        align(1.0, 0.5): xy(right, y + 0.5): horizalign(right):
        maxwidth((width - 12.0) / 0.46): zoom(0.46):
        diffuse(r, g, b, alpha): z(z)
    ));
    let judgments = &row.score.judgments;
    let counts = [
        (JudgmentColorRole::FantasticBlue, judgments.fantastic_plus, 0.0),
        (JudgmentColorRole::FantasticWhite, judgments.fantastic, 0.32),
        (JudgmentColorRole::Excellent, judgments.excellent, 0.62),
        (JudgmentColorRole::Miss, worse_than_excellent(row), 0.84),
    ];
    for (role, count, column) in counts {
        let [cr, cg, cb, _] = palette.color(role);
        let [cr, cg, cb] = if solid { INK } else { [cr, cg, cb] };
        actors.push(act!(text:
            font(SMALL): settext(count.to_string()):
            align(0.0, 0.5): xy((width - 12.0).mul_add(column, x + 6.0), y + 16.0):
            horizalign(left): zoom(0.205): diffuse(cr, cg, cb, 0.9 * alpha): z(z)
        ));
    }
    let mut kept = String::with_capacity(6);
    percent(&mut kept, FULL.saturating_sub(row.score.ex_lost));
    actors.push(act!(text:
        font(SMALL): settext(kept):
        align(1.0, 0.5): xy(right, y - 14.5): horizalign(right): zoom(0.205):
        diffuse(r, g, b, 0.75 * alpha): z(z)
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_never_overlap_or_leave_the_race() {
        let order = [2, 0, 3, 1];
        for mut tags in [
            [0.0; 4],
            [RACE_HEIGHT; 4],
            [5.0, RACE_HEIGHT, 0.0, 6.0],
            [100.0, 101.0, 0.0, 100.0],
        ] {
            spread(&mut tags, &order, RACE_HEIGHT);
            for pair in order.windows(2) {
                let apart = tags[pair[1]] - tags[pair[0]];
                assert!(apart >= TAG_SPACING - 0.01, "{tags:?}");
            }
            assert!(tags.iter().all(|y| (-0.01..=RACE_HEIGHT + 0.01).contains(y)));
        }
        let mut apart = [0.0, 200.0];
        spread(&mut apart, &[0, 1], RACE_HEIGHT);
        assert_eq!(apart, [0.0, 200.0], "tags with room stay on their lines");
    }

    #[test]
    fn easing_never_overshoots_at_any_frame_rate() {
        for delta_time in [1.0 / 240.0, 1.0 / 60.0, 0.25] {
            let mut value = 300.0;
            for _ in 0..2000 {
                let before = value;
                ease(&mut value, 10.0, delta_time, TAG_EASE);
                assert!((10.0..=before).contains(&value));
            }
            assert!((value - 10.0).abs() < 0.01);
        }
    }

    #[test]
    fn tags_trade_places_only_when_a_pass_holds() {
        let racer = |seat| Racer::new(sample_row(), seat);
        let mut hud = ShowdownHud {
            racers: vec![racer(0), racer(1)],
            order: vec![0, 1],
            ..Default::default()
        };
        for step in 0..60 {
            let flicker: [usize; 2] = if step % 3 == 0 { [0, 1] } else { [1, 0] };
            hud.advance(0.1, &flicker);
            assert_eq!(hud.order, [0, 1]);
        }
        for _ in 0..5 {
            hud.advance(0.1, &[1, 0]);
        }
        assert_eq!(hud.order, [1, 0]);
    }

    fn sample_row() -> Row {
        Row {
            name: String::new(),
            local: None,
            connected: true,
            score: Default::default(),
            place: 1,
            gap: 5,
            points: 0,
            ready: None,
        }
    }

    #[test]
    fn gaps_read_as_lead_or_deficit() {
        let mut row = sample_row();
        assert_eq!(gap_text(&row), "+0.05");
        (row.place, row.gap) = (2, -142);
        assert_eq!(gap_text(&row), "-1.42");
        row.gap = 0;
        assert_eq!(gap_text(&row), "0.00");
        row.ready = Some(false);
        assert_eq!(gap_text(&row), "WAITING");
        row.ready = Some(true);
        assert_eq!(gap_text(&row), "READY");
        row.score.failed = true;
        assert_eq!(gap_text(&row), "FAILED");
    }
}
