//! Exact text poses, root cue clocks and immutable fonts participate in preview identity.

use super::*;
use rve_audio::{AudioFormat, AudioLimits, PcmBlock, WavSink};
use serde_json::Value;
use std::io::Cursor;

fn sandbox() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "text-project-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("sans.ttf"), FONT).unwrap();
    root
}

fn document() -> Value {
    json!({"schema_version":7,"name":"Original text state proof","width":64,"height":48,
        "fps":{"numerator":10,"denominator":1},"duration_frames":20,"background":[0,0,0,0],
        "fonts":[{"id":"sans","path":"sans.ttf","family":"Noto Sans"}],
        "audio":{"sample_rate":1000,"channels":1,"assets":[],"tracks":[],"word_cues":[
            {"text":"AB","start_sample":200,"end_sample":800},
            {"text":"unbound","start_sample":1000,"end_sample":1600}]},
        "layers":[{"id":"words","content":{"type":"text","text":"AB","font":"sans","size":20,"max_width":64},
            "color":[0.3,0.2,0.7,1],"transform":{"x":2,"y":2},
            "karaoke":{"clock":{"type":"root_audio_word_cues"},"bindings":[{"cue_index":0,"byte_start":0,"byte_end":2}],
                "mode":"step","before_color":[1,1,1,1],"active_color":[0.2,1,0.3,1],"after_color":[0.2,0.3,1,1]}}]})
}

fn open(root: &Path, value: &Value) -> Project {
    let path = root.join("scene.json");
    fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
    Project::open(&path).unwrap()
}

fn render(project: &Project, frame: u64) -> Frame {
    rve_render::Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap()
    .render(&project.scene, frame)
    .unwrap()
}

#[test]
fn step_and_cluster_sweep_hash_only_the_effective_cluster_paints() {
    let root = sandbox();
    let mut project = open(&root, &document());
    let cache = FrameCache::new(&root, 1024 * 1024).unwrap();
    for (left, right) in [(0, 1), (2, 7), (8, 19)] {
        assert_eq!(
            cache.key(&project, left).unwrap(),
            cache.key(&project, right).unwrap()
        );
        assert_eq!(render(&project, left).rgba, render(&project, right).rgba);
    }
    assert_ne!(
        cache.key(&project, 1).unwrap(),
        cache.key(&project, 2).unwrap()
    );
    assert_ne!(
        cache.key(&project, 7).unwrap(),
        cache.key(&project, 8).unwrap()
    );
    project.scene.layers[0].karaoke.as_mut().unwrap().mode = rve_scene::KaraokeMode::ClusterSweep;
    // Two shaped clusters advance at 200/500/800 samples; sub-step sample progress is invisible.
    for (left, right) in [(0, 4), (2, 3), (5, 7)] {
        assert_eq!(
            cache.key(&project, left).unwrap(),
            cache.key(&project, right).unwrap()
        );
        assert_eq!(render(&project, left).rgba, render(&project, right).rgba);
    }
    assert_ne!(
        cache.key(&project, 4).unwrap(),
        cache.key(&project, 5).unwrap()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn future_motion_edits_and_unreferenced_cues_do_not_discard_unchanged_frames() {
    let root = sandbox();
    let mut value = document();
    value["layers"][0]["text_motion"] = json!({"unit":"shaped_cluster","tracks":[{"property":"x","keyframes":[
        {"frame":0,"value":0},{"frame":5,"value":5},{"frame":19,"value":15}]}]});
    let mut project = open(&root, &value);
    let cache = FrameCache::new(&root, 1024 * 1024).unwrap();
    let early = cache.key(&project, 1).unwrap();
    let late = cache.key(&project, 10).unwrap();
    let pixels = render(&project, 1).rgba;
    project.scene.layers[0].text_motion.as_mut().unwrap().tracks[0].keyframes[2].value = 25.0;
    assert_eq!(early, cache.key(&project, 1).unwrap());
    assert_eq!(pixels, render(&project, 1).rgba);
    assert_ne!(late, cache.key(&project, 10).unwrap());
    project.scene.audio.as_mut().unwrap().word_cues[1].text = "changed unrelated cue".into();
    project.scene.audio.as_mut().unwrap().word_cues[1].start_sample = 1100;
    assert_eq!(early, cache.key(&project, 1).unwrap());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reverse_loop_child_motion_retains_the_root_audio_clock() {
    let root = sandbox();
    let mut value = document();
    value["audio"]["word_cues"] = json!([{"text":"AB","start_sample":1000,"end_sample":1800}]);
    value["layers"][0]["text_motion"] = json!({"unit":"shaped_cluster","tracks":[{"property":"x","keyframes":[
        {"frame":0,"value":0},{"frame":9,"value":18}]}]});
    let child_layers = value["layers"].take();
    value["compositions"] = json!([{"id":"child","width":64,"height":48,"duration_frames":10,
        "background":[0,0,0,0],"layers":child_layers}]);
    value["layers"] = json!([{"id":"instance","color":[1,1,1,1],"content":{"type":"composition","composition":"child"},
        "timeline":{"stages":[{"mapping":{"start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":10,
            "iterations":2,"direction":"reverse"},"stagger_index":0}]}}]);
    let mut project = open(&root, &value);
    let cache = FrameCache::new(&root, 1024 * 1024).unwrap();
    // Frames 1/11 have identical child-local motion but different root cue paint.
    assert_ne!(
        cache.key(&project, 1).unwrap(),
        cache.key(&project, 11).unwrap()
    );
    assert_ne!(render(&project, 1).rgba, render(&project, 11).rgba);
    project.scene.compositions[0].layers[0].karaoke = None;
    assert_eq!(
        cache.key(&project, 1).unwrap(),
        cache.key(&project, 11).unwrap()
    );
    assert_eq!(render(&project, 1).rgba, render(&project, 11).rgba);
    assert_ne!(
        cache.key(&project, 0).unwrap(),
        cache.key(&project, 9).unwrap()
    );
    assert_ne!(render(&project, 0).rgba, render(&project, 9).rgba);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn invalid_partial_ligature_or_utf8_bindings_fail_even_when_a_frame_was_cached() {
    let root = sandbox();
    let mut value = document();
    value["layers"][0]["content"]["text"] = "office".into();
    value["audio"]["word_cues"][0]["text"] = "office".into();
    value["layers"][0]["karaoke"]["bindings"][0]["byte_end"] = 6.into();
    let mut project = open(&root, &value);
    let cache = FrameCache::new(&root, 1024 * 1024).unwrap();
    let key = cache.key(&project, 3).unwrap();
    cache.store(&key, &render(&project, 3)).unwrap();
    assert!(cache.load(&key, 64, 48).unwrap().is_some());
    project.scene.audio.as_mut().unwrap().word_cues[0].text = "f".into();
    let binding = &mut project.scene.layers[0].karaoke.as_mut().unwrap().bindings[0];
    binding.byte_start = 1;
    binding.byte_end = 2;
    // Cheap UTF-8/cue admission passes, but the pinned font shapes ffi as an atomic cluster.
    project.scene.validate().unwrap();
    let error = cache.key(&project, 3).unwrap_err().to_string();
    assert!(error.contains("cluster"), "{error}");
    assert!(cache.load(&key, 64, 48).unwrap().is_some());
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&project.scene).unwrap(),
    )
    .unwrap();
    assert!(Project::open(&root.join("scene.json")).is_err());
    value["layers"][0]["content"]["text"] = "İ".into();
    value["layers"][0]["karaoke"]["bindings"][0] =
        json!({"cue_index":0,"byte_start":1,"byte_end":2});
    value["audio"]["word_cues"][0]["text"] = "İ".into();
    fs::write(root.join("scene.json"), serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(Project::open(&root.join("scene.json")).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn fallback_font_bytes_are_snapshotted_before_cache_lookup_and_render() {
    let root = sandbox();
    let arabic = include_bytes!("../../../assets/fonts/NotoNaskhArabic-Regular.ttf");
    fs::write(root.join("arabic.ttf"), arabic).unwrap();
    let mut value = document();
    value["fonts"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"arabic","path":"arabic.ttf","family":"Noto Naskh Arabic"}));
    value["layers"][0]["content"]["text"] = "Aا".into();
    value["layers"][0]
        .as_object_mut()
        .unwrap()
        .remove("karaoke");
    value["layers"][0]["text_motion"] = json!({"unit":"shaped_cluster"});
    let old = open(&root, &value);
    let cache = FrameCache::new(&root, 1024 * 1024).unwrap();
    let key = cache.key(&old, 3).unwrap();
    let pixels = render(&old, 3).rgba;
    assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] > 0));
    let mut changed = arabic.to_vec();
    changed.push(0);
    fs::write(root.join("arabic.ttf"), changed).unwrap();
    assert_eq!(key, cache.key(&old, 3).unwrap());
    assert_eq!(pixels, render(&old, 3).rgba);
    let new = Project::open(&root.join("scene.json")).unwrap();
    assert_ne!(old.asset_hashes, new.asset_hashes);
    assert_ne!(key, cache.key(&new, 3).unwrap());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn changed_pcm_only_changes_the_bundle_identity_and_v7_migration_never_downgrades() {
    let root = sandbox();
    let mut value = document();
    value["audio"]["assets"] = json!([{"id":"voice","path":"voice.wav"}]);
    value["audio"]["tracks"] =
        json!([{"id":"voice","asset":"voice","start_frame":0,"end_frame":20,"channel_map":[[1]]}]);
    let write_pcm = |sample| {
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 1000,
            channels: 1,
        };
        let mut bytes = Cursor::new(Vec::new());
        let mut sink = WavSink::new(&mut bytes, format, &limits).unwrap();
        sink.write_block(&PcmBlock::new(0, format, vec![sample; 2000], &limits).unwrap())
            .unwrap();
        sink.finalize().unwrap();
        fs::write(root.join("voice.wav"), bytes.into_inner()).unwrap();
    };
    write_pcm(0.25);
    let old = open(&root, &value);
    let cache = FrameCache::new(&root, 1024 * 1024).unwrap();
    let key = cache.key(&old, 3).unwrap();
    write_pcm(-0.25);
    let new = Project::open(&root.join("scene.json")).unwrap();
    assert_ne!(old.content_hash, new.content_hash);
    assert_eq!(key, cache.key(&new, 3).unwrap());
    assert!(migrate_project(&new.scene_path, &root.join("back.json"), 6).is_err());
    assert!(!root.join("back.json").exists());
    let mut legacy = document();
    legacy["schema_version"] = 6.into();
    legacy["layers"][0]
        .as_object_mut()
        .unwrap()
        .remove("karaoke");
    let path = root.join("legacy.json");
    let bytes = serde_json::to_vec(&legacy).unwrap();
    fs::write(&path, &bytes).unwrap();
    let migrated = migrate_project(&path, &root.join("migrated.json"), 7).unwrap();
    assert_eq!(migrated.scene.schema_version, 7);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert!(migrated.scene.layers[0].text_motion.is_none());
    assert!(migrated.scene.layers[0].karaoke.is_none());
    fs::remove_dir_all(root).unwrap();
}
