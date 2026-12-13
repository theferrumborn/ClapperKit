//! Native texture dependencies must follow the prepared layer and mask tree.
use super::*;
use crate::{FrameCache, TEMP_ID};
use rve_render::{Backend, Renderer};
use std::{fs, path::PathBuf, sync::atomic::Ordering};

struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "native-texture-cache-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn image(&self, name: &str, color: [u8; 4]) {
        // A losslessly encoded indexed PNG expands to the opaque RGBA texture path.
        fs::write(
            self.0.join(name),
            super::pixel_cache_tests::indexed_png([0; 4], &[color]),
        )
        .unwrap();
    }

    fn open(&self, document: &Value) -> Project {
        let path = self.0.join("scene.json");
        fs::write(&path, serde_json::to_vec(document).unwrap()).unwrap();
        Project::open(&path).unwrap()
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn content(asset: &str) -> Value {
    json!({"type":"scene3d_textured","scene":{
        "width":8,"height":8,"clear_rgba":[0,0,0,0],"samples":"center",
        "meshes":[{"id":"mesh","source":{"type":"indexed","vertices":[
            {"position":[-1,-1,-3],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[1,-1,-3],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[-1,1,-3],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[1,1,-3],"normal":[0,0,1],"color":[1,1,1,1]}],
            "triangles":[[0,1,2],[1,3,2]]}}],
        "materials":[{"id":"mat","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},
            "diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"}],
        "objects":[{"id":"object","mesh":"mesh","material":"mat",
            "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
            "animations":{"translation":[],"rotation":[],"scale":[]},
            "casts_shadow":false,"receives_shadow":false}],
        "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},
            "animations":{"translation":[],"rotation":[]},
            "projection":{"type":"orthographic","vertical_span":2},"near":1,"far":9},
        "ambient_rgb":[1,1,1],"lights":[]},
        "textures":{"mesh_uvs":[{"mesh":"mesh","uv":[[0,0],[1,0],[0,1],[1,1]]}],
            "materials":[{"material":"mat","asset":asset}]}})
}

fn document() -> Value {
    // The visible texture belongs to a composition; the independent texture is a root mask.
    json!({"schema_version":23,"name":"native texture cache","width":8,"height":8,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,
        "background":[0,0,0,0],"fonts":[],
        "assets":[{"id":"image","path":"image.png","kind":"png"},
            {"id":"mask","path":"mask.png","kind":"png"},
            {"id":"unused","path":"unused.png","kind":"png"}],
        "compositions":[{"id":"child","width":8,"height":8,"duration_frames":1,
            "background":[0,0,0,0],"layers":[{"id":"textured",
                "content":content("image"),"color":[1,1,1,1]}]}],
        "layers":[{"id":"container","content":{"type":"composition","composition":"child"},
            "color":[1,1,1,1],"mask":{"content":content("mask")}}]})
}

fn observe(project: &Project, cache: &FrameCache) -> (String, Vec<u8>, BTreeSet<String>) {
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let prepared = renderer.prepare_frame(&project.scene, 0).unwrap();
    let assets = for_prepared(project, &prepared).unwrap().assets;
    let key = cache
        .key_with_prepared(project, &prepared, "native-texture-cache-cpu")
        .unwrap();
    let frame = renderer.render_prepared(&project.scene, &prepared).unwrap();
    (key, frame.rgba, assets)
}

#[test]
fn changed_texture_bytes_in_composition_and_mask_invalidate_frame_cache() {
    let root = Root::new();
    root.image("image.png", [255, 0, 0, 255]);
    root.image("mask.png", [255, 255, 255, 255]);
    root.image("unused.png", [10, 20, 30, 255]);
    let cache = FrameCache::new(&root.0, 1024 * 1024).unwrap();
    let scene = document();
    let original = root.open(&scene);
    let baseline = observe(&original, &cache);
    assert_eq!(baseline.2, BTreeSet::from(["image".into(), "mask".into()]));
    assert!(baseline.1.chunks_exact(4).any(|pixel| pixel[0] > 0));

    // An uncaptured asset cannot change this frame, while the old snapshot stays stable.
    root.image("unused.png", [100, 110, 120, 255]);
    assert_eq!(baseline, observe(&root.open(&scene), &cache));
    root.image("image.png", [0, 255, 0, 255]);
    let changed_image = observe(&root.open(&scene), &cache);
    assert_ne!(baseline.0, changed_image.0);
    assert_ne!(baseline.1, changed_image.1);
    assert_eq!(baseline, observe(&original, &cache));

    // Mask texture bytes must also enter the key, even when opaque alpha is unchanged.
    root.image("mask.png", [180, 180, 180, 255]);
    let changed_mask = observe(&root.open(&scene), &cache);
    assert_ne!(changed_image.0, changed_mask.0);
    assert_eq!(changed_image.2, changed_mask.2);
}

#[test]
fn font_cleanup_keeps_scene23_texture_bindings_and_scoped_fallbacks() {
    let mut value = document();
    value["fonts"] = json!([
        {"id":"fallback","path":"fallback.ttf","family":"Fallback"},
        {"id":"unused","path":"unused.ttf","family":"Unused"}]);
    value["font_scope"] = json!(["fallback"]);
    let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap();
    let cleaned = crate::font_cleanup::prune_unused_fonts(&scene).unwrap();
    assert_eq!(cleaned.removed_ids, ["unused"]);
    assert_eq!(cleaned.scene.layers, scene.layers);
    assert_eq!(cleaned.scene.compositions, scene.compositions);
    assert_eq!(cleaned.scene.font_scope, scene.font_scope);
    cleaned.scene.validate().unwrap();
}
