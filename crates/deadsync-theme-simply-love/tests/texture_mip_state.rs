//! Simply Love's textures carry no engine mip chains, whatever their hints.
//!
//! Frame comparisons cannot see per-texture sampler state, so this loads the
//! theme's startup textures and fonts plus every noteskin texture with the
//! ITGmania `(mipmaps)` hint through the same asset manager and headless
//! software renderer the tools use, and checks each one has a single level.
//! A positive control opts the same noteskin keys in, proving the check
//! would see a chain if one appeared.

use deadlib_assets::{AssetManager, mipmap::MipPolicy};
use deadlib_render::Backend;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_path_buf()
}

fn init_paths() {
    let root = root();
    let data = std::env::temp_dir().join(format!("sl-texture-mips-{}", std::process::id()));
    let _ = deadsync_assets::init_paths(deadsync_config::dirs::AssetPaths {
        search_roots: vec![root.clone()],
        graphic_roots: vec![root.join("assets/graphics")],
        texture_roots: [data.join("assets"), root.join("assets")],
        noteskin_roots: vec![root.join("assets/noteskins")],
        noteskin_pack_roots: vec![root.join("assets/noteskins")],
        noteskin_cache: data.join("cache/noteskins"),
        banner_cache: data.join("cache/banners"),
        cdtitle_cache: data.join("cache/cdtitles"),
    });
}

/// Every `(mipmaps)` noteskin texture, as texture keys.
fn hinted_noteskin_keys() -> Vec<String> {
    let mut keys = Vec::new();
    let mut dirs = vec![root().join("assets/noteskins")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.to_string_lossy().contains("(mipmaps)")
                && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
            {
                keys.push(deadsync_assets::textures::canonical_texture_key(&path));
            }
        }
    }
    keys.sort();
    keys
}

fn levels(assets: &AssetManager, key: &str) -> u32 {
    let handle = assets.texture_context().texture_handle(key);
    Backend::texture_mip_levels(assets.textures().get(&handle).unwrap_or_else(|| panic!("{key} not loaded")))
}

fn load_noteskins(assets: &mut AssetManager, backend: &mut Backend, keys: &[String]) {
    let needs_repeat = deadsync_theme_simply_love::asset_manifest().texture_needs_repeat_sampler;
    for key in keys {
        deadsync_assets::textures::ensure_texture_for_key(assets, backend, key, needs_repeat);
        assert!(assets.has_uploaded_texture_key(key), "{key} did not load");
    }
}

#[test]
fn simply_love_textures_have_one_level_on_mip_capable_backends() {
    init_paths();
    let mut backend = deadlib_render::create_headless_software_backend(
        64,
        64,
        deadlib_render::ProjectionMatrix::IDENTITY,
    );
    // The software renderer samples chains (as OpenGL does), so a texture
    // with one there would have been given one by the asset pipeline.
    assert!(backend.capabilities().mip_chain_upload);

    let mut assets = AssetManager::new();
    let manifest = deadsync_theme_simply_love::asset_manifest();
    assert!((manifest.texture_mip_policy)("noteskins/dance/cel/textures/Tap Note parts (mipmaps).png").is_off());
    deadsync_assets::load_initial_assets(&mut assets, &mut backend, manifest).unwrap();

    let keys = hinted_noteskin_keys();
    assert!(keys.len() >= 15, "expected the stock `(mipmaps)` noteskins, found {}", keys.len());
    load_noteskins(&mut assets, &mut backend, &keys);
    for key in &keys {
        // The hint itself is untouched (Metal still builds its own chain)...
        assert!(deadlib_assets::parse_texture_hints(key).sampler_desc().mipmaps, "{key}");
        // ...but no engine chain exists, so OpenGL and software draw level 0.
        assert_eq!(levels(&assets, key), 1, "{key}");
    }

    let mut chained = 0;
    for texture in assets.textures().values() {
        assert_eq!(Backend::texture_mip_levels(texture), 1, "a Simply Love texture gained mip levels");
        chained += 1;
    }
    assert!(chained > keys.len(), "startup textures were loaded too");

    // Positive control: opting the same keys in is visible to the check.
    let mut opted_in = AssetManager::new();
    opted_in.set_mip_policy(|key| {
        if key.starts_with("noteskins/") { MipPolicy::FULL } else { MipPolicy::OFF }
    });
    load_noteskins(&mut opted_in, &mut backend, &keys[..1]);
    assert!(levels(&opted_in, &keys[0]) > 1);
}
