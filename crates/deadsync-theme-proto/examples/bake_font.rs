//! Bake a TTF/OTF into the engine's bitmap font format (an `.ini` of metrics
//! plus a uniform-grid PNG), since the engine has no vector font support.
//!
//! Usage:
//!   cargo run -p deadsync-theme-proto --example bake_font -- \
//!       <font.ttf> <out-dir> <name> [--wght N] [--wdth N] [--size PX] [--scale N] [--em PX]
//!
//! Metrics are written in authored pixels; the PNG is `scale` times larger and
//! carries a `(res WxH)` hint so text stays sharp when the 480p canvas is
//! scaled up. `--em PX` sets the scale so the sheet's em is `PX` pixels
//! (a fractional scale, rounded so cells stay whole pixels). Proto bakes each
//! UI face once per em in `design::FONT_TIERS` with identical metrics, and
//! draws each label from the sheet whose em is nearest above its size on the
//! screen, so glyphs are never minified more than one tier step:
//!
//!   for em in 16 22 30 40 54 74 100; do
//!     cargo run -p deadsync-theme-proto --example bake_font -- \
//!       Outfit[wght].ttf "assets/fonts/proto/outfit-500-$em" "outfit 500 $em" --wght 500 --em $em
//!   done Digits use the font's tabular figures (`tnum`) when it has
//! them, and otherwise share one advance, so numbers do not jitter.

use ab_glyph::{Font, FontVec, GlyphId, PxScale, ScaleFont, VariableFont, point};
use std::fmt::Write as _;
use std::path::PathBuf;

const COLS: u32 = 16;
/// Printable ASCII, then a few typographic extras mapped individually.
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

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: bake_font <font> <out-dir> <name> [--wght N] [--wdth N] [--size PX] [--scale N] [--em PX]";
    let font_path = PathBuf::from(args.next().ok_or(usage)?);
    let out_dir = PathBuf::from(args.next().ok_or(usage)?);
    let name = args.next().ok_or(usage)?;
    let mut wdth: Option<f32> = None;
    let (mut wght, mut size, mut scale, mut em) = (None, 44.0_f32, 3.0_f32, None);
    while let Some(flag) = args.next() {
        let value = args.next().ok_or(usage)?;
        match flag.as_str() {
            "--wght" => wght = Some(value.parse::<f32>()?),
            "--wdth" => wdth = Some(value.parse::<f32>()?),
            "--size" => size = value.parse()?,
            "--scale" => scale = value.parse()?,
            "--em" => em = Some(value.parse::<f32>()?),
            _ => return Err(usage.into()),
        }
    }

    let bytes = std::fs::read(&font_path)?;
    let face = ttf_parser::Face::parse(&bytes, 0)?;
    let mut font = FontVec::try_from_vec(bytes.clone())?;
    if let Some(wght) = wght {
        font.set_variation(b"wght", wght);
    }
    if let Some(wdth) = wdth {
        font.set_variation(b"wdth", wdth);
    }
    let chars: Vec<char> = (' '..='~').chain(EXTRA).collect();
    let rows = (chars.len() as u32).div_ceil(COLS);

    // Authored metrics. The cell leaves room around the tallest/widest glyph
    // so antialiased edges never reach a neighbouring cell.
    let authored = font.as_scaled(PxScale::from(size));
    let ascent = authored.ascent();
    let descent = authored.descent();
    let cell = ((ascent - descent) * 1.3).ceil() as u32;
    let baseline = ((cell as f32 - (ascent - descent)) * 0.5 + ascent).round();
    let cap_height = font
        .outline_glyph(font.glyph_id('H').with_scale(PxScale::from(size)))
        .map_or(ascent, |g| g.px_bounds().height());
    let glyph_for = |c: char| {
        let id = font.glyph_id(c);
        if c.is_ascii_digit() { tabular_glyph(&face, id).unwrap_or(id) } else { id }
    };
    let digit_advance = ('0'..='9')
        .map(|c| authored.h_advance(glyph_for(c)))
        .fold(0.0_f32, f32::max)
        .round();

    if let Some(em) = em {
        scale = em / size;
    }
    // Whole-pixel cells keep every glyph on the sheet's grid.
    let cell_px = (cell as f32 * scale).round().max(1.0) as u32;
    let scale = cell_px as f32 / cell as f32;
    let real = PxScale::from(size * scale);
    let (width, height) = (COLS * cell_px, rows * cell_px);
    let mut image = deadlib_image::RgbaImage::from_pixel(width, height, deadlib_image::Rgba([255, 255, 255, 0]));
    let mut widths = String::new();

    for (index, c) in chars.iter().copied().enumerate() {
        let id = glyph_for(c);
        let natural = authored.h_advance(id);
        let advance = if c.is_ascii_digit() { digit_advance } else { natural.round() };
        writeln!(widths, "{index}={advance}")?;

        // The engine shows `advance` pixels centred in the cell, so place the
        // glyph origin where that box starts; digits are centred in theirs.
        let cell_x = (index as u32 % COLS * cell_px) as f32;
        let cell_y = (index as u32 / COLS * cell_px) as f32;
        let box_left = (cell as f32 - advance) * 0.5 + (advance - natural) * 0.5;
        let glyph = id.with_scale_and_position(
            real,
            // The baseline sits on a texel edge, so a label that puts it on a
            // device pixel edge gets crisp letter bottoms.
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

    std::fs::create_dir_all(&out_dir)?;
    let mut ini = String::new();
    writeln!(ini, "# Generated by `cargo run -p deadsync-theme-proto --example bake_font`.")?;
    writeln!(ini, "# Source: {}", font_path.file_name().unwrap_or_default().to_string_lossy())?;
    writeln!(ini, "[common]")?;
    writeln!(ini, "Baseline={baseline}")?;
    writeln!(ini, "Top={}", (baseline - cap_height).round())?;
    writeln!(ini, "LineSpacing={}", (ascent - descent + authored.line_gap()).round())?;
    writeln!(ini, "AdvanceExtraPixels=0")?;
    writeln!(ini, "DrawExtraPixelsLeft=3")?;
    writeln!(ini, "DrawExtraPixelsRight=3")?;
    writeln!(ini, "TextureHints=mipmaps clamp")?;
    writeln!(ini, "\n[main]")?;
    writeln!(ini, "range unicode #0020-007E=0")?;
    for (offset, c) in EXTRA.iter().enumerate() {
        writeln!(ini, "map U+{:04X}={}", *c as u32, 95 + offset)?;
    }
    ini.push_str(&widths);
    std::fs::write(out_dir.join(format!("{name}.ini")), ini)?;
    let png = format!("{name} {COLS}x{rows} (res {}x{}).png", COLS * cell, rows * cell);
    deadlib_image_io::save_png(&out_dir.join(&png), &image)?;
    println!("{name}: cell {cell}px authored, {width}x{height} texture, baseline {baseline}");
    Ok(())
}
