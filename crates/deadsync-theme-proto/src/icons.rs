//! Lucide icons (<https://lucide.dev>, ISC), the set the ArrowCloud site uses,
//! so a rival or your own row carries the same mark in the game and online.
//!
//! The engine draws no vectors and has no mip levels, so the icons are baked
//! offline by `examples/bake_icons.rs` into white-on-transparent atlases, one
//! per size in [`icon_set::TIERS`]. [`icon`] picks the atlas whose cell is the
//! smallest at or above the icon's size in device pixels (the same rule as
//! the font tiers), so it is minified at most 1.4x and its edges keep a clean
//! one-pixel ramp at any window size. Colour is the tint, so any colour works.

use crate::act;
use crate::design::{self as ds, Rgb};
use crate::icon_set::{self, COLUMNS, PAD, ROWS, SET, TEXTURES, TIERS, cell};
use deadlib_present::actors::Actor;

pub use crate::icon_set::{
    ALERT, AWARD, BPM, CALENDAR, CHART, CHECK, CLOCK, CLOUD_OFF, CROWN, DISC, DOWN, FAIL, FLAME, FOLDER, HEART,
    HISTORY, INFO, LEFT, LOADER, MUSIC, NPS, OFFLINE, PACK, PERSON, PLAY, RETRY, RIGHT, SEARCH, SERIES, SETTINGS,
    SPARKLES, STAR, STEPS, SWORDS, TIMER, TROPHY, UP, USERS, WARNING,
};

/// Every icon key, in atlas order.
pub fn keys() -> impl Iterator<Item = &'static str> {
    SET.iter().map(|(key, _)| *key)
}

/// Icons are baked atlases loaded with the theme's assets; none are generated.
pub fn textures() -> Vec<(&'static str, deadlib_image::RgbaImage)> {
    Vec::new()
}

/// The atlas textures, for the theme's asset manifest.
pub fn atlas_assets() -> impl Iterator<Item = deadlib_assets::TextureAssetSpec> {
    TEXTURES.into_iter().map(deadlib_assets::texture_asset)
}

/// The tier to draw an icon `device` pixels wide from.
fn tier_for(device: f32) -> usize {
    if ds::single_tier() {
        return TIERS.len() - 1;
    }
    // A hair of tolerance, so a size that lands on a tier uses it 1:1.
    TIERS.iter().position(|&t| t as f32 >= device * 0.98).unwrap_or(TIERS.len() - 1)
}

/// Draw icon `key` centred on (`x`, `y`), `size` canvas pixels square.
/// Unknown keys draw nothing.
#[allow(clippy::too_many_arguments)]
pub fn icon(actors: &mut Vec<Actor>, key: &'static str, x: f32, y: f32, size: f32, color: Rgb, alpha: f32, z: i16) {
    if alpha <= 0.0 || size <= 0.0 {
        return;
    }
    let Some(index) = SET.iter().position(|(k, _)| *k == key) else {
        return;
    };
    let [sx, sy] = ds::device_scale();
    let tier = tier_for(size * sx.max(sy));
    let side = cell(TIERS[tier]) as f32;
    let (width, height) = (COLUMNS as f32 * side, ROWS as f32 * side);
    let (col, row) = ((index as u32 % COLUMNS) as f32, (index as u32 / COLUMNS) as f32);
    let (pad, inner) = (PAD as f32, TIERS[tier] as f32);
    let (u0, v0) = ((col * side + pad) / width, (row * side + pad) / height);
    let (u1, v1) = (u0 + inner / width, v0 + inner / height);
    // Texel edges on device pixel edges: no extra blur from a half-pixel offset.
    let (left, top) = ds::snap(x - size * 0.5, y - size * 0.5);
    actors.push(act!(sprite(TEXTURES[tier]):
        align(0.0, 0.0): xy(left, top): zoomto(size, size):
        customtexturerect(u0, v0, u1, v1):
        diffuse(color[0], color[1], color[2], alpha): z(z)
    ));
}

/// The Lucide release the atlases were baked from.
pub const LUCIDE_VERSION: &str = icon_set::LUCIDE_VERSION;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_unique() {
        let mut keys: Vec<_> = keys().collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), SET.len());
    }

    #[test]
    fn atlases_fit_the_texture_limit() {
        for tier in TIERS {
            assert!(COLUMNS * cell(tier) <= 2048 && ROWS * cell(tier) <= 2048);
        }
    }

    #[test]
    fn tiers_step_at_most_1_4x() {
        for pair in TIERS.windows(2) {
            assert!(pair[1] as f32 / pair[0] as f32 <= 1.4 + 1e-3);
        }
    }

    /// The baked atlases list the icons in the order this build expects.
    #[test]
    fn baked_manifest_matches_the_set() {
        let manifest = include_str!("../../../assets/graphics/proto/icons/manifest.txt");
        let baked: Vec<(&str, &str)> = manifest
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let mut parts = line.split_whitespace().skip(1);
                Some((parts.next()?, parts.next()?))
            })
            .collect();
        assert_eq!(baked, SET.to_vec(), "re-run examples/bake_icons.rs");
    }
}
