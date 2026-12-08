//! Theme shaders on GL: the WGSL module from `deadlib_render_core::shader`
//! translated to GLSL with naga, plus what the GL side needs to bind it.
//!
//! The translation is GL-free so it can be tested without a context.

use deadlib_render_core::shader::module_source;
use naga::back::glsl;

/// Uniform buffer binding point of the `Camera` block.
pub const CAMERA_BINDING: u32 = 0;
/// Uniform buffer binding point of the `Params` block.
pub const PARAMS_BINDING: u32 = 1;
/// `Camera` in std140: one column-major mat4.
pub const CAMERA_BYTES: usize = 64;

/// A theme shader as GLSL, with the names the GL side binds.
#[derive(Debug)]
pub struct Translated {
    pub vertex: String,
    pub fragment: String,
    /// Uniform block names (per stage; naga suffixes them with the stage) and
    /// their binding points.
    pub blocks: Vec<(String, u32)>,
    /// Combined sampler uniform names and their texture units.
    pub samplers: Vec<(String, u32)>,
}

/// Which GLSL dialect to write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    /// `#version 330 core`.
    Desktop330,
    /// `#version 300 es`.
    Es300,
}

impl Dialect {
    const fn version(self) -> glsl::Version {
        match self {
            Self::Desktop330 => glsl::Version::Desktop(330),
            Self::Es300 => glsl::Version::Embedded { version: 300, is_webgl: false },
        }
    }
}

/// Translates a theme's `shade` source to GLSL for both stages.
///
/// # Errors
///
/// A message naming the shader, the stage and naga's diagnostic.
pub fn translate(name: &str, shade: &str, dialect: Dialect) -> Result<Translated, String> {
    let source = module_source(shade);
    let module = naga::front::wgsl::parse_str(&source)
        .map_err(|e| format!("shader '{name}' (WGSL parse): {}", e.emit_to_string(&source)))?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .map_err(|e| format!("shader '{name}' (validation): {}", e.emit_to_string(&source)))?;

    // No ADJUST_COORDINATE_SPACE: the camera is the same GL-convention matrix
    // the mesh programs take as `u_model_view_proj`, and the fixed vertex
    // stage writes `camera.proj * pos` exactly as they do.
    let options = glsl::Options {
        version: dialect.version(),
        writer_flags: glsl::WriterFlags::empty(),
        binding_map: glsl::BindingMap::default(),
        zero_initialize_workgroup_memory: false,
    };

    let mut blocks = Vec::new();
    let mut samplers = Vec::new();
    let mut write = |stage: naga::ShaderStage, entry: &str| -> Result<String, String> {
        let label = match stage {
            naga::ShaderStage::Vertex => "vertex",
            _ => "fragment",
        };
        let pipeline = glsl::PipelineOptions {
            shader_stage: stage,
            entry_point: entry.to_string(),
            multiview: None,
        };
        let mut out = String::new();
        let reflection = glsl::Writer::new(
            &mut out,
            &module,
            &info,
            &options,
            &pipeline,
            naga::proc::BoundsCheckPolicies::default(),
        )
        .and_then(|mut writer| writer.write())
        .map_err(|e| format!("shader '{name}' ({label} GLSL): {e}"))?;

        for (handle, block) in &reflection.uniforms {
            let binding = module.global_variables[*handle].binding.as_ref();
            let point = match binding.map(|b| (b.group, b.binding)) {
                Some((0, 0)) => CAMERA_BINDING,
                Some((0, 1)) => PARAMS_BINDING,
                other => {
                    return Err(format!(
                        "shader '{name}' ({label}): unexpected uniform block {block} at {other:?}"
                    ));
                }
            };
            blocks.push((block.clone(), point));
        }
        for (sampler, mapping) in &reflection.texture_mapping {
            let binding = module.global_variables[mapping.texture].binding.as_ref();
            let unit = match binding.map(|b| (b.group, b.binding)) {
                Some((1, 0)) => 0,
                Some((1, 2)) => 1,
                other => {
                    return Err(format!(
                        "shader '{name}' ({label}): unexpected texture {sampler} at {other:?}"
                    ));
                }
            };
            samplers.push((sampler.clone(), unit));
        }
        Ok(out)
    };
    let vertex = write(naga::ShaderStage::Vertex, "vs_main")?;
    let fragment = write(naga::ShaderStage::Fragment, "fs_main")?;
    blocks.sort();
    blocks.dedup();
    samplers.sort();
    samplers.dedup();
    Ok(Translated { vertex, fragment, blocks, samplers })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r"
fn shade(f: Frag) -> vec4<f32> {
    let p = params.p[0];
    let uv = f.local / max(p.xy, vec2<f32>(1.0));
    let a = textureSample(tex0, samp0, uv);
    let b = textureSample(tex1, samp1, f.world * 0.001);
    let edge = abs(dpdx(f.local.x)) + p.z;
    return vec4<f32>(a.rgb * b.rgb * edge, a.a);
}
";

    fn check(dialect: Dialect, header: &str) {
        let t = translate("test/sample", SAMPLE, dialect).unwrap_or_else(|e| panic!("{e}"));
        assert!(t.vertex.starts_with(header), "{}", t.vertex);
        assert!(t.fragment.starts_with(header), "{}", t.fragment);
        assert!(t.fragment.contains("dFdx"), "{}", t.fragment);
        assert!(t.vertex.contains("Camera"), "{}", t.vertex);
        assert!(t.fragment.contains("Params"), "{}", t.fragment);
        assert!(!t.vertex.contains("gl_Position.yz"), "no coordinate adjustment: {}", t.vertex);

        let points: Vec<u32> = t.blocks.iter().map(|(_, point)| *point).collect();
        assert!(points.contains(&CAMERA_BINDING), "{:?}", t.blocks);
        assert!(points.contains(&PARAMS_BINDING), "{:?}", t.blocks);
        for (block, _) in &t.blocks {
            assert!(t.vertex.contains(block.as_str()) || t.fragment.contains(block.as_str()));
        }
        let mut units: Vec<u32> = t.samplers.iter().map(|(_, unit)| *unit).collect();
        units.sort_unstable();
        assert_eq!(units, [0, 1], "{:?}", t.samplers);
        for (sampler, _) in &t.samplers {
            assert!(t.fragment.contains(sampler.as_str()), "{sampler}");
        }
    }

    #[test]
    fn translates_to_desktop_330() {
        check(Dialect::Desktop330, "#version 330 core");
    }

    #[test]
    fn translates_to_es_300() {
        check(Dialect::Es300, "#version 300 es");
    }

    #[test]
    fn reports_the_shader_and_stage() {
        let err = translate("test/broken", "fn shade(f: Frag) -> vec4<f32> { return nope; }", Dialect::Desktop330)
            .unwrap_err();
        assert!(err.contains("test/broken"), "{err}");
        assert!(err.contains("WGSL"), "{err}");
    }
}
