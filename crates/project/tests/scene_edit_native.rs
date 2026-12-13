//! Typed scene edits cover text content and native 3D scene ownership.

use rve_project::scene_edit::{
    EDIT_REQUEST_VERSION, EditOperation, EditRequest, apply_edit_operations,
};
use rve_scene::{Content, Scene};
use std::sync::Arc;

fn native_fixture() -> Scene {
    // Parse the native 3D fixture through the public schema-aware parser.
    rve_scene::parse_scene_bytes(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap()
}

fn text_fixture() -> Scene {
    // This fixture has real text layers and is parsed through the same public entry point.
    rve_scene::parse_scene_bytes(include_bytes!("../../../examples/camera-study/scene.json"))
        .unwrap()
}

fn request(operations: Vec<EditOperation>) -> EditRequest {
    EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations,
    }
}

fn native_arc(scene: &Scene) -> &Arc<rve_scene::scene3d::Scene3d> {
    let Content::Scene3d { scene } = &scene
        .layers
        .iter()
        .find(|layer| layer.id == "native-geometry")
        .expect("native 3D layer exists")
        .content
    else {
        panic!("fixture layer is not native 3D content")
    };
    scene
}

#[test]
fn set_text_replaces_text_content_and_preserves_schema_version() {
    let scene = text_fixture();
    let original = scene.clone();
    let text_layer = scene
        .layers
        .iter()
        .find(|layer| matches!(&layer.content, Content::Text { .. }))
        .expect("text fixture contains a text layer");
    let id = text_layer.id.clone();
    let schema_version = scene.schema_version;

    let edited = apply_edit_operations(
        &scene,
        &request(vec![EditOperation::SetText {
            id: id.clone(),
            text: "A changed headline".into(),
        }]),
    )
    .unwrap();

    let Content::Text { text, .. } = &edited
        .layers
        .iter()
        .find(|layer| layer.id == id)
        .unwrap()
        .content
    else {
        panic!("edited layer lost its text content")
    };
    assert_eq!(text, "A changed headline");
    assert_eq!(edited.schema_version, schema_version);
    assert_eq!(scene, original);
}

#[test]
fn oversized_typed_request_is_rejected_even_if_a_later_operation_shrinks_it() {
    // Embedders calling Rust directly must not bypass the CLI request budget.
    let scene = text_fixture();
    let id = scene
        .layers
        .iter()
        .find(|layer| matches!(&layer.content, Content::Text { .. }))
        .unwrap()
        .id
        .clone();
    let edit = request(vec![
        EditOperation::SetText {
            id: id.clone(),
            text: "x".repeat(1024 * 1024),
        },
        EditOperation::SetText {
            id,
            text: "short".into(),
        },
    ]);
    assert!(apply_edit_operations(&scene, &edit).is_err());
}

#[test]
fn native_camera_object_and_material_replacements_use_copy_on_write() {
    let scene = native_fixture();
    let snapshot = scene.clone();
    let original_schema_version = scene.schema_version;
    let original_native = native_arc(&scene).clone();

    let mut camera = original_native.camera.clone();
    camera.pose.translation = [0.25, 0.5, 0.75];
    let mut object = original_native
        .objects
        .iter()
        .find(|object| object.id == "orb")
        .unwrap()
        .clone();
    object.transform.translation = [-1.25, 0.4, -3.5];
    let mut material = original_native
        .materials
        .iter()
        .find(|material| material.id == "coral")
        .unwrap()
        .clone();
    material.base_rgba = [0.2, 0.45, 0.8, 1.0];

    let edited = apply_edit_operations(
        &scene,
        &request(vec![
            EditOperation::ReplaceNativeCamera {
                id: "native-geometry".into(),
                camera: Box::new(camera.clone()),
            },
            EditOperation::ReplaceNativeObject {
                id: "native-geometry".into(),
                object: Box::new(object.clone()),
            },
            EditOperation::ReplaceNativeMaterial {
                id: "native-geometry".into(),
                material: Box::new(material.clone()),
            },
        ]),
    )
    .unwrap();

    let source_native = native_arc(&scene);
    let snapshot_native = native_arc(&snapshot);
    let edited_native = native_arc(&edited);
    assert!(Arc::ptr_eq(source_native, snapshot_native));
    assert!(!Arc::ptr_eq(source_native, edited_native));
    assert_eq!(source_native.as_ref(), original_native.as_ref());
    assert_eq!(snapshot_native.as_ref(), original_native.as_ref());
    assert_eq!(edited_native.camera, camera);
    assert_eq!(
        edited_native
            .objects
            .iter()
            .find(|item| item.id == "orb")
            .unwrap(),
        &object
    );
    assert_eq!(
        edited_native
            .materials
            .iter()
            .find(|item| item.id == "coral")
            .unwrap(),
        &material
    );
    assert_eq!(edited.schema_version, original_schema_version);
}

#[test]
fn native_edit_does_not_change_another_layer_sharing_the_same_source() {
    // An aliased scene stays shared by the original and untouched sibling.
    let mut scene = native_fixture();
    let mut sibling = scene.layers[0].clone();
    sibling.id = "native-sibling".into();
    scene.layers.push(sibling);
    let original = scene.clone();
    let mut camera = native_arc(&scene).camera.clone();
    camera.pose.translation = [0.2, 0.3, 0.4];
    let edited = apply_edit_operations(
        &scene,
        &request(vec![EditOperation::ReplaceNativeCamera {
            id: "native-geometry".into(),
            camera: Box::new(camera.clone()),
        }]),
    )
    .unwrap();
    let Content::Scene3d {
        scene: sibling_scene,
    } = &edited.layers[1].content
    else {
        panic!("missing sibling")
    };
    assert_eq!(native_arc(&edited).camera, camera);
    assert!(Arc::ptr_eq(sibling_scene, native_arc(&original)));
    assert!(!Arc::ptr_eq(sibling_scene, native_arc(&edited)));
    assert_eq!(scene, original);
}

#[test]
fn repeated_shared_native_clones_obey_the_conservative_copy_budget() {
    // Spare source capacity is charged conservatively even if Vec::clone uses less.
    let mut scene = native_fixture();
    let Content::Scene3d { scene: native } = &mut scene.layers[0].content else {
        panic!("missing native scene")
    };
    let extra = (9 * 1024 * 1024) / std::mem::size_of::<rve_scene::scene3d::Object3d>();
    Arc::make_mut(native).objects.reserve_exact(extra);
    let mut sibling = scene.layers[0].clone();
    sibling.id = "native-sibling".into();
    scene.layers.push(sibling);
    let original = scene.clone();
    let camera = native_arc(&scene).camera.clone();
    let edits = request(vec![
        EditOperation::ReplaceNativeCamera {
            id: "native-geometry".into(),
            camera: Box::new(camera.clone()),
        },
        EditOperation::ReplaceNativeCamera {
            id: "native-sibling".into(),
            camera: Box::new(camera),
        },
    ]);
    assert!(apply_edit_operations(&scene, &edits).is_err());
    assert_eq!(scene, original);
}

#[test]
fn material_request_preserves_direct_f32_rounding() {
    // Nested internally tagged edit data must not be rounded through f64 first.
    let input = br#"{"version":1,"operations":[{"type":"replace_native_material","id":"native-geometry","material":{"id":"coral","base_rgba":[0.500000029802322387695312500000000001,0,0,1],"alpha":{"type":"opaque"},"diffuse":0.5,"specular_rgb":[0,0,0],"shininess":2,"cull":"back"}}]}"#;
    let request = rve_project::scene_edit::parse_edit_request(input).unwrap();
    let EditOperation::ReplaceNativeMaterial { material, .. } = &request.operations[0] else {
        panic!("wrong operation")
    };
    assert_eq!(material.base_rgba[0].to_bits(), 0x3f000001);
}

#[test]
fn missing_ids_and_wrong_content_kinds_are_rejected() {
    let native = native_fixture();
    let camera = native_arc(&native).camera.clone();
    assert!(
        apply_edit_operations(
            &native,
            &request(vec![EditOperation::ReplaceNativeCamera {
                id: "missing-layer".into(),
                camera: Box::new(camera.clone()),
            }]),
        )
        .is_err()
    );
    assert!(
        apply_edit_operations(
            &native,
            &request(vec![EditOperation::ReplaceNativeObject {
                id: "native-geometry".into(),
                object: Box::new(rve_scene::scene3d::Object3d {
                    id: "missing-object".into(),
                    ..native_arc(&native).objects[0].clone()
                }),
            }]),
        )
        .is_err()
    );
    assert!(
        apply_edit_operations(
            &native,
            &request(vec![EditOperation::ReplaceNativeMaterial {
                id: "native-geometry".into(),
                material: Box::new(rve_scene::scene3d::Material3d {
                    pbr: None,
                    id: "missing-material".into(),
                    ..native_arc(&native).materials[0].clone()
                }),
            }]),
        )
        .is_err()
    );

    let text = text_fixture();
    let text_layer = text
        .layers
        .iter()
        .find(|layer| matches!(&layer.content, Content::Text { .. }))
        .unwrap();
    assert!(
        apply_edit_operations(
            &text,
            &request(vec![EditOperation::ReplaceNativeCamera {
                id: text_layer.id.clone(),
                camera: Box::new(camera),
            }]),
        )
        .is_err()
    );
    assert!(
        apply_edit_operations(
            &native,
            &request(vec![EditOperation::SetText {
                id: "native-geometry".into(),
                text: "wrong content".into(),
            }]),
        )
        .is_err()
    );
}

#[test]
fn duplicate_source_ids_and_invalid_replacements_fail_without_mutation() {
    let mut duplicate_source = native_fixture();
    let Content::Scene3d { scene: native } = &mut duplicate_source.layers[0].content else {
        panic!("fixture layer is not native 3D content")
    };
    let mut duplicate = native.objects[0].clone();
    duplicate.id = native.objects[1].id.clone();
    Arc::make_mut(native).objects.push(duplicate);
    let duplicate_before = duplicate_source.clone();
    assert!(
        apply_edit_operations(
            &duplicate_source,
            &request(vec![EditOperation::ReplaceNativeCamera {
                id: "native-geometry".into(),
                camera: Box::new(native_arc(&duplicate_source).camera.clone()),
            }]),
        )
        .is_err()
    );
    assert_eq!(duplicate_source, duplicate_before);

    let scene = native_fixture();
    let original = scene.clone();
    let mut invalid_object = native_arc(&scene).objects[0].clone();
    invalid_object.mesh = "missing-mesh".into();
    assert!(
        apply_edit_operations(
            &scene,
            &request(vec![EditOperation::ReplaceNativeObject {
                id: "native-geometry".into(),
                object: Box::new(invalid_object),
            }]),
        )
        .is_err()
    );
    assert_eq!(scene, original);
}

#[test]
fn a_later_failed_native_edit_rolls_back_the_whole_request() {
    let scene = native_fixture();
    let snapshot = scene.clone();
    let original_native = native_arc(&scene).clone();
    let mut camera = original_native.camera.clone();
    camera.pose.translation = [8.0, 9.0, 10.0];
    let mut object = original_native.objects[0].clone();
    object.transform.translation = [7.0, 6.0, -5.0];

    let result = apply_edit_operations(
        &scene,
        &request(vec![
            EditOperation::ReplaceNativeCamera {
                id: "native-geometry".into(),
                camera: Box::new(camera),
            },
            EditOperation::ReplaceNativeObject {
                id: "native-geometry".into(),
                object: Box::new(object),
            },
            EditOperation::ReplaceNativeMaterial {
                id: "native-geometry".into(),
                material: Box::new(rve_scene::scene3d::Material3d {
                    pbr: None,
                    id: "absent".into(),
                    ..original_native.materials[0].clone()
                }),
            },
        ]),
    );

    assert!(result.is_err());
    assert_eq!(scene, snapshot);
    assert!(Arc::ptr_eq(native_arc(&scene), native_arc(&snapshot)));
    assert_eq!(native_arc(&scene).as_ref(), original_native.as_ref());
}
