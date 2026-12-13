//! Skinned meshes must accept the source clock produced by a longer reverse timeline.
use rve_render::{Backend, Renderer, RendererInputs};
use rve_scene::{Scene, parse_scene_bytes};
use serde_json::{Value, json};

fn scene(skinned: bool) -> Scene {
    let mut wire: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap();
    wire["schema_version"] = json!(22);
    wire["duration_frames"] = json!(4);
    // The original 300-frame fixture has long object tracks; remove those for this short clock test.
    for object in wire["layers"][0]["content"]["scene"]["objects"]
        .as_array_mut()
        .unwrap()
    {
        object["animations"] = json!({"translation":[],"scale":[],"rotation":[]});
    }
    wire["layers"][0]["timeline"] = json!({"stages":[{"stagger_index":0,"mapping":{
        "start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":8,
        "iterations":null,"direction":"reverse"}}]});
    // Both controls use the same indexed source; the original example uses a sphere.
    wire["layers"][0]["content"]["scene"]["meshes"][0]["source"] = json!({
        "type":"indexed",
        "vertices":[
            {"position":[-0.5,-0.5,0],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0.5,-0.5,0],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0,0.5,0],"normal":[0,0,1],"color":[1,1,1,1]}
        ], "triangles":[[0,1,2]]
    });
    if skinned {
        let source = &mut wire["layers"][0]["content"]["scene"]["meshes"][0]["source"];
        source["type"] = json!("skinned_indexed");
        source["skin"] = json!({
            "joints":[{"parent":null,"transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
                "animations":{"translation":[],"scale":[],"rotation":[]},
                "inverse_bind":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]}],
            "influences":source["vertices"].as_array().unwrap().iter().map(|_| json!({"joints":[0,0,0,0],"weights":[1,0,0,0]})).collect::<Vec<_>>()
        });
    }
    parse_scene_bytes(&serde_json::to_vec(&wire).unwrap()).unwrap()
}

#[test]
fn static_skin_holds_on_reverse_source_samples_beyond_the_root_duration() {
    let ordinary = scene(false);
    let skinned = scene(true);
    let ordinary_frame =
        Renderer::new_with_inputs(&ordinary, RendererInputs::default(), Backend::Cpu)
            .unwrap()
            .render(&ordinary, 0)
            .unwrap();
    // A duration-8 reverse stage maps root frame zero to local source frame seven,
    // while the enclosing scene duration is only four frames.
    let skinned_frame =
        Renderer::new_with_inputs(&skinned, RendererInputs::default(), Backend::Cpu)
            .unwrap()
            .render(&skinned, 0)
            .unwrap();
    assert_eq!(skinned_frame.rgba, ordinary_frame.rgba);
}

#[cfg(feature = "gpu")]
#[test]
fn animated_skinned_frame_cpu_metal_comparison() {
    use rve_animation::{Easing, Keyframe};
    use rve_scene::{
        Content,
        scene3d::{Axis3d, AxisTrack3d, MeshSource3d},
    };
    let mut skinned = scene(true);
    skinned.layers[0].timeline = None;
    let Content::Scene3d { scene } = &mut skinned.layers[0].content else {
        panic!("native scene required")
    };
    let MeshSource3d::SkinnedIndexed { skin, .. } =
        &mut std::sync::Arc::make_mut(scene).meshes[0].source
    else {
        panic!("skinned source required")
    };
    skin.joints[0].animations.translation = vec![AxisTrack3d {
        axis: Axis3d::X,
        keyframes: vec![
            Keyframe {
                frame: 0,
                value: 0.0,
                easing: Easing::Linear,
            },
            Keyframe {
                frame: 3,
                value: 0.5,
                easing: Easing::Linear,
            },
        ],
    }];
    for frame in [0, 3] {
        let cpu = Renderer::new_with_inputs(&skinned, RendererInputs::default(), Backend::Cpu)
            .unwrap()
            .render(&skinned, frame)
            .unwrap();
        let gpu = Renderer::new_with_inputs(&skinned, RendererInputs::default(), Backend::Gpu)
            .unwrap()
            .render(&skinned, frame)
            .unwrap();
        assert_eq!(cpu.rgba.len(), gpu.rgba.len());
        // Record an explicit tolerance; isolated edge pixels can differ between rasterizers.
        let large_differences = cpu
            .rgba
            .chunks_exact(4)
            .zip(gpu.rgba.chunks_exact(4))
            .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 3))
            .count();
        assert!(
            large_differences <= cpu.rgba.len() / 4 / 100,
            "frame {frame}: {large_differences} pixels exceed tolerance"
        );
    }
}
