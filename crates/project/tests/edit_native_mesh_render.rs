//! CPU rendering regression for authored native mesh replacement.

use rve_project::scene_edit::{
    EDIT_REQUEST_VERSION, EditOperation, EditRequest, apply_edit_operations,
};
use rve_render::{Backend, Renderer, RendererInputs};
use rve_scene::{Content, Scene, scene3d::MeshSource3d};
use serde_json::json;

#[test]
fn replacement_changes_rendered_vertex_color_without_changing_the_source() {
    // A visible triangle and an untouched corner make color and coverage independently observable.
    let scene: Scene = serde_json::from_value(json!({
        "schema_version":15,"name":"mesh edit render","width":8,"height":8,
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
    let Content::Scene3d { scene: native } = &scene.layers[0].content else {
        panic!("expected native scene")
    };
    let mut mesh = native.meshes[0].clone();
    let MeshSource3d::Indexed { vertices, .. } = &mut mesh.source else {
        panic!("expected indexed mesh")
    };
    for vertex in vertices {
        vertex.color = [1.0, 0.0, 0.0, 1.0];
    }
    let request = EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations: vec![EditOperation::ReplaceNativeMesh {
            id: "native".into(),
            mesh: Box::new(mesh),
        }],
    };
    let edited = apply_edit_operations(&scene, &request).unwrap();
    let render = |source: &Scene| {
        Renderer::new_with_inputs(source, RendererInputs::default(), Backend::Cpu)
            .unwrap()
            .render(source, 0)
            .unwrap()
    };
    let before = render(&scene);
    let after = render(&edited);
    let center = ((4 * 8 + 4) * 4) as usize;
    assert_eq!(&before.rgba[center..center + 4], &[255, 255, 255, 255]);
    assert_eq!(&after.rgba[center..center + 4], &[255, 0, 0, 255]);
    assert_eq!(&before.rgba[..4], &[0, 0, 0, 0]);
    assert_eq!(&after.rgba[..4], &[0, 0, 0, 0]);
    // The original remains renderable and unchanged after the copy-on-write edit.
    assert_eq!(render(&scene).rgba, before.rgba);
}
