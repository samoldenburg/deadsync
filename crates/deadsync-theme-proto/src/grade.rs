//! Grades, drawn Proto's way: star tiers as clusters of crisp, feathered
//! star meshes, letter tiers in Outfit.
//!
//! Every grade here is the ITG grade (from the ITG money score), as
//! DeadSync's `score_to_grade` and ArrowCloud's grading systems define it.
//! The only exceptions are the top tiers: a 100% EX score earns the quint
//! (five stars) and a 100% Hard EX score the sext (six stars, ArrowCloud
//! only). So a grade can be read off an ITG board's score, but on an EX or
//! Hard EX board only a perfect score says what grade it carries. ArrowCloud
//! sends each row's grade, which settles it; a row without one (GrooveStats'
//! EX board) is graded from its own score on ITG's scale.

use crate::board::Kind;
use crate::design::{self as ds, Align, Label, Rgb};
use deadlib_present::actors::{Actor, SizeSpec};
use deadlib_present::render::{BlendMode, MeshVertex};
use deadsync_score::{ArrowCloudServerGrade, Grade, LeaderboardEntry};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// One to six stars: star, two-star, three-star, quad, quint, sext.
    Stars(u8),
    /// `S+` down to `D`.
    Letter(&'static str),
    Failed,
}

const LETTERS: [&str; 13] = ["S+", "S", "S-", "A+", "A", "A-", "B+", "B", "B-", "C+", "C", "C-", "D"];

/// Stars one to four are gold; the quint and the sext take the colour of
/// the score type that earns them, EX and Hard EX.
const GOLD: Rgb = [1.0, 0.8, 0.3];

impl Mark {
    pub const fn from_grade(grade: Grade) -> Self {
        match grade {
            Grade::Quint => Self::Stars(5),
            Grade::Tier01 => Self::Stars(4),
            Grade::Tier02 => Self::Stars(3),
            Grade::Tier03 => Self::Stars(2),
            Grade::Tier04 => Self::Stars(1),
            Grade::Failed => Self::Failed,
            tier => Self::Letter(LETTERS[tier.to_sprite_state() as usize - 5]),
        }
    }

    pub const fn from_server(grade: ArrowCloudServerGrade) -> Self {
        use ArrowCloudServerGrade as G;
        match grade {
            G::Sex => Self::Stars(6),
            G::Quint => Self::Stars(5),
            G::Quad => Self::Stars(4),
            G::Tristar => Self::Stars(3),
            G::Twostar => Self::Stars(2),
            G::Star => Self::Stars(1),
            G::Failed => Self::Failed,
            letter => Self::Letter(letter.as_str()),
        }
    }

    /// The grade of a board row where it is known: the grade the service
    /// sent with it (`ArrowCloud` grades every row), a fail, any score on an
    /// ITG board, and a perfect score on an EX or Hard EX board.
    pub fn settled(entry: &LeaderboardEntry, kind: Kind) -> Option<Self> {
        if entry.is_fail {
            return Some(Self::Failed);
        }
        if let Some(grade) = entry.server_grade {
            return Some(Self::from_server(grade));
        }
        let perfect = entry.score >= 10000.0;
        match kind {
            Kind::Itg => Some(Self::from_grade(deadsync_score::score_to_grade(entry.score))),
            Kind::Ex => perfect.then_some(Self::Stars(5)),
            Kind::HardEx => perfect.then_some(Self::Stars(6)),
        }
    }

    /// The grade a score of `score` hundredths reads as on a `kind` board
    /// when nothing better is known: a perfect EX or Hard EX score is its
    /// quint or sext, and every other score is graded on ITG's scale. On an
    /// EX or Hard EX board that is an estimate (the row carries no ITG
    /// score), and usually a modest one, as those scores run below ITG's.
    pub fn of_score(score: f64, failed: bool, kind: Kind) -> Self {
        if failed {
            return Self::Failed;
        }
        match kind {
            Kind::Ex if score >= 10000.0 => Self::Stars(5),
            Kind::HardEx if score >= 10000.0 => Self::Stars(6),
            _ => Self::from_grade(deadsync_score::score_to_grade(score)),
        }
    }

    pub const fn color(self) -> Rgb {
        match self {
            Self::Stars(6) => Kind::HardEx.color(),
            Self::Stars(5) => Kind::Ex.color(),
            Self::Stars(_) => GOLD,
            Self::Letter(text) => match text.as_bytes()[0] {
                b'S' => ds::TEXT,
                b'A' => [0.82, 0.85, 0.9],
                _ => ds::TEXT_DIM,
            },
            Self::Failed => ds::FAILED,
        }
    }
}

/// Draw `mark` centred on (`x`, `y`) in a cell `size` canvas pixels tall
/// (stars use a cell a little wider than tall).
pub fn draw(actors: &mut Vec<Actor>, mark: Mark, x: f32, y: f32, size: f32, alpha: f32, z: i16) {
    if alpha <= 0.0 {
        return;
    }
    let color = mark.color();
    match mark {
        Mark::Stars(n) => {
            let (spots, r) = cluster(n);
            for [sx, sy] in spots {
                star(actors, sx.mul_add(size, x), sy.mul_add(size, y), r * size, color, alpha, z);
            }
        }
        Mark::Letter(text) => Label::new(text, size, color).bold().alpha(alpha).align(Align::Center).draw(actors, x, y, z),
        Mark::Failed => Label::new("F", size, color).bold().alpha(alpha).align(Align::Center).draw(actors, x, y, z),
    }
}

/// Star centres in a cell of unit height, and the stars' outer radius.
/// The clusters follow the ITG grade art: a pair, a triangle, a square, a
/// square with a centre star, and two rows of three.
fn cluster(n: u8) -> (Vec<[f32; 2]>, f32) {
    match n {
        1 => (vec![[0.0, 0.03]], 0.42),
        2 => (vec![[-0.31, 0.03], [0.31, 0.03]], 0.28),
        3 => (vec![[0.0, -0.21], [-0.27, 0.23], [0.27, 0.23]], 0.27),
        4 => (vec![[-0.27, -0.23], [0.27, -0.23], [-0.27, 0.25], [0.27, 0.25]], 0.25),
        5 => (vec![[-0.3, -0.27], [0.3, -0.27], [0.0, 0.01], [-0.3, 0.29], [0.3, 0.29]], 0.22),
        _ => (
            vec![[-0.5, -0.22], [0.0, -0.22], [0.5, -0.22], [-0.5, 0.26], [0.0, 0.26], [0.5, 0.26]],
            0.23,
        ),
    }
}

thread_local! {
    static STARS: RefCell<HashMap<(i32, i32), ds::Mesh>> = RefCell::new(HashMap::new());
}

/// One five-pointed star of outer radius `r` centred on (`x`, `y`).
pub fn star(actors: &mut Vec<Actor>, x: f32, y: f32, r: f32, color: Rgb, alpha: f32, z: i16) {
    let feather = ds::hairline();
    let key = ((r * 32.0).round() as i32, (feather * 4096.0).round() as i32);
    let mesh = STARS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() > 256 {
            cache.clear();
        }
        Arc::clone(cache.entry(key).or_insert_with(|| star_mesh(r, feather)))
    });
    let (x, y) = ds::snap(x - r, y - r);
    // The mesh is white; the tint colours it.
    actors.push(Actor::Mesh {
        vertex_color_encoding: Default::default(),
        align: [0.0, 0.0],
        offset: [x, y],
        size: [SizeSpec::Px(r * 2.0), SizeSpec::Px(r * 2.0)],
        tint: ds::with_alpha(color, alpha),
        vertices: mesh,
        visible: true,
        blend: BlendMode::Alpha,
        z,
    });
}

/// A star polygon in a `2r` box, filled from its centre, with a feather one
/// device pixel wide straddling its outline (offset along each corner's
/// mitre, so the ramp is even along every edge).
fn star_mesh(r: f32, feather: f32) -> ds::Mesh {
    const INNER: f32 = 0.47;
    let points: Vec<[f32; 2]> = (0..10)
        .map(|i| {
            let angle = i as f32 * std::f32::consts::PI / 5.0;
            let radius = if i % 2 == 0 { r } else { r * INNER };
            [r + angle.sin() * radius, r - angle.cos() * radius]
        })
        .collect();
    let offset = |d: f32| -> Vec<[f32; 2]> {
        let n = points.len();
        (0..n)
            .map(|i| {
                let (p, prev, next) = (points[i], points[(i + n - 1) % n], points[(i + 1) % n]);
                // Outward normals of the two edges: the ring runs clockwise
                // on screen (y down), so outward is the edge turned
                // anticlockwise. (It was turned the other way, which put
                // the feather inside the solid fill and left hard edges.)
                let normal = |a: [f32; 2], b: [f32; 2]| {
                    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                    let len = dx.hypot(dy).max(1e-6);
                    [dy / len, -dx / len]
                };
                let (n1, n2) = (normal(prev, p), normal(p, next));
                let (mx, my) = (n1[0] + n2[0], n1[1] + n2[1]);
                let len = mx.hypot(my).max(1e-6);
                let (mx, my) = (mx / len, my / len);
                let reach = d / mx.mul_add(n1[0], my * n1[1]).max(0.25);
                [mx.mul_add(reach, p[0]), my.mul_add(reach, p[1])]
            })
            .collect()
    };
    let half = feather * 0.5;
    let (inner, outer) = (offset(-half), offset(half));
    let v = |pos: [f32; 2], a: f32| MeshVertex { pos, color: [1.0, 1.0, 1.0, a] };
    let mut out = Vec::with_capacity(10 * 9);
    let n = inner.len();
    for i in 0..n {
        let j = (i + 1) % n;
        out.extend([v([r, r], 1.0), v(inner[i], 1.0), v(inner[j], 1.0)]);
        out.extend([v(inner[i], 1.0), v(outer[i], 0.0), v(outer[j], 0.0)]);
        out.extend([v(inner[i], 1.0), v(outer[j], 0.0), v(inner[j], 1.0)]);
    }
    out.into()
}

#[cfg(test)]
mod star_tests {
    use super::star_mesh;

    #[test]
    fn the_feather_is_outside_the_fill() {
        let (r, feather) = (10.0, 0.5);
        let mesh = star_mesh(r, feather);
        let reach = |v: &deadlib_present::render::MeshVertex| (v.pos[0] - r).hypot(v.pos[1] - r);
        let far = mesh.iter().map(reach).fold(0.0_f32, f32::max);
        // The outermost points are clear and lie past the star's tips;
        // every solid point lies within them.
        for v in mesh.iter() {
            if (reach(v) - far).abs() < 1e-4 {
                assert_eq!(v.color[3], 0.0);
            }
            if v.color[3] > 0.99 {
                assert!(reach(v) <= r + 1e-3, "a solid point at {:?} is outside the star", v.pos);
            }
        }
        assert!(far > r);
    }
}
