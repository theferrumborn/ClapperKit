//! Transactional replacement of authored native geometry through the public edit API.

use rve_project::scene_edit::{
    EDIT_REQUEST_VERSION, EditOperation, EditRequest, MAX_EDIT_REQUEST_BYTES,
    apply_edit_operations, parse_edit_request,
};
use rve_scene::{
    Content, Scene,
    scene3d::{Mesh3d, MeshSource3d, Scene3d, Vertex3d},
};
use std::sync::Arc;

fn fixture() -> Scene {
    // Keep this fixture shared with the existing native-edit integration coverage.
    rve_scene::parse_scene_bytes(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap()
}

fn native(scene: &Scene) -> &Arc<Scene3d> {
    let Content::Scene3d { scene } = &scene
        .layers
        .iter()
        .find(|layer| layer.id == "native-geometry")
        .unwrap()
        .content
    else {
        panic!("fixture native layer changed type")
    };
    scene
}

fn request(operations: Vec<EditOperation>) -> EditRequest {
    EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations,
    }
}

fn replacement(mesh: Mesh3d) -> EditOperation {
    EditOperation::ReplaceNativeMesh {
        id: "native-geometry".into(),
        mesh: Box::new(mesh),
    }
}

fn triangle(id: &str) -> Mesh3d {
    // Distinct vertex colors exercise authored attribute preservation, not just topology.
    Mesh3d {
        id: id.into(),
        source: MeshSource3d::Indexed {
            vertices: vec![
                Vertex3d {
                    position: [-0.5, 0.0, 0.0],
                    normal: [0.0, 0.0, 1.0],
                    color: [0.25, 0.5, 0.75, 1.0],
                },
                Vertex3d {
                    position: [0.5, 0.0, 0.0],
                    normal: [0.0, 0.0, 1.0],
                    color: [0.75, 0.25, 0.5, 1.0],
                },
                Vertex3d {
                    position: [0.0, 0.8, 0.0],
                    normal: [0.0, 0.0, 1.0],
                    color: [0.5, 0.75, 0.25, 1.0],
                },
            ],
            triangles: vec![[0, 1, 2]],
        },
    }
}

#[test]
fn indexed_replacement_preserves_binding_attributes_and_unrelated_geometry() {
    let mut scene = fixture();
    let mut sibling = scene
        .layers
        .iter()
        .find(|layer| layer.id == "native-geometry")
        .unwrap()
        .clone();
    sibling.id = "native-sibling".into();
    scene.layers.push(sibling);
    let snapshot = scene.clone();
    let original_native = native(&scene).clone();
    let mesh = triangle(&original_native.meshes[0].id);
    let edit = request(vec![replacement(mesh.clone())]);
    // Exercise the serialized operation as well as direct typed construction.
    let parsed = parse_edit_request(&serde_json::to_vec(&edit).unwrap()).unwrap();
    let edited = apply_edit_operations(&scene, &parsed).unwrap();

    let mut expected_native = original_native.as_ref().clone();
    expected_native.meshes[0] = mesh;
    assert_eq!(native(&edited).as_ref(), &expected_native);
    assert_eq!(edited.schema_version, scene.schema_version);
    assert!(!Arc::ptr_eq(native(&edited), &original_native));
    let Content::Scene3d {
        scene: sibling_native,
    } = &edited.layers.last().unwrap().content
    else {
        panic!()
    };
    assert!(Arc::ptr_eq(sibling_native, &original_native));
    assert_eq!(scene, snapshot);
    assert!(Arc::ptr_eq(native(&scene), &original_native));
}

#[test]
fn missing_layer_non_native_layer_and_changed_mesh_id_are_rejected() {
    let scene = fixture();
    let snapshot = scene.clone();
    let mesh = triangle(&native(&scene).meshes[0].id);
    let missing = EditOperation::ReplaceNativeMesh {
        id: "missing".into(),
        mesh: Box::new(mesh.clone()),
    };
    assert!(apply_edit_operations(&scene, &request(vec![missing])).is_err());
    // A replacement cannot insert a mesh or silently retarget existing objects.
    assert!(
        apply_edit_operations(
            &scene,
            &request(vec![replacement(triangle("renamed-mesh"))])
        )
        .is_err()
    );
    let text_scene =
        rve_scene::parse_scene_bytes(include_bytes!("../../../examples/camera-study/scene.json"))
            .unwrap();
    let text_snapshot = text_scene.clone();
    let wrong_type = EditOperation::ReplaceNativeMesh {
        id: text_scene.layers[0].id.clone(),
        mesh: Box::new(mesh),
    };
    assert!(apply_edit_operations(&text_scene, &request(vec![wrong_type])).is_err());
    assert_eq!(scene, snapshot);
    assert_eq!(text_scene, text_snapshot);
}

#[test]
fn bad_indices_and_later_failure_leave_the_source_untouched() {
    let scene = fixture();
    let snapshot = scene.clone();
    let original_native = native(&scene).clone();
    let valid = triangle(&original_native.meshes[0].id);
    let mut invalid = valid.clone();
    let MeshSource3d::Indexed { triangles, .. } = &mut invalid.source else {
        unreachable!()
    };
    triangles[0][2] = 3;
    assert!(apply_edit_operations(&scene, &request(vec![replacement(invalid)])).is_err());
    // The first valid edit must not leak out when a subsequent operation fails.
    assert!(
        apply_edit_operations(
            &scene,
            &request(vec![
                replacement(valid),
                replacement(triangle("missing-mesh"))
            ])
        )
        .is_err()
    );
    assert_eq!(scene, snapshot);
    assert!(Arc::ptr_eq(native(&scene), &original_native));
}

#[test]
fn skinned_replacement_requires_scene22() {
    // Keep this version-gate regression on its original Scene15 input.
    let scene = rve_scene::parse_scene_bytes(include_bytes!(
        "../../../examples/native3d-orbit/scene15-fixture.json"
    ))
    .unwrap();
    let id = native(&scene).meshes[0].id.clone();
    let MeshSource3d::Indexed {
        vertices,
        triangles,
    } = triangle(&id).source
    else {
        unreachable!()
    };
    // Minimal identity binding isolates the schema gate from deformation complexity.
    let mesh: Mesh3d = serde_json::from_value(serde_json::json!({
        "id": id,
        "source": {"type": "skinned_indexed", "vertices": vertices, "triangles": triangles,
            "skin": {"joints": [{"parent": null,
                "transform": {"translation": [0,0,0], "rotation_xyzw": [0,0,0,1], "scale": [1,1,1]},
                "animations": {"translation": [], "scale": [], "rotation": []},
                "inverse_bind": [1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]}],
                "influences": vec![serde_json::json!({"joints": [0,65535,65535,65535], "weights": [1,0,0,0]}); 3]}
        }
    })).unwrap();
    let snapshot = scene.clone();
    assert!(apply_edit_operations(&scene, &request(vec![replacement(mesh.clone())])).is_err());
    assert_eq!(scene, snapshot);
    let scene22 = rve_scene::migrate_to_v22(&scene).unwrap();
    let edited =
        apply_edit_operations(&scene22, &request(vec![replacement(mesh.clone())])).unwrap();
    assert_eq!(edited.schema_version, scene22.schema_version);
    assert_eq!(native(&edited).meshes[0], mesh);
}

#[test]
fn replacement_respects_request_and_geometry_resource_limits() {
    let scene = fixture();
    let snapshot = scene.clone();
    let small = triangle(&native(&scene).meshes[0].id);
    let mut oversized = small.clone();
    let MeshSource3d::Indexed { vertices, .. } = &mut oversized.source else {
        unreachable!()
    };
    vertices.resize(30_000, vertices[0]);
    // Later shrinking cannot bypass the admission limit on the entire edit request.
    let edit = request(vec![replacement(oversized), replacement(small.clone())]);
    let bytes = serde_json::to_vec(&edit).unwrap();
    assert!(bytes.len() > MAX_EDIT_REQUEST_BYTES);
    assert!(parse_edit_request(&bytes).is_err());
    assert!(apply_edit_operations(&scene, &edit).is_err());

    let mut too_many_triangles = small;
    let MeshSource3d::Indexed { triangles, .. } = &mut too_many_triangles.source else {
        unreachable!()
    };
    triangles.resize(65_537, [0, 1, 2]);
    let edit = request(vec![replacement(too_many_triangles)]);
    // Keep this request below the byte ceiling so geometry admission is exercised.
    assert!(serde_json::to_vec(&edit).unwrap().len() < MAX_EDIT_REQUEST_BYTES);
    assert!(apply_edit_operations(&scene, &edit).is_err());
    assert_eq!(scene, snapshot);
}
