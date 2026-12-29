//! The standing pane: the player's best for one score type beside the
//! online board it sits on, branded for the service the board comes from.
//!
//! Score type is the organising idea. Hard EX, EX and ITG each keep one
//! colour (the ArrowCloud theme's), and that colour runs through the tab, the
//! player's ring and every score on the board, so the type never has to be
//! read off a label.
//!
//! The ring and the board always agree: when the board lists the player,
//! its row is the figure in the ring. The player's own records (this
//! machine's, and the online scores cached with the profile) stand in only
//! while there is no such row.

use crate::act;
use crate::brand;
use crate::design::{self as ds, Align, Label, Rect, Rgb};
use crate::grade;
pub use crate::grade::Mark;
use crate::icons;
use deadlib_present::actors::Actor;
use deadsync_score::{
    ArrowCloudPaneKind, CachedPlayerLeaderboardData, LeaderboardEntry, LeaderboardPane, PlayerLeaderboardData,
};

/// Board rows fetched and shown.
pub const ROWS: usize = 5;
const TAB_W: f32 = 34.0;
const TAB_H: f32 = 20.0;
/// Header band holding the brand and the tabs.
const HEADER: f32 = 31.0;
/// Space below the last row.
const FOOT: f32 = 6.0;
/// A row's height, and the extra room a jump in rank opens above a row.
const ROW_H: f32 = 15.0;
const JUMP_H: f32 = 9.0;
/// Width of the column holding the player's own ring.
const OWN_W: f32 = 80.0;
/// Board row columns, from the row's left edge: the rank's right edge, the
/// self or rival mark, and where names start; from its right edge: the
/// grade's centre and the score's room.
const RANK_X: f32 = 13.0;
const MARK_X: f32 = 22.0;
const NAME_X: f32 = 30.0;
const GRADE_FROM_RIGHT: f32 = 46.0;
const SCORE_W: f32 = 34.0;
const ROW_TEXT: f32 = 10.5;
/// Grade cell height in rows and in the ring.
const ROW_GRADE: f32 = 12.5;
const RING_GRADE: f32 = 17.0;

/// The self colour from the ArrowCloud ITGmania theme's scorebox; rivals
/// in red (Sam, 2026-11-20).
const SELF: Rgb = [0xA1 as f32 / 255.0, 1.0, 0x94 as f32 / 255.0];
const RIVAL: Rgb = [1.0, 0.36, 0.4];
/// Rank one's crown.
const CROWN: Rgb = [1.0, 0.8, 0.3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    HardEx,
    Ex,
    Itg,
}

impl Kind {
    /// Tab order, as on the ArrowCloud site's leaderboard toggle.
    pub const ALL: [Self; 3] = [Self::HardEx, Self::Ex, Self::Itg];
    /// Which board to show when the player has not chosen one.
    const PREFERENCE: [Self; 3] = [Self::Ex, Self::HardEx, Self::Itg];

    pub const fn index(self) -> usize {
        self as usize
    }

    const fn label(self) -> &'static str {
        match self {
            Self::HardEx => "H.EX",
            Self::Ex => "EX",
            Self::Itg => "ITG",
        }
    }

    pub const fn color(self) -> Rgb {
        match self {
            Self::HardEx => [1.0, 0.0, 0.8],
            Self::Ex => ds::JUDGMENTS[0],
            Self::Itg => [1.0, 1.0, 1.0],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    ArrowCloud,
    GrooveStats,
}

impl Service {
    const fn name(self) -> &'static str {
        match self {
            Self::ArrowCloud => "ArrowCloud",
            Self::GrooveStats => "GrooveStats",
        }
    }

    /// ArrowCloud's site primary (oklch 0.53 0.23 261) and GrooveStats' blue.
    const fn color(self) -> Rgb {
        match self {
            Self::ArrowCloud => [0.0, 0.36, 0.93],
            Self::GrooveStats => [0.0, 0x7B as f32 / 255.0, 0x85 as f32 / 255.0],
        }
    }
}

/// Which service and score type a pane is, if it is one of the core boards.
fn classify(pane: &LeaderboardPane) -> Option<(Service, Kind)> {
    let golf = pane.arrowcloud_kind == Some(ArrowCloudPaneKind::Golf)
        || pane.name == deadsync_score::GOLF_LEADERBOARD_PANE_NAME;
    if pane.disabled || golf {
        return None;
    }
    if pane.is_arrowcloud() {
        let kind = if pane.is_hard_ex() {
            Kind::HardEx
        } else if pane.is_ex {
            Kind::Ex
        } else {
            Kind::Itg
        };
        Some((Service::ArrowCloud, kind))
    } else if pane.is_groovestats() {
        Some((Service::GrooveStats, if pane.is_ex { Kind::Ex } else { Kind::Itg }))
    } else {
        None
    }
}

/// The boards of one service, in tab order. ArrowCloud wins when it has any
/// board, so its branding only ever sits over its own data.
fn service_boards(panes: &[LeaderboardPane]) -> Option<(Service, Vec<(Kind, &LeaderboardPane)>)> {
    let classified: Vec<_> = panes.iter().filter_map(|p| classify(p).map(|c| (c, p))).collect();
    let service = [Service::ArrowCloud, Service::GrooveStats]
        .into_iter()
        .find(|s| classified.iter().any(|((service, _), _)| service == s))?;
    let boards = Kind::ALL
        .into_iter()
        .filter_map(|kind| {
            classified.iter().find(|((s, k), _)| *s == service && *k == kind).map(|(_, pane)| (kind, *pane))
        })
        .collect();
    Some((service, boards))
}

/// The board to show: the player's pick when it exists, else the first of
/// EX, Hard EX, ITG that does.
pub fn choose(available: &[Kind], pick: Option<Kind>) -> Option<Kind> {
    pick.filter(|k| available.contains(k))
        .or_else(|| Kind::PREFERENCE.into_iter().find(|k| available.contains(k)))
}

/// The player's best for one score type, 0-100, with its grade when known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Own {
    pub percent: f64,
    pub failed: bool,
    pub grade: Option<Mark>,
}

/// The best of several sources for one score type. A failed score only
/// wins when nothing passed: boards rank passes, and so does the ring.
pub fn best(sources: impl IntoIterator<Item = Option<Own>>) -> Option<Own> {
    sources.into_iter().flatten().max_by(|a, b| (!a.failed, a.percent).partial_cmp(&(!b.failed, b.percent)).unwrap_or(std::cmp::Ordering::Equal))
}

/// Same score, to the hundredth shown.
fn same_score(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.005
}

/// A row's grade: the one it settles (the service's grade, or its score's
/// where that is exact), else for the player's own row the grade of their
/// own record of that same score, else its score's grade on ITG's scale.
/// Every row shows one.
fn row_mark(entry: &LeaderboardEntry, kind: Kind, own: Option<Own>) -> Mark {
    Mark::settled(entry, kind)
        .or_else(|| own.filter(|o| entry.is_self && same_score(o.percent, entry.score / 100.0)).and_then(|o| o.grade))
        .unwrap_or_else(|| Mark::of_score(entry.score, false, kind))
}

/// Who the player should pass next, and by how much (in percent points).
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// Index into the entries.
    pub row: usize,
    pub gap: f64,
}

/// The next player up from the player's score `own` (hundredths of a
/// percent; the board's own self row wins when present). Prefers the
/// nearest rival above, else the nearest entry above. `None` when the
/// player has no score or nobody shown is ahead.
pub fn target(entries: &[LeaderboardEntry], own: Option<f64>) -> Option<Target> {
    let mine = entries.iter().find(|e| e.is_self).map(|e| e.score).or(own)?;
    let above = || entries.iter().enumerate().filter(move |(_, e)| !e.is_self && e.score > mine);
    let nearest = |rivals: bool| {
        above().filter(|(_, e)| !rivals || e.is_rival).min_by(|a, b| a.1.score.total_cmp(&b.1.score))
    };
    let (row, entry) = nearest(true).or_else(|| nearest(false))?;
    Some(Target {
        row,
        gap: (entry.score - mine) / 100.0,
    })
}

/// Springs for the pane; stepped by the screen every frame.
#[derive(Default)]
pub struct Motion {
    /// The selected tab, as a tab index the pill slides between.
    pill: ds::Body,
    /// Board rows arriving one after another.
    rows: [ds::Body; ROWS],
    /// The player's figure as displayed, 0-100, so it counts.
    own: ds::Body,
    /// The player's grade fading in once the figure has counted.
    seal: ds::Body,
    tint: [ds::Body; 3],
    /// The service brand, 0 while no service is known.
    brand: ds::Body,
    /// The score-type tabs, 0 until the boards arrive.
    tabs: ds::Body,
    /// Whether rows were shown last frame, so rows arriving after a load
    /// come in rather than appear.
    listing: bool,
    /// Whether the pane has been stepped yet; the first step starts the
    /// tab and colour at rest instead of sliding in from nothing.
    started: bool,
}

/// Counting up reads best a little slower than an arrival.
const COUNT: ds::Feel = ds::Feel { hz: 2.2, damping: 1.0 };

impl Motion {
    /// Send the rows away so they arrive again; `recount` also counts the
    /// player's figure up from zero.
    pub fn restart(&mut self, recount: bool) {
        for row in &mut self.rows {
            row.pos = row.pos.min(0.0);
        }
        if recount {
            self.own = ds::Body::at(0.0);
            self.seal = ds::Body::at(0.0);
        }
    }
}

/// Everything the pane shows, resolved from the screen's data.
pub struct Pane<'a> {
    pub boards: Option<&'a CachedPlayerLeaderboardData>,
    /// Whether the boards have been asked for since the chart changed.
    pub asked: bool,
    pub own: &'a [Option<Own>; 3],
    pub pick: Option<Kind>,
}

enum Body<'a> {
    Loading,
    SignedOut,
    Unavailable,
    Empty,
    Rows(&'a [LeaderboardEntry]),
}

struct Resolved<'a> {
    service: Option<Service>,
    tabs: Vec<Kind>,
    shown: Kind,
    body: Body<'a>,
    /// The player's figure for the shown type: their board row, else their
    /// own records.
    standing: Option<Own>,
    /// Whether a service's boards have arrived; until they do, which score
    /// types exist is unknown (it follows the player's settings), so no
    /// tabs are offered.
    loaded: bool,
}

impl<'a> Pane<'a> {
    fn resolve(&self) -> Resolved<'a> {
        let data = self.boards.and_then(|b| b.data.as_deref());
        let found = data.and_then(|d| service_boards(&d.panes));
        let loaded = found.as_ref().is_some_and(|(_, boards)| !boards.is_empty());
        let tabs: Vec<Kind> = match &found {
            Some((_, boards)) if loaded => boards.iter().map(|(k, _)| *k).collect(),
            _ => Kind::ALL.to_vec(),
        };
        let shown = choose(&tabs, self.pick).unwrap_or(Kind::Ex);
        let body = match (self.boards, &found) {
            (_, Some((_, boards))) => boards
                .iter()
                .find(|(k, _)| *k == shown)
                .map_or(Body::Empty, |(_, p)| if p.entries.is_empty() { Body::Empty } else { Body::Rows(&p.entries) }),
            _ if !self.asked => Body::Loading,
            (None, None) => Body::SignedOut,
            (Some(b), None) if b.loading => Body::Loading,
            (Some(b), None) if b.error.is_some() => Body::Unavailable,
            (Some(_), None) => Body::Empty,
        };
        // A record at nothing that did not fail is a placeholder, not a play.
        let own = self.own[shown.index()].filter(|o| o.failed || o.percent > 0.0);
        let mine = match body {
            Body::Rows(entries) => entries.iter().find(|e| e.is_self),
            _ => None,
        };
        // Off the board, the player's record carries a grade the way a row
        // does: its own when known, else its score's.
        let standing = mine.map_or_else(
            || own.map(|o| Own { grade: o.grade.or_else(|| Some(Mark::of_score(o.percent * 100.0, o.failed, shown))), ..o }),
            |row| {
                Some(Own {
                    percent: row.score / 100.0,
                    failed: row.is_fail,
                    grade: Some(row_mark(row, shown, own)),
                })
            },
        );
        Resolved {
            service: found.map(|(s, _)| s),
            tabs,
            shown,
            body,
            standing,
            loaded,
        }
    }

    /// Score types that can be picked, in tab order; none until the boards
    /// have arrived.
    pub fn tabs(&self) -> Vec<Kind> {
        let r = self.resolve();
        if r.loaded { r.tabs } else { Vec::new() }
    }

    pub fn shown(&self) -> Kind {
        self.resolve().shown
    }
}

fn tab_rects(area: Rect, count: usize) -> impl Iterator<Item = Rect> {
    let x = area.x + area.w - 8.0 - count as f32 * TAB_W;
    (0..count).map(move |i| Rect::new(x + i as f32 * TAB_W, area.y + 8.0, TAB_W, TAB_H))
}

/// The track holding `count` tabs on a pane in `area`, if there are any.
pub fn tab_track(area: Rect, count: usize) -> Option<Rect> {
    let rects: Vec<Rect> = tab_rects(area, count).collect();
    let (first, last) = (rects.first()?, rects.last()?);
    Some(Rect::new(first.x, first.y, last.x + last.w - first.x, TAB_H))
}

/// The tab under (`x`, `y`) for a pane resting in `area`.
pub fn tab_at(area: Rect, tabs: &[Kind], x: f32, y: f32) -> Option<Kind> {
    tab_rects(area, tabs.len())
        .zip(tabs)
        .find(|(r, _)| x >= r.x && x <= r.x + r.w && y >= r.y - 4.0 && y <= r.y + r.h + 4.0)
        .map(|(_, k)| *k)
}

pub fn update(motion: &mut Motion, pane: &Pane, dt: f32) {
    let r = pane.resolve();
    let at = r.tabs.iter().position(|k| *k == r.shown).unwrap_or(0) as f32;
    // Hidden tabs hold the pill still, so it is in place when they appear.
    if !motion.started || !r.loaded {
        motion.started = true;
        motion.pill = ds::Body::at(at);
        motion.tint = r.shown.color().map(ds::Body::at);
    }
    let listing = matches!(r.body, Body::Rows(_));
    if listing && !motion.listing {
        motion.restart(false);
    }
    motion.listing = listing;
    motion.pill.step(at, ds::TIGHT, dt);
    let mut lead = 1.0;
    for row in &mut motion.rows {
        row.step(lead, ds::LIVELY, dt);
        lead = row.pos.clamp(0.0, 1.0);
    }
    let own = r.standing.map_or(0.0, |o| o.percent as f32);
    motion.own.step(own, COUNT, dt);
    // The grade settles in as the count nears its figure.
    let counted = if own > 0.0 { (motion.own.pos / own).clamp(0.0, 1.0) } else { 0.0 };
    motion.seal.step(if counted > 0.9 { 1.0 } else { 0.0 }, ds::LIVELY, dt);
    for (body, target) in motion.tint.iter_mut().zip(r.shown.color()) {
        body.step(target, ds::SMOOTH, dt);
    }
    motion.brand.step(if r.service.is_some() { 1.0 } else { 0.0 }, ds::SMOOTH, dt);
    motion.tabs.step(if r.loaded { 1.0 } else { 0.0 }, ds::SMOOTH, dt);
}

/// Draw the pane in `area` at opacity `a`, as glass over `frost`. `t` is
/// screen time, for the loading shimmer.
#[allow(clippy::too_many_arguments)]
pub fn draw(actors: &mut Vec<Actor>, pane: &Pane, motion: &Motion, frost: &ds::Frost, area: Rect, a: f32, t: f32) {
    let r = pane.resolve();
    let tint: Rgb = motion.tint.map(|b| b.pos.clamp(0.0, 1.0));
    ds::glass_card(actors, frost, area, a, 2);
    // The service's colour washes faintly through the card under its mark,
    // so the pane reads as that service's board.
    let brand = motion.brand.pos.clamp(0.0, 1.0);
    if let Some(service) = r.service {
        ds::rounded_fade(
            actors,
            area,
            ds::RADIUS,
            ds::with_alpha(service.color(), 0.12 * a * brand),
            [0.0, 1.0, area.w * 0.6, 0.0],
            3,
        );
        brand_mark(actors, area, service, a * brand);
    }
    let shown_tabs = motion.tabs.pos.clamp(0.0, 1.0);
    if r.loaded || shown_tabs > 0.01 {
        tabs(actors, area, &r, motion, a * shown_tabs);
    }
    let next = match r.body {
        Body::Rows(entries) => target(entries, r.standing.map(|o| o.percent * 100.0)),
        _ => None,
    };
    own(actors, area, &r, motion, tint, a);

    let rows = Rect::new(area.x + OWN_W + 6.0, area.y + HEADER, area.w - OWN_W - 16.0, area.h - HEADER - FOOT);
    match r.body {
        Body::Rows(entries) => {
            let own = pane.own[r.shown.index()];
            board(actors, rows, entries, r.shown, own, next, motion, tint, a);
        }
        Body::Loading => skeleton(actors, rows, a, Some(t)),
        Body::Unavailable => {
            skeleton(actors, rows, a * 0.5, None);
            notice(actors, rows, Some(icons::ALERT), "Unavailable", a);
        }
        Body::SignedOut => notice(actors, rows, Some(icons::PERSON), "Not signed in", a),
        Body::Empty => notice(actors, rows, None, "No scores yet", a),
    }
}

/// The service's mark and name, top left, on the same line as the tabs.
fn brand_mark(actors: &mut Vec<Actor>, area: Rect, service: Service, a: f32) {
    if a <= 0.0 {
        return;
    }
    let (x, cy) = (area.x + ds::PAD - 2.0, area.y + 8.0 + TAB_H * 0.5);
    let text_x = match service {
        Service::ArrowCloud => {
            const H: f32 = 11.0;
            let w = H * brand::ASPECT;
            brand::arrowcloud_mark(actors, x + w * 0.5, cy, H, ds::TEXT, a, 6);
            x + w + 6.0
        }
        Service::GrooveStats => {
            // Placed on the device pixel grid; the logo is mipped (see
            // `mips`), so shrinking its 128 px down to 14 does not alias.
            let (left, top) = ds::snap(x, cy - 7.0);
            actors.push(act!(sprite("GrooveStats.png"):
                align(0.0, 0.0): xy(left, top): zoomto(14.0, 14.0): diffuse(1.0, 1.0, 1.0, a): z(6)
            ));
            x + 20.0
        }
    };
    let room = area.x + area.w - 16.0 - 3.0 * TAB_W - text_x;
    Label::new(service.name(), ds::LABEL, ds::TEXT).bold().alpha(a).fit(room).draw(actors, text_x, cy, 10);
}

/// A segmented control: a dark track with a pill in the shown type's
/// colour that slides between tabs. Each label takes the pill's ink as the
/// pill passes under it, as on the ArrowCloud site's filled and outlined chips.
fn tabs(actors: &mut Vec<Actor>, area: Rect, r: &Resolved, motion: &Motion, a: f32) {
    let rects: Vec<Rect> = tab_rects(area, r.tabs.len()).collect();
    let (Some(first), Some(last)) = (rects.first(), rects.last()) else {
        return;
    };
    let track = Rect::new(first.x, first.y, last.x + last.w - first.x, TAB_H);
    ds::panel(actors, track, TAB_H * 0.5, [0.0, 0.0, 0.0, 0.35 * a], 4);
    let tint: Rgb = motion.tint.map(|b| b.pos.clamp(0.0, 1.0));
    let pill = Rect::new(first.x + motion.pill.pos * TAB_W + 2.0, first.y + 2.0, TAB_W - 4.0, TAB_H - 4.0);
    ds::glow_rounded(actors, pill, pill.h * 0.5, tint, 6.0, 0.3 * a, 4);
    ds::panel(actors, pill, pill.h * 0.5, ds::with_alpha(tint, a), 5);
    for (i, (rect, kind)) in rects.iter().zip(&r.tabs).enumerate() {
        let under = (1.0 - (motion.pill.pos - i as f32).abs()).clamp(0.0, 1.0);
        let ink = ds::mix(kind.color(), ds::ink_on(tint), under);
        Label::new(kind.label(), 10.0, ink).bold().alpha(a * under.mul_add(0.25, 0.75)).align(Align::Center)
            .draw(actors, rect.x + rect.w * 0.5, rect.y + rect.h * 0.5, 10);
    }
}

/// The player's best as a ring in the type's colour that sweeps round as
/// the figure counts up, holding the grade over the figure.
fn own(actors: &mut Vec<Actor>, area: Rect, r: &Resolved, motion: &Motion, tint: Rgb, a: f32) {
    const RADIUS: f32 = 29.0;
    const STROKE: f32 = 3.5;
    // Held toward the card's left edge, clear of the board, and centred in
    // the height beside the rows.
    let cx = area.x + 2.0 + OWN_W * 0.5;
    let cy = area.y + HEADER + (area.h - HEADER - FOOT) * 0.5;
    let (x, y, d) = (cx - RADIUS, cy - RADIUS, RADIUS * 2.0);
    ds::mesh(actors, &ds::ring_mesh(RADIUS, STROKE, 1.0, [1.0, 1.0, 1.0, 0.08]), x, y, d, d, a, 5);
    let value = motion.own.pos.clamp(0.0, 100.0);
    let fraction = value / 100.0;
    let failed = r.standing.is_some_and(|o| o.failed);
    let strength = if failed { 0.45 } else { 1.0 };
    if fraction > 0.002 {
        let ring = if failed { ds::FAILED } else { tint };
        ds::mesh(actors, &ds::ring_mesh(RADIUS, STROKE, fraction, ds::with_alpha(ring, strength)), x, y, d, d, a, 6);
        let angle = fraction * std::f32::consts::TAU;
        let (hx, hy) = (angle.sin().mul_add(RADIUS - STROKE * 0.5, cx), cy - angle.cos() * (RADIUS - STROKE * 0.5));
        ds::burst(actors, hx, hy, 8.0, ring, 0.5 * a * strength, 7);
    }
    let Some(own) = r.standing else {
        // Never played: the empty ring holds a play mark and says so.
        icons::icon(actors, icons::PLAY, cx + 1.0, cy - 7.0, 14.0, ds::TEXT_DIM, a, 11);
        Label::new("Unplayed", 10.0, ds::TEXT_DIM).bold().alpha(a).align(Align::Center).fit(RADIUS * 2.0 - 12.0)
            .draw(actors, cx, cy + 9.0, 10);
        return;
    };
    // The grade sits in the upper half, the figure in the lower; with no
    // grade known, the figure takes the centre.
    let seal = motion.seal.pos.clamp(0.0, 1.0);
    let figure_y = if own.grade.is_some() { cy + 8.5 } else { cy };
    if let Some(mark) = own.grade {
        let rise = (1.0 - seal) * 3.0;
        grade::draw(actors, mark, cx, cy - 8.0 + rise, RING_GRADE, a * seal, 11);
    }
    let figure_color = if failed { ds::FAILED } else { tint };
    Label::new(&format!("{value:.2}"), 14.0, figure_color).bold().alpha(a).align(Align::Center).fit(44.0)
        .draw(actors, cx, figure_y, 10);

}

/// Where each row sits: its centre line, and whether a jump in rank opens
/// above it. Rows keep one rhythm; a jump adds a little air, carrying the
/// number of places skipped, so the board reads as two runs of neighbours.
fn row_layout(entries: &[LeaderboardEntry], height: f32) -> Vec<(f32, Option<u32>)> {
    let shown = &entries[..entries.len().min(ROWS)];
    let skips: Vec<Option<u32>> = shown
        .iter()
        .enumerate()
        .map(|(n, e)| {
            let previous = n.checked_sub(1).map(|p| shown[p].rank)?;
            (e.rank > previous + 1).then(|| e.rank - previous - 1)
        })
        .collect();
    let jumps = skips.iter().flatten().count() as f32;
    let rows = shown.len() as f32;
    // Squeeze the jumps first, then the rows, if everything does not fit.
    let jump_h = if jumps > 0.0 { JUMP_H.min(((height - rows * ROW_H) / jumps).max(4.0)) } else { 0.0 };
    let row_h = ROW_H.min((height - jumps * jump_h) / rows.max(1.0));
    let mut y = row_h * 0.5;
    skips
        .into_iter()
        .map(|skip| {
            if skip.is_some() {
                y += jump_h;
            }
            let at = y;
            y += row_h;
            (at, skip)
        })
        .collect()
}

/// The board, marked the ArrowCloud way: your row and rivals' rows carry an
/// icon, a name colour and a soft wash; rank one wears the crown; failed
/// scores are red. Every score carries its grade, and the score to beat
/// next sits in a chip of the type's colour.
#[allow(clippy::too_many_arguments)]
fn board(
    actors: &mut Vec<Actor>,
    area: Rect,
    entries: &[LeaderboardEntry],
    kind: Kind,
    own: Option<Own>,
    next: Option<Target>,
    motion: &Motion,
    tint: Rgb,
    a: f32,
) {
    let layout = row_layout(entries, area.h);
    // With little height the ranks alone show a jump.
    let jumps = layout.iter().filter(|(_, skip)| skip.is_some()).count() as f32;
    let roomy = layout.len() as f32 * ROW_H + jumps * JUMP_H <= area.h;
    for (n, (entry, (cy, skip))) in entries.iter().zip(layout).enumerate() {
        let arrive = motion.rows[n].pos;
        let ra = a * arrive.clamp(0.0, 1.0);
        let x = area.x + (1.0 - arrive) * 14.0;
        let y = area.y + cy;
        let w = area.w;
        if let Some(skip) = skip.filter(|_| roomy) {
            jump(actors, x, y - ROW_H * 0.5 - JUMP_H * 0.5 + 0.5, w, skip, ra);
        }
        let mark = if entry.is_self {
            Some((SELF, icons::PERSON))
        } else if entry.is_rival {
            Some((RIVAL, icons::SWORDS))
        } else {
            None
        };
        if let Some((color, _)) = mark {
            // A soft wash of the mark's colour, fading out along the row,
            // led by a short rounded bar.
            let row = Rect::new(x - 5.0, y - ROW_H * 0.5, w + 10.0, ROW_H);
            ds::rounded_fade(actors, row, 4.0, ds::with_alpha(color, 0.2 * ra), [0.0, 1.0, row.w, 0.15], 5);
            ds::panel(actors, Rect::new(row.x, row.y + 3.0, 2.0, row.h - 6.0), 1.0, ds::with_alpha(color, 0.9 * ra), 6);
        }
        if entry.rank == 1 {
            icons::icon(actors, icons::CROWN, x + RANK_X - 5.0, y - 0.5, 10.5, CROWN, ra, 11);
        } else {
            Label::new(&entry.rank.to_string(), ROW_TEXT, ds::TEXT_DIM).bold().alpha(ra).align(Align::Right).fit(RANK_X + 4.0)
                .draw(actors, x + RANK_X, y, 10);
        }
        if let Some((color, icon)) = mark {
            icons::icon(actors, icon, x + MARK_X, y, 9.5, color, ra, 11);
        }
        // The score, in a chip of the type's colour when it is the one to beat.
        let score_color = if entry.is_fail { ds::FAILED } else { tint };
        let score = format!("{:.2}", entry.score / 100.0);
        if next.as_ref().is_some_and(|next| next.row == n) {
            let chip_w = (score.len() as f32).mul_add(5.6, 7.0).min(SCORE_W + 8.0);
            let chip = Rect::new(x + w + 3.5 - chip_w, y - 6.5, chip_w, 13.0);
            ds::panel(actors, chip, 6.5, ds::with_alpha(tint, 0.16 * ra), 6);
            ds::outline(actors, chip, 6.5, ds::hairline(), ds::with_alpha(tint, 0.55 * ra), 7);
        }
        Label::new(&score, ROW_TEXT, score_color).bold().alpha(ra).align(Align::Right)
            .draw(actors, x + w, y, 10);
        grade::draw(actors, row_mark(entry, kind, own), x + w - GRADE_FROM_RIGHT, y, ROW_GRADE, ra, 11);
        let name_color = mark.map_or(ds::TEXT, |(color, _)| color);
        let name_w = w - NAME_X - GRADE_FROM_RIGHT - 9.0;
        Label::new(&entry.name, ROW_TEXT, name_color).alpha(ra).fit(name_w).draw(actors, x + NAME_X, y, 10);
    }
}

/// A jump in rank: a hairline across the row, broken round the number of
/// places skipped and fading out toward both ends.
fn jump(actors: &mut Vec<Actor>, x: f32, y: f32, w: f32, skipped: u32, a: f32) {
    let text = skipped.to_string();
    let half_text = text.len() as f32 * 2.4 + 5.0;
    let mid = x + RANK_X * 0.5 + (w - RANK_X * 0.5) * 0.5;
    let line = ds::hairline();
    let (ly, color) = (ds::snap(0.0, y).1 - line * 0.5, ds::with_alpha(ds::TEXT, 0.16 * a));
    let left = Rect::new(x, ly, mid - half_text - x, line);
    let right = Rect::new(mid + half_text, ly, x + w - mid - half_text, line);
    ds::rounded_fade(actors, left, 0.0, color, [0.0, 0.0, left.w, 1.0], 6);
    ds::rounded_fade(actors, right, 0.0, color, [0.0, 1.0, right.w, 0.0], 6);
    Label::new(&text, 8.5, ds::TEXT_FAINT).bold().alpha(a).align(Align::Center).draw(actors, mid, y, 10);
}

/// Placeholder rows while the board loads; a light passes along them.
fn skeleton(actors: &mut Vec<Actor>, area: Rect, a: f32, shimmer: Option<f32>) {
    const NAMES: [f32; ROWS] = [64.0, 50.0, 58.0, 44.0, 54.0];
    for (n, name_w) in NAMES.into_iter().enumerate() {
        let y = area.y + ROW_H * 0.5 + n as f32 * ROW_H;
        for bar in [
            Rect::new(area.x + RANK_X - 8.0, y - 3.0, 8.0, 6.0),
            Rect::new(area.x + NAME_X, y - 3.0, name_w, 6.0),
            Rect::new(area.x + area.w - 28.0, y - 3.0, 28.0, 6.0),
        ] {
            // The light runs diagonally: each row a little behind the last.
            let light = shimmer.map_or(0.0, |t| {
                let at = (t * 0.7 - n as f32 * 0.06).rem_euclid(1.0).mul_add(area.w + 120.0, area.x - 60.0);
                (-((bar.x + bar.w * 0.5 - at) / 36.0).powi(2)).exp()
            });
            ds::panel(actors, bar, 3.0, ds::with_alpha(ds::TEXT, a * light.mul_add(0.1, 0.07)), 6);
        }
    }
}

/// A board with nothing to list: a mark and a word, centred.
fn notice(actors: &mut Vec<Actor>, area: Rect, icon: Option<&'static str>, text: &str, a: f32) {
    let (cx, cy) = (area.x + area.w * 0.5, area.y + area.h * 0.5);
    match icon {
        Some(icon) => icons::icon(actors, icon, cx, cy - 9.0, 16.0, ds::TEXT_DIM, a * 0.8, 11),
        None => icons::icon(actors, icons::CROWN, cx, cy - 9.0, 18.0, CROWN, a * 0.35, 11),
    }
    Label::new(text, ds::LABEL, ds::TEXT_DIM).alpha(a).align(Align::Center).draw(actors, cx, cy + 10.0, 10);
}

/// A made-up board and own records, for rendering the pane offline.
pub struct Sample {
    pub boards: CachedPlayerLeaderboardData,
    pub own: [Option<Own>; 3],
}

/// A named sample: `ac` (a board personalised around the player, with a
/// rival, two jumps in rank, and a local record that differs from the
/// board's), `top` (the player holds rank one), `gs` (GrooveStats). The
/// ArrowCloud rows carry the server's grades, but for one row per EX and
/// Hard EX board without one; GrooveStats rows carry none.
#[doc(hidden)]
pub fn sample(name: &str) -> Option<Sample> {
    let row = |rank: u32, name: &str, score: f64, is_self: bool, is_rival: bool| LeaderboardEntry {
        rank,
        name: name.to_owned(),
        machine_tag: None,
        score: score * 100.0,
        date: String::new(),
        is_rival,
        is_self,
        is_fail: false,
        server_grade: None,
    };
    let pane = |name: &str, kind: Option<ArrowCloudPaneKind>, is_ex: bool, entries: Vec<LeaderboardEntry>| LeaderboardPane {
        name: name.to_owned(),
        entries,
        is_ex,
        disabled: false,
        personalized: true,
        arrowcloud_kind: kind,
    };
    let own = |percent: f64, grade: Option<Mark>| Some(Own { percent, failed: false, grade });
    // ArrowCloud sends every row's grade; "n/a" stands for a row without
    // one, which is graded from its score.
    let ac = |grade: &str, entry: LeaderboardEntry| LeaderboardEntry {
        server_grade: deadsync_score::ArrowCloudServerGrade::from_server_str(grade),
        ..entry
    };
    let (panes, own) = match name {
        "ac" => (
            vec![
                pane("ArrowCloud", Some(ArrowCloudPaneKind::HardEx), false, vec![
                    ac("Sex", row(1, "Zephyrine", 100.0, false, false)),
                    ac("Tristar", row(2, "PerfectTaste", 97.12, false, true)),
                    ac("Twostar", row(17, "Halcyon", 91.40, false, false)),
                    ac("Twostar", row(18, "samoldenburg", 91.02, true, false)),
                    ac("n/a", row(19, "Kiraboshi", 90.77, false, false)),
                ]),
                pane("ArrowCloud", Some(ArrowCloudPaneKind::Ex), true, vec![
                    ac("Quad", row(1, "Zephyrine", 99.81, false, false)),
                    ac("Tristar", row(2, "Hypersonic Fox", 99.40, false, false)),
                    ac("Tristar", row(9, "PerfectTaste", 98.36, false, true)),
                    ac("Twostar", row(41, "samoldenburg", 96.84, true, false)),
                    ac("n/a", row(42, "Moonbeam_ITG", 96.80, false, false)),
                ]),
                pane("ArrowCloud", Some(ArrowCloudPaneKind::Itg), false, vec![
                    ac("Quad", row(1, "Zephyrine", 100.0, false, false)),
                    ac("Tristar", row(2, "PerfectTaste", 99.62, false, true)),
                    ac("Twostar", row(12, "Halcyon", 98.71, false, false)),
                    ac("Twostar", row(13, "samoldenburg", 98.66, true, false)),
                    ac("Twostar", row(14, "Kiraboshi", 98.40, false, false)),
                ]),
            ],
            // This machine holds a better EX than the board: an unsubmitted
            // play. The board's figure is the one shown.
            [own(91.02, None), own(97.31, None), own(98.66, Some(Mark::Stars(2)))],
        ),
        "top" => (
            vec![
                pane("ArrowCloud", Some(ArrowCloudPaneKind::Ex), true, vec![
                    ac("Quad", row(1, "samoldenburg", 99.92, true, false)),
                    ac("Quad", row(2, "Zephyrine", 99.81, false, true)),
                    ac("Tristar", row(3, "Hypersonic Fox", 99.40, false, false)),
                    ac("Twostar", row(4, "Moonbeam_ITG", 98.02, false, false)),
                    ac("n/a", row(5, "Kiraboshi", 97.77, false, false)),
                ]),
                pane("ArrowCloud", Some(ArrowCloudPaneKind::Itg), false, vec![
                    ac("Quad", row(1, "samoldenburg", 100.0, true, false)),
                    ac("Quad", row(2, "Zephyrine", 100.0, false, true)),
                    ac("Tristar", row(3, "Hypersonic Fox", 99.95, false, false)),
                    ac("Tristar", row(4, "Moonbeam_ITG", 99.31, false, false)),
                    ac("Star", row(5, "Kiraboshi", 97.10, false, false)),
                ]),
            ],
            [None, own(99.92, Some(Mark::Stars(4))), own(100.0, Some(Mark::Stars(4)))],
        ),
        // Never played: the board lists others; the machine holds a 0.00
        // placeholder, which must not read as a play.
        "new" => (
            vec![pane("ArrowCloud", Some(ArrowCloudPaneKind::Ex), true, vec![
                ac("Quad", row(1, "Zephyrine", 99.81, false, false)),
                ac("Tristar", row(2, "Hypersonic Fox", 99.40, false, false)),
                ac("Tristar", row(6, "PerfectTaste", 99.01, false, true)),
            ])],
            [None, own(0.0, None), None],
        ),
        "gs" => (
            vec![
                pane("GrooveStats", None, true, vec![
                    row(1, "Zephyrine", 98.70, false, false),
                    row(2, "Hypersonic Fox", 97.12, false, false),
                    row(3, "Kiraboshi", 93.04, false, true),
                    row(4, "samoldenburg", 90.11, true, false),
                    row(5, "Moonbeam_ITG", 88.02, false, false),
                ]),
                pane("GrooveStats", None, false, vec![
                    row(1, "Zephyrine", 99.40, false, false),
                    row(2, "Hypersonic Fox", 97.80, false, false),
                    row(3, "Kiraboshi", 95.12, false, true),
                    row(4, "samoldenburg", 93.85, true, false),
                    LeaderboardEntry { is_fail: true, ..row(5, "Moonbeam_ITG", 81.20, false, false) },
                ]),
            ],
            [None, own(90.11, None), own(93.85, Some(Mark::Letter("S")))],
        ),
        _ => return None,
    };
    Some(Sample {
        boards: CachedPlayerLeaderboardData::ready(PlayerLeaderboardData {
            panes,
            srpg_self_score: None,
            itl_self_score: None,
            itl_self_rank: None,
        }),
        own,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(rank: u32, score: f64, is_self: bool, is_rival: bool) -> LeaderboardEntry {
        LeaderboardEntry {
            rank,
            name: format!("P{rank}"),
            machine_tag: None,
            score,
            date: String::new(),
            is_rival,
            is_self,
            is_fail: false,
            server_grade: None,
        }
    }

    fn pane(name: &str, kind: Option<ArrowCloudPaneKind>, is_ex: bool) -> LeaderboardPane {
        LeaderboardPane {
            name: name.to_owned(),
            entries: Vec::new(),
            is_ex,
            disabled: false,
            personalized: false,
            arrowcloud_kind: kind,
        }
    }

    fn own(percent: f64, failed: bool) -> Option<Own> {
        Some(Own { percent, failed, grade: None })
    }

    #[test]
    fn choose_keeps_a_pick_that_exists() {
        assert_eq!(choose(&Kind::ALL, Some(Kind::Itg)), Some(Kind::Itg));
    }

    #[test]
    fn choose_prefers_ex_then_hard_ex_then_itg() {
        assert_eq!(choose(&Kind::ALL, None), Some(Kind::Ex));
        assert_eq!(choose(&[Kind::HardEx, Kind::Itg], None), Some(Kind::HardEx));
        assert_eq!(choose(&[Kind::Itg], Some(Kind::HardEx)), Some(Kind::Itg));
        assert_eq!(choose(&[], Some(Kind::Ex)), None);
    }

    #[test]
    fn arrowcloud_boards_win_and_skip_golf_and_disabled() {
        let mut disabled = pane("ArrowCloud", Some(ArrowCloudPaneKind::Itg), false);
        disabled.disabled = true;
        let panes = vec![
            pane("GrooveStats", None, true),
            pane("ArrowCloud", Some(ArrowCloudPaneKind::Ex), true),
            pane("ArrowCloud", Some(ArrowCloudPaneKind::HardEx), false),
            pane(deadsync_score::GOLF_LEADERBOARD_PANE_NAME, Some(ArrowCloudPaneKind::Golf), false),
            disabled,
        ];
        let (service, boards) = service_boards(&panes).expect("boards");
        assert_eq!(service, Service::ArrowCloud);
        let kinds: Vec<Kind> = boards.iter().map(|(k, _)| *k).collect();
        assert_eq!(kinds, vec![Kind::HardEx, Kind::Ex]);
    }

    #[test]
    fn groovestats_alone_offers_ex_and_itg() {
        let panes = vec![pane("GrooveStats", None, true), pane("GrooveStats", None, false), pane("SRPG", None, false)];
        let (service, boards) = service_boards(&panes).expect("boards");
        assert_eq!(service, Service::GrooveStats);
        assert_eq!(boards.iter().map(|(k, _)| *k).collect::<Vec<_>>(), vec![Kind::Ex, Kind::Itg]);
    }

    #[test]
    fn target_is_the_next_player_up() {
        let entries = [entry(1, 9900.0, false, false), entry(2, 9850.0, false, false), entry(3, 9800.0, true, false)];
        let next = target(&entries, None).expect("target");
        assert_eq!(next.row, 1);
        assert!((next.gap - 0.5).abs() < 1e-9);
    }

    #[test]
    fn target_prefers_the_nearest_rival_above() {
        let entries = [
            entry(1, 9950.0, false, true),
            entry(2, 9900.0, false, true),
            entry(3, 9850.0, false, false),
            entry(4, 9800.0, true, false),
            entry(5, 9700.0, false, true),
        ];
        assert_eq!(target(&entries, None).map(|t| t.row), Some(1));
    }

    #[test]
    fn target_uses_own_score_when_off_the_board() {
        let entries = [entry(1, 9950.0, false, false), entry(2, 9900.0, false, false)];
        assert_eq!(target(&entries, Some(9920.0)).map(|t| t.row), Some(0));
        assert_eq!(target(&entries, Some(9990.0)), None, "nobody shown is ahead");
        assert_eq!(target(&entries, None), None, "no score, no target");
    }

    #[test]
    fn best_takes_the_higher_pass() {
        let local = own(91.0, false);
        let online = own(93.5, false);
        assert_eq!(best([local, online]), online);
        assert_eq!(best([None, local]), local);
        assert_eq!(best([None, None]), None);
        assert_eq!(best([own(95.0, true), local]), local, "a failed score does not beat a pass");
        assert_eq!(best([own(95.0, true), None]), own(95.0, true));
    }

    #[test]
    fn the_board_row_is_the_ring() {
        let sample = sample("ac").expect("sample");
        let pane = Pane { boards: Some(&sample.boards), asked: true, own: &sample.own, pick: Some(Kind::Ex) };
        let r = pane.resolve();
        assert!(r.loaded);
        let standing = r.standing.expect("standing");
        assert!(same_score(standing.percent, 96.84), "the board's 96.84 wins over the local 97.31");
        // Off the board, the player's own record stands.
        let none: [Option<Own>; 3] = [None, own(97.31, false), None];
        let pane = Pane { boards: None, asked: true, own: &none, pick: Some(Kind::Ex) };
        assert!(same_score(pane.resolve().standing.expect("own").percent, 97.31));
        assert!(pane.tabs().is_empty(), "no tabs before the boards arrive");
        let new = super::sample("new").expect("sample");
        let pane = Pane { boards: Some(&new.boards), asked: true, own: &new.own, pick: Some(Kind::Ex) };
        assert!(pane.resolve().standing.is_none(), "a 0.00 placeholder is not a play");
    }

    #[test]
    fn row_grades_come_from_what_the_score_settles() {
        assert_eq!(row_mark(&entry(1, 10000.0, false, false), Kind::Itg, None), Mark::Stars(4));
        assert_eq!(row_mark(&entry(1, 9866.0, false, false), Kind::Itg, None), Mark::Stars(2));
        assert_eq!(row_mark(&entry(1, 9400.0, false, false), Kind::Itg, None), Mark::Letter("S+"));
        assert_eq!(row_mark(&entry(1, 9399.0, false, false), Kind::Itg, None), Mark::Letter("S"));
        assert_eq!(row_mark(&entry(1, 10000.0, false, false), Kind::Ex, None), Mark::Stars(5));
        assert_eq!(row_mark(&entry(1, 10000.0, false, false), Kind::HardEx, None), Mark::Stars(6));
        let failed = LeaderboardEntry { is_fail: true, ..entry(1, 9000.0, false, false) };
        assert_eq!(row_mark(&failed, Kind::Ex, None), Mark::Failed);
    }

    #[test]
    fn every_row_has_a_grade_and_the_server_grade_wins() {
        use deadsync_score::ArrowCloudServerGrade as G;
        let graded = |grade, e: LeaderboardEntry| LeaderboardEntry { server_grade: Some(grade), ..e };
        // The server's grade is the ITG grade even on an EX board.
        assert_eq!(row_mark(&graded(G::Tristar, entry(1, 9790.0, false, false)), Kind::Ex, None), Mark::Stars(3));
        assert_eq!(row_mark(&graded(G::SPlus, entry(1, 9100.0, false, false)), Kind::HardEx, None), Mark::Letter("S+"));
        assert_eq!(row_mark(&graded(G::Quint, entry(1, 10000.0, false, false)), Kind::HardEx, None), Mark::Stars(5));
        // Without one, an EX row below perfect reads its score on ITG's scale.
        assert_eq!(Mark::settled(&entry(1, 9990.0, false, false), Kind::Ex), None, "EX alone does not set the ITG grade");
        assert_eq!(row_mark(&entry(1, 9990.0, false, false), Kind::Ex, None), Mark::Stars(3));
        assert_eq!(row_mark(&entry(1, 9011.0, false, false), Kind::HardEx, None), Mark::Letter("S-"));
        // The player's own row takes their record's grade before the estimate,
        // but never over the server's.
        let mine = Some(Own { percent: 96.84, failed: false, grade: Some(Mark::Stars(2)) });
        assert_eq!(row_mark(&entry(4, 9684.0, true, false), Kind::Ex, mine), Mark::Stars(2));
        assert_eq!(row_mark(&graded(G::Star, entry(4, 9684.0, true, false)), Kind::Ex, mine), Mark::Stars(1));
        assert_eq!(row_mark(&entry(4, 9684.0, false, false), Kind::Ex, mine), Mark::Stars(1), "only the player's row");
    }

    #[test]
    fn the_ring_shows_the_rows_grade() {
        for (name, kinds) in [("ac", &Kind::ALL[..]), ("top", &[Kind::Ex, Kind::Itg][..]), ("gs", &[Kind::Ex, Kind::Itg][..])] {
            let sample = sample(name).expect("sample");
            for &kind in kinds {
                let pane = Pane { boards: Some(&sample.boards), asked: true, own: &sample.own, pick: Some(kind) };
                let r = pane.resolve();
                let Body::Rows(entries) = r.body else { panic!("{name} {kind:?}: rows") };
                let mine = entries.iter().find(|e| e.is_self).expect("self row");
                let own = sample.own[kind.index()];
                assert_eq!(r.standing.and_then(|o| o.grade), Some(row_mark(mine, kind, own)), "{name} {kind:?}");
            }
        }
        // Off the board, the player's record is graded the same way.
        let none: [Option<Own>; 3] = [None, own(97.31, false), None];
        let pane = Pane { boards: None, asked: true, own: &none, pick: Some(Kind::Ex) };
        assert_eq!(pane.resolve().standing.and_then(|o| o.grade), Some(Mark::Stars(1)));
    }

    #[test]
    fn jumps_open_a_gap_carrying_the_count() {
        let entries = [entry(1, 0.0, false, false), entry(2, 0.0, false, false), entry(9, 0.0, false, false), entry(10, 0.0, false, false)];
        let layout = row_layout(&entries, 90.0);
        assert_eq!(layout.iter().map(|(_, s)| *s).collect::<Vec<_>>(), vec![None, None, Some(6), None]);
        assert!(layout[2].0 - layout[1].0 > layout[1].0 - layout[0].0);
        // Five rows and four jumps still fit.
        let crowded = [1, 3, 5, 7, 9].map(|r| entry(r, 0.0, false, false));
        let layout = row_layout(&crowded, 90.0);
        let row_h = layout[1].0 - layout[0].0 - 4.0;
        assert!(layout.last().expect("rows").0 + row_h * 0.5 <= 90.0 + 1e-3);
    }
}
