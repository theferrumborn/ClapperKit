use super::*;
use crate::{Backend, RendererInputs};
use serde_json::{Value, json};

fn font_inputs() -> RendererInputs {
    let mut inputs = RendererInputs::default();
    inputs.font_bytes.insert(
        "body".into(),
        Arc::from(&include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")[..]),
    );
    inputs
}

#[test]
fn scene19_owner_scopes_match_cpu_and_metal_after_cache_switches() {
    let mut scene: Scene = serde_json::from_value(json!({
        "schema_version":19,"name":"scoped Metal text","width":192,"height":64,
        "fps":{"numerator":10,"denominator":1},"duration_frames":3,"background":[0,0,0,0],
        "fonts":[{"id":"body","path":"body.ttf","family":"Noto Sans"},
                 {"id":"hebrew","path":"hebrew.ttf","family":"Noto Sans Hebrew"}],
        "font_scope":["body"],
        "layers":[{"id":"child","color":[1,1,1,1],"content":{"type":"composition","composition":"words"}},
                  {"id":"root","color":[1,1,1,1],"transform":{"x":100},
                   "content":{"type":"text","text":"A","font":"body","size":32,"max_width":80}}],
        "compositions":[{"id":"words","width":96,"height":64,"duration_frames":3,
            "background":[0,0,0,0],"font_scope":["body","hebrew"],"layers":[
                {"id":"title","color":[1,1,1,1],"content":{"type":"text","text":"א","font":"body","size":32,"max_width":80},
                 "text_motion":{"unit":"shaped_cluster"}}]}]
    })).unwrap();
    let mut inputs = font_inputs();
    inputs.font_bytes.insert(
        "hebrew".into(),
        Arc::from(&include_bytes!("../../../assets/fonts/NotoSansHebrew-Regular.ttf")[..]),
    );
    let mut cpu = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu).unwrap();
    let mut gpu = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
    assert!(gpu.gpu_adapter_info().unwrap().contains("Metal"));
    let mut previous = None;
    for frame in [0, 1, 0] {
        let reference = cpu.render(&scene, frame).unwrap();
        let actual = gpu.render(&scene, frame).unwrap();
        assert_alpha_weighted_close(&reference, &actual, 3.);
        assert!(actual.rgba.chunks_exact(4).any(|pixel| pixel[3] != 0));
        if let Some(first) = &previous {
            assert_eq!(first, &actual.rgba);
        }
        previous = Some(actual.rgba);
    }
    // Warming Metal's glyph atlas must not make a later narrower scope acquire Hebrew fallback.
    scene.compositions[0].font_scope = Some(vec!["body".into()]);
    assert!(matches!(
        cpu.render(&scene, 0),
        Err(RenderError::MissingGlyph { .. })
    ));
    assert!(matches!(
        gpu.render(&scene, 0),
        Err(RenderError::MissingGlyph { .. })
    ));
}

fn scene(layer: Value) -> Scene {
    serde_json::from_value(json!({
        "schema_version":7,"name":"original shaped text Metal fixture",
        "width":192,"height":64,"fps":{"numerator":10,"denominator":1},
        "duration_frames":8,"background":[0,0,0,0],
        "fonts":[{"id":"body","path":"fonts/body.ttf","family":"Noto Sans"}],
        "layers":[layer]
    }))
    .unwrap()
}

fn text_layer(text: &str) -> Value {
    json!({"id":"text","color":[1,1,1,1],"transform":{"x":8,"y":4},
        "content":{"type":"text","text":text,"font":"body","size":32,"max_width":176},
        "text_motion":{"unit":"shaped_cluster"}})
}

fn karaoke(text: &str) -> Value {
    json!({"clock":{"type":"root_audio_word_cues"},
        "bindings":[{"cue_index":0,"byte_start":0,"byte_end":text.len()}],
        "mode":"step","before_color":[0,0,1,0.5],
        "active_color":[0,1,0,0.5],"after_color":[1,1,0,0.5]})
}

fn add_cue(scene: &mut Scene, text: &str) {
    scene.audio = Some(
        serde_json::from_value(json!({"sample_rate":48000,"channels":1,
            "assets":[],"tracks":[],"word_cues":[{"text":text,"start_sample":9600,"end_sample":19200}]}))
        .unwrap(),
    );
}

fn renderers(scene: &Scene) -> (Renderer, Renderer) {
    scene.validate().unwrap();
    let cpu = Renderer::new_with_inputs(scene, font_inputs(), Backend::Cpu).unwrap();
    let gpu = Renderer::new_with_inputs(scene, font_inputs(), Backend::Gpu).unwrap();
    let adapter = gpu.gpu_adapter_info().unwrap();
    eprintln!("shaped text actual device: {adapter}");
    assert!(adapter.contains("Metal"));
    (cpu, gpu)
}

fn assert_alpha_weighted_close(cpu: &Frame, gpu: &Frame, tolerance: f32) {
    let mut worst = 0f32;
    let mut worst_pixel = (0, [0_u8; 4], [0_u8; 4]);
    for (index, (a, b)) in cpu
        .rgba
        .chunks_exact(4)
        .zip(gpu.rgba.chunks_exact(4))
        .enumerate()
    {
        let previous = worst;
        worst = worst.max(f32::from(a[3].abs_diff(b[3])));
        for channel in 0..3 {
            let a = f32::from(a[channel]) * f32::from(a[3]) / 255.;
            let b = f32::from(b[channel]) * f32::from(b[3]) / 255.;
            worst = worst.max((a - b).abs());
        }
        if worst > previous {
            worst_pixel = (index, a.try_into().unwrap(), b.try_into().unwrap());
        }
    }
    assert!(
        worst <= tolerance,
        "alpha-weighted code maximum {worst}, worst {worst_pixel:?}"
    );
}

fn strongest_in(frame: &Frame, start_x: u32, end_x: u32) -> [u8; 4] {
    (0..frame.height)
        .flat_map(|y| {
            (start_x..end_x).map(move |x| {
                let i = (y * frame.width + x) as usize * 4;
                frame.rgba[i..i + 4].try_into().unwrap()
            })
        })
        .max_by_key(|pixel: &[u8; 4]| pixel[3])
        .unwrap()
}

fn left_bound(frame: &Frame, start_x: u32, end_x: u32) -> u32 {
    (start_x..end_x)
        .find(|x| {
            (0..frame.height).any(|y| frame.rgba[((y * frame.width + x) * 4 + 3) as usize] > 100)
        })
        .unwrap()
}

#[test]
fn cluster_kernel_composites_translucent_colors_in_linear_light_then_layer_opacity_once() {
    let mut gpu = GpuRenderer::new().unwrap();
    assert!(gpu.adapter_info.contains("Metal"));
    gpu.ensure_resources(2, 1).unwrap();
    let visual_scene = scene(text_layer("H"));
    let mut view = visual_scene.visual();
    view.width = 2;
    view.height = 1;
    gpu.vector_scene.fill(
        Fill::NonZero,
        VectorAffine::IDENTITY,
        vello::peniko::Color::from_rgb8(255, 255, 255),
        None,
        &vello::kurbo::Rect::new(0., 0., 2., 1.),
    );
    gpu.render_vector_coverage(view).unwrap();
    let mut params = Parameters::new(2, 1);
    gpu.dispatch("clear", &params).unwrap();
    gpu.dispatch("clear_layer", &params).unwrap();
    params.color(0, [0.5, 0., 0., 0.5]);
    gpu.dispatch("paint_text_cluster", &params).unwrap();
    params.color(0, [0., 0., 0.5, 0.5]);
    gpu.dispatch("paint_text_cluster", &params).unwrap();
    params.f32(104, 0.5);
    gpu.dispatch("composite", &params).unwrap();
    gpu.dispatch("encode", &params).unwrap();
    let frame = gpu.readback().unwrap();
    // Independent over: blue(.5) over red(.5) gives (.25,0,.5,.75), then group opacity .5.
    let encode = |linear: f64| {
        let encoded = if linear <= 0.0031308 {
            linear * 12.92
        } else {
            1.055 * linear.powf(1. / 2.4) - 0.055
        };
        (encoded * 255.).round() as u8
    };
    let expected = [encode(1. / 3.), 0, encode(2. / 3.), 96];
    for pixel in frame.rgba.chunks_exact(4) {
        for (actual, expected) in pixel.iter().zip(expected) {
            assert!(actual.abs_diff(expected) <= 1, "{pixel:?} vs {expected}");
        }
    }
    assert_eq!(gpu.readback_count(), 1);
}

#[test]
fn retained_text_matches_full_paint_across_cues_seeks_and_edits() {
    let mut heading = text_layer("HE");
    heading["karaoke"] = karaoke("HE");
    let mut source = scene(heading);
    source.schema_version = rve_scene::SCHEMA_VERSION;
    source.height = 150;
    add_cue(&mut source, "HE");
    source.layers.insert(
        0,
        serde_json::from_value(json!({
            "id":"dot","content":{"type":"circle","radius":8.75},"color":[1,0.2,0.4,0.75],
            "transform":{"y":24},"animations":[{"property":"x","keyframes":[
                {"frame":0,"value":12},{"frame":7,"value":92}]}]
        }))
        .unwrap(),
    );
    let mut label = text_layer("Kıyı");
    label.as_object_mut().unwrap().remove("text_motion");
    label["id"] = json!("caption");
    label["transform"] = json!({"x":20.5,"y":72.25,"opacity":0.65,"rotation_degrees":5.5});
    source
        .layers
        .push(serde_json::from_value(label.clone()).unwrap());
    let (_, mut fast) = renderers(&source);
    let mut reference = Renderer::new_with_inputs(&source, font_inputs(), Backend::Gpu).unwrap();
    let identity: Effect = serde_json::from_value(json!({"type":"blur","sigma":0.})).unwrap();
    for step in 0..5 {
        // Edit the same ID, including replacement with a different glyph mask.
        match step {
            1 => label["content"]["text"] = json!("Kış"),
            2 => label["transform"]["y"] = json!(8.5),
            3 => {
                label["text_layout"] =
                    json!({"alignment":"center","baseline":"middle","direction":"ltr"});
                label["transform"]["x"] = json!(96);
                label["transform"]["y"] = json!(70);
            }
            4 => label["transform"]["opacity"] = json!(0.26),
            _ => {}
        }
        source.layers[2] = serde_json::from_value(label.clone()).unwrap();
        let mut full = source.clone();
        full.layers[0].effects.push(identity.clone());
        for n in [0, 1, 2, 4, 7, 7, 1, 0] {
            let actual = fast.render(&source, n).unwrap();
            let expected = reference.render(&full, n).unwrap();
            assert_eq!(
                actual
                    .rgba
                    .iter()
                    .zip(expected.rgba)
                    .position(|(a, b)| *a != b),
                None,
                "text edit {step} frame {n}"
            );
        }
    }
    let profile = fast.gpu_profile_counters();
    assert!(profile["reused_output_pixels"] > 192 * 150 * 20);
    assert!(profile["unchanged_frames"] >= 5);
    assert!(profile["direct_text_pixels"] > 0);
    assert!(profile["direct_text_pixels"] < profile["text_row_hits"] * 192 * 150);
    assert_eq!(reference.gpu_profile_counters()["reused_output_pixels"], 0);
}

#[test]
fn identical_shutter_runs_split_on_cue_color_and_cluster_motion() {
    let mut title = text_layer("HE");
    title["karaoke"] = karaoke("HE");
    let mut source = scene(title.clone());
    source.schema_version = rve_scene::SCHEMA_VERSION;
    source.output = Some(
        serde_json::from_value(json!({"temporal":{"type":"motion_blur",
        "samples":8,"shutter":{"numerator":1,"denominator":1},"boundary":"clamp"}}))
        .unwrap(),
    );
    add_cue(&mut source, "HE");
    let mut label = text_layer("Kıyı");
    label["id"] = json!("canvas");
    label.as_object_mut().unwrap().remove("text_motion");
    label["text_layout"] = json!({"alignment":"center","baseline":"middle","direction":"ltr"});
    label["transform"] = json!({"x":125,"y":30});
    source.layers.push(serde_json::from_value(label).unwrap());
    source.layers.insert(
        0,
        serde_json::from_value(json!({
            "id":"sky","content":{"type":"rect","width":192,"height":64},"color":[1,1,1,1],
            "gradient":{"type":"linear_srgb","start":[0,0],"end":[192,64],"stops":[
                {"offset":0,"color":[0.15,0.5,0.9,0.74]},{"offset":1,"color":[0.5,0.2,0.3,1]}]},
            "effects":[{"type":"glow","sigma":1.2,"color":[1,0.2,0.6,0.3],"intensity":0.8}]
        }))
        .unwrap(),
    );
    let (_, mut fast) = renderers(&source);
    let mut reference = Renderer::new_with_inputs(&source, font_inputs(), Backend::Gpu).unwrap();
    // The reference always evaluates all eight draws and uses the same shutter.
    let identity: Effect = serde_json::from_value(json!({"type":"blur","sigma":0.})).unwrap();
    for (moving, frame, expected_reuses) in [
        (false, 1, 7),
        (false, 2, 6),
        (false, 3, 7),
        (false, 4, 6),
        (false, 6, 7),
        (true, 3, 0),
        (true, 2, 0),
        (true, 5, 0),
        (false, 2, 6),
    ] {
        let mut layer = title.clone();
        if moving {
            layer["text_motion"]["tracks"] = json!([{"property":"x","keyframes":[
                {"frame":0,"value":0},{"frame":7,"value":35}]}]);
        }
        source.layers[1] = serde_json::from_value(layer).unwrap();
        let mut full = source.clone();
        full.layers[2].effects.push(identity.clone());
        let before = fast
            .gpu_profile_counters()
            .get("held_sample_reuses")
            .copied()
            .unwrap_or(0);
        let actual = fast.render(&source, frame).unwrap();
        let expected = reference.render(&full, frame).unwrap();
        assert!(
            actual.rgba == expected.rgba,
            "frame {frame}, moving={moving}"
        );
        assert_eq!(
            fast.gpu_profile_counters()["held_sample_reuses"] - before,
            expected_reuses
        );
        assert_eq!(reference.gpu_profile_counters()["held_sample_reuses"], 0);
        assert_eq!(fast.gpu.as_ref().unwrap().last_sample_count(), 8);
    }
}

#[test]
fn saved_title_blends_over_moving_shutter_samples_without_touching_other_rows() {
    let mut title = text_layer("Işık");
    title["color"] = json!([0.72, 0.16, 0.9, 0.71]);
    title["transform"]["opacity"] = json!(0.64);
    let mut source = scene(title);
    source.schema_version = rve_scene::SCHEMA_VERSION;
    source.height = 128;
    source.output = Some(
        serde_json::from_value(json!({"temporal":{"type":"motion_blur",
        "samples":4,"shutter":{"numerator":1,"denominator":1},"boundary":"clamp"}}))
        .unwrap(),
    );
    source.layers.insert(
        0,
        serde_json::from_value(json!({
            "id":"moving","color":[0.33,0.8,0.09,0.6],"content":{"type":"circle","radius":13},
            "transform":{"y":26},"animations":[{"property":"x","keyframes":[
                {"frame":0,"value":5},{"frame":7,"value":91}]}]
        }))
        .unwrap(),
    );
    let mut bottom = text_layer("Kıyı");
    bottom["id"] = json!("bottom");
    bottom["transform"]["y"] = json!(78);
    source.layers.push(serde_json::from_value(bottom).unwrap());
    let (_, mut fast) = renderers(&source);
    let mut reference = Renderer::new_with_inputs(&source, font_inputs(), Backend::Gpu).unwrap();
    let identity: Effect = serde_json::from_value(json!({"type":"blur","sigma":0.})).unwrap();
    // Force a full draw for the reference and interrupt the fast cache once.
    for (step, n) in [0, 1, 3, 7, 2, 2, 5, 0].into_iter().enumerate() {
        if step == 2 {
            source.layers[1].transform.opacity = 0.17;
        }
        if step == 4 {
            source.layers[0].effects.push(identity.clone());
        }
        if step == 5 {
            source.layers[0].effects.clear();
        }
        let mut full = source.clone();
        full.layers[0].effects = vec![identity.clone()];
        let actual = fast.render(&source, n).unwrap();
        let expected = reference.render(&full, n).unwrap();
        assert!(actual.rgba == expected.rgba, "shutter step {step}");
    }
    let profile = fast.gpu_profile_counters();
    assert!(profile["direct_text_pixels"] > 0 && profile["text_row_hits"] > 8);
    assert_eq!(reference.gpu_profile_counters()["direct_text_pixels"], 0);
}

#[test]
fn cached_rows_follow_cues_edits_overlap_and_scratch_reuse() {
    let mut heading = text_layer("HE");
    heading["karaoke"] = karaoke("HE");
    let mut source = scene(heading);
    source.height = 160;
    let mut subtitle = text_layer("GO");
    subtitle["id"] = json!("bottom");
    subtitle["transform"]["y"] = json!(95);
    source
        .layers
        .push(serde_json::from_value(subtitle).unwrap());
    add_cue(&mut source, "HE");
    let (_, mut gpu) = renderers(&source);
    let mut baseline = Renderer::new_with_inputs(&source, font_inputs(), Backend::Gpu).unwrap();
    // Disable strip reuse through an identity effect, leaving all cue clocks intact.
    let identity: Effect = serde_json::from_value(json!({"type":"blur","sigma":0.0})).unwrap();
    let mut hits = 0;
    for (step, (frame, reused)) in [
        (0, 0),
        (1, 2),
        (2, 1),
        (3, 2),
        (0, 1),
        (0, 1),
        (0, 0),
        (0, 0),
        (0, 0),
        (0, 0),
        (0, 2),
    ]
    .into_iter()
    .enumerate()
    {
        match step {
            5 => source.layers[1].transform.x += 13.25,
            6 => source.layers[0].transform.y = 95.,
            8 => {
                source.layers[0].transform.y = 4.;
                source.layers[0].effects.push(identity.clone());
            }
            9 => source.layers[0].effects.clear(),
            _ => {}
        }
        if step == 6 {
            // The first draw will replace the second draw's rows before it can hit.
            source.layers[0].color[3] = 0.7;
        }
        source.background[0] = step as f32 * 0.05;
        let mut cold = source.clone();
        cold.layers[0].effects = vec![identity.clone()];
        let expected = baseline.render(&cold, frame).unwrap();
        let actual = gpu.render(&source, frame).unwrap();
        assert!(actual.rgba == expected.rgba, "step {step}");
        hits += reused;
        assert_eq!(
            gpu.gpu.as_ref().unwrap().profile_counters()["text_row_hits"],
            hits,
            "step {step}"
        );
    }
}

#[test]
fn karaoke_replaces_nonwhite_layer_rgb_and_holds_palette_across_repeated_seeks() {
    let mut layer = text_layer("HH");
    layer["color"] = json!([1, 0, 0, 0.5]);
    layer["transform"]["opacity"] = json!(0.5);
    layer["karaoke"] = karaoke("HH");
    let mut scene = scene(layer);
    add_cue(&mut scene, "HH");
    let (mut cpu, mut gpu) = renderers(&scene);
    for (frame, expected_rgb) in [
        (1, [0, 0, 255]),
        (2, [0, 255, 0]),
        (4, [255, 255, 0]),
        (2, [0, 255, 0]),
    ] {
        let reference = cpu.render(&scene, frame).unwrap();
        let actual = gpu.render(&scene, frame).unwrap();
        let pixel = strongest_in(&actual, 0, actual.width);
        eprintln!(
            "palette frame {frame}: CPU {:?}, Metal {pixel:?}",
            strongest_in(&reference, 0, reference.width)
        );
        assert_eq!(&pixel[..3], expected_rgb);
        assert!(
            pixel[3].abs_diff(32) <= 1,
            "palette .5 × layer color alpha .5 × opacity .5: {pixel:?}"
        );
        assert_alpha_weighted_close(&reference, &actual, 3.);
    }
    assert_eq!(gpu.gpu.as_ref().unwrap().readback_count(), 4);
}

#[test]
fn legacy_text_survives_solid_mask_atlas_reset_and_full_residency_metadata() {
    let mut layer = text_layer("HH");
    layer.as_object_mut().unwrap().remove("text_motion");
    layer["mask"] = json!({"content":{"type":"rect","width":192,"height":64}});
    let mut scene = scene(layer);
    scene.schema_version = 6;
    let (mut cpu, mut gpu) = renderers(&scene);
    let expected = cpu.render(&scene, 0).unwrap();
    let first = gpu.render(&scene, 0).unwrap();
    assert_alpha_weighted_close(&expected, &first, 2.);
    assert!(first.rgba.chunks_exact(4).any(|pixel| pixel[3] == 255));
    // Exercise unknown-image fallback with full bounded metadata without allocating thousands of fonts.
    let backend = gpu.gpu.as_mut().unwrap();
    backend
        .resident_glyph_images
        .extend((0..MAX_TRACKED_GLYPH_IMAGES as u64).map(|index| u64::MAX - index));
    for frame in [4, 0] {
        let actual = gpu.render(&scene, frame).unwrap();
        assert_eq!(actual.rgba, first.rgba);
        // The solid-only mask invalidates tracking after each otherwise successful text pass.
        assert!(gpu.gpu.as_ref().unwrap().resident_glyph_images.is_empty());
    }
    assert_eq!(gpu.gpu.as_ref().unwrap().readback_count(), 3);
}

#[test]
fn clusters_move_without_leaving_stale_coverage_and_nested_reverse_keeps_root_cue_clock() {
    let mut layer = text_layer("HH");
    layer["color"] = json!([1, 0, 0, 1]);
    layer["karaoke"] = karaoke("HH");
    layer["text_motion"]["tracks"] = json!([{"property":"x","keyframes":[
        {"frame":0,"value":0},{"frame":7,"value":14}]}]);
    let mut scene = scene(json!({"id":"forward","color":[1,1,1,1],
        "content":{"type":"composition","composition":"words"}}));
    scene.layers.push(serde_json::from_value(json!({"id":"reverse","color":[1,1,1,1],
        "transform":{"x":96},"content":{"type":"composition","composition":"words"},
        "timeline":{"stages":[{"stagger_index":0,"mapping":{"start_frame":0,
            "delay_frames":0,"stagger_frames":0,"duration_frames":8,"iterations":1,"direction":"reverse"}}]}})).unwrap());
    scene.compositions.push(serde_json::from_value(json!({"id":"words","width":96,
        "height":64,"duration_frames":8,"background":[0,0,0,0],
        "camera":{"position":[48,32,-100],"projection":{"type":"orthographic","pixels_per_unit":1},"near":1,"far":1000},
        "layers":[layer]})).unwrap());
    add_cue(&mut scene, "HH");
    let (mut cpu, mut gpu) = renderers(&scene);
    let mut bounds = Vec::new();
    for frame in [1, 2, 4, 2] {
        let reference = cpu.render(&scene, frame).unwrap();
        let actual = gpu.render(&scene, frame).unwrap();
        assert_alpha_weighted_close(&reference, &actual, 3.);
        let expected_rgb = match frame {
            1 => [0, 0, 255],
            2 => [0, 255, 0],
            _ => [255, 255, 0],
        };
        for (start, end) in [(0, 96), (96, 192)] {
            assert_eq!(&strongest_in(&actual, start, end)[..3], expected_rgb);
        }
        bounds.push((left_bound(&actual, 0, 96), left_bound(&actual, 96, 192)));
    }
    assert_eq!(bounds[1].0, bounds[0].0 + 2);
    assert_eq!(bounds[1].1 + 2, bounds[0].1);
    assert_eq!(bounds[1], bounds[3]);
    assert_eq!(gpu.gpu.as_ref().unwrap().readback_count(), 4);
}

#[test]
fn moved_clusters_share_owner_gradient_then_effects_mask_and_camera_on_actual_metal() {
    let text = "İ e\u{301} H";
    let mut layer = text_layer(text);
    layer["color"] = json!([0.8, 0.1, 0.2, 0.8]);
    layer["transform"]["opacity"] = json!(0.75);
    layer["text_motion"] = json!({"unit":"shaped_cluster","anchor":"ink_center",
        "stagger_frames":1,"tracks":[{"property":"rotation_degrees","keyframes":[
            {"frame":0,"value":0},{"frame":7,"value":7}]}]});
    layer["karaoke"] = karaoke(text);
    layer["gradient"] = json!({"type":"linear","start":[0,0],"end":[120,0],"stops":[
        {"offset":0,"color":[1,0.5,0.5,0.5]},{"offset":1,"color":[0.5,1,1,1]}]});
    layer["mask"] = json!({"content":{"type":"rect","width":70,"height":64},"transform":{"x":24}});
    layer["effects"] = json!([{"type":"glow","sigma":1.5,"color":[0.1,0.8,1,0.5],"intensity":0.7}]);
    layer["depth"] = json!({"z":0});
    let mut scene = scene(layer);
    scene.camera = Some(
        serde_json::from_value(json!({"position":[96,32,-200],
        "projection":{"type":"perspective","focal_length_px":200},"near":1,"far":1000,
        "zoom":1.1,"roll_degrees":3}))
        .unwrap(),
    );
    add_cue(&mut scene, text);
    let (mut cpu, mut gpu) = renderers(&scene);
    for frame in [2, 4] {
        let reference = cpu.render(&scene, frame).unwrap();
        let actual = gpu.render(&scene, frame).unwrap();
        assert_alpha_weighted_close(&reference, &actual, 5.);
        assert!(actual.rgba.chunks_exact(4).any(|pixel| pixel[3] > 20));
        assert_eq!(
            gpu.gpu.as_ref().unwrap().readback_count(),
            if frame == 2 { 1 } else { 2 }
        );
    }
}

#[test]
fn long_vertical_caption_admits_and_matches_cpu_with_cropped_gpu_clusters() {
    let mut layer =
        text_layer("Dorduncu kat kapisi acildiginda koridorun sonunda sadece bir golge vardi.");
    layer["content"]["size"] = json!(54.0);
    layer["content"]["max_width"] = json!(960.0);
    layer["transform"] = json!({"x": 60.0, "y": 1400.0});
    layer["text_motion"] = json!({
        "unit": "shaped_cluster",
        "start_frame": 0,
        "stagger_frames": 1,
        "tracks": [{"property": "opacity", "keyframes": [
            {"frame": 0, "value": 0.0, "easing": {"type": "step"}},
            {"frame": 1, "value": 1.0, "easing": {"type": "linear"}}
        ]}]
    });
    let mut scene = scene(layer);
    scene.width = 1080;
    scene.height = 1920;
    scene.duration_frames = 120;
    let (mut cpu, mut gpu) = renderers(&scene);
    let reference = cpu.render(&scene, 100).unwrap();
    let actual = gpu.render(&scene, 100).unwrap();
    assert!(actual.rgba.chunks_exact(4).any(|pixel| pixel[3] > 200));
    assert_alpha_weighted_close(&reference, &actual, 4.);
}
