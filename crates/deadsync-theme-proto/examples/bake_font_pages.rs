//! Bake a TTF/OTF into the engine's bitmap font format like `bake_font`, but
//! for an explicit character set split over as many texture pages as it
//! needs, so large scripts (CJK, Hangul) fit under a texture size limit.
//!
//! Usage:
//!   cargo run -p deadsync-theme-proto --example bake_font_pages -- \
//!       <font> <out-dir> <name> [--chars FILE] [--wght N] [--wdth N] [--size PX] [--em PX]
//!       [--max-texture PX] [--face N]
//!
//! The sheet always starts with printable ASCII and `bake_font`'s typographic
//! extras (so frame 0 is the space, which the engine uses as the default
//! glyph), then every other character of `--chars` (a UTF-8 text file) the
//! font has. Characters the font lacks are listed on stderr and left out, so
//! a fallback font in the chain can supply them. Metrics follow `bake_font`
//! (authored at `--size`, 44 px by default; one cell size for every page);
//! a font baked at a smaller `--size` than the face it falls back from
//! draws proportionally smaller, which is how a CJK face is balanced
//! against a Latin one.
//!
//! Pages are `<name> [pNN] CxR (res WxH).png`, each mapped with `map U+XXXX`
//! lines and per-frame widths in its own `[pNN]` section.

use ab_glyph::{Font, FontVec, GlyphId, PxScale, ScaleFont, VariableFont, point};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::PathBuf;

const EXTRA: [char; 10] = ['\u{2013}', '\u{2014}', '\u{2026}', '\u{00B7}', '\u{00D7}', '\u{2022}',
    '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}'];

/// The glyph a font's `tnum` feature substitutes for `glyph`, if any.
fn tabular_glyph(face: &ttf_parser::Face<'_>, glyph: GlyphId) -> Option<GlyphId> {
    use ttf_parser::gsub::{SingleSubstitution, SubstitutionSubtable};
    let gsub = face.tables().gsub?;
    let source = ttf_parser::GlyphId(glyph.0);
    let tnum = ttf_parser::Tag::from_bytes(b"tnum");
    for feature in gsub.features.into_iter().filter(|f| f.tag == tnum) {
        for index in feature.lookup_indices {
            let Some(lookup) = gsub.lookups.get(index) else {
                continue;
            };
            for subtable in lookup.subtables.into_iter::<SubstitutionSubtable>() {
                let SubstitutionSubtable::Single(single) = subtable else {
                    continue;
                };
                let out = match single {
                    SingleSubstitution::Format1 { coverage, delta } => coverage
                        .get(source)
                        .map(|_| ttf_parser::GlyphId(source.0.wrapping_add_signed(delta))),
                    SingleSubstitution::Format2 { coverage, substitutes } => {
                        coverage.get(source).and_then(|i| substitutes.get(i))
                    }
                };
                if let Some(out) = out {
                    return Some(GlyphId(out.0));
                }
            }
        }
    }
    None
}

#[allow(clippy::too_many_lines)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: bake_font_pages <font> <out-dir> <name> [--chars FILE] [--wght N] [--wdth N] \
        [--size PX] [--em PX] [--max-texture PX] [--face N]";
    let font_path = PathBuf::from(args.next().ok_or(usage)?);
    let out_dir = PathBuf::from(args.next().ok_or(usage)?);
    let name = args.next().ok_or(usage)?;
    let (mut wght, mut wdth, mut em, mut chars_file) = (None, None, None, None);
    let (mut size, mut max_texture, mut face_index) = (44.0_f32, 4096_u32, 0_u32);
    while let Some(flag) = args.next() {
        let value = args.next().ok_or(usage)?;
        match flag.as_str() {
            "--chars" => chars_file = Some(PathBuf::from(value)),
            "--wght" => wght = Some(value.parse::<f32>()?),
            "--wdth" => wdth = Some(value.parse::<f32>()?),
            "--size" => size = value.parse()?,
            "--em" => em = Some(value.parse::<f32>()?),
            "--max-texture" => max_texture = value.parse()?,
            "--face" => face_index = value.parse()?,
            _ => return Err(usage.into()),
        }
    }

    let bytes = std::fs::read(&font_path)?;
    let face = ttf_parser::Face::parse(&bytes, face_index)?;
    let mut font = FontVec::try_from_vec_and_index(bytes.clone(), face_index)?;
    if let Some(wght) = wght {
        font.set_variation(b"wght", wght);
    }
    if let Some(wdth) = wdth {
        font.set_variation(b"wdth", wdth);
    }

    let mut chars: Vec<char> = (' '..='~').chain(EXTRA).collect();
    let mut seen: HashSet<char> = chars.iter().copied().collect();
    let mut missing = String::new();
    if let Some(path) = chars_file {
        for c in std::fs::read_to_string(path)?.chars() {
            if c.is_control() || !seen.insert(c) {
                continue;
            }
            if font.glyph_id(c).0 == 0 {
                missing.push(c);
            } else {
                chars.push(c);
            }
        }
    }

    let authored = font.as_scaled(PxScale::from(size));
    let ascent = authored.ascent();
    let descent = authored.descent();
    let glyph_for = |c: char| {
        let id = font.glyph_id(c);
        if c.is_ascii_digit() { tabular_glyph(&face, id).unwrap_or(id) } else { id }
    };
    let widest = chars.iter().map(|&c| authored.h_advance(glyph_for(c))).fold(0.0_f32, f32::max);
    // As `bake_font`, but never narrower than the widest glyph plus the
    // engine's 3 px draw margins on each side.
    let cell = ((ascent - descent) * 1.3).max(widest + 8.0).ceil() as u32;
    let baseline = ((cell as f32 - (ascent - descent)) * 0.5 + ascent).round();
    let cap_height = font
        .outline_glyph(font.glyph_id('H').with_scale(PxScale::from(size)))
        .map_or(ascent, |g| g.px_bounds().height());
    let digit_advance = ('0'..='9')
        .map(|c| authored.h_advance(glyph_for(c)))
        .fold(0.0_f32, f32::max)
        .round();

    let scale = em.map_or(3.0, |em| em / size);
    let cell_px = (cell as f32 * scale).round().max(1.0) as u32;
    let scale = cell_px as f32 / cell as f32;
    let real = PxScale::from(size * scale);
    let cols = (max_texture / cell_px).clamp(1, 64);
    let rows_max = (max_texture / cell_px).max(1);
    let per_page = (cols * rows_max) as usize;

    std::fs::create_dir_all(&out_dir)?;
    let mut ini = String::new();
    writeln!(ini, "# Generated by `cargo run -p deadsync-theme-proto --example bake_font_pages`.")?;
    writeln!(ini, "# Source: {}", font_path.file_name().unwrap_or_default().to_string_lossy())?;
    writeln!(ini, "[common]")?;
    writeln!(ini, "Baseline={baseline}")?;
    writeln!(ini, "Top={}", (baseline - cap_height).round())?;
    writeln!(ini, "LineSpacing={}", (ascent - descent + authored.line_gap()).round())?;
    writeln!(ini, "AdvanceExtraPixels=0")?;
    writeln!(ini, "DrawExtraPixelsLeft=3")?;
    writeln!(ini, "DrawExtraPixelsRight=3")?;
    writeln!(ini, "TextureHints=mipmaps clamp")?;

    let mut texture_bytes = 0_u64;
    for (page, page_chars) in chars.chunks(per_page).enumerate() {
        let rows = (page_chars.len() as u32).div_ceil(cols);
        let (width, height) = (cols * cell_px, rows * cell_px);
        let mut image = deadlib_image::RgbaImage::from_pixel(width, height, deadlib_image::Rgba([255, 255, 255, 0]));
        writeln!(ini, "\n[p{page:02}]")?;
        let mut widths = String::new();
        for (index, c) in page_chars.iter().copied().enumerate() {
            let id = glyph_for(c);
            let natural = authored.h_advance(id);
            let advance = if c.is_ascii_digit() { digit_advance } else { natural.round() };
            writeln!(ini, "map U+{:04X}={index}", c as u32)?;
            writeln!(widths, "{index}={advance}")?;
            let cell_x = (index as u32 % cols * cell_px) as f32;
            let cell_y = (index as u32 / cols * cell_px) as f32;
            let box_left = (cell as f32 - advance) * 0.5 + (advance - natural) * 0.5;
            let glyph = id.with_scale_and_position(
                real,
                point(cell_x + box_left * scale, (cell_y + baseline * scale).round()),
            );
            let Some(outline) = font.outline_glyph(glyph) else {
                continue;
            };
            let bounds = outline.px_bounds();
            outline.draw(|x, y, coverage| {
                let px = bounds.min.x as i64 + i64::from(x);
                let py = bounds.min.y as i64 + i64::from(y);
                if px >= 0 && py >= 0 && (px as u32) < width && (py as u32) < height {
                    let alpha = (coverage.clamp(0.0, 1.0) * 255.0).round() as u8;
                    let mut pixel = image.get_pixel(px as u32, py as u32);
                    pixel.0[3] = pixel.0[3].max(alpha);
                    image.put_pixel(px as u32, py as u32, pixel);
                }
            });
        }
        ini.push_str(&widths);
        let png = format!("{name} [p{page:02}] {cols}x{rows} (res {}x{}).png", cols * cell, rows * cell);
        deadlib_image_io::save_png(&out_dir.join(&png), &image)?;
        texture_bytes += u64::from(width) * u64::from(height) * 4;
    }
    std::fs::write(out_dir.join(format!("{name}.ini")), ini)?;
    println!(
        "{name}: {} glyphs, cell {cell}px authored / {cell_px}px texel, {} page(s) of up to {cols}x{rows_max}, {:.1} MiB RGBA",
        chars.len(),
        chars.len().div_ceil(per_page),
        texture_bytes as f64 / 1048576.0
    );
    if !missing.is_empty() {
        eprintln!("{name}: font lacks {} char(s): {missing}", missing.chars().count());
    }
    Ok(())
}
