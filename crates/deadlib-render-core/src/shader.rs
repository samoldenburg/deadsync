//! Theme shaders: fragment programs a theme supplies for its own surfaces.
//!
//! A theme writes one WGSL function, `fn shade(f: Frag) -> vec4<f32>`, against
//! the fixed interface in [`PRELUDE`]; the engine owns the vertex stage and the
//! bindings, and each GPU backend translates the module to its own language.
//! The software backend cannot run WGSL, so every shader also carries a Rust
//! version of the same function ([`CpuShade`]) that it calls per pixel.
//!
//! What a shader sees:
//! - `f.local`: the vertex's `local` position, interpolated (shape space, e.g.
//!   canvas pixels from the shape's corner).
//! - `f.world`: the vertex's position before the camera (engine space: the
//!   canvas's pixels, y up).
//! - `params.p[0..PARAMS]`: per draw, whatever the theme packs there.
//! - `tex0`/`samp0` and `tex1`/`samp1`: two textures the draw names (a render
//!   target, an image), or a 1x1 white texture.
//!
//! Output is premultiplied RGBA. Colour with zero alpha adds light without
//! covering what is below, which is how glows are drawn in the same pass as
//! the surface they surround. Do not read `f.position`: its origin differs
//! between backends.

use crate::TextureHandle;
use std::sync::Arc;

/// Parameter vectors per draw.
pub const PARAMS: usize = 8;

/// The engine's half of every theme shader. The theme's source is appended,
/// then [`EPILOGUE`].
pub const PRELUDE: &str = r"
struct Params { p: array<vec4<f32>, 8> };
struct Camera { proj: mat4x4<f32> };
@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<uniform> params: Params;
@group(1) @binding(0) var tex0: texture_2d<f32>;
@group(1) @binding(1) var samp0: sampler;
@group(1) @binding(2) var tex1: texture_2d<f32>;
@group(1) @binding(3) var samp1: sampler;
struct VertexIn { @location(0) pos: vec2<f32>, @location(1) local: vec2<f32>, @location(2) tint: vec4<f32> };
struct Frag {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) world: vec2<f32>,
    @location(2) tint: vec4<f32>,
};
@vertex
fn vs_main(v: VertexIn) -> Frag {
    var f: Frag;
    f.position = camera.proj * vec4<f32>(v.pos, 0.0, 1.0);
    f.local = v.local;
    f.world = v.pos;
    f.tint = v.tint;
    return f;
}
";

pub const EPILOGUE: &str = r"
@fragment
fn fs_main(f: Frag) -> @location(0) vec4<f32> {
    let c = shade(f);
    return vec4<f32>(c.rgb * f.tint.rgb * f.tint.a, c.a * f.tint.a);
}
";

/// The whole WGSL module for a theme's `shade` source.
#[must_use]
pub fn module_source(shade: &str) -> String {
    let mut s = String::with_capacity(PRELUDE.len() + shade.len() + EPILOGUE.len());
    s.push_str(PRELUDE);
    s.push_str(shade);
    s.push_str(EPILOGUE);
    s
}

/// A shader's identity: a hash of its name, so a theme can name the shaders
/// it draws with as constants and the host registers them under the same id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ShaderId(pub u32);

impl ShaderId {
    /// FNV-1a of `name`.
    #[must_use]
    pub const fn named(name: &str) -> Self {
        let bytes = name.as_bytes();
        let mut hash: u32 = 0x811c_9dc5;
        let mut i = 0;
        while i < bytes.len() {
            hash ^= bytes[i] as u32;
            hash = hash.wrapping_mul(0x0100_0193);
            i += 1;
        }
        Self(hash)
    }
}

/// How a shader's premultiplied output meets what is below.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ShaderBlend {
    /// `src + dst * (1 - src.a)`.
    #[default]
    Over,
    /// `src + dst`.
    Add,
}

/// One vertex of a shaded draw.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ShaderVertex {
    /// Position before the camera (engine space).
    pub pos: [f32; 2],
    /// Free for the shader: usually the position within the shape.
    pub local: [f32; 2],
    /// Multiplies the output (straight RGBA): the composed fades and tints
    /// of the actor's parents. Shaders do not see it.
    pub tint: [f32; 4],
}

/// One draw's parameters.
pub type ShaderParams = [[f32; 4]; PARAMS];

/// What the CPU version of a shader is given for one pixel.
pub struct CpuFrag<'a> {
    pub local: [f32; 2],
    pub world: [f32; 2],
    pub params: &'a ShaderParams,
    /// The size of one device pixel in `world` units at this pixel, for the
    /// shader's own `fwidth`-style antialiasing.
    pub world_px: f32,
    /// Bilinear sample of texture slot 0 or 1 at a UV (0-1, top-left origin).
    pub sample: &'a dyn Fn(usize, [f32; 2]) -> [f32; 4],
}

/// The software backend's version of a shader: premultiplied RGBA per pixel.
pub type CpuShade = Arc<dyn Fn(&CpuFrag<'_>) -> [f32; 4] + Send + Sync>;

/// A shader as a theme registers it.
#[derive(Clone)]
pub struct ShaderSource {
    pub id: ShaderId,
    pub name: String,
    /// The theme's `shade` function and its helpers (not the whole module).
    pub wgsl: String,
    pub cpu: CpuShade,
}

impl std::fmt::Debug for ShaderSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShaderSource").field("id", &self.id).field("name", &self.name).finish_non_exhaustive()
    }
}

/// A run of shaded triangles: one shader, one parameter block, one pair of
/// textures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShaderRun {
    pub shader: ShaderId,
    pub vertex_start: u32,
    pub vertex_count: u32,
    /// Index into the frame's `shader_params`.
    pub params: u32,
    /// Texture slots; `INVALID_TEXTURE_HANDLE` binds white.
    pub textures: [TextureHandle; 2],
    pub blend: ShaderBlend,
    pub camera: u8,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_stable_hashes() {
        assert_eq!(ShaderId::named(""), ShaderId(0x811c_9dc5));
        assert_eq!(ShaderId::named("a"), ShaderId(0xe40c_292c));
        assert_ne!(ShaderId::named("proto/glass"), ShaderId::named("proto/slab"));
    }
}
