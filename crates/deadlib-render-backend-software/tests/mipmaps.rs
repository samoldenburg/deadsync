//! Mip-chain sampling in the headless software renderer, through the public
//! API the engine uses: textures without a chain draw exactly as before
//! (whatever their sampler's `mipmaps` hint says), and chain textures are
//! filtered when minified.

use deadlib_render_backend_software as software;
use deadlib_render_core::{
    BlendMode, DrawOp, RenderFrame, SamplerDesc, SamplerFilter, SamplerWrap, SpriteInstanceRaw,
    SpriteRun, TextureHandle,
    mipmap::{MAX_MIP_LEVELS, build_mip_chain_rgba8},
};
use deadlib_math::Mat4;
use deadlib_image::{Rgba, RgbaImage};

const SIZE: u32 = 64;

struct One(software::Texture);

impl software::TextureLookup for One {
    fn software_texture(&self, handle: TextureHandle) -> Option<&software::Texture> {
        (handle == 1).then_some(&self.0)
    }
}

fn chain(image: &RgbaImage, levels: u8) -> Vec<RgbaImage> {
    build_mip_chain_rgba8(image.as_raw(), image.width(), image.height(), levels)
        .into_iter()
        .map(|level| RgbaImage::from_raw(level.width, level.height, level.pixels).unwrap())
        .collect()
}

/// `texture` drawn as one sprite `side` pixels square, centred, over `clear`.
fn draw(texture: software::Texture, side: f32, clear: [f32; 4]) -> RgbaImage {
    let s = SIZE as f32;
    // Canvas pixels to clip space, y down.
    let projection = Mat4::from_cols_array(&[
        2.0 / s, 0.0, 0.0, 0.0, 0.0, -2.0 / s, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, 1.0, 0.0, 1.0,
    ]);
    let mut state = software::init_headless(SIZE, SIZE, projection);
    let frame = RenderFrame {
        clear_color: clear,
        render_targets: Vec::new(),
        cameras: Vec::new(),
        sprite_instances: vec![SpriteInstanceRaw {
            center: [SIZE as f32 / 2.0, SIZE as f32 / 2.0, 0.0, 1.0],
            size: [side, side],
            rot_sin_cos: [0.0, 1.0],
            tint: [1.0; 4],
            uv_scale: [1.0, 1.0],
            uv_offset: [0.0, 0.0],
            local_offset: [0.0, 0.0],
            local_offset_rot_sin_cos: [0.0, 1.0],
            edge_fade: [0.0; 4],
            texture_mask: 0.0,
        }],
        mesh_vertices: Vec::new(),
        tmesh_instances: Vec::new(),
        tmesh_geometries: Vec::new(),
        shader_vertices: Vec::new(),
        shader_params: Vec::new(),
        ops: vec![DrawOp::Sprite(SpriteRun {
            instance_start: 0,
            instance_count: 1,
            blend: BlendMode::Alpha,
            texture_handle: 1,
            camera: 0,
        })],
    };
    software::draw(&mut state, &frame, &One(texture), false).unwrap();
    software::capture_frame(&state).unwrap()
}

fn checker(side: u32) -> RgbaImage {
    RgbaImage::from_fn(side, side, |x, y| {
        if (x + y) % 2 == 0 { Rgba([255, 255, 255, 255]) } else { Rgba([0, 0, 0, 255]) }
    })
}

fn linear() -> SamplerDesc {
    SamplerDesc { filter: SamplerFilter::Linear, wrap: SamplerWrap::Clamp, mipmaps: false }
}

fn spread(image: &RgbaImage, side: u32) -> (u8, u8) {
    let start = (SIZE - side) / 2 + 2;
    let end = (SIZE + side) / 2 - 2;
    let mut range = (u8::MAX, u8::MIN);
    for y in start..end {
        for x in start..end {
            let value = image.get_pixel(x, y).0[0];
            range = (range.0.min(value), range.1.max(value));
        }
    }
    range
}

#[test]
fn the_legacy_mipmaps_hint_alone_changes_nothing() {
    // Simply Love's noteskins carry `(mipmaps)`; without an engine-built chain
    // the software renderer must keep sampling the base level only.
    for side in [16.0, 32.0, 64.0] {
        let plain = draw(software::create_texture(&checker(256), linear()).unwrap(), side, [0.0; 4]);
        let hinted = software::create_texture(&checker(256), SamplerDesc { mipmaps: true, ..linear() }).unwrap();
        assert_eq!(software::texture_mip_levels(&hinted), 1);
        assert_eq!(plain, draw(hinted, side, [0.0; 4]), "side {side}");
    }
}

#[test]
fn magnified_and_unscaled_chains_read_the_base_level() {
    let base = checker(32);
    for side in [32.0, 48.0] {
        let plain = draw(software::create_texture(&base, linear()).unwrap(), side, [0.0; 4]);
        let mipped = software::create_texture_with_mips(&base, &chain(&base, MAX_MIP_LEVELS), linear(), 0.0).unwrap();
        assert_eq!(software::texture_mip_levels(&mipped), 6);
        assert_eq!(plain, draw(mipped, side, [0.0; 4]), "side {side}");
    }
}

#[test]
fn minified_chains_filter_where_the_base_level_aliases() {
    // A one-texel checker drawn 8x smaller: the base level shows arbitrary
    // black and white samples, the chain an even grey.
    let base = checker(256);
    let plain = draw(software::create_texture(&base, linear()).unwrap(), 31.0, [0.0; 4]);
    let (low, high) = spread(&plain, 31);
    assert!(high - low > 200, "base level aliases: {low}..{high}");
    let mipped = software::create_texture_with_mips(&base, &chain(&base, MAX_MIP_LEVELS), linear(), 0.0).unwrap();
    let filtered = draw(mipped, 31.0, [0.0; 4]);
    let (low, high) = spread(&filtered, 31);
    assert!(high - low <= 2 && (126..=129).contains(&low), "chain filters: {low}..{high}");
}

#[test]
fn level_caps_and_bias_limit_minification_filtering() {
    // Capped at two levels the 8x minified checker still aliases (level 1 is
    // grey already, so use a two-texel checker that survives one level).
    let base = RgbaImage::from_fn(256, 256, |x, y| {
        if (x / 2 + y / 2) % 2 == 0 { Rgba([255, 255, 255, 255]) } else { Rgba([0, 0, 0, 255]) }
    });
    let capped = software::create_texture_with_mips(&base, &chain(&base, 2), linear(), 0.0).unwrap();
    assert_eq!(software::texture_mip_levels(&capped), 2);
    let (low, high) = spread(&draw(capped, 31.0, [0.0; 4]), 31);
    assert!(high - low > 100, "level 1 alone cannot filter 8x: {low}..{high}");
    // A bias of -0.5 keeps a 1.4x minification on the base level.
    let biased = software::create_texture_with_mips(&base, &chain(&base, MAX_MIP_LEVELS), linear(), -0.5).unwrap();
    let plain = software::create_texture(&base, linear()).unwrap();
    assert_eq!(draw(biased, 184.0, [0.0; 4]), draw(plain, 184.0, [0.0; 4]));
}

#[test]
fn minified_white_ink_keeps_no_dark_fringe() {
    // White glyph ink on transparent black, drawn over white. A plain
    // (unweighted) chain turns partly covered texels grey; the alpha-weighted
    // one keeps them white. Bilinear filtering against fully transparent
    // black texels darkens the outermost pixels either way (as it does at
    // 1:1 on every GPU with straight alpha), so the chains are compared.
    let base = RgbaImage::from_fn(128, 128, |x, y| {
        let inside = (41..87).contains(&x) && (21..107).contains(&y);
        if inside { Rgba([255, 255, 255, 255]) } else { Rgba([0, 0, 0, 0]) }
    });
    let darkest = |image: RgbaImage| image.pixels().map(|p| p.0[0]).min().unwrap();
    let weighted = software::create_texture_with_mips(&base, &chain(&base, MAX_MIP_LEVELS), linear(), 0.0).unwrap();
    let naive: Vec<RgbaImage> = chain(&base, MAX_MIP_LEVELS)
        .iter()
        .enumerate()
        .map(|(index, level)| {
            let step = 1 << (index + 1);
            RgbaImage::from_fn(level.width(), level.height(), |x, y| {
                let mut sum = [0u32; 4];
                for dy in 0..step {
                    for dx in 0..step {
                        let p = base.get_pixel(x * step + dx, y * step + dy).0;
                        for c in 0..4 {
                            sum[c] += u32::from(p[c]);
                        }
                    }
                }
                Rgba(sum.map(|v| (v / (step * step)) as u8))
            })
        })
        .collect();
    let naive = software::create_texture_with_mips(&base, &naive, linear(), 0.0).unwrap();
    let (weighted, naive) = (draw(weighted, 21.0, [1.0; 4]), draw(naive, 21.0, [1.0; 4]));
    assert!(weighted.pixels().zip(naive.pixels()).all(|(w, n)| w.0[0] >= n.0[0]));
    let (weighted, naive) = (darkest(weighted), darkest(naive));
    assert!(weighted >= naive + 20, "alpha weighting no longer brightens edges ({weighted} vs {naive})");
}

#[test]
fn updating_a_chain_texture_rebuilds_its_levels() {
    let mut texture = software::create_texture_with_mips(
        &RgbaImage::from_pixel(64, 64, Rgba([255, 0, 0, 255])),
        &chain(&RgbaImage::from_pixel(64, 64, Rgba([255, 0, 0, 255])), MAX_MIP_LEVELS),
        linear(),
        0.0,
    )
    .unwrap();
    software::update_texture(&mut texture, &RgbaImage::from_pixel(64, 64, Rgba([0, 0, 255, 255]))).unwrap();
    assert_eq!(software::texture_mip_levels(&texture), 7);
    let image = draw(texture, 8.0, [0.0; 4]);
    assert_eq!(image.get_pixel(SIZE / 2, SIZE / 2).0, [0, 0, 255, 255], "stale level sampled");

    let green = RgbaImage::from_pixel(64, 64, Rgba([0, 255, 0, 255]));
    let mut texture = software::create_texture_with_mips(&green, &chain(&green, 3), linear(), 0.0).unwrap();
    let white = RgbaImage::from_pixel(64, 64, Rgba([255, 255, 255, 255]));
    software::update_texture_with_mips(&mut texture, &white, &chain(&white, 3)).unwrap();
    assert!(software::update_texture_with_mips(&mut texture, &white, &chain(&white, 4)).is_err());
    assert_eq!(draw(texture, 8.0, [0.0; 4]).get_pixel(SIZE / 2, SIZE / 2).0, [255, 255, 255, 255]);
}
