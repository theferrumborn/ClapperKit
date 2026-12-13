//! Public Scene23 renderer integration: real PNG input, not a visual-quality test.
use rve_render::{Backend, Frame, Renderer, RendererInputs};
use rve_scene::{Scene, parse_scene_bytes};
use serde_json::json;
use std::sync::Arc;

fn png(texels: &[u8; 16]) -> Arc<[u8]> {
    // Encode actual PNG bytes so the public captured-asset path performs decoding.
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(texels).unwrap();
        writer.finish().unwrap();
    }
    Arc::from(bytes)
}

fn scene() -> Scene {
    // A frontal quad avoids ambiguous coverage at the viewport boundary while
    // preserving two triangles, interpolation and the public compositing path.
    let wire = json!({
        "schema_version": 23, "name": "public textured native integration",
        "width": 32, "height": 32,
        "fps": {"numerator": 30, "denominator": 1}, "duration_frames": 1,
        "background": [0,0,0,1], "fonts": [],
        "assets": [{"id":"image", "path":"image.png", "kind":"png"}],
        "layers": [{"id":"native", "color":[1,1,1,1], "content": {
            "type":"scene3d_textured",
            "textures": {
                "mesh_uvs": [{"mesh":"quad", "uv":[[0,1],[1,1],[0,0],[1,0]]}],
                "materials": [{"material":"surface", "asset":"image"}]
            },
            "scene": {
                "width":32, "height":32, "clear_rgba":[0,0,0,0], "samples":"center",
                "meshes":[{"id":"quad", "source":{"type":"indexed", "vertices":[
                    {"position":[-0.75,-0.75,-3],"normal":[0,0,1],"color":[1,1,1,1]},
                    {"position":[0.75,-0.75,-3],"normal":[0,0,1],"color":[1,1,1,1]},
                    {"position":[-0.75,0.75,-3],"normal":[0,0,1],"color":[1,1,1,1]},
                    {"position":[0.75,0.75,-3],"normal":[0,0,1],"color":[1,1,1,1]}
                ], "triangles":[[0,1,2],[1,3,2]]}}],
                "materials":[{"id":"surface", "base_rgba":[1,1,1,1],
                    "alpha":{"type":"opaque"}, "diffuse":1,
                    "specular_rgb":[0,0,0], "shininess":1, "cull":"none"}],
                "objects":[{"id":"quad", "mesh":"quad", "material":"surface",
                    "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
                    "animations":{"translation":[],"scale":[],"rotation":[]},
                    "casts_shadow":false, "receives_shadow":false}],
                "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},
                    "animations":{"translation":[],"rotation":[]},
                    "projection":{"type":"orthographic","vertical_span":2},"near":1,"far":9},
                "ambient_rgb":[1,1,1], "lights":[]
            }
        }}]
    });
    let scene = parse_scene_bytes(&serde_json::to_vec(&wire).unwrap()).unwrap();
    scene.validate().unwrap();
    scene
}

fn inputs(texels: &[u8; 16]) -> RendererInputs {
    let mut inputs = RendererInputs::default();
    inputs.asset_bytes.insert("image".into(), png(texels));
    inputs
}

fn render(scene: &Scene, input: RendererInputs, backend: Backend) -> Frame {
    Renderer::new_with_inputs(scene, input, backend)
        .unwrap()
        .render(scene, 0)
        .unwrap()
}

const CHECKER: [u8; 16] = [
    128, 64, 64, 255, 64, 128, 64, 255, 64, 64, 128, 255, 128, 128, 128, 255,
];
const OTHER: [u8; 16] = [
    200, 180, 160, 255, 200, 180, 160, 255, 200, 180, 160, 255, 200, 180, 160, 255,
];

#[test]
fn public_scene23_cpu_samples_captured_png() {
    let scene = scene();
    let first = render(&scene, inputs(&CHECKER), Backend::Cpu);
    let repeat = render(&scene, inputs(&CHECKER), Backend::Cpu);
    let changed = render(&scene, inputs(&OTHER), Backend::Cpu);
    assert_eq!((first.width, first.height), (32, 32));
    assert_eq!(first.rgba, repeat.rgba);
    // Compare an interior pixel and the frame to reject a texture-ignored path.
    let center = (16 * 32 + 16) * 4;
    assert_ne!(
        &first.rgba[center..center + 3],
        &changed.rgba[center..center + 3]
    );
    assert_ne!(first.rgba, changed.rgba);
}

#[cfg(all(
    feature = "gpu",
    not(feature = "gpu-canonical-raster"),
    not(feature = "experimental-native3d-mip-cpu")
))]
#[test]
fn public_scene23_gpu_matches_cpu_after_png_decoding() {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(descriptor);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no Metal adapter for public textured Scene23 comparison");
        return;
    };
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        eprintln!("SKIP: software adapter is not hardware GPU evidence");
        return;
    }
    let required = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
    if !adapter
        .get_texture_format_features(wgpu::TextureFormat::Rgba32Float)
        .allowed_usages
        .contains(required)
    {
        eprintln!("SKIP: adapter cannot upload and sample Rgba32Float textures");
        return;
    }
    eprintln!(
        "public Scene23 textured GPU adapter: {:?}",
        adapter.get_info()
    );
    let scene = scene();
    let expected = render(&scene, inputs(&CHECKER), Backend::Cpu);
    // Once a supported hardware adapter exists, renderer errors are test failures.
    let actual = render(&scene, inputs(&CHECKER), Backend::Gpu);
    assert_eq!(
        (actual.width, actual.height),
        (expected.width, expected.height)
    );
    assert_eq!(actual.rgba.len(), expected.rgba.len());
    for (offset, (&cpu, &gpu)) in expected.rgba.iter().zip(&actual.rgba).enumerate() {
        assert!(
            cpu.abs_diff(gpu) <= 4,
            "adapter={:?}, byte={offset}, CPU={cpu}, GPU={gpu}",
            adapter.get_info()
        );
    }
    let other = render(&scene, inputs(&OTHER), Backend::Gpu);
    let center = (16 * 32 + 16) * 4;
    assert_ne!(
        &actual.rgba[center..center + 3],
        &other.rgba[center..center + 3]
    );

    // Clamp sampling permits authored V outside [-1,1]; it is not a normal component.
    // The public preflight must admit these UV carriers with the same bounds as encode.
    let mut clamped = scene.clone();
    let rve_scene::Content::Scene3dTextured { textures, .. } = &mut clamped.layers[0].content
    else {
        panic!("expected textured content");
    };
    for uv in &mut Arc::make_mut(textures).mesh_uvs[0].uv {
        uv[1] = 2.0;
    }
    clamped.validate().unwrap();
    let clamped_cpu = render(&clamped, inputs(&CHECKER), Backend::Cpu);
    let clamped_gpu = render(&clamped, inputs(&CHECKER), Backend::Gpu);
    // Compare complete frames so a truncated readback cannot pass the zip below.
    assert_eq!((clamped_cpu.width, clamped_cpu.height), (32, 32));
    assert_eq!((clamped_gpu.width, clamped_gpu.height), (32, 32));
    assert_eq!(clamped_cpu.rgba.len(), 32 * 32 * 4);
    assert_eq!(clamped_gpu.rgba.len(), clamped_cpu.rgba.len());
    assert_ne!(clamped_cpu.rgba, expected.rgba);
    for (offset, (&cpu, &gpu)) in clamped_cpu.rgba.iter().zip(&clamped_gpu.rgba).enumerate() {
        assert!(
            cpu.abs_diff(gpu) <= 4,
            "clamped V=2, adapter={:?}, byte={offset}, CPU={cpu}, GPU={gpu}",
            adapter.get_info()
        );
    }
}

#[cfg(all(
    feature = "gpu",
    feature = "experimental-native3d-mip-cpu",
    not(feature = "experimental-native3d-mip-gpu")
))]
#[test]
fn experimental_filtered_mode_rejects_gpu_instead_of_silent_downgrade() {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(descriptor);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no Metal adapter for fail-closed mode check");
        return;
    };
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        eprintln!("SKIP: software adapter is not hardware GPU evidence");
        return;
    }
    let source = scene();
    let mut renderer = Renderer::new_with_inputs(&source, inputs(&CHECKER), Backend::Gpu).unwrap();
    // The unsupported filtered GPU path must not silently render legacy pixels.
    let error = match renderer.prepare_frame(&source, 0) {
        Ok(_) => panic!("experimental GPU unexpectedly admitted textured content"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("experimental native mip mode currently requires CPU"),
        "{error}"
    );
    eprintln!("fail-closed mode checked on {:?}", adapter.get_info());
}

#[cfg(feature = "gpu-canonical-raster")]
#[test]
fn canonical_gpu_textures_fail_closed() {
    // A supported hardware adapter must reject the missing UV descriptor path explicitly.
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(descriptor);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no Metal adapter for canonical texture rejection");
        return;
    };
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        eprintln!("SKIP: software adapter is not hardware GPU evidence");
        return;
    }
    let scene = scene();
    let mut renderer = Renderer::new_with_inputs(&scene, inputs(&CHECKER), Backend::Gpu).unwrap();
    let error = renderer
        .render(&scene, 0)
        .err()
        .expect("canonical textured rendering must reject");
    assert!(
        error
            .to_string()
            .contains("canonical GPU descriptors do not support texture UVs"),
        "unexpected error: {error}"
    );
    eprintln!(
        "canonical texture rejection adapter: {:?}",
        adapter.get_info()
    );
}

#[cfg(feature = "experimental-native3d-mip-cpu")]
#[test]
fn experimental_full_frame_cpu_filters_minified_checker() {
    // An independently encoded odd-sized checker averages to approximately half
    // linear intensity when minified, corresponding to about 188 in sRGB.
    let mut bytes = Vec::new();
    {
        let mut rgba = Vec::with_capacity(63 * 63 * 4);
        for y in 0..63 {
            for x in 0..63 {
                let v = if (x + y) % 2 == 0 { 0 } else { 255 };
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let mut encoder = png::Encoder::new(&mut bytes, 63, 63);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&rgba).unwrap();
        writer.finish().unwrap();
    }
    let scene = scene();
    let mut input = RendererInputs::default();
    input.asset_bytes.insert("image".into(), Arc::from(bytes));
    let first = render(&scene, input.clone(), Backend::Cpu);
    let second = render(&scene, input, Backend::Cpu);
    assert_eq!(first.rgba, second.rgba);
    // These positions stay away from geometry edges and should suppress checker aliasing.
    for y in [10, 13, 16, 19, 22] {
        for x in [10, 13, 16, 19, 22] {
            let pixel = &first.rgba[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
            assert!((180..=195).contains(&pixel[0]), "pixel ({x},{y})={pixel:?}");
            assert_eq!(pixel[0], pixel[1]);
            assert_eq!(pixel[1], pixel[2]);
            assert_eq!(pixel[3], 255);
        }
    }
}

#[cfg(feature = "experimental-native3d-mip-cpu")]
#[test]
fn experimental_filtered_motion_blur_and_cached_frames_are_reproducible() {
    // Move the textured object far enough within one exposure to exercise distinct footprints.
    let mut wire = serde_json::to_value(scene()).unwrap();
    wire["duration_frames"] = json!(3);
    wire["output"] = json!({"temporal":{"type":"motion_blur","samples":4,
        "shutter":{"numerator":1,"denominator":1},"boundary":"clamp"}});
    wire["layers"][0]["content"]["scene"]["objects"][0]["animations"]["translation"] =
        json!([{"axis":"x","keyframes":[{"frame":0,"value":-0.7},{"frame":2,"value":0.7}]}]);
    let moving = parse_scene_bytes(&serde_json::to_vec(&wire).unwrap()).unwrap();
    moving.validate().unwrap();
    let input = inputs(&CHECKER);
    let mut renderer = Renderer::new_with_inputs(&moving, input.clone(), Backend::Cpu).unwrap();
    let prepared = renderer.prepare_frame(&moving, 1).unwrap();
    let first = renderer.render_prepared(&moving, &prepared).unwrap();
    let repeated = renderer.render_prepared(&moving, &prepared).unwrap();
    assert_eq!(first.rgba, repeated.rgba);
    // Exercise renderer cache reuse across frames and compare with an independent renderer.
    let earlier = renderer.render(&moving, 0).unwrap();
    let after_cache = renderer.render(&moving, 1).unwrap();
    let fresh = Renderer::new_with_inputs(&moving, input, Backend::Cpu)
        .unwrap()
        .render(&moving, 1)
        .unwrap();
    assert_eq!(first.rgba, after_cache.rgba);
    assert_eq!(first.rgba, fresh.rgba);
    assert_ne!(earlier.rgba, first.rgba);
    // A zero-width shutter has one effective sample and must differ during motion.
    wire["output"]["temporal"]["shutter"]["numerator"] = json!(0);
    let sharp = parse_scene_bytes(&serde_json::to_vec(&wire).unwrap()).unwrap();
    let sharp_frame = Renderer::new_with_inputs(&sharp, inputs(&CHECKER), Backend::Cpu)
        .unwrap()
        .render(&sharp, 1)
        .unwrap();
    assert_ne!(first.rgba, sharp_frame.rgba);

    // Independently render the four shutter positions and average in linear light.
    // Midpoint samples at frame 1 are 0.625, 0.875, 1.125 and 1.375.
    let mut stills = Vec::new();
    for x in [-0.2625, -0.0875, 0.0875, 0.2625] {
        let native = &mut wire["layers"][0]["content"]["scene"]["objects"][0];
        native["animations"]["translation"] = json!([]);
        native["transform"]["translation"][0] = json!(x);
        let still = parse_scene_bytes(&serde_json::to_vec(&wire).unwrap()).unwrap();
        stills.push(
            Renderer::new_with_inputs(&still, inputs(&CHECKER), Backend::Cpu)
                .unwrap()
                .render(&still, 1)
                .unwrap(),
        );
    }
    for (index, actual) in first.rgba.iter().copied().enumerate() {
        let expected = if index % 4 == 3 {
            255
        } else {
            let linear = stills
                .iter()
                .map(|frame| rve_render::srgb_to_linear(f32::from(frame.rgba[index]) / 255.0))
                .sum::<f32>()
                / 4.0;
            (rve_render::linear_to_srgb(linear).clamp(0.0, 1.0) * 255.0).round() as u8
        };
        assert!(
            actual.abs_diff(expected) <= 2,
            "byte {index}: blurred={actual}, independent mean={expected}"
        );
    }
}

#[cfg(all(
    feature = "experimental-native3d-mip-gpu",
    not(feature = "gpu-canonical-raster")
))]
#[test]
fn experimental_filtered_gpu_public_frame_matches_cpu() {
    // Hardware without the required storage format cannot run this optional backend.
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(descriptor);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no GPU adapter for filtered public frame");
        return;
    };
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu
        || !adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::FRAGMENT_WRITABLE_STORAGE)
        || !adapter
            .get_texture_format_features(wgpu::TextureFormat::Rgba32Float)
            .allowed_usages
            .contains(wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST)
    {
        eprintln!("SKIP: hardware filtered GPU requirements unavailable");
        return;
    }
    // The full scene path must preserve CPU output through GPU status verification and composition.
    let source = scene();
    let cpu = render(&source, inputs(&CHECKER), Backend::Cpu);
    let gpu = render(&source, inputs(&CHECKER), Backend::Gpu);
    assert_eq!(cpu.rgba.len(), gpu.rgba.len());
    for (index, (&a, &b)) in cpu.rgba.iter().zip(&gpu.rgba).enumerate() {
        assert!(a.abs_diff(b) <= 4, "byte {index}: CPU={a}, GPU={b}");
    }
    // An odd, minified checker must converge to gray in linear light on both paths.
    let mut data = Vec::new();
    {
        let pixels: Vec<u8> = (0..63 * 63)
            .flat_map(|i| {
                let v = if (i / 63 + i % 63) % 2 == 0 { 0 } else { 255 };
                [v, v, v, 255]
            })
            .collect();
        let mut encoder = png::Encoder::new(&mut data, 63, 63);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
        writer.finish().unwrap();
    }
    let mut checker = RendererInputs::default();
    checker.asset_bytes.insert("image".into(), Arc::from(data));
    let cpu = render(&source, checker.clone(), Backend::Cpu);
    let gpu = render(&source, checker, Backend::Gpu);
    for y in [10, 13, 16, 19, 22] {
        for x in [10, 13, 16, 19, 22] {
            let i = (y * 32 + x) * 4;
            assert!(
                (180..=195).contains(&gpu.rgba[i]),
                "({x},{y})={:?}",
                &gpu.rgba[i..i + 4]
            );
            for channel in 0..4 {
                assert!(cpu.rgba[i + channel].abs_diff(gpu.rgba[i + channel]) <= 4);
            }
        }
    }
    // Animate the textured object across a four-sample exposure and revisit its prepared frame.
    let mut wire = serde_json::to_value(&source).unwrap();
    wire["duration_frames"] = json!(3);
    wire["output"] = json!({"temporal":{"type":"motion_blur","samples":4,
        "shutter":{"numerator":1,"denominator":1},"boundary":"clamp"}});
    wire["layers"][0]["content"]["scene"]["objects"][0]["animations"]["translation"] =
        json!([{"axis":"x","keyframes":[{"frame":0,"value":-0.7},{"frame":2,"value":0.7}]}]);
    let moving = parse_scene_bytes(&serde_json::to_vec(&wire).unwrap()).unwrap();
    let mut cpu_renderer =
        Renderer::new_with_inputs(&moving, inputs(&CHECKER), Backend::Cpu).unwrap();
    let mut gpu_renderer =
        Renderer::new_with_inputs(&moving, inputs(&CHECKER), Backend::Gpu).unwrap();
    let reference = cpu_renderer.render(&moving, 1).unwrap();
    let prepared = gpu_renderer.prepare_frame(&moving, 1).unwrap();
    let first = gpu_renderer.render_prepared(&moving, &prepared).unwrap();
    let repeat = gpu_renderer.render_prepared(&moving, &prepared).unwrap();
    assert_eq!(first.rgba, repeat.rgba);
    assert_eq!(reference.rgba.len(), first.rgba.len());
    for (i, (&a, &b)) in reference.rgba.iter().zip(&first.rgba).enumerate() {
        assert!(a.abs_diff(b) <= 4, "temporal byte {i}: CPU={a}, GPU={b}");
    }
}
