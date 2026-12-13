//! Rig acceptance uses hand-derived joints, independent mask spaces and actual GPU pixels.

use super::*;
use serde_json::{Value, json};

fn rig(bones: Vec<Value>) -> Value {
    json!({"bones":bones,"poses":[],"expressions":[],"playback":{"poses":[],"expressions":[]}})
}

fn bone(id: &str, parent: Option<&str>, rest: Value) -> Value {
    json!({"id":id,"parent":parent,"rest":rest})
}

fn rect(id: &str, width: f64, height: f64) -> Value {
    json!({"id":id,"content":{"type":"rect","width":width,"height":height},"color":[1,1,1,1]})
}

fn scene(layers: Vec<Value>, skeleton: Value) -> Scene {
    serde_json::from_value(
        json!({"schema_version":8,"name":"original independent rig oracles",
        "width":96,"height":64,"fps":{"numerator":10,"denominator":1},"duration_frames":8,
        "background":[0,0,0,0],"fonts":[],"rig":skeleton,"layers":layers}),
    )
    .unwrap()
}

fn pixel(frame: &Frame, x: u32, y: u32) -> [u8; 4] {
    frame.rgba[((y * frame.width + x) * 4) as usize..][..4]
        .try_into()
        .unwrap()
}

fn engine(scene: &Scene, inputs: RendererInputs, backend: Backend) -> Renderer {
    let renderer = Renderer::new_with_inputs(scene, inputs, backend).unwrap();
    if backend == Backend::Gpu {
        let adapter = renderer.gpu_adapter_info().unwrap();
        eprintln!("rig actual device: {adapter}");
        assert!(adapter.contains("Metal"));
    }
    renderer
}

fn backends() -> Vec<Backend> {
    #[cfg(feature = "gpu")]
    {
        vec![Backend::Cpu, Backend::Gpu]
    }
    #[cfg(not(feature = "gpu"))]
    {
        vec![Backend::Cpu]
    }
}

#[cfg(feature = "gpu")]
fn assert_parity(cpu: &Frame, gpu: &Frame, tolerance: f32) {
    let mut worst = 0f32;
    for (a, b) in cpu.rgba.chunks_exact(4).zip(gpu.rgba.chunks_exact(4)) {
        worst = worst.max(f32::from(a[3].abs_diff(b[3])));
        for channel in 0..3 {
            worst = worst.max(
                (f32::from(a[channel]) * f32::from(a[3]) / 255.
                    - f32::from(b[channel]) * f32::from(b[3]) / 255.)
                    .abs(),
            );
        }
    }
    assert!(worst <= tolerance, "alpha-weighted code maximum {worst}");
}

#[test]
fn hand_composed_fk_joint_and_full_shear_reach_the_actual_rasterizer() {
    let mut marker = json!({"id":"joint","content":{"type":"circle","radius":2},
        "color":[1,1,1,1],"transform":{"x":1},"rig_attachment":{"bone":"child"}});
    let value = scene(
        vec![marker.clone()],
        rig(vec![
            // Declaration order deliberately differs from the parent-before-child evaluation order.
            bone("child", Some("root"), json!({"x":5,"rotation_degrees":90})),
            bone(
                "root",
                None,
                json!({"x":10,"y":20,"rotation_degrees":90,"scale_x":2}),
            ),
        ]),
    );
    for backend in backends() {
        let mut renderer = engine(&value, RendererInputs::default(), backend);
        let tree = value.evaluate_tree(0).unwrap();
        let placement = renderer
            .layer_placement(&tree.layers[0], 0, "joint")
            .unwrap();
        // T(10,20) R90 S(2,1) * T(5,0) R90 * (1,0) = (9,30).
        let point = placement.affine.point(0., 0.);
        assert!((point.0 - 9.).abs() < 1e-10 && (point.1 - 30.).abs() < 1e-10);
        let output = renderer.render(&value, 0).unwrap();
        assert_eq!(pixel(&output, 8, 29), [255; 4]);
        assert_eq!(pixel(&output, 12, 30), [0; 4]);
    }
    marker["content"] = json!({"type":"rect","width":12,"height":8});
    marker["transform"] = json!({});
    let value = scene(
        vec![marker],
        rig(vec![
            bone("root", None, json!({"x":32,"y":16,"scale_x":2})),
            bone("child", Some("root"), json!({"rotation_degrees":45})),
        ]),
    );
    let tree = value.evaluate_tree(0).unwrap();
    let mut renderer = engine(&value, RendererInputs::default(), Backend::Cpu);
    let placement = renderer
        .layer_placement(&tree.layers[0], 0, "shear")
        .unwrap();
    let m = placement.affine;
    assert!((m.a - 2f64.sqrt()).abs() < 1e-12 && (m.b - 1. / 2f64.sqrt()).abs() < 1e-12);
    assert!((m.a * m.c + m.b * m.d + 1.5).abs() < 1e-12);
    let output = renderer.render(&value, 0).unwrap();
    assert_eq!(pixel(&output, 35, 23), [255; 4]);
    #[cfg(feature = "gpu")]
    {
        let mut gpu = engine(&value, RendererInputs::default(), Backend::Gpu);
        let actual = gpu.render(&value, 0).unwrap();
        assert_parity(&output, &actual, 1.);
        assert_eq!(gpu.gpu.as_ref().unwrap().readback_count(), 1);
        assert_eq!(gpu.gpu.as_ref().unwrap().child_target_allocations(), 0);
    }
}

#[test]
fn bone_and_owner_masks_remain_independent_of_source_and_expression_with_camera_once() {
    let mut part = rect("part", 20., 16.);
    part["transform"] = json!({"x":4});
    part["rig_attachment"] = json!({"bone":"root","mask_space":"bone"});
    part["mask"] = json!({"content":{"type":"rect","width":12,"height":16}});
    let mut skeleton = rig(vec![bone("root", None, json!({"x":20,"y":20}))]);
    skeleton["expressions"] = json!([{"id":"shift","parts":[{"layer":"part","delta":{"x":4}}]}]);
    skeleton["playback"]["expressions"] = json!([{"frame":0,"value":"shift"}]);
    let mut value = serde_json::to_value(scene(vec![part], skeleton)).unwrap();
    value["camera"] = json!({"position":[48,32,-1000],"projection":{"type":"perspective","focal_length_px":1000},
        "near":1,"far":2000,"zoom":2});
    let mut value: Scene = serde_json::from_value(value).unwrap();
    for backend in backends() {
        let mut renderer = engine(&value, RendererInputs::default(), backend);
        let output = renderer.render(&value, 0).unwrap();
        // Source28..48 projects8..48. Bone-mask20..32 projects-8..16; only8..16 survives.
        assert_eq!(pixel(&output, 10, 10), [255; 4]);
        assert_eq!(pixel(&output, 20, 10), [0; 4]);
        value.layers[0].rig_attachment.as_mut().unwrap().mask_space =
            rve_scene::RigMaskSpace::Owner;
        let owner = renderer.render(&value, 0).unwrap();
        assert!(owner.rgba.iter().all(|byte| *byte == 0));
        value.layers[0].rig_attachment.as_mut().unwrap().mask_space = rve_scene::RigMaskSpace::Bone;
    }
}

#[test]
fn expression_part_opacity_and_isolated_character_opacity_each_apply_once() {
    let mut first = rect("first", 10., 8.);
    first["transform"] = json!({"opacity":0.5});
    first["rig_attachment"] = json!({"bone":"root"});
    let mut second = rect("second", 10., 8.);
    second["transform"] = json!({"x":4,"opacity":0.5});
    second["rig_attachment"] = json!({"bone":"root"});
    let mut skeleton = rig(vec![bone("root", None, json!({"x":4,"y":4}))]);
    skeleton["expressions"] = json!([{"id":"dim","parts":[
        {"layer":"first","delta":{"opacity":0.5}}, {"layer":"second","delta":{"opacity":0.5}}]}]);
    skeleton["playback"]["expressions"] = json!([{"frame":0,"value":"dim"}]);
    let value: Scene =
        serde_json::from_value(json!({"schema_version":8,"name":"rig isolated opacity",
        "width":24,"height":16,"fps":{"numerator":10,"denominator":1},"duration_frames":8,
        "background":[0,0,0,0],"fonts":[],"layers":[{"id":"character","color":[1,1,1,1],
        "content":{"type":"composition","composition":"character"},"transform":{"opacity":0.5}}],
        "compositions":[{"id":"character","width":24,"height":16,"duration_frames":8,
        "background":[0,0,0,0],"rig":skeleton,"layers":[first,second]}]}))
        .unwrap();
    for backend in backends() {
        let mut renderer = engine(&value, RendererInputs::default(), backend);
        let output = renderer.render(&value, 0).unwrap();
        // A part is.5*.5=.25; group.5 gives.125, while the two-part overlap gives.21875.
        assert_eq!(pixel(&output, 5, 6), [255, 255, 255, 32]);
        assert_eq!(pixel(&output, 9, 6), [255, 255, 255, 56]);
        assert_eq!(pixel(&output, 16, 6), [255, 255, 255, 32]);
        #[cfg(feature = "gpu")]
        if let Some(gpu) = &renderer.gpu {
            assert_eq!(gpu.readback_count(), 1);
            assert_eq!(gpu.child_target_allocations(), 1);
        }
    }
}

#[test]
fn rigged_float_child_uses_full_shear_without_allocating_a_target_per_bone() {
    let mut instance = json!({"id":"part","content":{"type":"composition","composition":"surface"},
        "color":[1,1,1,1],"transform":{"opacity":0.5},"rig_attachment":{"bone":"child"}});
    instance["mask"] = json!({"content":{"type":"rect","width":96,"height":64}});
    let mut skeleton = rig(vec![
        bone("root", None, json!({"x":32,"y":16,"scale_x":2})),
        bone("child", Some("root"), json!({"rotation_degrees":45})),
    ]);
    skeleton["expressions"] =
        json!([{"id":"dim","parts":[{"layer":"part","delta":{"opacity":0.5}}]}]);
    skeleton["playback"]["expressions"] = json!([{"frame":0,"value":"dim"}]);
    let mut value = serde_json::to_value(scene(vec![instance], skeleton)).unwrap();
    value["compositions"] = json!([{"id":"surface","width":12,"height":8,"duration_frames":8,
        "background":[1,1,1,1],"layers":[]}]);
    let value: Scene = serde_json::from_value(value).unwrap();
    for backend in backends() {
        let mut renderer = engine(&value, RendererInputs::default(), backend);
        let output = renderer.render(&value, 0).unwrap();
        assert_eq!(pixel(&output, 35, 23), [255, 255, 255, 64]);
        assert_eq!(pixel(&output, 50, 23), [0; 4]);
        #[cfg(feature = "gpu")]
        if let Some(gpu) = &renderer.gpu {
            assert_eq!(gpu.child_target_allocations(), 1);
            assert_eq!(gpu.readback_count(), 1);
        }
    }
}

#[test]
fn expired_rigged_child_keeps_transform_mask_and_asset_work_lazy() {
    let mut instance = json!({"id":"part","content":{"type":"composition","composition":"surface"},
        "color":[1,1,1,1],"transform":{"scale_x":1e-200},
        "mask":{"content":{"type":"image","asset":"bad","width":8,"height":8}}});
    instance["effects"] = json!([{"type":"blur","sigma":1}]);
    let mut value = serde_json::to_value(scene(vec![instance], rig(vec![]))).unwrap();
    value["assets"] = json!([{"id":"bad","path":"bad.png","kind":"png"}]);
    value["compositions"] = json!([{"id":"surface","width":8,"height":8,"duration_frames":1,
        "background":[0,0,0,0],"layers":[{"id":"bad","color":[1,1,1,1],
            "content":{"type":"image","asset":"bad","width":8,"height":8}}]}]);
    let value: Scene = serde_json::from_value(value).unwrap();
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("bad".into(), Arc::from(&b"invalid PNG"[..]));
    for backend in backends() {
        let mut renderer = engine(&value, inputs.clone(), backend);
        let output = renderer.render(&value, 2).unwrap();
        assert!(output.rgba.iter().all(|byte| *byte == 0));
        assert!(renderer.render(&value, 0).is_err());
        if let Some(cpu) = &renderer.cpu {
            assert_eq!(cpu.allocated_filter_pixels(), 0);
        }
        #[cfg(feature = "gpu")]
        if let Some(gpu) = &renderer.gpu {
            assert_eq!(gpu.child_target_allocations(), 0);
            assert_eq!(gpu.readback_count(), 1);
        }
    }
}

#[test]
fn explicit_zero_bone_skips_invalid_assets_children_filters_and_both_mask_spaces() {
    for kind in ["image", "child", "mask", "mask_geometry"] {
        for space in ["owner", "bone"] {
            let bad = json!({"type":"image","asset":"bad","width":8,"height":8});
            let mut layer = json!({"id":"part","content":bad,"color":[1,1,1,1],
                "rig_attachment":{"bone":"child","mask_space":space},
                "effects":[{"type":"blur","sigma":1}]});
            let mut value = serde_json::to_value(scene(
                vec![],
                rig(vec![
                    bone(
                        "root",
                        None,
                        json!({"x":20,"y":20,"scale_x":0,"rotation_degrees":37}),
                    ),
                    bone("child", Some("root"), json!({"rotation_degrees":51})),
                ]),
            ))
            .unwrap();
            value["assets"] = json!([{"id":"bad","path":"bad.png","kind":"png"}]);
            if kind == "child" {
                layer["content"] = json!({"type":"composition","composition":"badchild"});
                value["compositions"] = json!([{"id":"badchild","width":8,"height":8,"duration_frames":8,
                    "background":[0,0,0,0],"layers":[{"id":"bad","color":[1,1,1,1],"content":bad}]}]);
            } else if kind.starts_with("mask") {
                layer["content"] = json!({"type":"rect","width":8,"height":8});
                layer["mask"] = json!({"content":bad});
                if kind == "mask_geometry" {
                    layer["mask"]["transform"] = json!({"scale_x":1e-200});
                }
            }
            value["layers"] = json!([layer]);
            let mut value: Scene = serde_json::from_value(value).unwrap();
            let graph = graph::RenderGraph::for_frame(&value, 0).unwrap();
            assert_eq!(graph.targets.len(), 1);
            assert!(graph.passes.iter().all(|pass| pass.layer_id.is_none()));
            let mut inputs = RendererInputs::default();
            inputs
                .asset_bytes
                .insert("bad".into(), Arc::from(&b"invalid PNG"[..]));
            for backend in backends() {
                let mut renderer = engine(&value, inputs.clone(), backend);
                let output = renderer.render(&value, 0).unwrap();
                assert!(
                    output.rgba.iter().all(|byte| *byte == 0),
                    "{kind}/{space}/{backend:?}"
                );
                if let Some(cpu) = &renderer.cpu {
                    assert_eq!(cpu.allocated_filter_pixels(), 0);
                }
                #[cfg(feature = "gpu")]
                if let Some(gpu) = &renderer.gpu {
                    assert_eq!(gpu.child_target_allocations(), 0);
                    assert_eq!(gpu.readback_count(), 1);
                }
                value.rig.as_mut().unwrap().bones[0].rest.scale_x = 1.;
                assert!(
                    renderer.render(&value, 0).is_err(),
                    "restored positive {kind}/{space}"
                );
                value.rig.as_mut().unwrap().bones[0].rest.scale_x = 0.;
            }
        }
    }
}

#[test]
fn nonzero_underflowed_bone_chain_is_an_error_instead_of_transparent_pixels() {
    let mut layer = rect("part", 8., 8.);
    layer["rig_attachment"] = json!({"bone":"root"});
    let value = scene(
        vec![layer],
        rig(vec![bone(
            "root",
            None,
            json!({"scale_x":1e-200,"scale_y":1e-200}),
        )]),
    );
    assert!(value.validate().is_ok());
    assert!(value.evaluate_tree(0).is_err());
    for backend in backends() {
        let mut renderer = engine(&value, RendererInputs::default(), backend);
        assert!(renderer.render(&value, 0).is_err());
    }
}

#[test]
fn collapsed_mask_skips_its_bad_image_while_inversion_and_source_decode_remain_correct() {
    for (version, space) in [(7, None), (8, Some("owner")), (8, Some("bone"))] {
        for invert in [false, true] {
            let mut part = rect("part", 8., 8.);
            part["rig_attachment"] = json!({"bone":"root","mask_space":space.unwrap_or("owner")});
            part["mask"] = json!({"content":{"type":"image","asset":"bad","width":8,"height":8},
                "transform":{"scale_x":0},"invert":invert});
            let mut value = serde_json::to_value(scene(
                vec![part],
                rig(vec![bone("root", None, json!({"x":8,"y":8}))]),
            ))
            .unwrap();
            value["schema_version"] = json!(version);
            value["assets"] = json!([{"id":"bad","path":"bad.png","kind":"png"}]);
            if version == 7 {
                value.as_object_mut().unwrap().remove("rig");
                value["layers"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("rig_attachment");
                value["layers"][0]["transform"] = json!({"x":8,"y":8});
            }
            let mut value: Scene = serde_json::from_value(value).unwrap();
            let mut inputs = RendererInputs::default();
            inputs
                .asset_bytes
                .insert("bad".into(), Arc::from(&b"invalid PNG"[..]));
            for backend in backends() {
                let mut renderer = engine(&value, inputs.clone(), backend);
                let output = renderer.render(&value, 0).unwrap();
                assert_eq!(
                    pixel(&output, 10, 10),
                    if invert { [255; 4] } else { [0; 4] },
                    "v{version}/{space:?}/invert={invert}/{backend:?}"
                );
                value.layers[0].mask.as_mut().unwrap().transform.scale_x = 1.;
                assert!(matches!(
                    renderer.render(&value, 0),
                    Err(RenderError::Asset(_))
                ));
                value.layers[0].mask.as_mut().unwrap().transform.scale_x = 0.;
                // Only the collapsed mask is lazy: a malformed positive-area source still errors.
                let original = value.layers[0].content.clone();
                value.layers[0].content = serde_json::from_value(
                    json!({"type":"image","asset":"bad","width":8,"height":8}),
                )
                .unwrap();
                assert!(matches!(
                    renderer.render(&value, 0),
                    Err(RenderError::Asset(_))
                ));
                value.layers[0].content = original;
            }
        }
    }
}

fn font_inputs() -> RendererInputs {
    let mut inputs = RendererInputs::default();
    inputs.font_bytes.insert(
        "body".into(),
        Arc::from(&include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")[..]),
    );
    inputs
}

fn strongest(frame: &Frame, start: u32, end: u32) -> [u8; 4] {
    (0..frame.height)
        .flat_map(|y| (start..end).map(move |x| pixel(frame, x, y)))
        .max_by_key(|pixel| pixel[3])
        .unwrap()
}

#[test]
fn instance_pose_overrides_and_reverse_motion_preserve_the_root_karaoke_clock() {
    let mut skeleton = rig(vec![bone("root", None, json!({"x":8,"y":4}))]);
    skeleton["poses"] = json!([
        {"id":"left","bones":[{"bone":"root","delta":{}}]},
        {"id":"right","bones":[{"bone":"root","delta":{"x":24}}]}]);
    skeleton["playback"]["poses"] = json!([{"frame":0,"value":"left"},{"frame":7,"value":"right"}]);
    let part = json!({"id":"word","content":{"type":"text","text":"H","font":"body","size":30,"max_width":90},
        "color":[0.4,0.2,0.7,1],"rig_attachment":{"bone":"root"},
        "text_motion":{"unit":"shaped_cluster","tracks":[{"property":"y","keyframes":[
            {"frame":0,"value":0},{"frame":7,"value":4}]}]},
        "karaoke":{"clock":{"type":"root_audio_word_cues"},"bindings":[{"cue_index":0,"byte_start":0,"byte_end":1}],
            "mode":"step","before_color":[0,0,1,1],"active_color":[0,1,0,1],"after_color":[1,1,0,1]}});
    let value:Scene=serde_json::from_value(json!({"schema_version":8,"name":"instance/root clocks",
        "width":288,"height":64,"fps":{"numerator":10,"denominator":1},"duration_frames":8,
        "background":[0,0,0,0],"fonts":[{"id":"body","path":"body.ttf","family":"Noto Sans"}],
        "audio":{"sample_rate":48000,"channels":1,"assets":[],"tracks":[],
            "word_cues":[{"text":"H","start_sample":9600,"end_sample":19200}]},
        "layers":[
            {"id":"forward","content":{"type":"composition","composition":"character"},"color":[1,1,1,1]},
            {"id":"override","content":{"type":"composition","composition":"character"},"color":[1,1,1,1],
                "transform":{"x":96},"rig_playback":{"poses":[{"frame":0,"value":"right"}],"expressions":[]}},
            {"id":"reverse","content":{"type":"composition","composition":"character"},"color":[1,1,1,1],
                "transform":{"x":192},"timeline":{"stages":[{"stagger_index":0,"mapping":{
                    "start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":8,"iterations":1,"direction":"reverse"}}]}}
        ],
        "compositions":[{"id":"character","width":96,"height":64,"duration_frames":8,
            "background":[0,0,0,0],"rig":skeleton,"layers":[part]}]})).unwrap();
    let tree = value.evaluate_tree(2).unwrap();
    let xs = tree
        .layers
        .iter()
        .map(|instance| {
            instance.child.as_ref().unwrap().layers[0]
                .rig
                .unwrap()
                .source
                .matrix
                .x
        })
        .collect::<Vec<_>>();
    assert!((xs[0] - (8. + 48. / 7.)).abs() < 1e-10);
    assert!((xs[1] - 32.).abs() < 1e-10);
    assert!((xs[2] - (8. + 120. / 7.)).abs() < 1e-10);
    for backend in backends() {
        let mut renderer = engine(&value, font_inputs(), backend);
        let mut replay = None;
        for frame in [2, 4, 0, 2] {
            let output = renderer.render(&value, frame).unwrap();
            let rgb = match frame {
                2 => [0, 255, 0],
                4 => [255, 255, 0],
                _ => [0, 0, 255],
            };
            for (start, end) in [(0, 96), (96, 192), (192, 288)] {
                assert_eq!(
                    &strongest(&output, start, end)[..3],
                    rgb,
                    "{backend:?} frame{frame}"
                );
            }
            if frame == 2 {
                if let Some(first) = &replay {
                    assert_eq!(&output, first);
                } else {
                    replay = Some(output);
                }
            }
        }
        #[cfg(feature = "gpu")]
        if let Some(gpu) = &renderer.gpu {
            assert_eq!(gpu.readback_count(), 4);
            assert_eq!(gpu.child_target_allocations(), 12);
        }
    }
}

#[test]
fn identity_rig_preserves_legacy_motion_path_reverse_orientation_and_local_tracks() {
    let layer = json!({"id":"moving","content":{"type":"rect","width":5,"height":2},
        "color":[0.2,0.7,1,0.7],"transform":{"x":10,"y":10,"opacity":0.8},
        "animations":[{"property":"x","keyframes":[{"frame":0,"value":0},{"frame":7,"value":3}]}],
        "timeline":{"stages":[{"stagger_index":0,"mapping":{"start_frame":0,"delay_frames":0,
            "stagger_frames":0,"duration_frames":8,"iterations":1,"direction":"reverse"}}]},
        "motion_path":{"path":{"segments":[{"type":"line","start":[2,8],"end":[26,16]}]},
            "start_frame":0,"end_frame":7,"orient_to_path":true}});
    let value = scene(vec![layer], rig(vec![]));
    let mut legacy = value.clone();
    legacy.schema_version = 7;
    legacy.rig = None;
    for backend in backends() {
        let mut original = engine(&legacy, RendererInputs::default(), backend);
        let mut rigged = engine(&value, RendererInputs::default(), backend);
        for frame in [6, 0, 4, 1, 6] {
            // The independently retained legacy evaluator supplies a strict equivalence oracle here.
            assert_eq!(
                original.render(&legacy, frame).unwrap(),
                rigged.render(&value, frame).unwrap()
            );
        }
    }
}

#[cfg(feature = "gpu")]
#[test]
fn sheared_vector_png_and_shaped_text_share_gpu_inverse_paint_and_repeated_mask_state() {
    let mut skeleton = rig(vec![
        bone(
            "root",
            None,
            json!({"x":80,"y":24,"scale_x":1.6,"scale_y":0.9}),
        ),
        bone("child", Some("root"), json!({"rotation_degrees":18})),
    ]);
    skeleton["poses"] = json!([
        {"id":"rest","bones":[]},{"id":"turn","bones":[{"bone":"child","delta":{"rotation_degrees":8}}]}]);
    skeleton["playback"]["poses"] = json!([{"frame":0,"value":"rest"},{"frame":7,"value":"turn"}]);
    let attachment = json!({"bone":"child","mask_space":"bone"});
    let mask = json!({"content":{"type":"rect","width":120,"height":80}});
    let layers = vec![
        json!({"id":"vector","color":[0.1,0.8,0.5,0.8],"rig_attachment":attachment,
            "content":{"type":"vector","shape":{"source":{"type":"inline","path":{"fill_rule":"non_zero","commands":[
                {"type":"move","to":[0,0]},{"type":"line","to":[24,0]},
                {"type":"line","to":[24,20]},{"type":"line","to":[0,20]},{"type":"close"}]}}}}}),
        json!({"id":"image","color":[1,1,1,0.75],"rig_attachment":attachment,
            "content":{"type":"image","asset":"checker","width":20,"height":20},
            "transform":{"x":32,"y":4},"mask":mask}),
        json!({"id":"text","color":[0.3,0.8,1,0.7],"rig_attachment":attachment,
            "content":{"type":"text","text":"Hi","font":"body","size":24,"max_width":80},
            "transform":{"y":32,"opacity":0.8},"mask":mask,
            "text_motion":{"unit":"shaped_cluster","stagger_frames":1,"tracks":[{"property":"rotation_degrees","keyframes":[
                {"frame":0,"value":0},{"frame":7,"value":5}]}]},
            "gradient":{"type":"linear","start":[0,0],"end":[80,0],"stops":[
                {"offset":0,"color":[1,0.5,1,0.7]},{"offset":1,"color":[0.5,1,1,1]}]},
            "effects":[{"type":"glow","sigma":0.8,"color":[0.1,0.8,1,0.5],"intensity":0.4}]}),
    ];
    let mut value = serde_json::to_value(scene(layers, skeleton)).unwrap();
    value["width"] = json!(256);
    value["height"] = json!(192);
    value["fonts"] = json!([{"id":"body","path":"body.ttf","family":"Noto Sans"}]);
    value["assets"] = json!([{"id":"checker","path":"checker.png","kind":"png"}]);
    value["camera"] = json!({"position":[128,96,-1000],"projection":{"type":"orthographic","pixels_per_unit":1.05},
        "near":1,"far":2000,"roll_degrees":-3});
    let value: Scene = serde_json::from_value(value).unwrap();
    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, 2, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_image_data(&[
                255, 0, 0, 255, 0, 0, 255, 128, 0, 255, 0, 255, 255, 255, 255, 255,
            ])
            .unwrap();
        writer.finish().unwrap();
    }
    let mut inputs = font_inputs();
    inputs
        .asset_bytes
        .insert("checker".into(), Arc::from(png_bytes));
    let mut cpu = engine(&value, inputs.clone(), Backend::Cpu);
    let mut gpu = engine(&value, inputs, Backend::Gpu);
    let mut first = None;
    for frame in [0, 3, 0] {
        let reference = cpu.render(&value, frame).unwrap();
        let actual = gpu.render(&value, frame).unwrap();
        assert_parity(&reference, &actual, 5.);
        assert!(
            actual
                .rgba
                .chunks_exact(4)
                .filter(|pixel| pixel[3] > 20)
                .count()
                > 500
        );
        if frame == 0 {
            if let Some(first) = &first {
                assert_eq!(&actual, first);
            } else {
                first = Some(actual);
            }
        }
    }
    assert_eq!(gpu.gpu.as_ref().unwrap().readback_count(), 3);
    assert_eq!(gpu.gpu.as_ref().unwrap().child_target_allocations(), 0);
}

#[test]
fn scene34_anchor_inside_rig_and_mask_keeps_local_pivot() {
    let mut marker = rect("anchored", 8., 4.);
    marker["rig_attachment"] = json!({"bone":"root","mask_space":"bone"});
    marker["transform"] = json!({"x":10,"y":10,"rotation_degrees":90});
    marker["mask"] = json!({"content":{"type":"rect","width":8,"height":4},
        "transform":{"x":10,"y":10,"rotation_degrees":90}});
    let mut value = scene(
        vec![marker],
        rig(vec![bone("root", None, json!({"x":10,"y":20}))]),
    );
    value.schema_version = 34;
    value.layers[0].transform.anchor = Some([4., 2.]);
    value.layers[0].mask.as_mut().unwrap().transform.anchor = Some([4., 2.]);
    for backend in backends() {
        let mut renderer = engine(&value, RendererInputs::default(), backend);
        let tree = value.evaluate_tree(0).unwrap();
        let placement = renderer
            .layer_placement(&tree.layers[0], 0, "anchored")
            .unwrap();
        for affine in [placement.affine, placement.mask.unwrap().1] {
            // Bone T(10,20) follows the part pivot at T(10,10) + (4,2).
            let pivot = affine.point(4., 2.);
            assert!((pivot.0 - 24.).abs() < 1e-10 && (pivot.1 - 32.).abs() < 1e-10);
        }
        let frame = renderer.render(&value, 0).unwrap();
        assert_eq!(pixel(&frame, 23, 30), [255; 4]);
        assert_eq!(pixel(&frame, 20, 30), [0; 4]);
    }
}
