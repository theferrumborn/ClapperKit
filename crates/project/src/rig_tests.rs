//! Rig cache keys describe sampled geometry, never raw palette names or unused skeleton data.

use super::*;
use rve_render::{Backend, Renderer};
use serde_json::Value;

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "rig-project-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn open(&self, document: &Value) -> Project {
        let path = self.0.join("scene.json");
        fs::write(&path, serde_json::to_vec(document).unwrap()).unwrap();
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

fn document() -> Value {
    json!({"schema_version":8,"name":"Original rig cache oracle","width":64,"height":48,
        "fps":{"numerator":30,"denominator":1},"duration_frames":12,"background":[0,0,0,0],"fonts":[],
        "rig":{"bones":[
            {"id":"root","rest":{"x":10,"y":10}},
            {"id":"hand","parent":"root","rest":{"x":8}},
            {"id":"unused","rest":{}}],
            "poses":[{"id":"rest","bones":[]},
                {"id":"raised","bones":[{"bone":"hand","delta":{"x":4}}]},
                {"id":"far","bones":[{"bone":"hand","delta":{"x":12}}]}],
            "expressions":[{"id":"unused-face","parts":[{"layer":"part","delta":{"x":5}}]}],
            "playback":{"poses":[{"frame":0,"value":"rest"},{"frame":5,"value":"raised"},{"frame":11,"value":"far"}]}},
        "layers":[{"id":"part","color":[1,0,0,1],"content":{"type":"rect","width":4,"height":4},
            "rig_attachment":{"bone":"hand"}}]})
}

fn render(project: &Project, frame: u64) -> Frame {
    Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
        .unwrap()
        .render(&project.scene, frame)
        .unwrap()
}

#[test]
fn future_pose_unused_states_and_unused_bones_preserve_the_actual_early_pixels() {
    let root = Root::new();
    let mut value = document();
    let first = root.open(&value);
    let cache = root.cache();
    let early_key = cache.key(&first, 1).unwrap();
    let late_key = cache.key(&first, 7).unwrap();
    let early_pixels = render(&first, 1);
    let late_pixels = render(&first, 7);
    value["rig"]["poses"][2]["bones"][0]["delta"]["x"] = json!(20);
    value["rig"]["bones"][2]["rest"]["x"] = json!(7);
    value["rig"]["expressions"][0]["parts"][0]["delta"]["x"] = json!(15);
    let edited = root.open(&value);
    assert_eq!(early_key, cache.key(&edited, 1).unwrap());
    assert_eq!(early_pixels.rgba, render(&edited, 1).rgba);
    assert_ne!(late_key, cache.key(&edited, 7).unwrap());
    assert_ne!(late_pixels.rgba, render(&edited, 7).rgba);
    value["rig"]["bones"][0]["rest"]["x"] = json!(12);
    let ancestor = root.open(&value);
    assert_ne!(early_key, cache.key(&ancestor, 1).unwrap());
    assert_ne!(early_pixels.rgba, render(&ancestor, 1).rgba);
}

#[test]
fn compensating_bone_layer_and_camera_edits_share_the_fully_effective_affine_key() {
    let root = Root::new();
    let mut value = document();
    value["camera"] = json!({"position":[32,24,-10],"projection":{"type":"orthographic","pixels_per_unit":1},"near":1,"far":100});
    value["layers"][0]["transform"] = json!({"x":2});
    let first = root.open(&value);
    let cache = root.cache();
    let key = cache.key(&first, 0).unwrap();
    let pixels = render(&first, 0);
    // The source translation and camera move together; no raw camera or bone key should force a miss.
    value["rig"]["bones"][0]["rest"]["x"] = json!(13);
    value["layers"][0]["transform"]["x"] = json!(1);
    value["camera"]["position"][0] = json!(34);
    let equivalent = root.open(&value);
    assert_eq!(pixels.rgba, render(&equivalent, 0).rgba);
    assert_eq!(key, cache.key(&equivalent, 0).unwrap());
}

#[test]
fn child_override_and_mapped_pose_clock_invalidate_only_the_effective_child_state() {
    let root = Root::new();
    let mut value = document();
    let rig = value.as_object_mut().unwrap().remove("rig").unwrap();
    let parts = value["layers"].take();
    value["compositions"] = json!([{"id":"character","width":64,"height":48,"duration_frames":12,
        "background":[0,0,0,0],"rig":rig,"layers":parts}]);
    value["layers"] = json!([{"id":"instance","color":[1,1,1,1],
        "content":{"type":"composition","composition":"character"},
        "rig_playback":{"poses":[{"frame":0,"value":"rest"}]}}]);
    let first = root.open(&value);
    let cache = root.cache();
    let key = cache.key(&first, 0).unwrap();
    let pixels = render(&first, 0);
    value["layers"][0]["rig_playback"]["poses"][0]["value"] = json!("far");
    let overridden = root.open(&value);
    assert_ne!(key, cache.key(&overridden, 0).unwrap());
    assert_ne!(pixels.rgba, render(&overridden, 0).rgba);
    value["layers"][0]["rig_playback"] =
        json!({"poses":[{"frame":0,"value":"rest"},{"frame":11,"value":"far"}]});
    value["layers"][0]["timeline"] = json!({"stages":[{"mapping":{"start_frame":0,"delay_frames":0,"stagger_frames":0,
        "duration_frames":12,"iterations":1,"direction":"reverse"},"stagger_index":0}]});
    let reversed = root.open(&value);
    assert_eq!(render(&reversed, 0).rgba, render(&overridden, 0).rgba);
    assert_eq!(render(&reversed, 11).rgba, pixels.rgba);
    assert_ne!(
        cache.key(&reversed, 0).unwrap(),
        cache.key(&reversed, 11).unwrap()
    );
}

#[test]
fn expression_alpha_and_owner_or_bone_mask_placements_are_part_of_the_effective_state() {
    let root = Root::new();
    let mut value = document();
    value["rig"]["expressions"] =
        json!([{"id":"half","parts":[{"layer":"part","delta":{"opacity":0.5}}]}]);
    value["rig"]["playback"]["expressions"] = json!([{"frame":0,"value":"half"}]);
    value["layers"][0]["transform"] = json!({"opacity":0.5});
    value["layers"][0]["mask"] = json!({"content":{"type":"rect","width":4,"height":4}});
    let owner_mask = root.open(&value);
    let cache = root.cache();
    assert!(render(&owner_mask, 0).rgba.iter().all(|&byte| byte == 0));
    let owner_key = cache.key(&owner_mask, 0).unwrap();
    value["layers"][0]["rig_attachment"]["mask_space"] = json!("bone");
    let bone_mask = root.open(&value);
    let pixels = render(&bone_mask, 0);
    assert_eq!(
        &pixels.rgba[(10 * 64 + 18) * 4..(10 * 64 + 18) * 4 + 4],
        &[255, 0, 0, 64]
    );
    assert_ne!(owner_key, cache.key(&bone_mask, 0).unwrap());
    value["rig"]["expressions"][0]["parts"][0]["delta"]["opacity"] = json!(1);
    let opaque = root.open(&value);
    assert_ne!(
        cache.key(&bone_mask, 0).unwrap(),
        cache.key(&opaque, 0).unwrap()
    );
    assert_eq!(render(&opaque, 0).rgba[(10 * 64 + 18) * 4 + 3], 128);
}

#[test]
fn intentional_collapse_omits_bad_assets_but_derived_overflow_cannot_accept_an_old_frame() {
    let root = Root::new();
    fs::write(root.0.join("bad.png"), b"deliberately invalid image bytes").unwrap();
    let mut value = document();
    value["assets"] = json!([{"id":"bad","path":"bad.png","kind":"png"}]);
    value["layers"][0]["content"] = json!({"type":"image","asset":"bad","width":4,"height":4});
    value["rig"]["bones"][1]["rest"]["scale_x"] = json!(0);
    let collapsed = root.open(&value);
    let cache = root.cache();
    let transparent = render(&collapsed, 0);
    assert!(transparent.rgba.iter().all(|&byte| byte == 0));
    let key = cache.key(&collapsed, 0).unwrap();
    cache.store(&key, &transparent).unwrap();
    value["layers"] = json!([]);
    value["rig"]["expressions"] = json!([]);
    let no_parts = root.open(&value);
    assert_eq!(key, cache.key(&no_parts, 0).unwrap());
    let mut valid_value = document();
    valid_value["rig"]["bones"] = json!(
        (0..5)
            .map(|i| {
                let mut bone = json!({"id":format!("b{i}"),"rest":{}});
                if i > 0 {
                    bone["parent"] = json!(format!("b{}", i - 1));
                }
                bone
            })
            .collect::<Vec<_>>()
    );
    valid_value["rig"]["poses"] = json!([]);
    valid_value["rig"]["playback"] = json!({});
    valid_value["layers"][0]["rig_attachment"]["bone"] = json!("b4");
    let mut valid = root.open(&valid_value);
    let old = cache.key(&valid, 0).unwrap();
    cache.store(&old, &render(&valid, 0)).unwrap();
    for bone in valid_value["rig"]["bones"].as_array_mut().unwrap() {
        bone["rest"]["scale_x"] = json!(1e9);
        bone["rest"]["scale_y"] = json!(1e9);
    }
    valid.scene = serde_json::from_value(valid_value).unwrap();
    // Old verified pixels may exist on disk, but deriving a fresh key must reject the invalid FK chain.
    assert!(cache.load(&old, 64, 48).unwrap().is_some());
    assert!(cache.key(&valid, 0).is_err());
}

#[test]
fn explicit_v8_migration_without_a_rig_preserves_pixels_keys_and_source_bytes() {
    let root = Root::new();
    let mut value = document();
    value["schema_version"] = json!(7);
    value.as_object_mut().unwrap().remove("rig");
    value["layers"][0]
        .as_object_mut()
        .unwrap()
        .remove("rig_attachment");
    value["layers"][0]["transform"] = json!({"x":18,"y":10});
    let legacy = root.open(&value);
    let original = fs::read(&legacy.scene_path).unwrap();
    let upgraded = migrate_project(&legacy.scene_path, &root.0.join("v8.json"), 8).unwrap();
    assert_eq!(upgraded.scene.schema_version, 8);
    assert_eq!(render(&legacy, 0).rgba, render(&upgraded, 0).rgba);
    assert_eq!(
        root.cache().key(&legacy, 0).unwrap(),
        root.cache().key(&upgraded, 0).unwrap()
    );
    assert_eq!(fs::read(&legacy.scene_path).unwrap(), original);
    assert!(upgraded.scene.rig.is_none());
    assert!(upgraded.scene.layers[0].rig_attachment.is_none());
    assert!(upgraded.scene.layers[0].rig_playback.is_none());
    assert!(migrate_project(&upgraded.scene_path, &root.0.join("downgrade.json"), 7).is_err());
    assert!(!root.0.join("downgrade.json").exists());
}

#[test]
fn looped_child_rig_overrides_keep_the_root_karaoke_clock_in_cache_and_pixels() {
    let root = Root::new();
    fs::write(root.0.join("font.ttf"), FONT).unwrap();
    let value = json!({"schema_version":8,"name":"Original rig and lyric clock proof","width":48,"height":32,
        "fps":{"numerator":10,"denominator":1},"duration_frames":8,"background":[0,0,0,0],
        "fonts":[{"id":"body","path":"font.ttf","family":"Noto Sans"}],
        "audio":{"sample_rate":1000,"channels":1,"assets":[],"tracks":[],"word_cues":[
            {"text":"AB","start_sample":200,"end_sample":600}]},
        "layers":[{"id":"instance","color":[1,1,1,1],"content":{"type":"composition","composition":"child"},
            "rig_playback":{"poses":[{"frame":0,"value":"posed"}]},
            "timeline":{"stages":[{"mapping":{"start_frame":0,"delay_frames":0,"stagger_frames":0,
                "duration_frames":4,"iterations":2,"direction":"reverse"},"stagger_index":0}]}}],
        "compositions":[{"id":"child","width":48,"height":32,"duration_frames":4,"background":[0,0,0,0],
            "rig":{"bones":[{"id":"joint","rest":{"x":2}}],
                "poses":[{"id":"posed","bones":[{"bone":"joint","delta":{"x":4}}]}],"expressions":[],"playback":{}},
            "layers":[{"id":"word","color":[1,1,1,1],"transform":{"y":2},"rig_attachment":{"bone":"joint"},
                "content":{"type":"text","text":"AB","font":"body","size":16,"max_width":40},
                "karaoke":{"clock":{"type":"root_audio_word_cues"},"bindings":[{"cue_index":0,"byte_start":0,"byte_end":2}],
                    "mode":"step","before_color":[0,0,1,1],"active_color":[0,1,0,1],"after_color":[1,0,0,1]}}]}]});
    let project = root.open(&value);
    let tree0 = project.scene.evaluate_tree(0).unwrap();
    let tree4 = project.scene.evaluate_tree(4).unwrap();
    let child0 = tree0.layers[0].child.as_ref().unwrap();
    let child4 = tree4.layers[0].child.as_ref().unwrap();
    assert_eq!(child0.frame, child4.frame);
    assert_eq!(child0.layers[0].rig, child4.layers[0].rig);
    let cache = root.cache();
    assert_ne!(
        cache.key(&project, 0).unwrap(),
        cache.key(&project, 4).unwrap()
    );
    assert_ne!(render(&project, 0).rgba, render(&project, 4).rgba);
    // Different local child frames can still share pixels when both the FK pose and cue paint are held.
    assert_eq!(
        cache.key(&project, 2).unwrap(),
        cache.key(&project, 3).unwrap()
    );
    assert_eq!(render(&project, 2).rgba, render(&project, 3).rgba);
}

#[test]
fn collapsed_rig_masks_omit_unread_asset_bytes_but_keep_inversion_in_the_pixel_key() {
    let root = Root::new();
    let mut value = document();
    fs::write(root.0.join("mask.png"), b"invalid but unread mask A").unwrap();
    value["assets"] = json!([{"id":"mask","path":"mask.png","kind":"png"}]);
    value["layers"][0]["mask"] = json!({"content":{"type":"image","asset":"mask","width":4,"height":4},
        "transform":{"scale_x":0}});
    let first = root.open(&value);
    let cache = root.cache();
    let key = cache.key(&first, 0).unwrap();
    assert!(render(&first, 0).rgba.iter().all(|&byte| byte == 0));
    fs::write(
        root.0.join("mask.png"),
        b"different invalid but still unread mask B",
    )
    .unwrap();
    value["layers"][0]["mask"]["transform"]["x"] = json!(7);
    value["layers"][0]["mask"]["transform"]["opacity"] = json!(0.25);
    let changed = root.open(&value);
    assert_eq!(key, cache.key(&changed, 0).unwrap());
    assert_eq!(render(&first, 0).rgba, render(&changed, 0).rgba);
    value["layers"][0]["mask"]["invert"] = json!(true);
    let inverted = root.open(&value);
    assert_ne!(key, cache.key(&inverted, 0).unwrap());
    assert!(render(&inverted, 0).rgba.iter().any(|&byte| byte != 0));
}
