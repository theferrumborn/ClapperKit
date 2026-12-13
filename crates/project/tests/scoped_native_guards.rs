//! Scoped native edits must keep texture and copy-on-write admission intact.

use rve_project::scene_edit::{EditOperation, EditRequest, apply_edit_operations};
use rve_scene::{Content, Scene};
use serde_json::{Value, json};
use std::sync::Arc;

fn fixture() -> Scene {
    let mut value: Value = serde_json::from_slice(include_bytes!(
        "../../../fixtures/native3d-texture-minification-v1/scene.json"
    ))
    .unwrap();
    let mut child = value["layers"][0].clone();
    child["mask"] = json!({"content": child["content"].clone()});
    value["compositions"] = json!([{
        "id":"child", "width":value["width"], "height":value["height"],
        "duration_frames":value["duration_frames"], "background":[0,0,0,0],
        "layers":[child]
    }]);
    rve_scene::parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap()
}

fn request(operations: Vec<EditOperation>) -> EditRequest {
    EditRequest {
        version: 1,
        operations,
    }
}

fn native(content: &Content) -> &Arc<rve_scene::scene3d::Scene3d> {
    let Content::Scene3dTextured { scene, .. } = content else {
        panic!("expected textured native scene")
    };
    scene
}

#[test]
fn scoped_mesh_replacement_rejects_uv_count_mismatch_atomically() {
    let scene = fixture();
    let before = serde_json::to_vec(&scene).unwrap();
    for (composition, mask) in [(None, false), (Some("child"), false), (Some("child"), true)] {
        let source = native(&scene.layers[0].content);
        let mut material = source.materials[0].clone();
        material.base_rgba = [0.25, 0.5, 0.75, 1.0];
        let mut mesh = source.meshes[0].clone();
        let rve_scene::scene3d::MeshSource3d::Indexed { vertices, .. } = &mut mesh.source else {
            panic!("expected indexed fixture")
        };
        // An unused but valid vertex changes topology without updating its UV binding.
        vertices.push(vertices[0]);
        let ops = request(vec![
            EditOperation::ReplaceScopedNativeMaterial {
                id: "textured-panel".into(),
                composition: composition.map(str::to_owned),
                mask,
                material: Box::new(material),
            },
            EditOperation::ReplaceScopedNativeMesh {
                id: "textured-panel".into(),
                composition: composition.map(str::to_owned),
                mask,
                mesh: Box::new(mesh),
            },
        ]);
        // Confirm the earlier operation is valid before the UV failure forces rollback.
        assert!(apply_edit_operations(&scene, &request(vec![ops.operations[0].clone()])).is_ok());
        let error = apply_edit_operations(&scene, &ops).unwrap_err().to_string();
        assert!(
            error.to_lowercase().contains("uv"),
            "unexpected rejection: {error}"
        );
        assert_eq!(serde_json::to_vec(&scene).unwrap(), before);
    }
}

#[test]
fn scoped_clone_budget_accepts_boundary_and_rejects_one_byte_more() {
    let limit = rve_scene::ResourceLimits::default().max_scene3d_source_bytes;
    let half = limit / 2;
    fn with_shared_source_bytes(target: u64) -> Scene {
        let mut scene = fixture();
        let Content::Scene3dTextured { scene: source, .. } = &mut scene.layers[0].content else {
            unreachable!()
        };
        let source = Arc::make_mut(source);
        let measured = rve_scene::scene3d_memory::source_owned_bytes(source, "fixture").unwrap();
        let name = &mut source.meshes[0].id;
        let target_capacity = name.capacity() + usize::try_from(target - measured).unwrap();
        name.reserve_exact(target_capacity - name.len());
        assert_eq!(
            rve_scene::scene3d_memory::source_owned_bytes(source, "fixture").unwrap(),
            target
        );
        // Two selected owners share a single admitted source before edits.
        let shared = scene.layers[0].content.clone();
        scene.compositions[0].layers[0].content = shared.clone();
        scene.compositions[0].layers[0]
            .mask
            .as_mut()
            .unwrap()
            .content = shared;
        scene
    }
    let scene = with_shared_source_bytes(half);
    let material = native(&scene.layers[0].content).materials[0].clone();
    let edits = request(vec![
        EditOperation::ReplaceScopedNativeMaterial {
            id: "textured-panel".into(),
            composition: None,
            mask: false,
            material: Box::new(material.clone()),
        },
        EditOperation::ReplaceScopedNativeMaterial {
            id: "textured-panel".into(),
            composition: Some("child".into()),
            mask: true,
            material: Box::new(material),
        },
    ]);
    assert!(apply_edit_operations(&scene, &edits).is_ok());
    // Two COW receipts for this separately built source exceed the cap by two bytes.
    let scene = with_shared_source_bytes(half + 1);
    let error = apply_edit_operations(&scene, &edits)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("copy-on-write budget exceeded"),
        "unexpected rejection: {error}"
    );
}
