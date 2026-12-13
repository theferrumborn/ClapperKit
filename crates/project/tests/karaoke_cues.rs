//! Authored cue strings become UTF-8 spans with real shaping and root sample timing.
use rve_project::{
    Project,
    karaoke_cues::{
        KaraokeCueLayoutScript, KaraokeCueScript, prepare_karaoke_cue_layout, prepare_karaoke_cues,
    },
};
use rve_render::{Backend, Renderer};
use rve_scene::Content;
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

fn fixture() -> (Project, PathBuf) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "karaoke-cues-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            FIXTURE_ID.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("font.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    fs::write(
        root.join("arabic.ttf"),
        include_bytes!("../../../assets/fonts/NotoNaskhArabic-Regular.ttf"),
    )
    .unwrap();
    let scene = json!({"schema_version":20,"name":"Authored karaoke","width":400,"height":80,"fps":{"numerator":30000,"denominator":1001},"duration_frames":10,"background":[0,0,0,0],
        "fonts":[{"id":"body","path":"font.ttf","family":"Noto Sans"},{"id":"arabic","path":"arabic.ttf","family":"Noto Naskh Arabic"}],
        "audio":{"sample_rate":48000,"channels":1,"assets":[],"tracks":[],"word_cues":[
        {"text":"Türkçe","start_sample":0,"end_sample":1602},{"text":"e\u{301}","start_sample":1602,"end_sample":4805},{"text":"مرحبا","start_sample":4805,"end_sample":9600}]},
        "layers":[{"id":"lyric","color":[1,1,1,1],"transform":{"x":3,"y":3},"content":{"type":"text","text":"placeholder","font":"body","size":28,"max_width":390}}]});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    (Project::open(&root.join("scene.json")).unwrap(), root)
}
fn script() -> KaraokeCueScript {
    serde_json::from_value(json!({"version":1,"layer_id":"lyric","first_cue":0,"last_cue":2,"separator":" / ","mode":"step","before_color":[0,0,1,1],"active_color":[1,0,0,1],"after_color":[0,1,0,1]})).unwrap()
}

#[test]
fn authored_karaoke_fits_a_static_box_without_changing_cue_timing() {
    let (mut project, root) = fixture();
    let prepared = prepare_karaoke_cues(&project, &script()).unwrap();
    project.scene = prepared.scene;
    let original = project.scene.clone();
    let fitted = rve_project::text_box::prepare_static_text_box(
        &project,
        "lyric",
        [30.0, 10.0, 180.0, 60.0],
        8.0,
        36.0,
        15,
    )
    .unwrap();
    assert_eq!(project.scene, original);
    assert_eq!(fitted.scene.audio, original.audio);
    assert_eq!(fitted.scene.layers[0].karaoke, original.layers[0].karaoke);
    let mut renderer =
        Renderer::new_with_inputs(&fitted.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let mut frames = Vec::new();
    for index in [0, 2, 4, 7] {
        let frame = renderer.render(&fitted.scene, index).unwrap();
        let mut painted = 0;
        for (position, pixel) in frame.rgba.chunks_exact(4).enumerate() {
            if pixel[3] != 0 {
                let (x, y) = (position % 400, position / 400);
                assert!((30..210).contains(&x) && (10..70).contains(&y), "{x},{y}");
                painted += 1;
            }
        }
        assert!(painted > 20);
        frames.push(frame.rgba);
    }
    // Cue colors evolve while the same fitted geometry stays inside the box.
    assert_ne!(frames[0], frames[1]);
    assert_ne!(frames[1], frames[2]);
    assert_ne!(frames[2], frames[3]);
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn selected_line_breaks_keep_multilingual_cue_spans_and_validate_indices() {
    let (project, root) = fixture();
    let mut layout: KaraokeCueLayoutScript = serde_json::from_value(json!({
        "version":2,"layer_id":"lyric","first_cue":0,"last_cue":2,
        "separator":" / ","line_break_after":[1],"mode":"step",
        "before_color":[0,0,1,1],"active_color":[1,0,0,1],"after_color":[0,1,0,1]
    }))
    .unwrap();
    let prepared = prepare_karaoke_cue_layout(&project, &layout).unwrap();
    let Content::Text { text, .. } = &prepared.scene.layers[0].content else {
        panic!("text")
    };
    assert_eq!(text, "Türkçe / e\u{301}\nمرحبا");
    assert_eq!(
        prepared
            .bindings
            .iter()
            .map(|b| (b.cue_index, b.byte_start, b.byte_end))
            .collect::<Vec<_>>(),
        [(0, 0, 8), (1, 11, 14), (2, 15, 25)]
    );
    // Reject duplicates, ordering errors and breaks with no following cue.
    for invalid in [vec![1, 1], vec![1, 0], vec![2], vec![9]] {
        layout.line_break_after = invalid;
        assert!(prepare_karaoke_cue_layout(&project, &layout).is_err());
    }
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn utf8_spans_and_fractional_root_clock_render_from_captured_fonts() {
    let (project, root) = fixture();
    let before = project.scene.clone();
    let prepared = prepare_karaoke_cues(&project, &script()).unwrap();
    assert_eq!(project.scene, before);
    let Content::Text { text, .. } = &prepared.scene.layers[0].content else {
        panic!("text")
    };
    assert_eq!(text, "Türkçe / e\u{301} / مرحبا");
    assert_eq!(
        prepared
            .bindings
            .iter()
            .map(|b| (b.cue_index, b.byte_start, b.byte_end))
            .collect::<Vec<_>>(),
        [(0, 0, 8), (1, 11, 14), (2, 17, 27)]
    );
    let mut renderer =
        Renderer::new_with_inputs(&prepared.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    // 3*1001/30000 seconds is 4804.8 samples: cue 1 is active until frame 4.
    let images: Vec<_> = (0..7)
        .map(|frame| renderer.render(&prepared.scene, frame).unwrap())
        .collect();
    let red = |image: &rve_render::Frame| {
        image
            .rgba
            .chunks_exact(4)
            .filter(|p| p[3] > 0 && p[0] > 200 && p[1] < 5 && p[2] < 5)
            .count()
    };
    assert!(images[..6].iter().all(|image| red(image) > 0));
    assert_eq!(red(&images[6]), 0);
    assert_ne!(images[1].rgba, images[2].rgba);
    assert_ne!(images[3].rgba, images[4].rgba);
    // Captured font bytes suffice after the filesystem sources disappear.
    fs::remove_file(root.join("font.ttf")).unwrap();
    fs::remove_file(root.join("arabic.ttf")).unwrap();
    assert!(prepare_karaoke_cues(&project, &script()).is_ok());
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn ambiguous_clusters_invalid_ranges_and_ownership_fail_without_mutation() {
    let (mut project, root) = fixture();
    let before = project.scene.clone();
    let mut bad = script();
    bad.last_cue = usize::MAX;
    assert!(prepare_karaoke_cues(&project, &bad).is_err());
    bad = script();
    bad.first_cue = 2;
    bad.last_cue = 0;
    assert!(prepare_karaoke_cues(&project, &bad).is_err());
    bad = script();
    bad.separator = "x".repeat(17);
    assert!(prepare_karaoke_cues(&project, &bad).is_err());
    bad = script();
    bad.layer_id = "missing".into();
    assert!(prepare_karaoke_cues(&project, &bad).is_err());
    bad = script();
    bad.active_color[0] = f32::NAN;
    assert!(prepare_karaoke_cues(&project, &bad).is_err());
    assert_eq!(project.scene, before);
    project.scene.audio.as_mut().unwrap().word_cues[0].text = "a".into();
    project.scene.audio.as_mut().unwrap().word_cues[1].text = "\u{301}".into();
    bad = script();
    bad.last_cue = 1;
    bad.separator.clear();
    // A combining mark crosses the requested cue boundary in actual shaping.
    assert!(prepare_karaoke_cues(&project, &bad).is_err());
    let receipt = json!({"recipe_id":"x","recipe_revision":1,"instance_id":"x","compiler_version":"rve-recipe-1","storage_hash":"a".repeat(64),"compiler_source_hash":"b".repeat(64),"compiler_generated_digest":"c".repeat(64),"managed_scene_digest":"d".repeat(64),"bindings":[]});
    // Ownership guard runs before changing the selected root text.
    project.scene.authoring = Some(serde_json::from_value(receipt).unwrap());
    assert!(prepare_karaoke_cues(&project, &script()).is_err());
    fs::remove_dir_all(root).unwrap();
}
