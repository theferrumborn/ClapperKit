use crate::{Backend, Frame, Renderer, RendererInputs};
use rve_scene::Scene;
use serde_json::{Value, json};
use std::sync::Arc;

fn legacy_title_fixture(strict: bool, binary: bool) -> (Scene, RendererInputs) {
    let mut value = json!({"schema_version":12,"name":"nine pixel legacy coverage domain","width":320,"height":180,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,"background":if strict {[0,0,0,1]} else {[0,0,0,0]},
            "fonts":[{"id":"sans","family":"Noto Sans","path":"unused.ttf"}],
            "layers":[{"id":"title","content":{"type":"text","text":"SIGNAL CREW / SOLAR FIELD","font":"sans","size":9,"max_width":296},
                "color":[1,1,1,1],"transform":{"x":12,"y":8}}]});
    if strict {
        value["output"] = json!({"pixel_canvas":{"cell_px":[1,1],"palette":{"colors":[[0,0,0,255],[255,255,255,255]]}}});
    }
    if binary {
        value["layers"][0]["effects"] = json!([{"type":"palette_quantize","palette":{"colors":[[255,255,255,255]]},"alpha":{"type":"binary","threshold":0.25}}]);
    }
    let scene = serde_json::from_value(value).unwrap();
    let mut inputs = RendererInputs::default();
    // The repository-pinned original fixture font retains its separate OFL rights file.
    inputs.font_bytes.insert(
        "sans".into(),
        Arc::from(include_bytes!("../../../../assets/fonts/NotoSans-Regular.ttf").as_slice()),
    );
    (scene, inputs)
}

fn copied_gpu_layer_pixel(gpu: &super::GpuRenderer, x: usize, y: usize) -> [f32; 4] {
    gpu.flush_pending_encoder();
    let resources = gpu.resources.as_ref().unwrap();
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test-only-one-linear-layer-pixel"),
        size: 16,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("test-only-layer-domain-readback"),
        });
    encoder.copy_buffer_to_buffer(
        &resources.layer,
        ((y * resources.width as usize + x) * 16) as u64,
        &buffer,
        0,
        16,
    );
    let submission = gpu.queue.submit([encoder.finish()]);
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            sender.send(result).unwrap();
        });
    gpu.device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(std::time::Duration::from_secs(30)),
        })
        .unwrap();
    receiver.recv().unwrap().unwrap();
    let mapped = buffer.slice(..).get_mapped_range().unwrap();
    let result = std::array::from_fn(|channel| {
        f32::from_le_bytes(mapped[channel * 4..channel * 4 + 4].try_into().unwrap())
    });
    drop(mapped);
    buffer.unmap();
    result
}

fn copied_gpu_layer_region(
    gpu: &super::GpuRenderer,
    origin: [usize; 2],
    extent: [usize; 2],
) -> Vec<[f32; 4]> {
    assert!(extent[0] > 0 && extent[0] <= 17 && extent[1] > 0 && extent[1] <= 11);
    gpu.flush_pending_encoder();
    let resources = gpu.resources.as_ref().unwrap();
    assert!(
        origin[0] + extent[0] <= resources.width as usize
            && origin[1] + extent[1] <= resources.height as usize
    );
    let row_bytes = extent[0] * 16;
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test-only-bounded-source-float-region"),
        size: (row_bytes * extent[1]) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("test-only-source-neighborhood-readback"),
        });
    for row in 0..extent[1] {
        let source_offset = ((origin[1] + row) * resources.width as usize + origin[0]) * 16;
        encoder.copy_buffer_to_buffer(
            &resources.layer,
            source_offset as u64,
            &buffer,
            (row * row_bytes) as u64,
            row_bytes as u64,
        );
    }
    let submission = gpu.queue.submit([encoder.finish()]);
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            sender.send(result).unwrap();
        });
    gpu.device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(std::time::Duration::from_secs(30)),
        })
        .unwrap();
    receiver.recv().unwrap().unwrap();
    let mapped = buffer.slice(..).get_mapped_range().unwrap();
    let result = mapped
        .chunks_exact(16)
        .map(|pixel| {
            std::array::from_fn(|channel| {
                f32::from_le_bytes(pixel[channel * 4..channel * 4 + 4].try_into().unwrap())
            })
        })
        .collect();
    drop(mapped);
    buffer.unmap();
    result
}

fn enable_test_layer_copy(renderer: &mut Renderer, scene: &Scene) {
    let gpu = renderer.gpu.as_mut().unwrap();
    gpu.ensure_resources(scene.width, scene.height).unwrap();
    // Only the development test enables a bounded read of the already painted native layer.
    gpu.resources.as_mut().unwrap().layer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test-only-readable-source-layer"),
        size: u64::from(scene.width) * u64::from(scene.height) * 16,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
}

#[test]
fn normal_outline_float_boundary_matches_each_backends_own_measured_source() {
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/sticker-workshop");
    let mut source: Scene =
        rve_scene::parse_scene_bytes(&std::fs::read(directory.join("alternate.json")).unwrap())
            .unwrap();
    let background = source.background;
    source.layers.retain(|layer| layer.id == "cutout-1");
    assert_eq!(source.layers.len(), 1);
    let effects = std::mem::take(&mut source.layers[0].effects);
    let [
        rve_scene::Effect::AlphaOutline {
            radius_px,
            threshold,
            color,
            placement,
        },
    ] = effects.as_slice()
    else {
        panic!("canonical cutout must retain its one original outline")
    };
    assert_eq!(
        (*radius_px, *threshold, *placement),
        (4, 0.5, rve_scene::OutlinePlacement::Both)
    );
    let outline_color = *color;
    source.background = [0.0; 4];
    source.output = None;
    let inputs = RendererInputs::load(&source, &directory).unwrap();
    let mut outlined = source.clone();
    outlined.background = background;
    outlined.layers[0].effects = effects;
    assert_eq!(source.layers[0].transform.opacity, 0.96);
    let opacity = f64::from(source.layers[0].transform.opacity as f32);
    let mut cpu = Renderer::new_with_inputs(&source, inputs.clone(), Backend::Cpu).unwrap();
    let mut gpu = Renderer::new_with_inputs(&source, inputs, Backend::Gpu).unwrap();
    enable_test_layer_copy(&mut gpu, &source);
    let origin = [374usize, 337usize];
    let extent = [17usize, 11usize];
    let points = [[378usize, 342usize], [382, 342], [386, 342]];
    let transfer = |value: f64| {
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let encode = |value: f64| {
        let value = value.clamp(0.0, 1.0);
        let encoded = if value <= 0.0031308 {
            12.92 * value
        } else {
            1.055 * value.powf(1.0 / 2.4) - 0.055
        };
        (encoded * 255.0).round().clamp(0.0, 255.0) as u8
    };
    let at = |region: &[[f32; 4]], point: [usize; 2]| {
        region[(point[1] - origin[1]) * extent[0] + point[0] - origin[0]]
    };
    let classify = |region: &[[f32; 4]]| {
        region
            .iter()
            .map(|pixel| pixel[3] >= 0.5)
            .collect::<Vec<_>>()
    };
    let oracle = |region: &[[f32; 4]], classes: &[bool], point: [usize; 2]| {
        let index = (point[1] - origin[1]) * extent[0] + point[0] - origin[0];
        let foreground = classes[index];
        let mut dilation = false;
        let mut erosion = true;
        // Literal r4 disk row half-widths independently specify all49 integer neighbors.
        for (row, half) in [0isize, 2, 3, 3, 4, 3, 3, 2, 0].into_iter().enumerate() {
            let y = point[1] as isize + row as isize - 4;
            for dx in -half..=half {
                let x = point[0] as isize + dx;
                let selected = (y - origin[1] as isize) as usize * extent[0]
                    + (x - origin[0] as isize) as usize;
                dilation |= classes[selected];
                erosion &= classes[selected];
            }
        }
        let outside = dilation && !foreground;
        let inside = foreground && !erosion;
        let source = region[index].map(f64::from);
        let color_alpha = f64::from(outline_color[3]);
        let color: [f64; 3] =
            std::array::from_fn(|channel| transfer(f64::from(outline_color[channel])));
        let mut result = source;
        if inside {
            for channel in 0..3 {
                result[channel] = source[channel] * (1.0 - color_alpha)
                    + color[channel] * source[3] * color_alpha;
            }
        }
        if outside {
            for channel in 0..3 {
                result[channel] += color[channel] * color_alpha * (1.0 - source[3]);
            }
            result[3] += color_alpha * (1.0 - source[3]);
        }
        let group_alpha = result[3] * opacity;
        let background_alpha = f64::from(background[3]);
        let composite_alpha = group_alpha + background_alpha * (1.0 - group_alpha);
        let mut rgba = [0u8; 4];
        for channel in 0..3 {
            let background_linear = transfer(f64::from(background[channel])) * background_alpha;
            let composite = result[channel] * opacity + background_linear * (1.0 - group_alpha);
            rgba[channel] = encode(if composite_alpha > 0.0 {
                composite / composite_alpha
            } else {
                0.0
            });
        }
        rgba[3] = (composite_alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        (foreground, dilation, erosion, inside, outside, result, rgba)
    };
    for frame in [0u64, 299] {
        let cpu_no_fx = cpu.render(&source, frame).unwrap();
        let cpu_region: Vec<[f32; 4]> = (0..extent[1])
            .flat_map(|y| (0..extent[0]).map(move |x| [x, y]))
            .map(|point| {
                cpu.cpu
                    .as_ref()
                    .unwrap()
                    .source_linear_pixel(origin[0] + point[0], origin[1] + point[1])
            })
            .collect();
        let gpu_no_fx = gpu.render(&source, frame).unwrap();
        let gpu_region = copied_gpu_layer_region(gpu.gpu.as_ref().unwrap(), origin, extent);
        for (backend, region, no_fx) in [
            ("cpu", &cpu_region, &cpu_no_fx),
            ("metal", &gpu_region, &gpu_no_fx),
        ] {
            let center = at(region, [382, 342]);
            eprintln!(
                "normal outline preFX {backend} frame{frame} center={center:?} bits={:?} alpha_minus_half={:.12} post-opacityRGBA8={:?}",
                center.map(f32::to_bits),
                f64::from(center[3]) - 0.5,
                pixel(no_fx, 382, 342)
            );
            assert!(
                (f64::from(center[3]) - 0.5).abs() < 0.00001,
                "fixture center is not near the expected alpha threshold"
            );
            eprintln!(
                "normal outline source region {}",
                json!({"backend":backend,"frame":frame,"origin":origin,"extent":extent,"premultiplied_linear_rgba_f32":region,"rgba_f32_bits":region.iter().map(|pixel|pixel.map(f32::to_bits)).collect::<Vec<_>>()})
            );
        }
        let cpu_classes = classify(&cpu_region);
        let gpu_classes = classify(&gpu_region);
        let different: Vec<[usize; 2]> = cpu_classes
            .iter()
            .zip(&gpu_classes)
            .enumerate()
            .filter_map(|(index, (a, b))| {
                (a != b).then_some([origin[0] + index % extent[0], origin[1] + index / extent[0]])
            })
            .collect();
        eprintln!(
            "normal outline frame{frame} measured classification differences={different:?}; threshold straddle observed={}",
            cpu_classes[(342 - origin[1]) * extent[0] + 382 - origin[0]]
                != gpu_classes[(342 - origin[1]) * extent[0] + 382 - origin[0]]
        );
        let cpu_outlined = cpu.render(&outlined, frame).unwrap();
        let gpu_outlined = gpu.render(&outlined, frame).unwrap();
        for (backend, region, classes, rendered) in [
            ("cpu", &cpu_region, &cpu_classes, &cpu_outlined),
            ("metal", &gpu_region, &gpu_classes, &gpu_outlined),
        ] {
            for point in points {
                let (b, d, e, inside, outside, effect, expected) = oracle(region, classes, point);
                let source = at(region, point);
                let actual = pixel(rendered, point[0], point[1]);
                eprintln!(
                    "normal outline own-input oracle backend={backend} frame={frame} point={point:?} source={source:?} bits={:?} B={b} D={d} E={e} inside={inside} outside={outside} pre-opacity-effect={effect:?} expectedRGBA8={expected:?} actualRGBA8={actual:?}",
                    source.map(f32::to_bits)
                );
                for channel in 0..4 {
                    assert!(
                        actual[channel].abs_diff(expected[channel]) <= 1,
                        "{backend} frame{frame} {point:?} channel{channel} differs from independently measured-input disk/compositing oracle: actual{actual:?}, expected{expected:?}"
                    );
                }
            }
        }
        if different == vec![[382, 342]] {
            let mut counterfactual = cpu_classes.clone();
            counterfactual[(342 - origin[1]) * extent[0] + 382 - origin[0]] =
                gpu_classes[(342 - origin[1]) * extent[0] + 382 - origin[0]];
            for point in points {
                // Keep CPU source floats fixed and change only the measured central binary class.
                let expected = oracle(&cpu_region, &counterfactual, point).6;
                let actual = pixel(&gpu_outlined, point[0], point[1]);
                let cpu_actual = pixel(&cpu_outlined, point[0], point[1]);
                let source_delta = at(&cpu_region, point)
                    .into_iter()
                    .zip(at(&gpu_region, point))
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0f32, f32::max);
                eprintln!(
                    "normal outline sole-class-flip counterfactual frame{frame} point{point:?}: CPUactual={cpu_actual:?}, CPUfloats+MetalcentralB={expected:?}, Metalactual={actual:?}, source_max_float_delta={source_delta:.12}"
                );
                if source_delta <= 0.00001 {
                    for channel in 0..4 {
                        assert!(
                            actual[channel].abs_diff(expected[channel]) <= 1,
                            "central-class-only counterfactual failed at{point:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn strict_legacy_text_a8_domain_resolves_binary_quarter_threshold() {
    let (scene, inputs) = legacy_title_fixture(true, true);
    for backend in [Backend::Gpu, Backend::Cpu] {
        let mut renderer = Renderer::new_with_inputs(&scene, inputs.clone(), backend).unwrap();
        let frame = renderer.render(&scene, 0).unwrap();
        let actual = pixel(&frame, 31, 10);
        eprintln!(
            "strict binary legacy text: backend={backend:?}, pixel[31,10]={actual:?}; independent A8=64 exceeds0.25*255=63.75"
        );
        // The observed neutral A8 coverage64 is above the unchanged authored quarter threshold.
        assert_eq!(
            actual,
            [255, 255, 255, 255],
            "strict {backend:?} legacy glyph A8 threshold"
        );
    }
}

#[test]
fn legacy_text_no_effect_measures_cpu_float_and_gpu_unorm_coverage_domains() {
    let (scene, inputs) = legacy_title_fixture(false, false);
    let mut cpu = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu).unwrap();
    let cpu_frame = cpu.render(&scene, 0).unwrap();
    let cpu_linear = cpu.cpu.as_ref().unwrap().linear_pixel(31, 10);
    let mut gpu = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
    {
        let gpu = gpu.gpu.as_mut().unwrap();
        gpu.ensure_resources(320, 180).unwrap();
        // Only this test buffer adds COPY_SRC; production retains its existing native storage path.
        gpu.resources.as_mut().unwrap().layer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test-only-readable-linear-layer"),
            size: 320 * 180 * 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
    }
    let gpu_frame = gpu.render(&scene, 0).unwrap();
    let gpu_linear = copied_gpu_layer_pixel(gpu.gpu.as_ref().unwrap(), 31, 10);
    eprintln!(
        "neutral legacy glyph[31,10]: CPU A8={}, alpha={:.10}, bits=0x{:08x}; Metal A8={}, layer alpha={:.10}, bits=0x{:08x}",
        pixel(&cpu_frame, 31, 10)[3],
        cpu_linear[3],
        cpu_linear[3].to_bits(),
        pixel(&gpu_frame, 31, 10)[3],
        gpu_linear[3],
        gpu_linear[3].to_bits()
    );
    assert_eq!(pixel(&cpu_frame, 31, 10), [255, 255, 255, 64]);
    assert_eq!(pixel(&gpu_frame, 31, 10), [255, 255, 255, 64]);
    assert!(cpu_linear[3] < 0.25);
    assert_eq!(gpu_linear[3].to_bits(), (64.0f32 / 255.0).to_bits());
    for version in [1, 11] {
        let mut legacy = scene.clone();
        legacy.schema_version = version;
        assert_eq!(
            cpu.render(&legacy, 0).unwrap(),
            cpu_frame,
            "unchanged normal Scene{version} bytes"
        );
        assert_eq!(
            cpu.cpu.as_ref().unwrap().linear_pixel(31, 10)[3].to_bits(),
            cpu_linear[3].to_bits(),
            "unchanged normal Scene{version} float coverage"
        );
        assert_eq!(
            gpu.render(&legacy, 0).unwrap(),
            gpu_frame,
            "unchanged normal Scene{version} Metal bytes"
        );
    }
}

#[test]
fn strict_legacy_text_mask_uses_a8_before_owner_final_alpha_threshold() {
    let (scene, inputs) = legacy_title_fixture(true, false);
    let mut value = serde_json::to_value(scene).unwrap();
    value["background"] = json!([0, 0, 0, 0]);
    value["output"]["pixel_canvas"]["alpha_threshold"] = json!(0.25);
    value["layers"] = json!([{"id":"masked","content":{"type":"rect","width":320,"height":180,"radius":0},"color":[1,1,1,1],
            "mask":{"content":{"type":"text","text":"SIGNAL CREW / SOLAR FIELD","font":"sans","size":9,"max_width":296},"transform":{"x":12,"y":8}}}]);
    let scene: Scene = serde_json::from_value(value).unwrap();
    for backend in [Backend::Cpu, Backend::Gpu] {
        let mut renderer = Renderer::new_with_inputs(&scene, inputs.clone(), backend).unwrap();
        let frame = renderer.render(&scene, 0).unwrap();
        assert_eq!(
            pixel(&frame, 31, 10),
            [255, 255, 255, 255],
            "{backend:?} text mask neutralA8=64 before owner threshold"
        );
        assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 0]);
    }
}

fn indexed_png(width: u32, height: u32, colors: &[[u8; 4]], indices: &[u8]) -> Vec<u8> {
    // Original native-index fixture data is encoded without any external image tool.
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_palette(
            colors
                .iter()
                .flat_map(|color| color[..3].iter().copied())
                .collect::<Vec<_>>(),
        );
        encoder.set_trns(colors.iter().map(|color| color[3]).collect::<Vec<_>>());
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(indices).unwrap();
    }
    bytes
}

fn source(width: u32, height: u32) -> Value {
    json!({"schema_version":12,"name":"native pixel proof","width":width,"height":height,
            "fps":{"numerator":60,"denominator":1},"duration_frames":12,"background":[0,0,0,0],
            "fonts":[],"assets":[{"id":"sprite","path":"unused.png","kind":"png"}],"layers":[]})
}

fn inputs(bytes: Vec<u8>) -> RendererInputs {
    let mut inputs = RendererInputs::default();
    inputs.asset_bytes.insert("sprite".into(), Arc::from(bytes));
    inputs
}

fn pixel(frame: &Frame, x: usize, y: usize) -> [u8; 4] {
    frame.rgba[(y * frame.width as usize + x) * 4..][..4]
        .try_into()
        .unwrap()
}

#[test]
fn indexed_native_child_quarter_turn_and_exact_integer_output_reuse() {
    let colors = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [0, 0, 0, 255],
    ];
    let bytes = indexed_png(2, 2, &colors, &[0, 1, 2, 3]);
    let canvas = json!({"cell_px":[1,1],"palette":{"colors":colors}});
    let mut value = source(6, 6);
    value["output"] = json!({"pixel_canvas":canvas});
    value["compositions"] = json!([{"id":"native","width":2,"height":2,"duration_frames":12,
            "background":[0,0,0,0],"pixel_canvas":canvas,"layers":[{"id":"pixel","color":[1,1,1,1],
                "content":{"type":"indexed_image","asset":"sprite","width":2,"height":2}}]}]);
    value["layers"] = json!([{"id":"enlarge","color":[1,1,1,1],"sampling":{"source":"nearest"},"transform":{"x":6,"rotation_degrees":90,"scale_x":3,"scale_y":3},
            "content":{"type":"composition","composition":"native"}}]);
    let scene: Scene = serde_json::from_value(value.clone()).unwrap();
    let shared = inputs(bytes);
    let mut cpu = Renderer::new_with_inputs(&scene, shared.clone(), Backend::Cpu).unwrap();
    let mut renderer = Renderer::new_with_inputs(&scene, shared, Backend::Gpu).unwrap();
    let frame = renderer.render(&scene, 0).unwrap();
    let cpu_frame = cpu.render(&scene, 0).unwrap();
    // A positive quarter turn maps top-left source red to the upper-right block.
    let expected = [[2usize, 0], [3, 1]];
    for y in 0..6 {
        for x in 0..6 {
            assert_eq!(
                pixel(&frame, x, y),
                colors[expected[y / 3][x / 3]],
                "{x},{y}"
            );
            assert_eq!(pixel(&cpu_frame, x, y), colors[expected[y / 3][x / 3]]);
        }
    }
    assert_eq!(renderer.last_render_diagnostics().unwrap().gpu_readbacks, 1);
    let initial_generation = renderer.gpu.as_ref().unwrap().resource_generation();
    value.as_object_mut().unwrap().remove("output");
    let ordinary: Scene = serde_json::from_value(value).unwrap();
    let normal = renderer.render(&ordinary, 0).unwrap();
    assert_eq!(normal, frame);
    assert_eq!(cpu.render(&ordinary, 0).unwrap(), frame);
    assert_eq!(
        renderer.gpu.as_ref().unwrap().resource_generation(),
        initial_generation + 1
    );
    assert_eq!(renderer.render(&scene, 0).unwrap(), frame);
    assert_eq!(cpu.render(&scene, 0).unwrap(), frame);
    assert_eq!(
        renderer.gpu.as_ref().unwrap().resource_generation(),
        initial_generation + 2
    );
    assert_eq!(renderer.last_render_diagnostics().unwrap().gpu_readbacks, 1);
    let mut reflected = scene.clone();
    reflected.layers[0].transform.rotation_degrees = 0.0;
    reflected.layers[0].transform.scale_x = -3.0;
    for backend in [&mut cpu, &mut renderer] {
        let frame = backend.render(&reflected, 0).unwrap();
        let expected = [[1usize, 0], [3, 2]];
        for y in 0..6 {
            for x in 0..6 {
                assert_eq!(
                    pixel(&frame, x, y),
                    colors[expected[y / 3][x / 3]],
                    "reflection {x},{y}"
                );
            }
        }
    }
    let mut camera_scene = scene.clone();
    camera_scene.layers[0].transform.rotation_degrees = 0.0;
    camera_scene.layers[0].transform.x = -3.0;
    camera_scene.layers[0].transform.y = -3.0;
    // Billboard cameras look toward increasing depth, so the camera precedes z=0.
    camera_scene.camera = Some(serde_json::from_value(json!({"position":[0,0,-10],"projection":{"type":"orthographic","pixels_per_unit":1},"near":1,"far":100,"roll_degrees":90})).unwrap());
    for backend in [&mut cpu, &mut renderer] {
        let frame = backend.render(&camera_scene, 0).unwrap();
        let expected = [[1usize, 3], [0, 2]];
        for y in 0..6 {
            for x in 0..6 {
                assert_eq!(
                    pixel(&frame, x, y),
                    colors[expected[y / 3][x / 3]],
                    "camera quarter turn {x},{y}"
                );
            }
        }
    }
}

#[test]
fn pixel_grid_uses_declared_integer_source_coordinates_and_partial_cells() {
    let colors: Vec<[u8; 4]> = (0..35u8)
        .map(|index| [index * 7, 255 - index * 7, index * 3, 255])
        .collect();
    let bytes = indexed_png(7, 5, &colors, &(0..35u8).collect::<Vec<_>>());
    let mut value = source(7, 5);
    value["layers"] = json!([{"id":"grid","color":[1,1,1,1],"content":{"type":"indexed_image","asset":"sprite","width":7,"height":5},
            "effects":[{"type":"pixel_grid","cell_px":[3,2],"origin_px":[-2,-2],"edge":"transparent"}]}]);
    let scene: Scene = serde_json::from_value(value.clone()).unwrap();
    let shared = inputs(bytes);
    let mut cpu = Renderer::new_with_inputs(&scene, shared.clone(), Backend::Cpu).unwrap();
    let mut renderer = Renderer::new_with_inputs(&scene, shared, Backend::Gpu).unwrap();
    let transparent = renderer.render(&scene, 0).unwrap();
    let cpu_transparent = cpu.render(&scene, 0).unwrap();
    // These independent tables include a left cell centered outside and a partial bottom cell.
    let source_x = [-1i32, 2, 2, 2, 5, 5, 5];
    let source_y = [1i32, 1, 3, 3, 5];
    for y in 0..5 {
        for x in 0..7 {
            let expected = if source_x[x] < 0 || source_y[y] >= 5 {
                [0; 4]
            } else {
                colors[(source_y[y] * 7 + source_x[x]) as usize]
            };
            assert_eq!(pixel(&transparent, x, y), expected, "transparent {x},{y}");
            assert_eq!(
                pixel(&cpu_transparent, x, y),
                expected,
                "CPU transparent {x},{y}"
            );
        }
    }
    value["layers"][0]["effects"][0]["edge"] = json!("clamp");
    let clamped: Scene = serde_json::from_value(value).unwrap();
    let frame = renderer.render(&clamped, 0).unwrap();
    let cpu_frame = cpu.render(&clamped, 0).unwrap();
    for y in 0..5 {
        for x in 0..7 {
            assert_eq!(
                pixel(&frame, x, y),
                colors[(source_y[y].clamp(0, 4) * 7 + source_x[x].clamp(0, 6)) as usize]
            );
            assert_eq!(
                pixel(&cpu_frame, x, y),
                colors[(source_y[y].clamp(0, 4) * 7 + source_x[x].clamp(0, 6)) as usize]
            );
        }
    }
}

#[test]
fn palette_classification_precedes_exact_cycle_and_preserves_alpha() {
    let bytes = indexed_png(2, 1, &[[255, 0, 0, 128], [200, 100, 50, 0]], &[0, 1]);
    let mut value = source(2, 1);
    value["layers"] = json!([{"id":"cycle","color":[1,1,1,1],"content":{"type":"indexed_image","asset":"sprite","width":2,"height":1},
            "effects":[{"type":"palette_quantize","palette":{"colors":[[0,0,255,255],[255,0,0,255]],
                "cycle":{"start":0,"length":2,"rate_hz":{"numerator":12,"denominator":1}}}}]}]);
    let scene: Scene = serde_json::from_value(value).unwrap();
    let shared = inputs(bytes);
    let mut cpu = Renderer::new_with_inputs(&scene, shared.clone(), Backend::Cpu).unwrap();
    let mut renderer = Renderer::new_with_inputs(&scene, shared, Backend::Gpu).unwrap();
    for (frame, expected) in [
        (5, [0, 0, 255, 128]),
        (0, [255, 0, 0, 128]),
        (4, [255, 0, 0, 128]),
        (10, [255, 0, 0, 128]),
        (5, [0, 0, 255, 128]),
    ] {
        let rendered = renderer.render(&scene, frame).unwrap();
        let cpu_frame = cpu.render(&scene, frame).unwrap();
        assert_eq!(pixel(&rendered, 0, 0), expected);
        assert_eq!(pixel(&rendered, 1, 0), [0; 4]);
        assert_eq!(pixel(&cpu_frame, 0, 0), expected);
        assert_eq!(pixel(&cpu_frame, 1, 0), [0; 4]);
        assert_eq!(renderer.last_render_diagnostics().unwrap().gpu_readbacks, 1);
    }
}

#[test]
fn alpha_outline_is_the_thirteen_site_disk_with_alpha_preserving_inside_tint() {
    let mut indices = [0u8; 25];
    indices[12] = 1;
    let bytes = indexed_png(5, 5, &[[123, 45, 67, 0], [255, 255, 255, 191]], &indices);
    let mut value = source(5, 5);
    value["layers"] = json!([{"id":"cutout","color":[1,1,1,1],"content":{"type":"indexed_image","asset":"sprite","width":5,"height":5},
            "effects":[{"type":"alpha_outline","radius_px":2,"threshold":0.5,"color":[1,0,0,0.5],"placement":"outside"}]}]);
    let scene: Scene = serde_json::from_value(value.clone()).unwrap();
    let shared = inputs(bytes);
    let mut cpu = Renderer::new_with_inputs(&scene, shared.clone(), Backend::Cpu).unwrap();
    let mut renderer = Renderer::new_with_inputs(&scene, shared, Backend::Gpu).unwrap();
    let outside = renderer.render(&scene, 0).unwrap();
    let cpu_outside = cpu.render(&scene, 0).unwrap();
    // Hand-listed r2 disk rows: one, three, five, three, one.
    let ring = [
        (2, 0),
        (1, 1),
        (2, 1),
        (3, 1),
        (0, 2),
        (1, 2),
        (3, 2),
        (4, 2),
        (1, 3),
        (2, 3),
        (3, 3),
        (2, 4),
    ];
    for y in 0..5 {
        for x in 0..5 {
            let expected = if (x, y) == (2, 2) {
                [255, 255, 255, 191]
            } else if ring.contains(&(x, y)) {
                [255, 0, 0, 128]
            } else {
                [0; 4]
            };
            assert_eq!(pixel(&outside, x, y), expected, "outside {x},{y}");
            assert_eq!(pixel(&cpu_outside, x, y), expected, "CPU outside {x},{y}");
        }
    }
    value["layers"][0]["effects"][0]["placement"] = json!("inside");
    let inside: Scene = serde_json::from_value(value).unwrap();
    let frame = renderer.render(&inside, 0).unwrap();
    let cpu_frame = cpu.render(&inside, 0).unwrap();
    assert_eq!(pixel(&frame, 2, 2), [255, 188, 188, 191]);
    assert_eq!(pixel(&frame, 2, 1), [0; 4]);
    assert_eq!(pixel(&cpu_frame, 2, 2), [255, 188, 188, 191]);
    assert_eq!(pixel(&cpu_frame, 2, 1), [0; 4]);
}

#[test]
fn strict_root_writes_all_declared_byte_codes_without_a_transfer_roundtrip() {
    let colors: Vec<[u8; 4]> = (0..=255u8)
        .map(|value| [value, value.wrapping_mul(73), 255 - value, 255])
        .collect();
    let indices: Vec<u8> = (0..=255u8).collect();
    let mut value = source(16, 16);
    value["output"] = json!({"pixel_canvas":{"cell_px":[1,1],"palette":{"colors":colors}}});
    value["layers"] = json!([{"id":"codes","color":[1,1,1,1],"content":{"type":"indexed_image","asset":"sprite","width":16,"height":16}}]);
    let scene: Scene = serde_json::from_value(value).unwrap();
    let shared = inputs(indexed_png(16, 16, &colors, &indices));
    for backend in [Backend::Cpu, Backend::Gpu] {
        let mut renderer = Renderer::new_with_inputs(&scene, shared.clone(), backend).unwrap();
        let frame = renderer.render(&scene, 0).unwrap();
        for (index, color) in colors.iter().enumerate() {
            assert_eq!(
                pixel(&frame, index % 16, index / 16),
                *color,
                "{backend:?} code {index}"
            );
        }
    }
}

#[test]
fn legacy_image_nearest_and_independent_mask_filter_keep_their_own_samples() {
    let mut value = source(6, 3);
    value["assets"] = json!([{"id":"sprite","path":"unused.png","kind":"png"},{"id":"mask","path":"mask.png","kind":"png"}]);
    value["layers"] = json!([{"id":"sample","color":[1,1,1,1],"sampling":{"source":"nearest"},
            "content":{"type":"image","asset":"sprite","width":2,"height":1},"transform":{"scale_x":3,"scale_y":3},
            "mask":{"content":{"type":"image","asset":"mask","width":2,"height":1},"transform":{"scale_x":3,"scale_y":3}}}]);
    let mut shared = inputs(indexed_png(
        2,
        1,
        &[[255, 0, 0, 255], [0, 0, 255, 255]],
        &[0, 1],
    ));
    shared.asset_bytes.insert(
        "mask".into(),
        Arc::from(indexed_png(
            2,
            1,
            &[[255, 255, 255, 255], [111, 222, 123, 0]],
            &[0, 1],
        )),
    );
    let scene: Scene = serde_json::from_value(value.clone()).unwrap();
    let mut cpu = Renderer::new_with_inputs(&scene, shared.clone(), Backend::Cpu).unwrap();
    let mut gpu = Renderer::new_with_inputs(&scene, shared, Backend::Gpu).unwrap();
    for backend in [&mut cpu, &mut gpu] {
        let frame = backend.render(&scene, 0).unwrap();
        for y in 0..3 {
            for (x, expected) in [
                [255, 0, 0, 255],
                [255, 0, 0, 255],
                [255, 0, 0, 170],
                [0, 0, 255, 85],
                [0; 4],
                [0; 4],
            ]
            .iter()
            .enumerate()
            {
                assert_eq!(
                    pixel(&frame, x, y),
                    *expected,
                    "source nearest/mask bilinear {x},{y}"
                );
            }
        }
    }
    value["layers"][0]["sampling"]["mask"] = json!("nearest");
    let nearest_mask: Scene = serde_json::from_value(value.clone()).unwrap();
    for backend in [&mut cpu, &mut gpu] {
        let frame = backend.render(&nearest_mask, 0).unwrap();
        assert_eq!(pixel(&frame, 2, 1), [255, 0, 0, 255]);
        assert_eq!(pixel(&frame, 3, 1), [0; 4]);
    }
    value["layers"][0]["sampling"]["source"] = json!("bilinear");
    let bilinear_source: Scene = serde_json::from_value(value).unwrap();
    for backend in [&mut cpu, &mut gpu] {
        let frame = backend.render(&bilinear_source, 0).unwrap();
        assert_eq!(pixel(&frame, 2, 1), [213, 0, 156, 255]);
        assert_eq!(pixel(&frame, 3, 1), [0; 4]);
    }
}

#[test]
fn metal_q15_bits_and_unsigned_distance_choose_independent_declared_codes() {
    use super::{GpuRenderer, Parameters};
    use crate::pixel::{PaletteEntry, PreparedPalette};
    let mut gpu = GpuRenderer::new().unwrap();
    gpu.ensure_resources_mode(1, 1, true).unwrap();
    let red = |base_rgb15| PaletteEntry {
        linear: [1.0, 0.0, 0.0, 1.0],
        base_rgb15,
        rgba: u32::from_le_bytes([255, 0, 0, 255]),
    };
    let blue = |base_rgb15| PaletteEntry {
        linear: [0.0, 0.0, 1.0, 1.0],
        base_rgb15,
        rgba: u32::from_le_bytes([0, 0, 255, 255]),
    };
    // Exact expected Q15 values are independent constants at represented f32 boundaries.
    for (bits, expected) in [
        (0x3effffffu32, 16383u32),
        (0x3f000000, 16384),
        (0x3f000001, 16384),
        (0x3f800000, 32767),
        (0x3f800001, 32767),
        (0x80000001, 0),
        (0x00000001, 0),
        (0x377fffff, 0),
        (0x37800000, 0),
        (0x37ffffff, 1),
    ] {
        for neighbor in [
            expected.checked_sub(1),
            expected.checked_add(1).filter(|value| *value <= 32767),
        ]
        .into_iter()
        .flatten()
        {
            let table = PreparedPalette {
                entries: vec![red([expected, 0, 0]), blue([neighbor, 0, 0])],
            };
            gpu.upload_palette(&table).unwrap();
            let mut params = Parameters::new(1, 1);
            params.color(0, [f32::from_bits(bits), 0.0, 0.0, 1.0]);
            gpu.dispatch("clear", &params).unwrap();
            params.grid([1, 1], [0, 0], rve_scene::SampleEdge::Clamp);
            params.palette(&table, Some(0.5));
            gpu.dispatch_resolve(&params, true).unwrap();
            assert_eq!(
                gpu.readback().unwrap().rgba,
                [255, 0, 0, 255],
                "bits={bits:08x}, q={expected}, neighbor={neighbor}"
            );
        }
    }
    let table = PreparedPalette {
        entries: vec![red([32767; 3]), blue([30000; 3])],
    };
    gpu.upload_palette(&table).unwrap();
    let mut params = Parameters::new(1, 1);
    params.color(0, [0.0, 0.0, 0.0, 1.0]);
    gpu.dispatch("clear", &params).unwrap();
    params.grid([1, 1], [0, 0], rve_scene::SampleEdge::Clamp);
    params.palette(&table, Some(0.5));
    gpu.dispatch_resolve(&params, true).unwrap();
    assert_eq!(gpu.readback().unwrap().rgba, [0, 0, 255, 255]);
    let table = PreparedPalette {
        entries: vec![red([0, 0, 0]), blue([2, 0, 0])],
    };
    gpu.upload_palette(&table).unwrap();
    params.color(0, [1.0 / 32767.0, 0.0, 0.0, 1.0]);
    gpu.dispatch("clear", &params).unwrap();
    params.palette(&table, Some(0.5));
    gpu.dispatch_resolve(&params, true).unwrap();
    // Query Q15=1 is equidistant from0 and2; the first declared entry wins.
    assert_eq!(gpu.readback().unwrap().rgba, [255, 0, 0, 255]);
}

#[test]
fn queued_small_uploads_drain_at_the_bound_and_alternating_native_slots_restage() {
    use super::{
        AssetFootprint, GpuRenderer, MAX_PENDING_SMALL_UPLOAD_BYTES, PARAMETER_BYTES, Parameters,
    };
    use crate::pixel::PreparedPalette;
    let mut gpu = GpuRenderer::new().unwrap();
    gpu.ensure_resources_mode(1, 1, true).unwrap();
    let params = Parameters::new(1, 1);
    // Simulate the accounted boundary without allocating a16MiB submission backlog in the test.
    gpu.pending_small_upload_bytes
        .set(MAX_PENDING_SMALL_UPLOAD_BYTES - PARAMETER_BYTES as u64);
    gpu.dispatch("clear", &params).unwrap();
    assert_eq!(
        gpu.pending_small_upload_bytes.get(),
        MAX_PENDING_SMALL_UPLOAD_BYTES
    );
    gpu.dispatch("clear", &params).unwrap();
    assert_eq!(gpu.pending_small_upload_bytes.get(), PARAMETER_BYTES as u64);
    gpu.finish_submissions().unwrap();
    assert_eq!(gpu.pending_small_upload_bytes.get(), 0);
    assert_eq!(
        AssetFootprint {
            linear: 100,
            static_cache: 0,
            indexed: 40,
            brush: 0,
            brush_host: 0,
            glyph_field: 0,
            glyph_field_host: 0,
        }
        .slots_and_staging(),
        16_785_648
    );
    let colors = [
        [[255, 0, 0, 255], [0, 0, 255, 255]],
        [[0, 255, 0, 255], [255, 255, 255, 255]],
    ];
    for phase in 0..8usize {
        let table = PreparedPalette::new(
            &colors[phase % 2],
            None,
            rve_scene::FrameRate {
                numerator: 60,
                denominator: 1,
            },
            rve_scene::FrameSample::integer(0),
            rve_scene::FrameSample::integer(0),
        )
        .unwrap();
        // Consecutive uploads intentionally omit a compute dispatch. Each barrier
        // must submit the prior transfer before resetting its accounted staging.
        gpu.upload_palette(&table).unwrap();
        assert_eq!(gpu.pending_small_upload_bytes.get(), 64);
    }
    for native in [0usize, 1, 0, 1] {
        let image = rve_graphics::IndexedRasterImage {
            width: 2,
            height: 1,
            indices: if native == 0 { vec![0, 1] } else { vec![1, 0] },
            palette: colors[0].to_vec(),
            max_index: 1,
        };
        gpu.upload_indices(if native == 0 { "left" } else { "right" }, &image)
            .unwrap();
        assert_eq!(gpu.pending_small_upload_bytes.get(), 0);
    }
    gpu.finish_submissions().unwrap();
    for visit in 0..16usize {
        let native = visit % 2;
        let phase = (visit / 2) % 2;
        let image = rve_graphics::IndexedRasterImage {
            width: 2,
            height: 1,
            indices: if native == 0 { vec![0, 1] } else { vec![1, 0] },
            palette: colors[phase].to_vec(),
            max_index: 1,
        };
        let table = PreparedPalette::new(
            &colors[phase],
            None,
            rve_scene::FrameRate {
                numerator: 60,
                denominator: 1,
            },
            rve_scene::FrameSample::integer(0),
            rve_scene::FrameSample::integer(0),
        )
        .unwrap();
        gpu.upload_indices(if native == 0 { "left" } else { "right" }, &image)
            .unwrap();
        gpu.upload_palette(&table).unwrap();
        let mut params = Parameters::new(1, 1);
        params.color(0, [0.0; 4]);
        gpu.dispatch("clear", &params).unwrap();
        params.color(0, [1.0; 4]);
        params.u32(24, 2);
        params.u32(28, 1);
        params.color(32, [1.0, 0.0, 0.0, 1.0]);
        params.f32(56, 2.0);
        params.f32(60, 1.0);
        params.u32(92, 1);
        params.u32(super::PIXEL_BASE, 1);
        params.u32(super::PIXEL_BASE + 4, 1);
        gpu.dispatch("paint", &params).unwrap();
        gpu.dispatch("composite", &params).unwrap();
        params.grid([1, 1], [0, 0], rve_scene::SampleEdge::Clamp);
        params.palette(&table, Some(0.5));
        gpu.dispatch_resolve(&params, true).unwrap();
        assert_eq!(
            gpu.readback().unwrap().rgba,
            colors[phase][native],
            "visit {visit}"
        );
        assert!(gpu.pending_small_upload_bytes.get() <= MAX_PENDING_SMALL_UPLOAD_BYTES);
    }
    gpu.finish_submissions().unwrap();
    assert_eq!(gpu.pending_small_upload_bytes.get(), 0);
}
