use crate::{Capabilities, SamplerDesc, Yuv420Upload};
use std::error::Error;

/// Texture operations for the render thread's asset owner.
pub trait TextureBackend {
    type Texture;
    type RgbaImage;

    fn create_texture(
        &mut self,
        image: &Self::RgbaImage,
        sampler: SamplerDesc,
    ) -> Result<Self::Texture, Box<dyn Error>>;

    fn update_texture(
        &mut self,
        texture: &mut Self::Texture,
        image: &Self::RgbaImage,
    ) -> Result<(), Box<dyn Error>>;

    fn create_yuv420_texture(
        &mut self,
        image: Yuv420Upload<'_>,
        sampler: SamplerDesc,
    ) -> Result<Self::Texture, Box<dyn Error>>;

    fn update_yuv420_texture(
        &mut self,
        texture: &mut Self::Texture,
        image: Yuv420Upload<'_>,
    ) -> Result<(), Box<dyn Error>>;

    /// What the backend supports beyond the shared baseline.
    fn capabilities(&self) -> Capabilities {
        Capabilities::BASELINE
    }

    /// A texture that samples `mips` (levels 1..) when minified. Backends
    /// without [`Capabilities::mip_chain_upload`] store `image` alone.
    fn create_texture_with_mips(
        &mut self,
        image: &Self::RgbaImage,
        _mips: &[Self::RgbaImage],
        sampler: SamplerDesc,
        _lod_bias: f32,
    ) -> Result<Self::Texture, Box<dyn Error>> {
        self.create_texture(image, sampler)
    }

    /// Replaces the base level and its chain (same level count).
    fn update_texture_with_mips(
        &mut self,
        texture: &mut Self::Texture,
        image: &Self::RgbaImage,
        _mips: &[Self::RgbaImage],
    ) -> Result<(), Box<dyn Error>> {
        self.update_texture(texture, image)
    }

    /// Levels in `texture`, base included: 1 without an engine mip chain.
    fn texture_mip_levels(&self, _texture: &Self::Texture) -> u32 {
        1
    }

    fn texture_is_yuv420(&self, texture: &Self::Texture) -> bool;
    fn retire_texture(&mut self, texture: Self::Texture);
}
