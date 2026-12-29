//! What a render backend can do beyond the baseline every backend shares.
//!
//! Callers query [`Capabilities`] once per backend and fall back when a
//! feature is missing (base-level textures instead of mip chains, CPU meshes,
//! baked size tiers). Every field describes today's behaviour, so adding a
//! field never changes what any backend draws.

/// Optional features of one backend instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Textures can carry a mip chain that minified draws sample (trilinear
    /// for linear filtering), from [`Self::mip_chain_upload`] or
    /// [`Self::generates_mipmaps`].
    pub mipmaps: bool,
    /// Accepts engine-built mip levels (`create_texture_with_mips`) and
    /// samples exactly those levels, so every such backend shows the same
    /// filtered images. When false the engine sends only level 0.
    pub mip_chain_upload: bool,
    /// Builds its own mip chain on the device for textures whose sampler asks
    /// for mipmaps (the legacy `(mipmaps)` hint path). Only Metal does today.
    pub generates_mipmaps: bool,
    /// Honours a per-texture level-of-detail bias on mip-chain textures.
    pub mip_lod_bias: bool,
    /// Largest MSAA sample count for the main pass; 1 means no MSAA.
    pub max_msaa_samples: u8,
    /// Offscreen render targets (`RenderFrame::render_targets`).
    pub render_targets: bool,
    /// Distance-field sprite modes (SDF/MSDF text and icons). None yet.
    pub sdf_sprites: bool,
    /// Largest texture side the device accepts, when the backend knows it.
    pub max_texture_size: Option<u32>,
    /// Theme shaders (`DrawOp::Shader`, see [`crate::shader`]).
    pub custom_shaders: bool,
}

impl Capabilities {
    /// What every backend supports: no mips, no MSAA, render targets.
    pub const BASELINE: Self = Self {
        mipmaps: false,
        mip_chain_upload: false,
        generates_mipmaps: false,
        mip_lod_bias: false,
        max_msaa_samples: 1,
        render_targets: true,
        sdf_sprites: false,
        max_texture_size: None,
        custom_shaders: false,
    };
}

impl Default for Capabilities {
    fn default() -> Self {
        Self::BASELINE
    }
}
