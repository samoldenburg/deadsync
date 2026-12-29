//! Opt-in mip chains for textures, decided per texture key by its owner.
//!
//! The legacy `(mipmaps)` filename/INI hint sets [`SamplerDesc::mipmaps`]
//! and is passed to backends as before: only Metal acts on it (by building
//! its own chain), so Simply Love's noteskins look exactly as they always
//! have on OpenGL, Vulkan, wgpu and the software renderer.
//!
//! A [`MipPolicy`] is separate and explicit. An [`AssetManager`] asks its
//! policy function about every texture key it creates or updates; for keys
//! the owner opted in, it builds an alpha-weighted chain on the CPU
//! ([`deadlib_render_core::mipmap`]) and uploads every level to backends
//! with [`Capabilities::mip_chain_upload`] (OpenGL and software today), so
//! those backends sample identical levels. Backends that generate their own
//! (Metal) get the `mipmaps` sampler bit instead; the rest get level 0.
//! Updates rebuild the chain, so dynamic textures never sample stale levels.
//!
//! The default policy is [`no_mipmaps`]: nothing changes unless a theme
//! host or tool opts in with `AssetManager::set_mip_policy`.
//!
//! [`AssetManager`]: crate::AssetManager
//! [`SamplerDesc::mipmaps`]: deadlib_render_core::SamplerDesc
//! [`Capabilities::mip_chain_upload`]: deadlib_render_core::Capabilities

pub use deadlib_render_core::mipmap::MAX_MIP_LEVELS;
use deadlib_render_core::mipmap::{build_mip_chain_rgba8, mip_level_count};
use deadlib_image::RgbaImage;

/// How deep a mip chain the engine builds for one texture, and the bias
/// applied to its level of detail.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MipPolicy {
    /// Levels including the base; 0 or 1 means no chain.
    pub max_levels: u8,
    /// Added to the level of detail on backends with
    /// `Capabilities::mip_lod_bias`. Negative is sharper: -0.5 keeps a
    /// texture on its base level up to 1.41x minification, the point
    /// bilinear filtering alone starts to alias.
    pub lod_bias: f32,
}

impl MipPolicy {
    /// No chain: the texture is created exactly as without a policy.
    pub const OFF: Self = Self {
        max_levels: 1,
        lod_bias: 0.0,
    };
    /// A full chain down to 1x1.
    pub const FULL: Self = Self {
        max_levels: MAX_MIP_LEVELS,
        lod_bias: 0.0,
    };

    /// At most `max_levels` levels, base included. Atlases cap this so a
    /// level never averages a neighbour's texels into a cell: see
    /// [`atlas_padding_for_levels`].
    #[must_use]
    pub const fn levels(max_levels: u8) -> Self {
        Self {
            max_levels,
            lod_bias: 0.0,
        }
    }

    #[must_use]
    pub const fn with_lod_bias(self, lod_bias: f32) -> Self {
        Self { lod_bias, ..self }
    }

    #[must_use]
    pub const fn is_off(self) -> bool {
        self.max_levels <= 1
    }

    /// Levels (base included) this policy gives a `width` x `height` texture.
    #[must_use]
    pub const fn level_count(self, width: u32, height: u32) -> u8 {
        mip_level_count(width, height, self.max_levels)
    }
}

impl Default for MipPolicy {
    fn default() -> Self {
        Self::OFF
    }
}

/// Decides each texture key's [`MipPolicy`].
pub type MipPolicyFn = fn(&str) -> MipPolicy;

/// The default policy: no texture gets an engine mip chain.
#[must_use]
pub const fn no_mipmaps(_key: &str) -> MipPolicy {
    MipPolicy::OFF
}

/// Levels 1.. of `image`'s chain, `levels` levels in all (base included).
#[must_use]
pub fn build_mip_chain(image: &RgbaImage, levels: u8) -> Vec<RgbaImage> {
    build_mip_chain_rgba8(image.as_raw(), image.width(), image.height(), levels)
        .into_iter()
        .filter_map(|level| RgbaImage::from_raw(level.width, level.height, level.pixels))
        .collect()
}

/// Transparent texels an atlas needs between a cell's drawn rectangle and
/// any neighbour's ink so that no level of a `levels`-level chain blends the
/// neighbour into the cell: level `k` reaches `2^k` base texels past the
/// rectangle edge (half a level texel of filter footprint plus the level
/// texel grid's misalignment), so the deepest level `levels - 1` needs
/// `2^(levels - 1)`.
#[must_use]
pub const fn atlas_padding_for_levels(levels: u8) -> u32 {
    if levels <= 1 { 1 } else { 1 << (levels - 1) }
}

/// The most levels (base included) an atlas with `padding` clear texels
/// between drawn rectangles and neighbouring ink can use without bleeding:
/// the inverse of [`atlas_padding_for_levels`].
#[must_use]
pub const fn safe_levels_for_padding(padding: u32) -> u8 {
    if padding == 0 {
        1
    } else {
        let levels = (u32::BITS - padding.leading_zeros()) as u8;
        if levels > MAX_MIP_LEVELS { MAX_MIP_LEVELS } else { levels }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padding_and_levels_are_inverse() {
        assert_eq!(atlas_padding_for_levels(1), 1);
        assert_eq!(atlas_padding_for_levels(4), 8);
        assert_eq!(safe_levels_for_padding(0), 1);
        assert_eq!(safe_levels_for_padding(1), 1);
        assert_eq!(safe_levels_for_padding(3), 2);
        assert_eq!(safe_levels_for_padding(8), 4);
        for levels in 1..10 {
            assert_eq!(safe_levels_for_padding(atlas_padding_for_levels(levels)), levels);
        }
    }

    #[test]
    fn default_policy_is_off() {
        assert!(no_mipmaps("anything").is_off());
        assert_eq!(MipPolicy::default(), MipPolicy::OFF);
        assert_eq!(MipPolicy::OFF.level_count(512, 512), 1);
        assert_eq!(MipPolicy::FULL.level_count(512, 512), 10);
        assert_eq!(MipPolicy::levels(4).level_count(512, 512), 4);
    }

    fn backend() -> deadlib_render::Backend {
        deadlib_render::create_headless_software_backend(
            64,
            64,
            deadlib_render::ProjectionMatrix::IDENTITY,
        )
    }

    fn levels(assets: &crate::AssetManager<deadlib_render::Texture>, key: &str) -> u32 {
        let handle = assets.texture_context().texture_handle(key);
        deadlib_render::Backend::texture_mip_levels(assets.textures().get(&handle).expect("texture"))
    }

    fn opted_in(key: &str) -> MipPolicy {
        if key.starts_with("mipped/") { MipPolicy::levels(3) } else { MipPolicy::OFF }
    }

    #[test]
    fn only_keys_the_policy_names_get_chains() {
        let mut backend = backend();
        let mut assets = crate::AssetManager::new();
        let image = RgbaImage::from_pixel(64, 32, deadlib_image::Rgba([255, 255, 255, 128]));
        let hinted = deadlib_render_core::SamplerDesc {
            mipmaps: true,
            ..deadlib_render_core::SamplerDesc::default()
        };
        // Without a policy even the legacy `mipmaps` hint gets one level.
        assets.update_texture_for_key_with_sampler(&mut backend, "mipped/a", &image, hinted).unwrap();
        assert_eq!(levels(&assets, "mipped/a"), 1);

        assets.set_mip_policy(opted_in);
        assets.update_texture_for_key_with_sampler(&mut backend, "plain", &image, hinted).unwrap();
        assets.update_texture_for_key(&mut backend, "mipped/b", &image).unwrap();
        assert_eq!(levels(&assets, "plain"), 1);
        assert_eq!(levels(&assets, "mipped/b"), 3);
        // The texture created before the policy is rebuilt on its next update.
        assets.update_texture_for_key(&mut backend, "mipped/a", &image).unwrap();
        assert_eq!(levels(&assets, "mipped/a"), 3);

        // In-place updates keep (and rebuild) the chain.
        let handle = assets.texture_context().texture_handle("mipped/b");
        assets.update_texture_for_key(&mut backend, "mipped/b", &RgbaImage::new(64, 32)).unwrap();
        assert_eq!(assets.texture_context().texture_handle("mipped/b"), handle);
        assert_eq!(levels(&assets, "mipped/b"), 3);

        // Queued uploads (generated and dynamic images) follow the policy too.
        assets.queue_texture_upload("mipped/c".to_owned(), image.clone());
        assets.queue_texture_upload("queued".to_owned(), image);
        assets.drain_texture_uploads(&mut backend, crate::upload::TextureUploadBudget { max_uploads: usize::MAX, max_bytes: usize::MAX });
        assert_eq!(levels(&assets, "mipped/c"), 3);
        assert_eq!(levels(&assets, "queued"), 1);
    }

    #[test]
    fn chains_are_rgba_images_of_halving_size() {
        let image = RgbaImage::from_pixel(10, 6, deadlib_image::Rgba([10, 20, 30, 40]));
        let chain = build_mip_chain(&image, MAX_MIP_LEVELS);
        let sizes: Vec<_> = chain.iter().map(RgbaImage::dimensions).collect();
        assert_eq!(sizes, vec![(5, 3), (2, 1), (1, 1)]);
        assert!(chain.iter().all(|level| level.pixels().all(|p| p.0 == [10, 20, 30, 40])));
    }
}
