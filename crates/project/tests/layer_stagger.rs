//! Ordered outer clocks drive actual animation while retaining existing inner clocks.
use rve_animation::{PlaybackDirection, TimelineChain, TimelineMapping, TimelineStage};
use rve_project::{
    Project,
    layer_stagger::{LayerStaggerScript, prepare_layer_stagger},
};
use rve_render::{Backend, Renderer};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);

fn open(value: Value) -> (Project, PathBuf) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "layer-stagger-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("scene.json"), serde_json::to_vec(&value).unwrap()).unwrap();
    (Project::open(&root.join("scene.json")).unwrap(), root)
}
fn scene() -> Value {
    let layer = |id, y, color| {
        json!({"id":id,"content":{"type":"rect","width":4,"height":4},
        "transform":{"y":y},"color":color,"animations":[{"property":"x","keyframes":[
            {"frame":0,"value":0},{"frame":4,"value":8}]}]})
    };
    json!({"schema_version":5,"name":"stagger","width":32,"height":16,
        "fps":{"numerator":30,"denominator":1},"duration_frames":20,
        "background":[0,0,0,0],"fonts":[],"layers":[layer("red",0,[1,0,0,1]),layer("green",8,[0,1,0,1])]})
}
fn script() -> LayerStaggerScript {
    LayerStaggerScript {
        version: 1,
        composition: None,
        layers: vec!["red".into(), "green".into()],
        mapping: TimelineMapping {
            start_frame: 2,
            delay_frames: 1,
            stagger_frames: 3,
            duration_frames: 5,
            iterations: Some(2),
            direction: PlaybackDirection::Alternate,
        },
    }
}
fn pixel(frame: &rve_render::Frame, x: usize, y: usize) -> &[u8] {
    &frame.rgba[(y * frame.width as usize + x) * 4..(y * frame.width as usize + x) * 4 + 4]
}

#[test]
fn ordered_stagger_repeats_and_reverses_actual_cpu_layer_motion() {
    let (project, root) = open(scene());
    let original = project.scene.clone();
    let prepared = prepare_layer_stagger(&project, &script()).unwrap();
    assert_eq!(project.scene, original);
    assert_eq!(
        prepared
            .placements
            .iter()
            .map(|p| p.onset_frame)
            .collect::<Vec<_>>(),
        [3, 6]
    );
    let mut renderer =
        Renderer::new_with_inputs(&prepared.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    for (frame, red_x, green_x) in [
        (0, None, None),
        (3, Some(0), None),
        (5, Some(4), None),
        (6, Some(6), Some(0)),
        (7, Some(8), Some(2)),
        (8, Some(8), Some(4)),
        (12, Some(0), Some(6)),
        (13, None, Some(4)),
    ] {
        let output = renderer.render(&prepared.scene, frame).unwrap();
        for (y, position, channel) in [(0, red_x, 0), (8, green_x, 1)] {
            for x in 0..16 {
                let expected = position.is_some_and(|start| (start..start + 4).contains(&x));
                assert_eq!(
                    pixel(&output, x, y)[3] != 0,
                    expected,
                    "frame={frame} x={x} y={y}"
                );
                if expected {
                    assert_eq!(pixel(&output, x, y)[channel], 255);
                }
            }
        }
    }
    let sample = rve_scene::FrameSample::new(5, 1, 2).unwrap();
    assert_eq!(
        prepared.scene.layers[0].local_sample(sample).unwrap(),
        rve_scene::FrameSample::new(2, 1, 2).unwrap()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn existing_inner_chain_is_preserved_and_invalid_batches_are_atomic() {
    let (mut project, root) = open(scene());
    let inner = TimelineChain {
        stages: vec![TimelineStage {
            mapping: TimelineMapping {
                start_frame: 1,
                delay_frames: 0,
                stagger_frames: 0,
                duration_frames: 4,
                iterations: Some(1),
                direction: PlaybackDirection::Reverse,
            },
            stagger_index: 0,
        }],
    };
    project.scene.layers[0].timeline = Some(inner.clone());
    let original = project.scene.clone();
    let prepared = prepare_layer_stagger(&project, &script()).unwrap();
    assert_eq!(
        &prepared.scene.layers[0].timeline.as_ref().unwrap().stages[1..],
        inner.stages
    );
    assert_eq!(prepared.scene.layers[0].local_frame(3), None);
    assert_eq!(prepared.scene.layers[0].local_frame(4), Some(3));
    assert_eq!(project.scene, original);
    for layers in [vec!["red", "red"], vec!["missing"], Vec::new()] {
        let mut invalid = script();
        invalid.layers = layers.into_iter().map(String::from).collect();
        assert!(prepare_layer_stagger(&project, &invalid).is_err());
        assert_eq!(project.scene, original);
    }
    let mut invalid = script();
    invalid.mapping.start_frame = u64::MAX;
    assert!(prepare_layer_stagger(&project, &invalid).is_err());
    invalid = script();
    invalid.mapping.duration_frames = 0;
    assert!(prepare_layer_stagger(&project, &invalid).is_err());
    project.scene.layers[0].timeline.as_mut().unwrap().stages = vec![inner.stages[0].clone(); 16];
    assert!(prepare_layer_stagger(&project, &script()).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn shared_owner_edit_keeps_root_and_other_owners_untouched() {
    let mut value = scene();
    value["compositions"] = json!([{"id":"child","width":32,"height":16,"duration_frames":20,
        "background":[0,0,0,0],"layers":value["layers"].clone()}]);
    let (project, root) = open(value);
    let mut edit = script();
    edit.composition = Some("child".into());
    let prepared = prepare_layer_stagger(&project, &edit).unwrap();
    assert_eq!(prepared.scene.layers, project.scene.layers);
    assert_eq!(
        prepared.scene.compositions[0].layers[1].local_frame(5),
        None
    );
    assert_eq!(
        prepared.scene.compositions[0].layers[1].local_frame(6),
        Some(0)
    );
    fs::remove_dir_all(root).unwrap();
}
