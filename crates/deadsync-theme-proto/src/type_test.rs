//! Type specimen: candidate fonts drawn by the engine itself, so spacing is
//! judged with its real limits (whole-pixel advances, no kerning).

use crate::{ProtoEffect, ProtoScreen};
use deadlib_present::actors::Actor;
use deadsync_input::{InputEvent, VirtualAction};
use deadsync_theme::ThemeEffect;

pub fn handle_input(ev: &InputEvent) -> ProtoEffect {
    use VirtualAction as A;
    if ev.pressed && matches!(ev.action, A::p1_back | A::p2_back | A::p1_start | A::p2_start) {
        return ThemeEffect::Navigate(ProtoScreen::Title);
    }
    ThemeEffect::None
}

/// Number-font candidates, numbered so they can be named in feedback.
const FACES: [(&str, &str); 18] = [
    (" 1  Outfit (now)", "num-outfit"),
    (" 2  Oxanium", "num-oxanium"),
    (" 3  Saira Expanded", "num-saira-wide"),
    (" 4  Saira Condensed", "num-saira-narrow"),
    (" 5  Teko", "num-teko"),
    (" 6  Bebas Neue", "num-bebas"),
    (" 7  Unbounded", "num-unbounded"),
    (" 8  Russo One", "num-russo"),
    (" 9  Michroma", "num-michroma"),
    ("10  Tomorrow", "num-tomorrow"),
    ("11  Exo 2", "num-exo2"),
    ("12  Azeret Mono", "num-azeret"),
    ("13  Archivo Expanded", "num-archivo-wide"),
    ("14  Kanit", "num-kanit"),
    ("15  Big Shoulders", "num-bigshoulders"),
    ("16  Chakra Petch", "num-chakra"),
    ("17  Orbitron", "num-orbitron"),
    ("18  Barlow Condensed", "num-barlowcond"),
];

pub fn push_actors(actors: &mut Vec<Actor>) {
    use crate::design::{self as ds, Label};
    let rows = 6;
    let (cell_w, cell_h) = (270.0, 74.0);
    for (n, (name, face)) in FACES.into_iter().enumerate() {
        let (column, row) = (n / rows, n % rows);
        let x = 26.0 + column as f32 * cell_w;
        let y = 16.0 + row as f32 * cell_h;
        Label::new(name, 10.0, ds::TEXT_DIM).draw(actors, x, y + 6.0, 10);
        Label::new("97.31", 30.0, ds::TEXT).font(face).draw(actors, x, y + 30.0, 10);
        Label::new("1,284  11.9  +1.24", 12.0, ds::TEXT).font(face).draw(actors, x, y + 56.0, 10);
        Label::new("-0.48%", 16.0, [0.13, 0.8, 0.91]).font(face).align(ds::Align::Right)
            .draw(actors, x + cell_w - 30.0, y + 30.0, 10);
    }
}

/// Icon specimen: every icon with its key, a size ramp on dark and on light,
/// colours, and icons beside Outfit at matching sizes to judge stroke weight.
/// Drawn by `examples/render_screen.rs icons`.
pub fn push_icon_sheet(actors: &mut Vec<Actor>) {
    use crate::design::{self as ds, Label, Rect};
    use crate::icons::{self, icon};
    const LIGHT_BG: [f32; 4] = [0.94, 0.945, 0.955, 1.0];
    const INK: ds::Rgb = [0.11, 0.12, 0.16];
    const INK_DIM: ds::Rgb = [0.38, 0.41, 0.48];
    const GOLD: ds::Rgb = ds::JUDGMENTS[2];

    // Every icon at 16 px with its key.
    for (n, key) in icons::keys().enumerate() {
        let (column, row) = (n % 8, n / 8);
        let (x, y) = (18.0 + column as f32 * 105.0, 16.0 + row as f32 * 25.0);
        icon(actors, key, x, y, 16.0, ds::TEXT, 1.0, 10);
        let name = key.rsplit('/').next().unwrap_or(key);
        Label::new(name, 10.0, ds::TEXT_DIM).draw(actors, x + 14.0, y, 10);
    }

    // Size ramp, dark half then light half.
    let half = 427.0;
    ds::rounded(actors, Rect::new(half, 138.0, half, 342.0), 0.0, LIGHT_BG, 5);
    let sizes = [8.0, 11.0, 16.0, 24.0, 32.0, 48.0, 64.0];
    for (side, (ink, dim)) in [(ds::TEXT, ds::TEXT_DIM), (INK, INK_DIM)].into_iter().enumerate() {
        let left = side as f32 * half;
        for (row, key) in [icons::SWORDS, icons::SETTINGS].into_iter().enumerate() {
            let cy = 182.0 + row as f32 * 72.0;
            let mut x = left + 16.0;
            for size in sizes {
                icon(actors, key, x + size * 0.5, cy, size, ink, 1.0, 10);
                x += size + 12.0;
            }
        }
        for (i, size) in sizes.into_iter().enumerate() {
            let x = left + 16.0 + sizes[..i].iter().map(|s| s + 12.0).sum::<f32>() + size * 0.5;
            Label::new(&format!("{size}"), 9.0, dim).align(ds::Align::Center).draw(actors, x, 300.0, 10);
        }

        // Colours, on each ground.
        let colours = [ds::ACCENT, ds::JUDGMENTS[0], GOLD, ds::JUDGMENTS[3], ds::FAILED, dim];
        let keys = [icons::STAR, icons::BPM, icons::CROWN, icons::CHECK, icons::FAIL, icons::OFFLINE];
        for (i, (colour, key)) in colours.into_iter().zip(keys).enumerate() {
            let x = left + 24.0 + i as f32 * 30.0;
            icon(actors, key, x, 326.0, 16.0, colour, 1.0, 10);
            icon(actors, key, x + 200.0, 326.0, 11.0, colour, 1.0, 10);
        }

        // Beside text: icon a little larger than the text's size.
        let mut y = 360.0;
        for size in [10.0, 13.0, 16.0, 20.0] {
            let icon_size = size * 1.15;
            let x = left + 16.0;
            icon(actors, icons::PERSON, x + icon_size * 0.5, y, icon_size, ink, 1.0, 10);
            Label::new("samoldenburg", size, ink).draw(actors, x + icon_size + size * 0.35, y, 10);
            let x = left + 16.0 + size * 9.5;
            icon(actors, icons::SWORDS, x + icon_size * 0.5, y, icon_size, ink, 1.0, 10);
            Label::new("97.31", size, ink).draw(actors, x + icon_size + size * 0.35, y, 10);
            let x = left + 16.0 + size * 14.5;
            icon(actors, icons::STEPS, x + icon_size * 0.5, y, icon_size, dim, 1.0, 10);
            Label::new("1,284", size, dim).draw(actors, x + icon_size + size * 0.35, y, 10);
            y += size * 1.2 + 12.0;
        }
    }
}
