//! Effective ordered brush plans own source and mask cache identity.

use super::*;
use crate::{FrameCache, TEMP_ID};
use rve_render::{Backend, Frame, Renderer};
use std::{fs, path::PathBuf, sync::atomic::Ordering};

#[path = "../../../apps/mcp/tests/support/brush_contract.rs"]
mod fixture;

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "brush-cache-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn open(&self, value: &Value) -> Project {
        let path = self.0.join("scene.json");
        fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
        Project::open(&path).unwrap()
    }
    fn cache(&self) -> FrameCache {
        FrameCache::new(&self.0, 1024 * 1024).unwrap()
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn key_and_frame(project: &Project, cache: &FrameCache, frame: u64) -> (String, Frame) {
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let prepared = renderer.prepare_frame(&project.scene, frame).unwrap();
    let key = cache
        .key_with_prepared(project, &prepared, "brush-test-cpu")
        .unwrap();
    let image = renderer.render_prepared(&project.scene, &prepared).unwrap();
    (key, image)
}

#[test]
fn static_brush_reuses_prepared_source_and_mask_state_across_shuffled_seeks() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = fixture::document();
    value["duration_frames"] = json!(u64::MAX);
    let project = root.open(&value);
    let initial = key_and_frame(&project, &cache, 0);
    assert!(initial.1.rgba.chunks_exact(4).any(|pixel| pixel[3] > 0));
    cache.store(&initial.0, &initial.1).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    for frame in [19, 3, (1_u64 << 53) + 1, u64::MAX - 1, 0] {
        let prepared = renderer.prepare_frame(&project.scene, frame).unwrap();
        let key = cache
            .key_with_prepared(&project, &prepared, "brush-test-cpu")
            .unwrap();
        let image = renderer.render_prepared(&project.scene, &prepared).unwrap();
        assert_eq!((key.clone(), image), initial);
        assert_eq!(cache.load(&key, 32, 24).unwrap(), Some(initial.1.clone()));
    }
    let prepared = renderer.prepare_frame(&project.scene, 0).unwrap();
    let state = for_prepared(&project, &prepared).unwrap().value;
    assert_eq!(state["layers"][0]["content"]["type"], "prepared_brush");
    assert_eq!(
        state["layers"][0]["mask"]["content"]["type"],
        "prepared_brush"
    );
    assert!(state["layers"][0]["content"].get("stroke").is_none());
}

#[test]
fn reused_renderer_admits_dormant_brush_svg_bindings_before_a_cached_frame() {
    let root = Root::new();
    let cache = root.cache();
    fs::write(
        root.0.join("ink.svg"),
        br#"<svg width="32" height="24"><path id="ink" d="M4 12L28 12"/></svg>"#,
    )
    .unwrap();
    let mut value = fixture::document();
    value["assets"] = json!([{"id":"ink","path":"ink.svg","kind":"svg"}]);
    let mut dormant = fixture::stroke();
    dormant["stroke"]["source"] = json!({"type":"svg_path","asset":"ink","path_id":"ink"});
    value["compositions"] = json!([{"id":"unused","width":32,"height":24,"duration_frames":20,
        "background":[0,0,0,0],"layers":[{"id":"hidden","color":[1,1,1,1],"content":dormant}]}]);
    let mut project = root.open(&value);
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let prepared = renderer.prepare_frame(&project.scene, 0).unwrap();
    let key = cache
        .key_with_prepared(&project, &prepared, "brush-test-cpu")
        .unwrap();
    let image = renderer.render_prepared(&project.scene, &prepared).unwrap();
    cache.store(&key, &image).unwrap();
    drop(prepared);
    let Content::BrushStroke { stroke } = &mut project.scene.compositions[0].layers[0].content
    else {
        unreachable!();
    };
    let rve_scene::VectorSource::SvgPath { path_id, .. } = &mut stroke.source else {
        unreachable!();
    };
    *path_id = "missing".into();
    // Scene syntax admits the asset ID; immutable SVG path admission must catch this unused name.
    project.scene.validate().unwrap();
    assert!(renderer.prepare_frame(&project.scene, 0).is_err());
    assert!(cache.key(&project, 0).is_err());
    assert_eq!(cache.load(&key, 32, 24).unwrap(), Some(image));
}

#[test]
fn source_mask_and_post_deposition_effect_changes_invalidate_their_effective_frame() {
    let root = Root::new();
    let cache = root.cache();
    let value = fixture::document();
    let initial = key_and_frame(&root.open(&value), &cache, 0);
    for (pointer, replacement) in [
        ("/layers/0/content/stroke/spacing", json!(5)),
        ("/layers/0/content/stroke/tip/hardness", json!(1)),
        ("/layers/0/content/stroke/pigment_variation", json!(0.7)),
        ("/layers/0/content/stroke/seed", json!(92)),
        ("/layers/0/mask/content/stroke/width", json!(3)),
        ("/layers/0/mask/content/stroke/grain/amount", json!(0.8)),
        ("/layers/0/mask/invert", json!(true)),
        ("/layers/0/color", json!([0.9, 0.1, 0.2, 0.8])),
    ] {
        let mut changed = value.clone();
        *changed.pointer_mut(pointer).unwrap() = replacement;
        let next = key_and_frame(&root.open(&changed), &cache, 0);
        assert_ne!(next.0, initial.0, "cache ignored {pointer}");
        assert_ne!(next.1, initial.1, "pixels ignored {pointer}");
    }
    let mut changed = value;
    changed["layers"][0]["effects"] =
        json!([{"type":"alpha_outline","radius_px":1,"color":[1,0,0,1]}]);
    let outlined = key_and_frame(&root.open(&changed), &cache, 0);
    assert_ne!(outlined.0, initial.0);
    assert_ne!(outlined.1, initial.1);
}

#[test]
fn zero_randomness_ignores_seed_and_unused_grain_configuration() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = fixture::document();
    for pointer in ["/layers/0/content/stroke", "/layers/0/mask/content/stroke"] {
        let stroke = value.pointer_mut(pointer).unwrap();
        stroke["jitter"] = json!(0);
        stroke["pigment_variation"] = json!(0);
        stroke["grain"]["amount"] = json!(0);
    }
    let initial = key_and_frame(&root.open(&value), &cache, 0);
    for pointer in ["/layers/0/content/stroke", "/layers/0/mask/content/stroke"] {
        let stroke = value.pointer_mut(pointer).unwrap();
        stroke["seed"] = json!(u64::MAX);
        stroke["grain"]["cell_size"] = json!(17);
    }
    // Identity configuration must not gain a dependency on random domains it never samples.
    assert_eq!(key_and_frame(&root.open(&value), &cache, 19), initial);
}

#[test]
fn reveal_keys_only_current_lattice_membership_and_preserves_local_clock() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = fixture::document();
    value["layers"][0].as_object_mut().unwrap().remove("mask");
    value["layers"][0]["content"]["stroke"]["reveal"] = json!({"keyframes":[
        {"frame":0,"range":{"start":0,"end":0}},
        {"frame":10,"range":{"start":0,"end":1}},
        // This final held key also fits the fifteen-frame clock after the five-frame start shift.
        {"frame":14,"range":{"start":0,"end":1}}]});
    let early = key_and_frame(&root.open(&value), &cache, 1);
    let settled = key_and_frame(&root.open(&value), &cache, 12);
    assert_ne!(early.0, settled.0);
    assert_ne!(early.1, settled.1);
    assert_eq!(key_and_frame(&root.open(&value), &cache, 19), settled);
    value["layers"][0]["start_frame"] = json!(5);
    assert_eq!(key_and_frame(&root.open(&value), &cache, 6), early);
}

#[test]
fn source_and_morph_svg_bytes_are_captured_dependencies_even_at_zero_progress() {
    let root = Root::new();
    let cache = root.cache();
    let first = br#"<svg width="32" height="24"><path id="ink" d="M4 12L28 12"/></svg>"#;
    let second = br#"<svg width="32" height="24"><path id="ink" d="M4 18L28 18"/></svg>"#;
    fs::write(root.0.join("source.svg"), first).unwrap();
    fs::write(root.0.join("target.svg"), first).unwrap();
    let mut value = fixture::document();
    value["assets"] = json!([{"id":"source","path":"source.svg","kind":"svg"},
        {"id":"target","path":"target.svg","kind":"svg"}]);
    let stroke = &mut value["layers"][0]["content"]["stroke"];
    stroke["source"] = json!({"type":"svg_path","asset":"source","path_id":"ink"});
    stroke["morph"] = json!({"target":{"type":"svg_path","asset":"target","path_id":"ink"},
        "keyframes":[{"frame":0,"progress":0},{"frame":19,"progress":1}]});
    let old = root.open(&value);
    let initial = key_and_frame(&old, &cache, 0);
    let mut assets = BTreeSet::new();
    let mut fonts = false;
    record_content_dependencies(&old.scene.layers[0].content, &mut assets, &mut fonts);
    assert_eq!(assets, BTreeSet::from(["source".into(), "target".into()]));
    assert!(!fonts);
    fs::write(root.0.join("target.svg"), second).unwrap();
    assert_eq!(key_and_frame(&old, &cache, 0), initial);
    let changed = Project::open(&old.scene_path).unwrap();
    assert_ne!(changed.content_hash, old.content_hash);
    assert_ne!(key_and_frame(&changed, &cache, 0).0, initial.0);
    // Asset admission must still resolve an unused named target before a known frame can be reused.
    value["layers"][0]["content"]["stroke"]["morph"]["target"]["path_id"] = json!("missing");
    assert!(
        Project::open(&{
            let path = root.0.join("invalid.json");
            fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
            path
        })
        .is_err()
    );
}
