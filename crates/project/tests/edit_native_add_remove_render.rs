//! CPU pixel regression for transactional insertion and removal of native resources.

use rve_project::scene_edit::{
    EDIT_REQUEST_VERSION, EditOperation, EditRequest, apply_edit_operations,
};
use rve_render::{Backend, Renderer, RendererInputs};
use rve_scene::{Content, Scene};
use serde_json::json;

#[test]
fn added_object_occludes_existing_geometry_and_removal_restores_pixels() {
    // The baseline triangle is white and leaves the image corners transparent.
    let scene: Scene = serde_json::from_value(json!({
        "schema_version":15,"name":"native edit render","width":8,"height":8,
        "fps":{"numerator":30,"denominator":1},"duration_frames":4,
        "background":[0,0,0,0],"fonts":[],"layers":[{"id":"native",
        "content":{"type":"scene3d","scene":{
            "width":8,"height":8,"clear_rgba":[0,0,0,0],"samples":"center",
            "meshes":[{"id":"mesh","source":{"type":"indexed","vertices":[
                {"position":[-0.8,-0.8,-2.0],"normal":[0,0,1],"color":[1,1,1,1]},
                {"position":[0.8,-0.8,-2.0],"normal":[0,0,1],"color":[1,1,1,1]},
                {"position":[0.0,0.8,-2.0],"normal":[0,0,1],"color":[1,1,1,1]}],
                "triangles":[[0,1,2]]}}],
            "materials":[{"id":"white","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},
                "diffuse":1.0,"specular_rgb":[0,0,0],"shininess":1.0,"cull":"none"}],
            "objects":[{"id":"object","mesh":"mesh","material":"white",
                "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
                "animations":{"translation":[],"scale":[],"rotation":[]},
                "casts_shadow":false,"receives_shadow":false}],
            "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},
                "animations":{"translation":[],"rotation":[]},
                "projection":{"type":"orthographic","vertical_span":2.0},"near":1.0,"far":9.0},
            "ambient_rgb":[1,1,1],"lights":[]}},"color":[1,1,1,1]}]
    }))
    .unwrap();
    let baseline_scene = scene.clone();
    let Content::Scene3d { scene: native } = &scene.layers[0].content else {
        panic!("expected native scene")
    };
    let mut mesh = native.meshes[0].clone();
    mesh.id = "foreground-mesh".into();
    let mut material = native.materials[0].clone();
    material.id = "red".into();
    material.base_rgba = [1.0, 0.0, 0.0, 1.0];
    let mut object = native.objects[0].clone();
    object.id = "foreground".into();
    object.mesh = mesh.id.clone();
    object.material = material.id.clone();
    // Move the added triangle toward the camera, without moving the original one.
    object.transform.translation[2] = 0.5;

    let added = apply_edit_operations(
        &scene,
        &EditRequest {
            version: EDIT_REQUEST_VERSION,
            operations: vec![
                EditOperation::AddNativeMesh {
                    id: "native".into(),
                    mesh: Box::new(mesh),
                },
                EditOperation::AddNativeMaterial {
                    id: "native".into(),
                    material: Box::new(material),
                },
                EditOperation::AddNativeObject {
                    id: "native".into(),
                    object: Box::new(object),
                },
            ],
        },
    )
    .unwrap();
    let render = |source: &Scene| {
        Renderer::new_with_inputs(source, RendererInputs::default(), Backend::Cpu)
            .unwrap()
            .render(source, 0)
            .unwrap()
    };
    let before = render(&scene);
    let foreground = render(&added);
    let center = (4 * 8 + 4) * 4;
    assert_eq!(&before.rgba[center..center + 4], &[255, 255, 255, 255]);
    assert_eq!(&foreground.rgba[center..center + 4], &[255, 0, 0, 255]);
    assert_eq!(&foreground.rgba[..4], &[0, 0, 0, 0]);
    assert_eq!(scene, baseline_scene);

    // Removing the object and both newly added resources restores the entire image.
    let removed = apply_edit_operations(
        &added,
        &EditRequest {
            version: EDIT_REQUEST_VERSION,
            operations: vec![
                EditOperation::RemoveNativeObject {
                    id: "native".into(),
                    object_id: "foreground".into(),
                },
                EditOperation::RemoveNativeMesh {
                    id: "native".into(),
                    mesh_id: "foreground-mesh".into(),
                },
                EditOperation::RemoveNativeMaterial {
                    id: "native".into(),
                    material_id: "red".into(),
                },
            ],
        },
    )
    .unwrap();
    assert_eq!(removed, scene);
    assert_eq!(render(&removed).rgba, before.rgba);
    assert_eq!(render(&scene).rgba, before.rgba);
}
