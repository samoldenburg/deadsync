//! Which of Proto's textures get engine-built mip chains, and how deep.
//!
//! With a chain, a sheet minified on screen is filtered instead of aliasing,
//! so one large font or icon tier can stand in for the smaller ones (see
//! [`crate::design::single_tier`]). Atlases cap their levels so no level
//! averages a neighbouring glyph or icon into a cell: level `k` reaches
//! `2^k` texels past a drawn rectangle, and the tests below measure every
//! sheet's clearance and hold the caps to it.
//!
//! The UI sheets use a level-of-detail bias of -0.5: up to 1.41x
//! minification (the most the size tiers ever minify) they stay on the base
//! level and look exactly as before; beyond that they are filtered.

use deadlib_assets::mipmap::{MipPolicy, atlas_padding_for_levels};

/// Glyph-cache pages: padded for this many levels (8 texels each side).
pub const GLYPH_MIP_LEVELS: u8 = 4;
/// Row-art thumbnails and banners: whole images, so a full chain.
pub const ART_MIP_LEVELS: u8 = deadlib_assets::mipmap::MAX_MIP_LEVELS;

/// Sharper than plain trilinear; see the module docs.
pub const UI_LOD_BIAS: f32 = -0.5;

/// Glyph-cache page keys start with this ([`crate::glyph_cache_config`]).
pub const GLYPH_KEY_PREFIX: &str = "proto/glyphs";

/// Levels for a UI font sheet folder (`ptjp-500`, `ptjp-700-16`, ...), from
/// the clearance its glyphs have (measured by the tests below: the 132 px
/// base sheets have 26 texels, the 16 px tier 4).
fn ui_sheet_levels(folder: &str) -> Option<u8> {
    let tier = folder.strip_prefix("ptjp-500").or_else(|| folder.strip_prefix("ptjp-700"))?;
    let em = match tier.strip_prefix('-') {
        None if tier.is_empty() => return Some(5),
        Some(em) => em.parse::<u16>().ok()?,
        None => return None,
    };
    Some(match em {
        0..=16 => 2,
        17..=30 => 3,
        31..=54 => 4,
        _ => 5,
    })
}

/// Levels for a font sheet key (`fonts/proto/...`); `None` keeps it unmipped.
fn font_levels(key: &str) -> Option<u8> {
    let rest = key.strip_prefix("fonts/proto/")?;
    if let Some(number) = rest.strip_prefix("numbers/") {
        // Outfit and Orbitron ink touches the drawn rectangle: no clearance.
        let face = number.split('/').next()?;
        return (!matches!(face, "outfit" | "orbitron")).then_some(4);
    }
    rest.split('/').find_map(ui_sheet_levels)
}

/// Levels for an icon atlas (`proto/icons/lucide-<tier>.png`): every cell has
/// `icon_set::PAD` = 2 clear texels plus the icon's own margin, 5 texels at
/// the small tiers and 9 or more from 100 px up.
fn icon_levels(key: &str) -> Option<u8> {
    let tier: u32 = key.strip_prefix("proto/icons/lucide-")?.strip_suffix(".png")?.parse().ok()?;
    Some(if tier >= 100 { 4 } else { 3 })
}

/// The mip policy of every texture key a Proto host creates.
#[must_use]
pub fn texture_mip_policy(key: &str) -> MipPolicy {
    if let Some(levels) = font_levels(key).or_else(|| icon_levels(key)) {
        MipPolicy::levels(levels).with_lod_bias(UI_LOD_BIAS)
    } else if key.starts_with(GLYPH_KEY_PREFIX) {
        MipPolicy::levels(GLYPH_MIP_LEVELS).with_lod_bias(UI_LOD_BIAS)
    } else if key.starts_with("host/thumb/")
        || key.starts_with("render-screen/thumb/")
        || key == "render-screen/banner"
        // The 128 px GrooveStats logo shows at 14 canvas px on the board.
        || key == "GrooveStats.png"
    {
        MipPolicy::levels(ART_MIP_LEVELS)
    } else {
        // Simply Love's textures (noteskins, judgments) loaded for gameplay,
        // backdrops (always magnified), generated shapes and sheets with no
        // clearance stay as they are.
        MipPolicy::OFF
    }
}

/// Clear texels the glyph cache leaves around each glyph.
#[must_use]
pub const fn glyph_padding() -> u32 {
    atlas_padding_for_levels(GLYPH_MIP_LEVELS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use deadlib_assets::mipmap::safe_levels_for_padding;
    use deadlib_image::RgbaImage;
    use std::path::{Path, PathBuf};

    /// Faint antialiasing dust below this alpha is not counted as ink.
    const INK: u8 = 4;

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_path_buf()
    }

    /// The fewest clear texels between any of `rects` (texel space, as drawn)
    /// and ink outside it, looking at most `limit` texels out.
    fn clearance(image: &RgbaImage, rects: &[[f32; 4]], limit: i64) -> i64 {
        let (w, h) = (i64::from(image.width()), i64::from(image.height()));
        let mut best = limit;
        for rect in rects {
            let (x0, y0) = (rect[0].floor() as i64, rect[1].floor() as i64);
            let (x1, y1) = (rect[2].ceil() as i64, rect[3].ceil() as i64);
            for y in (y0 - limit).max(0)..(y1 + limit).min(h) {
                for x in (x0 - limit).max(0)..(x1 + limit).min(w) {
                    let dx = if x < x0 { x0 - x } else if x >= x1 { x - x1 + 1 } else { 0 };
                    let dy = if y < y0 { y0 - y } else if y >= y1 { y - y1 + 1 } else { 0 };
                    let d = dx.max(dy);
                    if d == 0 || d > best {
                        continue;
                    }
                    if image.get_pixel(x as u32, y as u32).0[3] >= INK {
                        best = d;
                    }
                }
            }
        }
        best
    }

    /// Levels whose reach (`2^(levels-1)`) stays short of `clearance`.
    fn safe_levels(clearance: i64) -> u8 {
        safe_levels_for_padding(u32::try_from(clearance - 1).unwrap_or(0))
    }

    #[test]
    fn policy_keeps_everything_else_unmipped() {
        assert!(texture_mip_policy("noteskins/dance/cel/Tap Note parts (mipmaps).png").is_off());
        assert!(texture_mip_policy("arrowcloud.png").is_off());
        assert!(texture_mip_policy("host/backdrop/0").is_off());
        assert_eq!(texture_mip_policy("proto/glyphs/page0").max_levels, GLYPH_MIP_LEVELS);
        assert!(glyph_padding() >= atlas_padding_for_levels(GLYPH_MIP_LEVELS));
    }

    #[test]
    fn icon_atlases_do_not_bleed_at_their_mip_levels() {
        use crate::icon_set::{COLUMNS, PAD, SET, TEXTURES, TIERS, cell};
        for (tier, texture) in TIERS.iter().zip(TEXTURES) {
            let path = root().join("assets/graphics").join(texture);
            let image = deadlib_image_io::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let side = cell(*tier) as f32;
            let rects: Vec<[f32; 4]> = (0..SET.len() as u32)
                .map(|i| {
                    let (col, row) = ((i % COLUMNS) as f32, (i / COLUMNS) as f32);
                    let (x, y) = (col * side + PAD as f32, row * side + PAD as f32);
                    [x, y, x + *tier as f32, y + *tier as f32]
                })
                .collect();
            let clear = clearance(&image, &rects, 64);
            let levels = texture_mip_policy(texture).max_levels;
            println!("{texture}: clearance {clear} texels, safe levels {}, policy {levels}", safe_levels(clear));
            assert!(levels > 1 && levels <= safe_levels(clear), "{texture}: {levels} levels bleed");
        }
    }

    #[test]
    fn font_sheets_do_not_bleed_at_their_mip_levels() {
        let roots = vec![root().join("assets")];
        for spec in crate::asset_manifest().fonts {
            let ini = root().join(spec.ini_path);
            if !ini.is_file() {
                continue;
            }
            let data = deadlib_assets::parse_font_with_asset_context(&ini, roots.clone())
                .unwrap_or_else(|e| panic!("{}: {e}", ini.display()));
            let glyphs: Vec<_> = data
                .font
                .glyph_map
                .values()
                .chain(data.font.ascii_glyphs.iter().flatten())
                .collect();
            for path in &data.required_textures {
                let key = deadlib_assets::font_texture_key(path, &roots);
                if !key.starts_with("fonts/proto/") {
                    // Shared fallback sheets (`fonts/Common default`) stay unmipped.
                    assert!(texture_mip_policy(&key).is_off(), "{key}");
                    continue;
                }
                let image = deadlib_image_io::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                let rects: Vec<[f32; 4]> = glyphs
                    .iter()
                    .filter(|glyph| *glyph.texture_key == *key && glyph.size[0] > 0.0)
                    .map(|glyph| glyph.tex_rect)
                    .collect();
                let clear = clearance(&image, &rects, 64);
                let levels = texture_mip_policy(&key).max_levels;
                println!(
                    "{}: clearance {clear} texels, safe levels {}, policy {levels}",
                    spec.name,
                    safe_levels(clear)
                );
                assert!(levels <= safe_levels(clear), "{key}: {levels} levels bleed");
            }
        }
    }
}
