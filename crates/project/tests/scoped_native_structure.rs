//! Scoped structural native edits keep aggregate COW and texture references intact.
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
    child["mask"] = json!({"content":child["content"].clone()});
    value["compositions"] = json!([{"id":"child","width":value["width"],"height":value["height"],"duration_frames":value["duration_frames"],"background":[0,0,0,0],"layers":[child]}]);
    rve_scene::parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap()
}
fn native(content: &Content) -> &Arc<rve_scene::scene3d::Scene3d> {
    let Content::Scene3dTextured { scene, .. } = content else {
        panic!("expected textured source")
    };
    scene
}
fn request(operations: Vec<EditOperation>) -> EditRequest {
    EditRequest {
        version: 1,
        operations,
    }
}

#[test]
fn scoped_structural_edits_preserve_texture_bindings_and_rollback_dangling_removal() {
    let scene = fixture();
    let before = serde_json::to_vec(&scene).unwrap();
    let source = native(&scene.layers[0].content);
    for (composition, mask) in [(None, false), (Some("child"), false), (Some("child"), true)] {
        let mut material = source.materials[0].clone();
        material.id = "temporary".into();
        let first = EditOperation::AddScopedNativeMaterial {
            id: "textured-panel".into(),
            composition: composition.map(str::to_owned),
            mask,
            material: Box::new(material),
        };
        // An unused material is legal and leaves the texture binding untouched.
        let accepted = apply_edit_operations(&scene, &request(vec![first.clone()])).unwrap();
        let selected = if composition.is_some() {
            &accepted.compositions[0].layers[0]
        } else {
            &accepted.layers[0]
        };
        let content = if mask {
            &selected.mask.as_ref().unwrap().content
        } else {
            &selected.content
        };
        assert!(
            native(content)
                .materials
                .iter()
                .any(|m| m.id == "temporary")
        );
        let remove = EditOperation::RemoveScopedNativeMesh {
            id: "textured-panel".into(),
            composition: composition.map(str::to_owned),
            mask,
            mesh_id: source.meshes[0].id.clone(),
        };
        assert!(apply_edit_operations(&scene, &request(vec![first, remove])).is_err());
        assert_eq!(serde_json::to_vec(&scene).unwrap(), before);
    }
}

#[test]
fn scoped_structural_additions_charge_shared_sources_at_cow_boundary() {
    fn with_bytes(target: u64) -> Scene {
        let mut scene = fixture();
        let Content::Scene3dTextured { scene: source, .. } = &mut scene.layers[0].content else {
            unreachable!()
        };
        let source = Arc::make_mut(source);
        let current = rve_scene::scene3d_memory::source_owned_bytes(source, "fixture").unwrap();
        let name = &mut source.meshes[0].id;
        let capacity = name.capacity() + usize::try_from(target - current).unwrap();
        name.reserve_exact(capacity - name.len());
        assert_eq!(
            rve_scene::scene3d_memory::source_owned_bytes(source, "fixture").unwrap(),
            target
        );
        let shared = scene.layers[0].content.clone();
        scene.compositions[0].layers[0].content = shared.clone();
        scene.compositions[0].layers[0]
            .mask
            .as_mut()
            .unwrap()
            .content = shared;
        scene
    }
    let half = rve_scene::ResourceLimits::default().max_scene3d_source_bytes / 2;
    let make_request = |scene: &Scene| {
        let mut material = native(&scene.layers[0].content).materials[0].clone();
        material.id = "extra".into();
        request(vec![
            EditOperation::AddScopedNativeMaterial {
                id: "textured-panel".into(),
                composition: None,
                mask: false,
                material: Box::new(material.clone()),
            },
            EditOperation::AddScopedNativeMaterial {
                id: "textured-panel".into(),
                composition: Some("child".into()),
                mask: true,
                material: Box::new(material),
            },
        ])
    };
    let scene = with_bytes(half);
    assert!(apply_edit_operations(&scene, &make_request(&scene)).is_ok());
    let scene = with_bytes(half + 1);
    let error = apply_edit_operations(&scene, &make_request(&scene))
        .unwrap_err()
        .to_string();
    assert!(error.contains("copy-on-write budget exceeded"), "{error}");
}
