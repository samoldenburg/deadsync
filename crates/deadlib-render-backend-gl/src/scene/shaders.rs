//! Theme programs: caller-translated GLSL drawn in painter order between the
//! renderer's own runs. Their streams are orphaned once per frame, so they need
//! no fence-retired slots. Needs GL 3.3 or ES 3.0 (uniform blocks).
use super::{Matrix, TextureArena, TextureRef, targets::Target};
use crate::{
    Error, Result,
    gl::{self, Gl},
    renderer::{gl_check, gl_integer, program_sources},
};
use std::{
    ffi::{CString, c_void},
    ptr,
};

/// Uniform buffer binding point of the camera block (one column-major mat4).
pub const CAMERA_BINDING: u32 = 0;
/// Uniform buffer binding point of the per-draw parameter block.
pub const PARAMS_BINDING: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShaderVertex {
    pub pos: [f32; 2],
    pub local: [f32; 2],
    pub tint: [f32; 4],
}
/// One draw's parameter block.
pub type ShaderParams = [[f32; 4]; 8];
const _: () = assert!(size_of::<ShaderVertex>() == 32 && size_of::<ShaderParams>() == 128);

/// Renderer-local theme program; valid until the renderer drops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProgramId(u32);

/// GLSL for both stages and the names to bind.
#[derive(Clone, Copy, Debug)]
pub struct ProgramSource<'a> {
    pub vertex: &'a str,
    pub fragment: &'a str,
    /// Uniform block names and their binding points.
    pub blocks: &'a [(String, u32)],
    /// Sampler uniforms and their texture units (0 or 1).
    pub samplers: &'a [(String, u32)],
}

/// A run of theme-shaded triangles; output is premultiplied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShaderRun {
    pub program: ProgramId,
    pub first: u32,
    pub count: u32,
    /// Index into the frame's parameter blocks.
    pub params: u32,
    /// `Missing` binds a white texel.
    pub textures: [TextureRef; 2],
    /// Add onto what is below instead of covering it by alpha.
    pub add: bool,
    pub camera: u8,
}

const PARAMS_BYTES: usize = size_of::<ShaderParams>();
const fn stride(alignment: usize) -> usize {
    if alignment <= 1 {
        PARAMS_BYTES
    } else {
        PARAMS_BYTES.div_ceil(alignment) * alignment
    }
}

pub(super) struct Shaders {
    vao: u32,
    vertices: u32,
    params: u32,
    camera: u32,
    white: u32,
    /// Bytes between parameter blocks, a multiple of the device's alignment.
    stride: usize,
    scratch: Vec<u8>,
    programs: Vec<u32>,
}
impl Shaders {
    /// `None` where the context cannot draw theme programs.
    pub(super) fn new(g: &Gl) -> Result<Option<Self>> {
        if g.modern.is_none() || g.blocks.is_none() {
            return Ok(None);
        }
        let mut s = Self {
            vao: 0,
            vertices: 0,
            params: 0,
            camera: 0,
            white: 0,
            stride: stride(
                usize::try_from(gl_integer(g, gl::UNIFORM_BUFFER_OFFSET_ALIGNMENT)).unwrap_or(0),
            ),
            scratch: Vec::new(),
            programs: Vec::new(),
        };
        unsafe {
            (g.modern().gen_vaos)(1, &mut s.vao);
            for buffer in [&mut s.vertices, &mut s.params, &mut s.camera] {
                (g.gen_buffers)(1, buffer);
            }
            (g.gen_textures)(1, &mut s.white);
            if [s.vao, s.vertices, s.params, s.camera, s.white].contains(&0) {
                s.destroy(g);
                return Err(Error::Unavailable("theme shader objects"));
            }
            (g.modern().bind_vao)(s.vao);
            (g.bind_buffer)(gl::ARRAY_BUFFER, s.vertices);
            for (index, count, offset) in [(0, 2, 0usize), (1, 2, 8), (2, 4, 16)] {
                (g.enable_attrib)(index);
                (g.attrib_pointer)(index, count, gl::FLOAT, 0, 32, offset as *const c_void);
            }
            (g.modern().bind_vao)(0);
            (g.bind_buffer)(gl::UNIFORM_BUFFER, s.camera);
            (g.buffer_data)(gl::UNIFORM_BUFFER, 64, ptr::null(), gl::STREAM_DRAW);
            (g.active_texture)(gl::TEXTURE0);
            (g.bind_texture)(gl::TEXTURE_2D, s.white);
            for (key, value) in [
                (gl::TEXTURE_MIN_FILTER, gl::NEAREST),
                (gl::TEXTURE_MAG_FILTER, gl::NEAREST),
                (gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE),
                (gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE),
            ] {
                (g.texture_parameter)(gl::TEXTURE_2D, key, value);
            }
            (g.tex_image_2d)(
                gl::TEXTURE_2D,
                0,
                gl::RGBA8,
                1,
                1,
                0,
                gl::RGBA,
                gl::UNSIGNED_BYTE,
                [255u8; 4].as_ptr().cast(),
            );
        }
        if let Err(e) = gl_check(g, "theme shader objects") {
            s.destroy(g);
            return Err(e);
        }
        Ok(Some(s))
    }
    /// Link a program, replacing `old` in place when given.
    pub(super) fn register(
        &mut self,
        g: &Gl,
        source: ProgramSource<'_>,
        old: Option<ProgramId>,
    ) -> Result<ProgramId> {
        let name = |s: &str| CString::new(s).map_err(|_| Error::Invalid("shader name"));
        let program = program_sources(g, source.vertex, source.fragment, &[])?;
        let bind = || -> Result<()> {
            let blocks = g.blocks.as_ref().expect("theme shader profile");
            unsafe {
                for (block, point) in source.blocks {
                    let index = (blocks.index)(program, name(block)?.as_ptr());
                    // Blocks the linker dropped have no index.
                    if index != gl::INVALID_INDEX {
                        (blocks.bind)(program, index, *point);
                    }
                }
                (g.use_program)(program);
                for (sampler, unit) in source.samplers {
                    let location = (g.get_uniform)(program, name(sampler)?.as_ptr());
                    if location >= 0 {
                        (g.uniform_1i)(location, *unit as i32);
                    }
                }
                (g.use_program)(0);
            }
            gl_check(g, "theme shader bindings")
        };
        if let Err(e) = bind() {
            unsafe { (g.delete_program)(program) };
            return Err(e);
        }
        if let Some((id, slot)) =
            old.and_then(|id| Some((id, self.programs.get_mut(id.0 as usize)?)))
        {
            unsafe { (g.delete_program)(*slot) };
            *slot = program;
            return Ok(id);
        }
        self.programs.push(program);
        Ok(ProgramId(self.programs.len() as u32 - 1))
    }
    pub(super) fn contains(&self, id: ProgramId) -> bool {
        (id.0 as usize) < self.programs.len()
    }
    /// Replace the frame's streams, shared by every pass.
    pub(super) fn upload(&mut self, g: &Gl, vertices: &[ShaderVertex], params: &[ShaderParams]) {
        if vertices.is_empty() || params.is_empty() {
            return;
        }
        self.scratch.clear();
        self.scratch.resize(params.len() * self.stride, 0);
        for (out, block) in self.scratch.chunks_exact_mut(self.stride).zip(params) {
            for (out, value) in out.chunks_exact_mut(4).zip(block.as_flattened()) {
                out.copy_from_slice(&value.to_ne_bytes());
            }
        }
        unsafe {
            (g.bind_buffer)(gl::ARRAY_BUFFER, self.vertices);
            (g.buffer_data)(
                gl::ARRAY_BUFFER,
                size_of_val(vertices) as isize,
                vertices.as_ptr().cast(),
                gl::STREAM_DRAW,
            );
            (g.bind_buffer)(gl::UNIFORM_BUFFER, self.params);
            (g.buffer_data)(
                gl::UNIFORM_BUFFER,
                self.scratch.len() as isize,
                self.scratch.as_ptr().cast(),
                gl::STREAM_DRAW,
            );
        }
    }
    /// Draw one validated run; false when a named target has never been
    /// drawn. Leaves the program, VAO, blend and texture units 0/1 changed.
    pub(super) fn draw(
        &self,
        g: &Gl,
        run: ShaderRun,
        camera: &Matrix,
        textures: &mut TextureArena,
        targets: &mut [Target],
        serial: u64,
    ) -> bool {
        let blocks = g.blocks.as_ref().expect("theme shader profile");
        unsafe {
            for (unit, reference) in run.textures.into_iter().enumerate() {
                (g.active_texture)(gl::TEXTURE0 + unit as u32);
                match reference {
                    TextureRef::Image(id) => {
                        let asset = textures.get_mut(id).expect("prevalidated image");
                        let bound = asset.mark_and_get(serial);
                        (g.bind_texture)(gl::TEXTURE_2D, bound.names[0]);
                        asset.change_sampler(g, asset.authored_sampler());
                    }
                    TextureRef::Target { handle, .. } => {
                        let Some(t) = targets.iter_mut().find(|t| t.handle == handle) else {
                            (g.active_texture)(gl::TEXTURE0);
                            return false;
                        };
                        t.bind(g, reference, false, super::MeshSampler::Texture);
                    }
                    TextureRef::Missing => (g.bind_texture)(gl::TEXTURE_2D, self.white),
                }
            }
            (g.active_texture)(gl::TEXTURE0);
            (g.use_program)(self.programs[run.program.0 as usize]);
            (g.modern().bind_vao)(self.vao);
            (g.blend_equation)(gl::FUNC_ADD);
            let dst = if run.add { 1 } else { gl::ONE_MINUS_SRC_ALPHA };
            (g.blend_func_separate)(1, dst, 1, dst);
            // Orphan per draw: an earlier draw may still read the old matrix.
            (g.bind_buffer)(gl::UNIFORM_BUFFER, self.camera);
            (g.buffer_data)(gl::UNIFORM_BUFFER, 64, camera.as_ptr().cast(), gl::STREAM_DRAW);
            (blocks.bind_base)(gl::UNIFORM_BUFFER, CAMERA_BINDING, self.camera);
            (blocks.bind_range)(
                gl::UNIFORM_BUFFER,
                PARAMS_BINDING,
                self.params,
                (run.params as usize * self.stride) as isize,
                PARAMS_BYTES as isize,
            );
            (g.draw_arrays)(gl::TRIANGLES, run.first as i32, run.count as i32);
        }
        true
    }
    pub(super) fn destroy(&mut self, g: &Gl) {
        unsafe {
            for program in self.programs.drain(..) {
                (g.delete_program)(program);
            }
            if self.vao != 0 {
                (g.modern().delete_vaos)(1, &self.vao);
            }
            for buffer in [self.vertices, self.params, self.camera] {
                if buffer != 0 {
                    (g.delete_buffers)(1, &buffer);
                }
            }
            if self.white != 0 {
                (g.delete_textures)(1, &self.white);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parameter_blocks_follow_the_device_alignment() {
        assert_eq!(stride(0), 128);
        assert_eq!(stride(16), 128);
        assert_eq!(stride(256), 256);
        assert_eq!(stride(96), 192);
    }
}
