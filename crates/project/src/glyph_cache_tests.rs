//! Prepared sampled glyph fields, exact local clocks and pinned fonts own preview identity.

use super::*;
use crate::{FONT, FrameCache, TEMP_ID};
use rve_render::{Backend, Frame, Renderer};
use std::{fs, path::PathBuf, sync::atomic::Ordering};

#[path = "../../../apps/mcp/tests/support/glyph_contract.rs"]
mod fixture;

fn document() -> Value {
    let mut value = fixture::document();
    // Transparent output lets nonempty coverage checks observe the field rather than a solid backdrop.
    value["background"] = json!([0, 0, 0, 0]);
    value
}

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "glyph-cache-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("sans.ttf"), FONT).unwrap();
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

#[derive(Debug, PartialEq)]
struct Observed {
    key: String,
    frame: Frame,
    source: String,
    mask: Option<String>,
}

fn observe(project: &Project, cache: &FrameCache, frame: u64) -> Observed {
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    observe_with_renderer(project, cache, &mut renderer, frame)
}

fn observe_with_renderer(
    project: &Project,
    cache: &FrameCache,
    renderer: &mut Renderer,
    frame: u64,
) -> Observed {
    let prepared = renderer.prepare_frame(&project.scene, frame).unwrap();
    let key = cache
        .key_with_prepared(project, &prepared, "glyph-test-cpu")
        .unwrap();
    let source_key = rve_render::scoped_layer_key("root", &project.scene.layers[0].id);
    let source = prepared.glyph_field_digest(0, &source_key).unwrap();
    let mask = project.scene.layers[0].mask.as_ref().map(|_| {
        prepared
            .glyph_field_digest(0, &rve_render::scoped_mask_key(&source_key))
            .unwrap()
    });
    let image = renderer.render_prepared(&project.scene, &prepared).unwrap();
    Observed {
        key,
        frame: image,
        source,
        mask,
    }
}

#[test]
fn static_glyph_source_and_mask_repeat_at_large_random_access_clocks() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = document();
    value["duration_frames"] = json!(u64::MAX);
    let project = root.open(&value);
    let initial = observe(&project, &cache, 0);
    assert!(initial.frame.rgba.chunks_exact(4).any(|pixel| pixel[3] > 0));
    cache.store(&initial.key, &initial.frame).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    for frame in [19, 3, (1_u64 << 53) + 1, u64::MAX - 1, 0] {
        let next = observe_with_renderer(&project, &cache, &mut renderer, frame);
        assert_eq!(next, initial);
        assert_eq!(
            cache.load(&next.key, 96, 64).unwrap(),
            Some(initial.frame.clone())
        );
    }
    let prepared = renderer.prepare_frame(&project.scene, 0).unwrap();
    let state = for_prepared(&project, &prepared).unwrap();
    assert!(state.needs_fonts);
    assert!(state.assets.is_empty());
    assert_eq!(
        state.value["layers"][0]["content"]["type"],
        "prepared_glyph_field"
    );
    assert_eq!(
        state.value["layers"][0]["mask"]["content"]["type"],
        "prepared_glyph_field"
    );
    // Authored text and future circle tracks are represented by the actual prepared numeric field.
    assert!(state.value["layers"][0]["content"].get("field").is_none());
}

#[test]
fn source_and_mask_changes_invalidate_their_actual_prepared_fields() {
    let root = Root::new();
    let cache = root.cache();
    let value = document();
    let initial = observe(&root.open(&value), &cache, 0);
    for (pointer, replacement, source_changes) in [
        ("/layers/0/content/field/glyph/text", json!("OO"), true),
        (
            "/layers/0/content/field/glyph/alpha_threshold",
            json!(240),
            true,
        ),
        ("/layers/0/content/field/blobs/0/radius", json!(13), true),
        (
            "/layers/0/content/field/operation",
            json!("intersection"),
            true,
        ),
        (
            "/layers/0/mask/content/field/operation",
            json!("intersection"),
            false,
        ),
        (
            "/layers/0/mask/content/field/blobs/0/radius",
            json!(8),
            false,
        ),
    ] {
        let mut changed = value.clone();
        *changed.pointer_mut(pointer).unwrap() = replacement;
        let next = observe(&root.open(&changed), &cache, 0);
        assert_ne!(next.key, initial.key, "cache ignored {pointer}");
        assert_ne!(next.frame, initial.frame, "pixels ignored {pointer}");
        if source_changes {
            assert_ne!(
                next.source, initial.source,
                "source digest ignored {pointer}"
            );
            assert_eq!(next.mask, initial.mask);
        } else {
            assert_eq!(next.source, initial.source);
            assert_ne!(next.mask, initial.mask, "mask digest ignored {pointer}");
        }
    }
}

#[test]
fn future_circle_tracks_and_redundant_constant_keys_reuse_current_effective_state() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = document();
    value["layers"][0]["content"]["field"]["blobs"][0]["animations"] = json!([
        {"property":"x","keyframes":[{"frame":0,"value":24},{"frame":5,"value":24},{"frame":19,"value":40}]}]);
    let old = root.open(&value);
    let early = observe(&old, &cache, 1);
    let late = observe(&old, &cache, 12);
    value["layers"][0]["content"]["field"]["blobs"][0]["animations"][0]["keyframes"][2]["value"] =
        json!(48);
    let changed = root.open(&value);
    assert_ne!(old.content_hash, changed.content_hash);
    assert_eq!(observe(&changed, &cache, 1), early);
    let changed_late = observe(&changed, &cache, 12);
    assert_ne!(changed_late.key, late.key);
    assert_ne!(changed_late.source, late.source);
    assert_ne!(changed_late.frame, late.frame);

    let mut constant = document();
    let initial = observe(&root.open(&constant), &cache, 0);
    constant["layers"][0]["content"]["field"]["blobs"][0]["animations"] = json!([
        {"property":"x","keyframes":[{"frame":0,"value":24},{"frame":7,"value":24},{"frame":19,"value":24}]}]);
    // A changed authoring list is not an output dependency when its evaluated numeric value is held.
    assert_eq!(observe(&root.open(&constant), &cache, 12), initial);
}

#[test]
fn glyph_only_operation_and_smoothing_do_not_create_spurious_cache_dependencies() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = document();
    value["layers"][0].as_object_mut().unwrap().remove("mask");
    value["layers"][0]["content"]["field"]["blobs"] = json!([]);
    value["layers"][0]["content"]["field"]["operation"] = json!("union");
    value["layers"][0]["content"]["field"]["smoothness"] = json!(0);
    let initial = observe(&root.open(&value), &cache, 0);
    assert!(initial.frame.rgba.chunks_exact(4).any(|pixel| pixel[3] > 0));
    value["layers"][0]["content"]["field"]["operation"] = json!("intersection");
    value["layers"][0]["content"]["field"]["smoothness"] = json!(5);
    // With no circles there is no combination stage; both authored modes shade the same glyph.
    assert_eq!(observe(&root.open(&value), &cache, 19), initial);
}

#[test]
fn glyph_timeline_remaps_source_but_visibility_start_and_mask_keep_owner_time() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = document();
    value["duration_frames"] = json!(30);
    for (pointer, end) in [
        ("/layers/0/content/field/blobs/0/animations", 40),
        ("/layers/0/mask/content/field/blobs/0/animations", 30),
    ] {
        *value.pointer_mut(pointer).unwrap() = json!([
            {"property":"x","keyframes":[{"frame":0,"value":24},{"frame":10,"value":end},{"frame":24,"value":end}]}]);
    }
    let project = root.open(&value);
    let early = observe(&project, &cache, 1);
    let held = observe(&project, &cache, 19);
    assert_ne!(early.key, held.key);
    assert_ne!(early.frame, held.frame);
    assert_eq!(observe(&project, &cache, 24), held);
    value["layers"][0]["start_frame"] = json!(5);
    let shifted = root.open(&value);
    // As with existing liquid, visibility start alone does not remap the source clock.
    assert_eq!(observe(&shifted, &cache, 6), observe(&project, &cache, 6));
    assert_eq!(observe(&shifted, &cache, 29), held);
    value["layers"][0]["timeline"] = json!({"stages":[{"mapping":{
        "start_frame":5,"duration_frames":25,"direction":"normal","delay_frames":0,
        "stagger_frames":0,"iterations":1},"stagger_index":0}]});
    let retimed = root.open(&value);
    let retimed_early = observe(&retimed, &cache, 6);
    // Explicit mapping selects source time one; the inline mask still samples owner time six.
    assert_eq!(retimed_early.source, early.source);
    assert_eq!(retimed_early.mask, observe(&project, &cache, 6).mask);
    assert_ne!(retimed_early.mask, early.mask);
    assert_ne!(retimed_early.key, early.key);
    assert_eq!(observe(&retimed, &cache, 29), held);
}

#[test]
fn glyph_numeric_state_ignores_seed_while_owner_key_keeps_its_existing_seed_policy() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = document();
    let initial = observe(&root.open(&value), &cache, 0);
    value["seed"] = json!(u64::MAX);
    let changed = observe(&root.open(&value), &cache, 0);
    assert_eq!(changed.source, initial.source);
    assert_eq!(changed.mask, initial.mask);
    assert_eq!(changed.frame, initial.frame);
    // The pre-existing owner state conservatively hashes its seed for every content kind.
    assert_ne!(changed.key, initial.key);
}

#[test]
fn glyph_font_snapshots_remain_pinned_and_font_bytes_are_frame_dependencies() {
    let root = Root::new();
    let cache = root.cache();
    let value = document();
    let old = root.open(&value);
    let initial = observe(&old, &cache, 0);
    let mut changed_font = FONT.to_vec();
    changed_font.push(0);
    fs::write(root.0.join("sans.ttf"), changed_font).unwrap();
    assert_eq!(observe(&old, &cache, 19), initial);
    let changed = Project::open(&old.scene_path).unwrap();
    assert_ne!(changed.asset_hashes, old.asset_hashes);
    let next = observe(&changed, &cache, 0);
    assert_ne!(next.key, initial.key);
    // Trailing font bytes change immutable identity without changing this font's actual outlines.
    assert_eq!(next.frame, initial.frame);
}

#[test]
fn reused_renderer_rejects_uncaptured_dormant_glyph_font_before_cache_reuse() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = document();
    value["compositions"] = json!([{"id":"unused","width":96,"height":64,"duration_frames":20,
        "background":[0,0,0,0],"layers":[{"id":"dormant","color":[1,1,1,1],"content":fixture::glyph_field()}]}]);
    let mut project = root.open(&value);
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let initial = observe_with_renderer(&project, &cache, &mut renderer, 0);
    cache.store(&initial.key, &initial.frame).unwrap();
    let mut font = project.scene.fonts[0].clone();
    font.id = "uncaptured".into();
    project.scene.fonts.push(font);
    let Content::GlyphField { field } = &mut project.scene.compositions[0].layers[0].content else {
        unreachable!();
    };
    field.glyph.font = "uncaptured".into();
    // This is a valid declaration but not part of the immutable input bytes captured by the renderer.
    project.scene.validate().unwrap();
    assert!(renderer.prepare_frame(&project.scene, 0).is_err());
    assert!(cache.key(&project, 0).is_err());
    assert_eq!(
        cache.load(&initial.key, 96, 64).unwrap(),
        Some(initial.frame)
    );
}

#[test]
fn explicit_scene14_migration_preserves_legacy_data_and_glyph_documents_never_downgrade() {
    let root = Root::new();
    let glyph = root.open(&document());
    assert!(crate::migrate_project(&glyph.scene_path, &root.0.join("back.json"), 13).is_err());
    assert!(!root.0.join("back.json").exists());
    let mut legacy = document();
    legacy["schema_version"] = json!(13);
    legacy["layers"][0]["content"] = json!({"type":"circle","radius":8});
    legacy["layers"][0].as_object_mut().unwrap().remove("mask");
    let source = root.0.join("legacy.json");
    let bytes = serde_json::to_vec(&legacy).unwrap();
    fs::write(&source, &bytes).unwrap();
    let old = Project::open(&source).unwrap();
    let migrated = crate::migrate_project(&source, &root.0.join("migrated.json"), 14).unwrap();
    assert_eq!(migrated.scene.schema_version, 14);
    assert_eq!(migrated.scene.layers, old.scene.layers);
    assert_eq!(migrated.scene.fonts, old.scene.fonts);
    assert_eq!(fs::read(&source).unwrap(), bytes);
}
