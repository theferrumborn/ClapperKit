//! Transactional insertion and removal of editable native 3D scene resources.

use rve_project::scene_edit::{
    EDIT_REQUEST_VERSION, EditOperation, EditRequest, apply_edit_operations, parse_edit_request,
};
use rve_scene::{Content, Scene, scene3d::Scene3d};
use std::sync::Arc;

fn fixture() -> Scene {
    // Use the real versioned native-scene fixture, not an unchecked constructed scene.
    rve_scene::parse_scene_bytes(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap()
}

fn native(scene: &Scene) -> &Arc<Scene3d> {
    let layer = scene
        .layers
        .iter()
        .find(|layer| layer.id == "native-geometry")
        .unwrap();
    let Content::Scene3d { scene } = &layer.content else {
        panic!("expected native fixture")
    };
    scene
}

fn request(operations: Vec<EditOperation>) -> EditRequest {
    EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations,
    }
}

const LAYER: &str = "native-geometry";

#[test]
fn ordered_add_and_remove_transactions_preserve_references_and_shared_scene() {
    let mut source = fixture();
    let mut sibling = source.layers[0].clone();
    sibling.id = "native-sibling".into();
    source.layers.push(sibling);
    let original = source.clone();
    let shared = native(&source).clone();

    let mut mesh = shared.meshes[0].clone();
    mesh.id = "added-mesh".into();
    let mut material = shared.materials[0].clone();
    material.id = "added-material".into();
    let mut object = shared.objects[0].clone();
    object.id = "added-object".into();
    object.mesh = mesh.id.clone();
    object.material = material.id.clone();
    // A forward reference is temporarily unresolved; the whole transaction is validated at the end.
    let edits = request(vec![
        EditOperation::AddNativeObject {
            id: LAYER.into(),
            object: Box::new(object.clone()),
        },
        EditOperation::AddNativeMesh {
            id: LAYER.into(),
            mesh: Box::new(mesh.clone()),
        },
        EditOperation::AddNativeMaterial {
            id: LAYER.into(),
            material: Box::new(material.clone()),
        },
    ]);
    let serialized = serde_json::to_vec(&edits).unwrap();
    let parsed = parse_edit_request(&serialized).unwrap();
    let added = apply_edit_operations(&source, &parsed).unwrap();
    assert_eq!(native(&added).meshes.last(), Some(&mesh));
    assert_eq!(native(&added).materials.last(), Some(&material));
    assert_eq!(native(&added).objects.last(), Some(&object));
    assert!(!Arc::ptr_eq(native(&added), &shared));
    let Content::Scene3d { scene: untouched } = &added.layers[1].content else {
        panic!("expected shared native sibling")
    };
    assert!(Arc::ptr_eq(untouched, &shared));
    assert_eq!(source, original);

    // Removing dependencies first is safe only if the final candidate has no dangling object.
    let removed = apply_edit_operations(
        &added,
        &request(vec![
            EditOperation::RemoveNativeMesh {
                id: LAYER.into(),
                mesh_id: mesh.id,
            },
            EditOperation::RemoveNativeMaterial {
                id: LAYER.into(),
                material_id: material.id,
            },
            EditOperation::RemoveNativeObject {
                id: LAYER.into(),
                object_id: object.id,
            },
        ]),
    )
    .unwrap();
    assert_eq!(native(&removed).as_ref(), shared.as_ref());
    assert_eq!(source, original);
}

#[test]
fn duplicate_additions_and_missing_removals_fail_without_mutation() {
    let source = fixture();
    let original = source.clone();
    let shared = native(&source).clone();
    let failures = vec![
        EditOperation::AddNativeMesh {
            id: LAYER.into(),
            mesh: Box::new(shared.meshes[0].clone()),
        },
        EditOperation::AddNativeMaterial {
            id: LAYER.into(),
            material: Box::new(shared.materials[0].clone()),
        },
        EditOperation::AddNativeObject {
            id: LAYER.into(),
            object: Box::new(shared.objects[0].clone()),
        },
        EditOperation::RemoveNativeMesh {
            id: LAYER.into(),
            mesh_id: "missing".into(),
        },
        EditOperation::RemoveNativeMaterial {
            id: LAYER.into(),
            material_id: "missing".into(),
        },
        EditOperation::RemoveNativeObject {
            id: LAYER.into(),
            object_id: "missing".into(),
        },
        EditOperation::AddNativeMesh {
            id: "missing-layer".into(),
            mesh: Box::new(shared.meshes[0].clone()),
        },
    ];
    for operation in failures {
        assert!(apply_edit_operations(&source, &request(vec![operation])).is_err());
        assert_eq!(source, original);
        assert!(Arc::ptr_eq(native(&source), &shared));
    }
}

#[test]
fn dangling_references_and_later_failures_roll_back_the_whole_request() {
    let source = fixture();
    let original = source.clone();
    let shared = native(&source).clone();
    // Removing a referenced mesh or material must fail final candidate validation.
    for operation in [
        EditOperation::RemoveNativeMesh {
            id: LAYER.into(),
            mesh_id: shared.objects[0].mesh.clone(),
        },
        EditOperation::RemoveNativeMaterial {
            id: LAYER.into(),
            material_id: shared.objects[0].material.clone(),
        },
    ] {
        assert!(apply_edit_operations(&source, &request(vec![operation])).is_err());
    }
    let mut mesh = shared.meshes[0].clone();
    mesh.id = "temporary".into();
    let failed = request(vec![
        EditOperation::AddNativeMesh {
            id: LAYER.into(),
            mesh: Box::new(mesh),
        },
        EditOperation::RemoveNativeObject {
            id: LAYER.into(),
            object_id: "missing".into(),
        },
    ]);
    assert!(apply_edit_operations(&source, &failed).is_err());
    assert_eq!(source, original);
    assert!(Arc::ptr_eq(native(&source), &shared));
}

#[test]
fn final_native_resource_limit_cannot_be_bypassed_by_small_individual_operations() {
    let source = fixture();
    let original = source.clone();
    let template = native(&source).meshes[1].clone();
    // The source has two meshes; 127 additions cross the native limit of 128.
    let edits = (0..127)
        .map(|index| {
            let mut mesh = template.clone();
            mesh.id = format!("new-{index}");
            EditOperation::AddNativeMesh {
                id: LAYER.into(),
                mesh: Box::new(mesh),
            }
        })
        .collect();
    assert!(apply_edit_operations(&source, &request(edits)).is_err());
    assert_eq!(source, original);
}

#[test]
fn adding_skinned_geometry_obeys_the_scene_version_gate() {
    // Keep this version-gate regression on its original Scene15 input.
    let scene = rve_scene::parse_scene_bytes(include_bytes!(
        "../../../examples/native3d-orbit/scene15-fixture.json"
    ))
    .unwrap();
    let original = scene.clone();
    // Minimal identity skin tests version admission without requiring a visible object.
    let mesh: rve_scene::scene3d::Mesh3d = serde_json::from_value(serde_json::json!({
        "id": "new-skinned-mesh",
        "source": {
            "type": "skinned_indexed",
            "vertices": [
                {"position": [0,0,0], "normal": [0,0,1], "color": [1,1,1,1]},
                {"position": [1,0,0], "normal": [0,0,1], "color": [1,1,1,1]},
                {"position": [0,1,0], "normal": [0,0,1], "color": [1,1,1,1]}
            ],
            "triangles": [[0,1,2]],
            "skin": {
                "joints": [{"parent": null,
                    "transform": {"translation": [0,0,0], "rotation_xyzw": [0,0,0,1], "scale": [1,1,1]},
                    "animations": {"translation": [], "scale": [], "rotation": []},
                    "inverse_bind": [1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]}],
                "influences": vec![serde_json::json!({"joints": [0,65535,65535,65535], "weights": [1,0,0,0]}); 3]
            }
        }
    }))
    .unwrap();
    let edit = request(vec![EditOperation::AddNativeMesh {
        id: LAYER.into(),
        mesh: Box::new(mesh.clone()),
    }]);
    assert!(apply_edit_operations(&scene, &edit).is_err());
    assert_eq!(scene, original);
    let v22 = rve_scene::migrate_to_v22(&scene).unwrap();
    let edited = apply_edit_operations(&v22, &edit).unwrap();
    assert_eq!(edited.schema_version, v22.schema_version);
    assert_eq!(native(&edited).meshes.last(), Some(&mesh));
}
