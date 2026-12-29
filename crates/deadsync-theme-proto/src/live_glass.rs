//! Live frosted glass: the scene behind Proto's panes, blurred on the GPU
//! every frame, so glass shows the light pools and the drifting backdrop as
//! well as the art.
//!
//! Built only from offscreen render targets and sprites, which every
//! backend already draws (song Lua's ActorFrameTextures use the same path),
//! so there is no shader to port and the software backend renders it too.
//! The chain, in canvas-relative sizes so its look and cost do not depend on
//! the window (at the 854 x 480 canvas):
//!
//! 1. `SCENE` (428 x 240): what is behind the glass, drawn by the screen.
//! 2. `HALF` (214 x 120): one bilinear tap per pixel, exactly between four
//!    scene texels, so a 2 x 2 box average (no aliasing on the way down).
//! 3. `BLUR_X`, then `BLUR_Y` (214 x 120): a separable gaussian, each pass a
//!    stack of full-target sprites of the previous target shifted by a tap
//!    offset and added with the tap's weight. Linear-sampling offsets halve
//!    the taps: 15 per pass for the glass radius.
//!
//! Glass panes then sample `BLUR_Y` at their own screen position
//! ([`crate::design::Frost::live`]). Every target is RGBA16F so the added
//! taps do not band. Per frame that is about 100 k scene pixels plus
//! 31 x 26 k blur pixels, under one full-screen layer at 1080p.

use deadlib_present::actors::{Actor, RenderTarget, SizeSpec, SpriteSource};
use deadlib_present::anim::EffectState;
use deadlib_present::render::{BlendMode, TextureHandle, render_target_texture_handle};
use deadlib_present::space::Metrics;
use std::sync::Arc;

/// Render-target ids, out of the way of song Lua's (which count up from 1).
const ID_BASE: u64 = 0x5052_4f54_0000;
/// The scene itself, unblurred: what the bent rim of a pane samples.
pub const SCENE: TextureHandle = render_target_texture_handle(ID_BASE);
const HALF: TextureHandle = render_target_texture_handle(ID_BASE + 1);
const BLUR_X: TextureHandle = render_target_texture_handle(ID_BASE + 2);
/// The blurred scene, covering the whole canvas; what glass samples.
pub const OUTPUT: TextureHandle = render_target_texture_handle(ID_BASE + 3);

/// The finished screen, while a whole-screen effect draws it
/// ([`push_frame`]).
pub const FRAME: TextureHandle = render_target_texture_handle(ID_BASE + 4);

/// Rows of the blur targets: a texel is 4 canvas pixels (about 9 screen
/// pixels at 1080p). Plenty for a blur this wide, which has no fine detail.
const BLUR_ROWS: u32 = 120;

/// Blur radius (gaussian sigma) in canvas pixels; the CPU glass uses the
/// same share of the screen width (`frost::GLASS_SIGMA`).
pub const SIGMA: f32 = 854.0 / 46.0;

/// Blur target size for a `w` x `h` canvas; the scene target is twice it.
fn blur_size(w: f32, h: f32) -> [u32; 2] {
    let cols = (w / h * BLUR_ROWS as f32).round().max(1.0) as u32;
    [cols, BLUR_ROWS]
}

/// Gaussian taps for `sigma` texels, as (offset in texels, weight) pairs
/// whose weights sum to 1. Neighbouring texels are merged into one bilinear
/// tap placed between them in proportion to their weights.
fn taps(sigma: f32) -> Vec<(f32, f32)> {
    let reach = (sigma * 3.0).ceil().max(1.0) as i32;
    let g = |k: i32| (-((k * k) as f32) / (2.0 * sigma * sigma)).exp();
    let total: f32 = (-reach..=reach).map(g).sum();
    let mut out = vec![(0.0, g(0) / total)];
    let mut k = 1;
    while k <= reach {
        let (a, b) = (g(k), if k < reach { g(k + 1) } else { 0.0 });
        let weight = a + b;
        let offset = (k as f32).mul_add(a, (k + 1) as f32 * b) / weight;
        out.push((offset, weight / total));
        out.push((-offset, weight / total));
        k += 2;
    }
    out
}

/// A sprite covering the whole `w` x `h` target, sampling `source` (a
/// render target of `size` pixels) through `uv`, added with weight `add`,
/// or drawn opaque when `add` is `None`.
fn cover(source: TextureHandle, size: [u32; 2], uv: [f32; 4], w: f32, h: f32, add: Option<f32>) -> Actor {
    Actor::Sprite {
        vertex_color_encoding: Default::default(),
        align: [0.0, 0.0],
        offset: [0.0, 0.0],
        world_z: 0.0,
        size: [SizeSpec::Px(w), SizeSpec::Px(h)],
        source: SpriteSource::RenderTarget { handle: source, size: size.map(|v| v as f32) },
        tint: [1.0, 1.0, 1.0, add.unwrap_or(1.0)],
        glow: [0.0; 4],
        z: 0,
        cell: None,
        grid: None,
        uv_rect: Some(uv),
        visible: true,
        flip_x: false,
        flip_y: false,
        cropleft: 0.0,
        cropright: 0.0,
        croptop: 0.0,
        cropbottom: 0.0,
        fadeleft: 0.0,
        faderight: 0.0,
        fadetop: 0.0,
        fadebottom: 0.0,
        blend: if add.is_some() { BlendMode::Add } else { BlendMode::Alpha },
        mask_source: false,
        mask_dest: false,
        rot_x_deg: 0.0,
        rot_y_deg: 0.0,
        rot_z_deg: 0.0,
        skew: [0.0; 2],
        local_offset: [0.0; 2],
        local_offset_rot_sin_cos: [0.0, 1.0],
        texcoordvelocity: None,
        animate: false,
        state_delay: 0.1,
        scale: [1.0, 1.0],
        shadow_len: [0.0; 2],
        shadow_color: [0.0; 4],
        effect: EffectState::default(),
    }
}

/// An RGBA16F target of `size` pixels drawing `children` in canvas
/// coordinates (`w` x `h`, top left origin, as screens draw).
fn target(handle: TextureHandle, size: [u32; 2], w: f32, h: f32, children: impl IntoIterator<Item = Actor>) -> RenderTarget {
    let mut actors = vec![Actor::CameraPush { view_proj: Metrics::centered(w, h).projection() }];
    actors.extend(children);
    actors.push(Actor::CameraPop);
    RenderTarget {
        texture_handle: handle,
        size,
        viewport: size,
        logical_size: [w, h],
        float_color: true,
        alpha: false,
        depth: false,
        preserve: false,
        children: Arc::from(actors),
    }
}

/// Append the passes that blur `scene` (actors drawn in canvas coordinates
/// on a `w` x `h` canvas) into [`OUTPUT`]. They must run before the main
/// pass, which they do as the frame's render targets.
pub fn push_targets(out: &mut Vec<RenderTarget>, scene: Vec<Actor>, w: f32, h: f32) {
    let size = blur_size(w, h);
    let scene_size = size.map(|v| v * 2);
    let full = [0.0, 0.0, 1.0, 1.0];
    out.push(target(SCENE, scene_size, w, h, scene));
    out.push(target(HALF, size, w, h, [cover(SCENE, scene_size, full, w, h, None)]));
    let sigma = SIGMA * size[0] as f32 / w;
    let taps = taps(sigma);
    let du = 1.0 / size[0] as f32;
    let dv = 1.0 / size[1] as f32;
    out.push(target(
        BLUR_X,
        size,
        w,
        h,
        taps.iter().map(|&(o, weight)| cover(HALF, size, [o * du, 0.0, 1.0 + o * du, 1.0], w, h, Some(weight))),
    ));
    out.push(target(
        OUTPUT,
        size,
        w,
        h,
        taps.iter().map(|&(o, weight)| cover(BLUR_X, size, [0.0, o * dv, 1.0, 1.0 + o * dv], w, h, Some(weight))),
    ));
}

/// Append the pass that draws `screen` into [`FRAME`] at the window's own
/// resolution. After [`push_targets`], whose output its glass samples.
pub fn push_frame(out: &mut Vec<RenderTarget>, screen: Vec<Actor>, w: f32, h: f32) {
    let [sx, sy] = crate::design::device_scale();
    let size = [(w * sx).round().max(1.0) as u32, (h * sy).round().max(1.0) as u32];
    out.push(target(FRAME, size, w, h, screen));
}

/// The blurred scene drawn over the whole `w` x `h` canvas, for inspecting
/// the chain (`render_screen` with `DEBUG_SHOW_GLASS=1`).
#[doc(hidden)]
#[must_use]
pub fn show_output(w: f32, h: f32) -> Actor {
    let mut actor = cover(OUTPUT, blur_size(w, h), [0.0, 0.0, 1.0, 1.0], w, h, None);
    if let Actor::Sprite { z, .. } = &mut actor {
        *z = 100;
    }
    actor
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taps_are_a_normalised_symmetric_gaussian() {
        let sigma = SIGMA * blur_size(854.0, 480.0)[0] as f32 / 854.0;
        let taps = taps(sigma);
        assert_eq!(taps.len(), 15, "{taps:?}");
        let sum: f32 = taps.iter().map(|t| t.1).sum();
        assert!((sum - 1.0).abs() < 1e-5, "{sum}");
        let mean: f32 = taps.iter().map(|t| t.0 * t.1).sum();
        assert!(mean.abs() < 1e-5);
        // The bilinear taps keep the gaussian's spread.
        let var: f32 = taps.iter().map(|t| t.0 * t.0 * t.1).sum();
        assert!((var.sqrt() - sigma).abs() < 0.25, "{} vs {sigma}", var.sqrt());
    }

    #[test]
    fn chain_runs_scene_then_half_then_two_passes() {
        let mut out = Vec::new();
        push_targets(&mut out, Vec::new(), 854.0, 480.0);
        let handles: Vec<_> = out.iter().map(|t| t.texture_handle).collect();
        assert_eq!(handles, [SCENE, HALF, BLUR_X, OUTPUT]);
        assert_eq!(out[0].size, [428, 240]);
        assert!(out[1..].iter().all(|t| t.size == [214, 120] && t.float_color && !t.alpha));
    }
}
