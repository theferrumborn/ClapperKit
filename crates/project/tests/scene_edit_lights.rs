//! Transactional native-light edits across root, composition and mask scopes.

use rve_project::scene_edit::{
    EDIT_REQUEST_VERSION, EditOperation, EditRequest, apply_edit_operations, parse_edit_request,
};
use rve_scene::{
    Content, Scene,
    scene3d::{Axis3d, AxisTrack3d, DirectionalLight3d, PunctualEmitter3d, Scene3d},
};
use serde_json::{Value, json};
use std::sync::Arc;

const LAYER: &str = "native-geometry";

fn fixture() -> Scene {
    // The composition and mask intentionally reuse the root layer's stable ID.
    let mut value: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-orbit/scene15-fixture.json"
    ))
    .unwrap();
    value["schema_version"] = json!(35);
    let mut child = value["layers"][0].clone();
    child["mask"] = json!({"content": child["content"].clone()});
    value["compositions"] = json!([{
        "id": "child", "width": value["width"], "height": value["height"],
        "duration_frames": value["duration_frames"], "background": [0,0,0,0],
        "layers": [child]
    }]);
    rve_scene::parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap()
}

fn native(content: &Content) -> &Arc<Scene3d> {
    let Content::Scene3d { scene } = content else {
        panic!("expected inline native scene")
    };
    scene
}

fn request(operations: Vec<EditOperation>) -> EditRequest {
    EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations,
    }
}

fn spot(source: &DirectionalLight3d) -> DirectionalLight3d {
    let mut light = source.clone();
    light.id = "spot".into();
    light.emitter = Some(PunctualEmitter3d::Spot {
        position: [1.0, 2.0, 3.0],
        range: Some(8.0),
        inner_cone_radians: 0.2,
        outer_cone_radians: 0.5,
    });
    light.rotation_keys = serde_json::from_value(json!([
        {"frame":0,"value_xyzw":[0,0,0,1],"easing":{"type":"linear"}},
        {"frame":30,"value_xyzw":[0,0.382683432365,0,0.923879532511],"easing":{"type":"linear"}}
    ]))
    .unwrap();
    light.intensity_keys = serde_json::from_value(json!([
        {"frame":0,"value":0.5,"easing":{"type":"linear"}},
        {"frame":30,"value":1.5,"easing":{"type":"linear"}}
    ]))
    .unwrap();
    // Position keys and the original light properties travel through the same edit request.
    light.position_tracks = vec![position_track(3.0)];
    light
}

fn position_track(end: f64) -> AxisTrack3d {
    serde_json::from_value(json!({
        "axis": "x",
        "keyframes": [
            {"frame": 0, "value": 1.0, "easing": {"type": "linear"}},
            {"frame": 30, "value": end, "easing": {"type": "linear"}}
        ]
    }))
    .unwrap()
}

#[test]
fn root_light_edits_round_trip_tracks_and_leave_shared_source_unchanged() {
    let mut source = fixture();
    let mut sibling = source.layers[0].clone();
    sibling.id = "sibling".into();
    source.layers.push(sibling);
    let snapshot = source.clone();
    let original = native(&source.layers[0].content).clone();
    let added_light = spot(&original.lights[0]);
    let edit = request(vec![EditOperation::AddNativeLight {
        id: LAYER.into(),
        light: Box::new(added_light.clone()),
    }]);
    let encoded = serde_json::to_vec(&edit).unwrap();
    let decoded = parse_edit_request(&encoded).unwrap();
    let added = apply_edit_operations(&source, &decoded).unwrap();
    assert_eq!(
        native(&added.layers[0].content).lights.last(),
        Some(&added_light)
    );
    assert!(Arc::ptr_eq(native(&added.layers[1].content), &original));
    assert!(!Arc::ptr_eq(native(&added.layers[0].content), &original));
    assert_eq!(source, snapshot);

    let mut changed = added_light.clone();
    changed.intensity = 1.25;
    let replaced = apply_edit_operations(
        &added,
        &request(vec![EditOperation::ReplaceNativeLight {
            id: LAYER.into(),
            light: Box::new(changed.clone()),
        }]),
    )
    .unwrap();
    assert_eq!(
        native(&replaced.layers[0].content).lights.last(),
        Some(&changed)
    );
    assert_eq!(changed.rotation_keys, added_light.rotation_keys);
    assert_eq!(changed.intensity_keys, added_light.intensity_keys);
    assert_eq!(changed.position_tracks, added_light.position_tracks);
    let removed = apply_edit_operations(
        &replaced,
        &request(vec![EditOperation::RemoveNativeLight {
            id: LAYER.into(),
            light_id: changed.id,
        }]),
    )
    .unwrap();
    assert_eq!(
        native(&removed.layers[0].content).as_ref(),
        original.as_ref()
    );
}

#[test]
fn position_track_edits_round_trip_and_are_scoped() {
    let source = fixture();
    let light = spot(&native(&source.layers[0].content).lights[0]);
    for (composition, mask) in [(None, false), (Some("child"), false), (Some("child"), true)] {
        let selection = composition.map(str::to_string);
        let added = apply_edit_operations(
            &source,
            &request(vec![EditOperation::AddScopedNativeLight {
                id: LAYER.into(),
                composition: selection.clone(),
                mask,
                light: Box::new(light.clone()),
            }]),
        )
        .unwrap();
        let mut y_track = position_track(7.0);
        y_track.axis = Axis3d::Y;
        let edit = request(vec![
            EditOperation::SetNativeLightPositionTrack {
                id: LAYER.into(),
                composition: selection.clone(),
                mask,
                light_id: light.id.clone(),
                track: position_track(5.0),
            },
            EditOperation::SetNativeLightPositionTrack {
                id: LAYER.into(),
                composition: selection.clone(),
                mask,
                light_id: light.id.clone(),
                track: y_track.clone(),
            },
        ]);
        let decoded = parse_edit_request(&serde_json::to_vec(&edit).unwrap()).unwrap();
        let changed = apply_edit_operations(&added, &decoded).unwrap();
        let layer = if composition.is_some() {
            &changed.compositions[0].layers[0]
        } else {
            &changed.layers[0]
        };
        let content = if mask {
            &layer.mask.as_ref().unwrap().content
        } else {
            &layer.content
        };
        let result = native(content).lights.last().unwrap();
        assert_eq!(
            result.position_tracks,
            vec![position_track(5.0), y_track.clone()]
        );
        assert_eq!(result.rotation_keys, light.rotation_keys);
        assert_eq!(result.intensity_keys, light.intensity_keys);
        let removed = apply_edit_operations(
            &changed,
            &request(vec![EditOperation::RemoveNativeLightPositionTrack {
                id: LAYER.into(),
                composition: selection,
                mask,
                light_id: light.id.clone(),
                axis: Axis3d::X,
            }]),
        )
        .unwrap();
        let layer = if composition.is_some() {
            &removed.compositions[0].layers[0]
        } else {
            &removed.layers[0]
        };
        let content = if mask {
            &layer.mask.as_ref().unwrap().content
        } else {
            &layer.content
        };
        assert_eq!(
            native(content).lights.last().unwrap().position_tracks,
            vec![y_track]
        );
    }
}

#[test]
fn invalid_position_tracks_roll_back_all_edits() {
    let source = fixture();
    let snapshot = source.clone();
    let light = spot(&native(&source.layers[0].content).lights[0]);
    let directional = native(&source.layers[0].content).lights[0].id.clone();
    // A patch must not target a nonexistent position on a directional source, even transiently.
    let transient = request(vec![
        EditOperation::SetNativeLightPositionTrack {
            id: LAYER.into(),
            composition: None,
            mask: false,
            light_id: directional.clone(),
            track: position_track(5.0),
        },
        EditOperation::RemoveNativeLightPositionTrack {
            id: LAYER.into(),
            composition: None,
            mask: false,
            light_id: directional,
            axis: Axis3d::X,
        },
    ]);
    assert!(apply_edit_operations(&source, &transient).is_err());
    let mut malformed = position_track(5.0);
    // Equal frame numbers violate scalar track ordering.
    malformed.keyframes[1].frame = malformed.keyframes[0].frame;
    for failure in [
        EditOperation::SetNativeLightPositionTrack {
            id: LAYER.into(),
            composition: None,
            mask: false,
            light_id: light.id.clone(),
            track: malformed,
        },
        EditOperation::SetNativeLightPositionTrack {
            id: LAYER.into(),
            composition: None,
            mask: false,
            light_id: native(&source.layers[0].content).lights[0].id.clone(),
            track: position_track(5.0),
        },
        EditOperation::RemoveNativeLightPositionTrack {
            id: LAYER.into(),
            composition: None,
            mask: false,
            light_id: light.id.clone(),
            axis: Axis3d::Y,
        },
    ] {
        let first = EditOperation::AddNativeLight {
            id: LAYER.into(),
            light: Box::new(light.clone()),
        };
        assert!(apply_edit_operations(&source, &request(vec![first, failure])).is_err());
        assert_eq!(source, snapshot);
    }
}

#[test]
fn scoped_edits_affect_only_the_selected_composition_and_mask() {
    let source = fixture();
    let snapshot = source.clone();
    let root = native(&source.layers[0].content);
    let spot = spot(&root.lights[0]);
    for mask in [false, true] {
        let added = apply_edit_operations(
            &source,
            &request(vec![EditOperation::AddScopedNativeLight {
                id: LAYER.into(),
                composition: Some("child".into()),
                mask,
                light: Box::new(spot.clone()),
            }]),
        )
        .unwrap();
        let child = &added.compositions[0].layers[0];
        let main = native(&child.content);
        let mask_scene = native(&child.mask.as_ref().unwrap().content);
        let (selected, other) = if mask {
            (mask_scene, main)
        } else {
            (main, mask_scene)
        };
        assert_eq!(selected.lights.last(), Some(&spot));
        assert_eq!(other.lights, root.lights);
        assert_eq!(native(&added.layers[0].content).lights, root.lights);

        let mut changed = spot.clone();
        changed.linear_rgb = [0.1, 0.2, 0.3];
        let replaced = apply_edit_operations(
            &added,
            &request(vec![EditOperation::ReplaceScopedNativeLight {
                id: LAYER.into(),
                composition: Some("child".into()),
                mask,
                light: Box::new(changed.clone()),
            }]),
        )
        .unwrap();
        let child = &replaced.compositions[0].layers[0];
        let selected = if mask {
            &child.mask.as_ref().unwrap().content
        } else {
            &child.content
        };
        assert_eq!(native(selected).lights.last(), Some(&changed));
        let removed = apply_edit_operations(
            &replaced,
            &request(vec![EditOperation::RemoveScopedNativeLight {
                id: LAYER.into(),
                composition: Some("child".into()),
                mask,
                light_id: changed.id,
            }]),
        )
        .unwrap();
        assert_eq!(removed, source);
    }
    assert_eq!(source, snapshot);
}

#[test]
fn invalid_light_edits_roll_back_the_transaction() {
    let source = fixture();
    let snapshot = source.clone();
    let existing = native(&source.layers[0].content).lights[0].clone();
    let valid = spot(&existing);
    let mut invalid_range = valid.clone();
    invalid_range.id = "invalid-range".into();
    invalid_range.emitter = Some(PunctualEmitter3d::Point {
        position: [1.0, 2.0, 3.0],
        range: Some(0.0),
    });
    let mut invalid_shadow = valid.clone();
    invalid_shadow.id = "invalid-shadow".into();
    invalid_shadow.shadow = serde_json::from_value(json!({
        "type":"orthographic", "origin":[0,0,0], "origin_translation_tracks":[],
        "vertical_span":2, "near":0.1, "far":10, "resolution":128,
        "bias_ndc":0.001, "filter":"one"
    }))
    .unwrap();
    let mut invalid_id = valid.clone();
    invalid_id.id.clear();
    let failures = vec![
        EditOperation::AddNativeLight {
            id: LAYER.into(),
            light: Box::new(existing),
        },
        EditOperation::AddNativeLight {
            id: LAYER.into(),
            light: Box::new(invalid_range),
        },
        EditOperation::AddNativeLight {
            id: LAYER.into(),
            light: Box::new(invalid_shadow),
        },
        EditOperation::AddNativeLight {
            id: LAYER.into(),
            light: Box::new(invalid_id),
        },
        EditOperation::RemoveNativeLight {
            id: LAYER.into(),
            light_id: "missing".into(),
        },
        EditOperation::ReplaceNativeLight {
            id: "missing-layer".into(),
            light: Box::new(valid.clone()),
        },
        EditOperation::RemoveScopedNativeLight {
            id: LAYER.into(),
            composition: Some("missing-composition".into()),
            mask: false,
            light_id: "key".into(),
        },
    ];
    for failure in failures {
        // A preceding successful edit must never leak when the transaction is rejected.
        let first = EditOperation::AddNativeLight {
            id: LAYER.into(),
            light: Box::new(valid.clone()),
        };
        assert!(apply_edit_operations(&source, &request(vec![first, failure])).is_err());
        assert_eq!(source, snapshot);
    }
}

#[test]
fn legacy_scene_accepts_directional_lights_and_rejects_positional_emitters() {
    let source = rve_scene::parse_scene_bytes(include_bytes!(
        "../../../examples/native3d-orbit/scene15-fixture.json"
    ))
    .unwrap();
    let snapshot = source.clone();
    let original = native(&source.layers[0].content).lights[0].clone();
    let mut directional = original.clone();
    directional.id = "fill".into();
    let accepted = apply_edit_operations(
        &source,
        &request(vec![EditOperation::AddNativeLight {
            id: LAYER.into(),
            light: Box::new(directional.clone()),
        }]),
    )
    .unwrap();
    assert_eq!(
        native(&accepted.layers[0].content).lights.last(),
        Some(&directional)
    );
    assert_eq!(accepted.schema_version, source.schema_version);
    assert!(
        apply_edit_operations(
            &source,
            &request(vec![EditOperation::AddNativeLight {
                id: LAYER.into(),
                light: Box::new(spot(&original))
            }])
        )
        .is_err()
    );
    // A field-specific edit must not let a legacy scene silently lose the field.
    for operation in [
        EditOperation::SetNativeLightPositionTrack {
            id: LAYER.into(),
            composition: None,
            mask: false,
            light_id: original.id.clone(),
            track: position_track(2.0),
        },
        EditOperation::RemoveNativeLightPositionTrack {
            id: LAYER.into(),
            composition: None,
            mask: false,
            light_id: original.id.clone(),
            axis: Axis3d::X,
        },
    ] {
        assert!(apply_edit_operations(&source, &request(vec![operation])).is_err());
    }
    assert_eq!(source, snapshot);
}
