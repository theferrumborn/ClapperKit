//! Verify that editing a shared composition camera changes its rendered instances only.

use rve_project::scene_edit::{
    EDIT_REQUEST_VERSION, EditOperation, EditRequest, apply_edit_operations,
};
use rve_render::{Backend, Renderer, RendererInputs};
use rve_scene::{Content, Scene};
use serde_json::{Value, json};

#[test]
fn scoped_camera_edit_changes_both_instances_but_not_the_control() {
    let mut value: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-orbit/scene15-fixture.json"
    ))
    .unwrap();
    let mut native = value["layers"][0].clone();
    native["content"]["scene"]["width"] = json!(64);
    native["content"]["scene"]["height"] = json!(36);
    value["width"] = json!(192);
    value["height"] = json!(36);
    value["compositions"] = json!([
        {"id":"target","width":64,"height":36,"duration_frames":300,
         "background":[0,0,0,0],"layers":[native]},
        {"id":"control","width":64,"height":36,"duration_frames":300,
         "background":[0,0,0,0],"layers":[native]}
    ]);
    // Both target layers reference one shared composition definition.
    value["layers"] = json!([
        {"id":"first","content":{"type":"composition","composition":"target"},"color":[1,1,1,1]},
        {"id":"second","content":{"type":"composition","composition":"target"},"color":[1,1,1,1],
         "transform":{"x":64,"y":0,"scale_x":1,"scale_y":1,"rotation_degrees":0,"opacity":1}},
        {"id":"control","content":{"type":"composition","composition":"control"},"color":[1,1,1,1],
         "transform":{"x":128,"y":0,"scale_x":1,"scale_y":1,"rotation_degrees":0,"opacity":1}}
    ]);
    let source: Scene = serde_json::from_value(value).unwrap();
    let Content::Scene3d { scene: native } = &source.compositions[0].layers[0].content else {
        panic!("expected native 3D composition")
    };
    let mut camera = native.camera.clone();
    camera.pose.translation[0] = 0.6;
    let edited = apply_edit_operations(
        &source,
        &EditRequest {
            version: EDIT_REQUEST_VERSION,
            operations: vec![EditOperation::ReplaceScopedNativeCamera {
                id: "native-geometry".into(),
                composition: Some("target".into()),
                mask: false,
                camera: Box::new(camera),
            }],
        },
    )
    .unwrap();
    let render = |scene: &Scene, frame| {
        Renderer::new_with_inputs(scene, RendererInputs::default(), Backend::Cpu)
            .unwrap()
            .render(scene, frame)
            .unwrap()
            .rgba
    };
    for frame in [0, 150] {
        let before = render(&source, frame);
        let after = render(&edited, frame);
        let mut changed = [0usize; 3];
        for y in 0..36 {
            for x in 0..64 {
                let first = (y * 192 + x) * 4;
                let second = first + 64 * 4;
                let control = second + 64 * 4;
                // Both shared instances must match, while the other owner stays unchanged.
                assert_eq!(&after[first..first + 4], &after[second..second + 4]);
                for (index, offset) in [first, second, control].into_iter().enumerate() {
                    changed[index] +=
                        usize::from(before[offset..offset + 4] != after[offset..offset + 4]);
                }
            }
        }
        assert!(changed[0] > 0 && changed[1] > 0);
        assert_eq!(changed[2], 0);
    }
}
