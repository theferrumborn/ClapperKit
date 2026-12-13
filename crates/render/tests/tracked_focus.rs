//! Compare tracked focus with independently calculated axial focal planes.
use rve_render::{Backend, Renderer, RendererInputs};
use rve_scene::Content;
use serde_json::{Value, json};

#[test]
fn moving_camera_and_off_axis_target_match_manual_focus() {
    let mut value: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap();
    value["schema_version"] = json!(35);
    value["width"] = json!(64);
    value["height"] = json!(36);
    let native = &mut value["layers"][0]["content"]["scene"];
    native["width"] = json!(64);
    native["height"] = json!(36);
    native["samples"] = json!("center");
    native["camera"]["focus_object"] = json!("orb");
    native["camera"]["depth_of_field"] = json!({"aperture_radius":0.1,"focus_distance":4.0});
    native["camera"]["animations"]["translation"] = json!([
        {"axis":"x","keyframes":[{"frame":0,"value":0},{"frame":10,"value":1}]},
        {"axis":"z","keyframes":[{"frame":0,"value":0},{"frame":10,"value":-1}]}
    ]);
    let half = -std::f64::consts::FRAC_PI_8 / 2.0;
    native["camera"]["animations"]["rotation"] = json!([
        {"frame":0,"value_xyzw":[0,0,0,1],"easing":{"type":"linear"}},
        {"frame":10,"value_xyzw":[0,half.sin(),0,half.cos()],"easing":{"type":"linear"}}
    ]);
    native["objects"][0]["transform"]["translation"] = json!([1.5, 0, -4]);
    native["objects"][0]["animations"]["translation"] = json!([
        {"axis":"x","keyframes":[{"frame":0,"value":1.5},{"frame":10,"value":1.65}]},
        {"axis":"z","keyframes":[{"frame":0,"value":-4},{"frame":10,"value":-3.8}]}
    ]);
    native["objects"][1]["transform"]["translation"] = json!([-1, 0, -3.3]);
    let source = rve_scene::parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap();
    let mut tracking =
        Renderer::new_with_inputs(&source, RendererInputs::default(), Backend::Cpu).unwrap();
    for frame in [0_u64, 5, 10] {
        // The target stays visible as its offset changes relative to the translating, turning camera.
        let t = frame as f64 / 10.0;
        let angle = -std::f64::consts::FRAC_PI_8 * t;
        let (x, neg_z) = (1.5 - 0.85 * t, 4.0 - 1.2 * t);
        let axial = neg_z * angle.cos() - x * angle.sin();
        let mut reference = source.clone();
        let Content::Scene3d { scene } = &mut reference.layers[0].content else {
            panic!("native fixture")
        };
        let native = std::sync::Arc::make_mut(scene);
        native.camera.focus_object = None;
        native
            .camera
            .depth_of_field
            .as_mut()
            .unwrap()
            .focus_distance = axial;
        let mut manual =
            Renderer::new_with_inputs(&reference, RendererInputs::default(), Backend::Cpu).unwrap();
        let tracked = tracking.render(&source, frame).unwrap().rgba;
        let camera_x = x * angle.cos() + neg_z * angle.sin();
        let column =
            (32.0 + 18.0 / std::f64::consts::FRAC_PI_8.tan() * camera_x / axial).round() as usize;
        let pixel = (18 * 64 + column) * 4;
        assert!(
            column < 64 && tracked[pixel] > tracked[pixel + 1],
            "red target at frame {frame}"
        );
        let expected = manual.render(&reference, frame).unwrap().rgba;
        assert_eq!(tracked.len(), expected.len());
        assert!(
            tracked
                .iter()
                .zip(&expected)
                .all(|(a, b)| a.abs_diff(*b) <= 1),
            "frame {frame}"
        );
    }
}
