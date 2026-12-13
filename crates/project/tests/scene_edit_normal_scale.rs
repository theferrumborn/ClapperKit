//! Transactional editing of signed normal-map strength in every inline scope.
use rve_project::scene_edit::{
    EDIT_REQUEST_VERSION, EditOperation, EditRequest, apply_edit_operations, parse_edit_request,
};
use rve_scene::{Content, Scene, scene3d::Scene3d};
use serde_json::{Value, json};
use std::sync::Arc;

const LAYER: &str = "textured-panel";

fn fixture() -> Scene {
    let mut value: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/handoff-visual/native3d-materials/scene.json"
    ))
    .unwrap();
    let content = &mut value["layers"][0]["content"];
    content["textures"]["normal_maps"] = json!([{"material":"surface","asset":"pattern"}]);
    // The planar fixture's UVs correspond to a +X tangent and a -Y bitangent.
    for binding in content["textures"]["mesh_uvs"].as_array_mut().unwrap() {
        let count = binding["uv"].as_array().unwrap().len();
        binding["tangents"] = json!(vec![[1.0, 0.0, 0.0, -1.0]; count]);
    }
    let mut child = value["layers"][0].clone();
    child["mask"] = json!({"content": child["content"].clone()});
    value["compositions"] = json!([{
        "id":"child","width":value["width"],"height":value["height"],
        "duration_frames":value["duration_frames"],"background":[0,0,0,0],"layers":[child]
    }]);
    rve_scene::parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap()
}

fn native(content: &Content) -> &Arc<Scene3d> {
    let Content::Scene3dTextured { scene, .. } = content else {
        panic!("expected inline textured native scene")
    };
    scene
}

fn operation(composition: Option<&str>, mask: bool, scale: f32) -> EditOperation {
    EditOperation::SetNativeNormalScale {
        id: LAYER.into(),
        composition: composition.map(str::to_owned),
        mask,
        material: "surface".into(),
        scale,
    }
}

fn request(operations: Vec<EditOperation>) -> EditRequest {
    EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations,
    }
}

fn selected<'a>(scene: &'a Scene, composition: Option<&str>, mask: bool) -> &'a Arc<Scene3d> {
    let layer = if composition.is_some() {
        &scene.compositions[0].layers[0]
    } else {
        &scene.layers[0]
    };
    let content = if mask {
        &layer.mask.as_ref().unwrap().content
    } else {
        &layer.content
    };
    native(content)
}

#[test]
fn scoped_edits_round_trip_preserve_shared_sources_and_other_scopes() {
    let source = fixture();
    let original = source.clone();
    for (composition, mask) in [(None, false), (Some("child"), false), (Some("child"), true)] {
        let request = request(vec![operation(composition, mask, -0.5)]);
        let encoded = serde_json::to_vec(&request).unwrap();
        assert!(String::from_utf8_lossy(&encoded).contains("set_native_normal_scale"));
        let decoded = parse_edit_request(&encoded).unwrap();
        let updated = apply_edit_operations(&source, &decoded).unwrap();
        assert_eq!(
            selected(&updated, composition, mask).materials[0]
                .pbr
                .unwrap()
                .normal_scale,
            -0.5
        );
        assert!(!Arc::ptr_eq(
            selected(&updated, composition, mask),
            selected(&source, composition, mask)
        ));
        for (other, other_mask) in [(None, false), (Some("child"), false), (Some("child"), true)] {
            if other != composition || other_mask != mask {
                assert_eq!(
                    selected(&updated, other, other_mask),
                    selected(&source, other, other_mask)
                );
            }
        }
        assert_eq!(source, original);
        let bytes = serde_json::to_vec(&updated).unwrap();
        let reopened = rve_scene::parse_scene_bytes(&bytes).unwrap();
        assert_eq!(
            selected(&reopened, composition, mask).materials[0]
                .pbr
                .unwrap()
                .normal_scale,
            -0.5
        );
    }
}

#[test]
#[allow(clippy::excessive_precision)]
fn invalid_intermediate_edits_and_missing_bindings_are_rejected_atomically() {
    let source = fixture();
    for invalid in [f32::NAN, f32::INFINITY, 1_048_576.125, -1_048_576.125] {
        let snapshot = source.clone();
        let ops = request(vec![
            operation(None, false, invalid),
            operation(None, false, 0.5),
        ]);
        assert!(apply_edit_operations(&source, &ops).is_err());
        assert_eq!(source, snapshot);
    }
    for invalid in [-1_048_576.0, 0.0, 1_048_576.0] {
        assert!(
            apply_edit_operations(&source, &request(vec![operation(None, false, invalid)])).is_ok()
        );
    }
    let mut absent = source.clone();
    let Content::Scene3dTextured { textures, .. } = &mut absent.layers[0].content else {
        unreachable!()
    };
    Arc::make_mut(textures).normal_maps.clear();
    let before = absent.clone();
    assert!(apply_edit_operations(&absent, &request(vec![operation(None, false, 1.0)])).is_err());
    assert_eq!(absent, before);
    let mut missing = operation(None, false, 1.0);
    if let EditOperation::SetNativeNormalScale { material, .. } = &mut missing {
        *material = "missing".into();
    }
    assert!(apply_edit_operations(&source, &request(vec![missing])).is_err());
}

#[test]
fn missing_pbr_at_operation_time_is_rejected_even_if_later_restored() {
    let source = fixture();
    let original = selected(&source, None, false).materials[0].clone();
    let mut legacy = original.clone();
    legacy.pbr = None;
    let replace = |material| EditOperation::ReplaceScopedNativeMaterial {
        id: LAYER.into(),
        composition: None,
        mask: false,
        material: Box::new(material),
    };
    let changes = request(vec![
        replace(legacy),
        operation(None, false, 0.5),
        replace(original),
    ]);
    assert!(apply_edit_operations(&source, &changes).is_err());
}

#[test]
fn linked_model_requires_an_expanded_editable_layer() {
    let mut document: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/handoff-visual/native3d-materials/scene.json"
    ))
    .unwrap();
    document["assets"] = json!([{"id":"model-source","path":"model.glb","kind":"glb"}]);
    document["layers"][0]["content"] = json!({
        "type":"scene3d_asset","asset":"model-source","width":65,"height":65,
        "clear_rgba":[0,0,0,0]
    });
    let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&document).unwrap()).unwrap();
    let error = apply_edit_operations(&scene, &request(vec![operation(None, false, 1.0)]))
        .unwrap_err()
        .to_string();
    assert!(error.contains("inline textured native 3D"), "{error}");
}
