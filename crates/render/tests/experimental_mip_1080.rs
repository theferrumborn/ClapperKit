//! Production-sized admission regression for the opt-in filtered CPU path.
#![cfg(feature = "experimental-native3d-mip-cpu")]

use rve_render::{Backend, Renderer, RendererInputs};
use rve_scene::{Scene, parse_scene_bytes};
use serde_json::{Value, json};
use std::sync::Arc;

fn fixture() -> (Scene, RendererInputs) {
    // A textured region occupies roughly one quarter of a 1080p frame; it is not a full-screen stress scene.
    let mut value: Value = serde_json::from_slice(include_bytes!(
        "../../../fixtures/native3d-texture-minification-v1/scene.json"
    ))
    .unwrap();
    let native = &mut value["layers"][0]["content"]["scene"];
    native["samples"] = json!("center");
    let vertices = native["meshes"][0]["source"]["vertices"]
        .as_array_mut()
        .unwrap();
    for (vertex, position) in vertices.iter_mut().zip([
        [-0.8, -0.6, -3.0],
        [0.8, -0.6, -3.0],
        [-0.8, 0.6, -3.0],
        [0.8, 0.6, -3.0],
    ]) {
        vertex["position"] = json!(position);
    }
    let source = parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap();
    let mut inputs = RendererInputs::default();
    inputs.asset_bytes.insert(
        "pattern".into(),
        Arc::from(
            include_bytes!(
                "../../../fixtures/native3d-texture-minification-v1/pattern.png"
            )
            .as_slice(),
        ),
    );
    (source, inputs)
}

#[test]
fn moderate_1080p_minification_can_be_rendered() {
    let (source, inputs) = fixture();
    let mut renderer = Renderer::new_with_inputs(&source, inputs, Backend::Cpu).unwrap();
    // Execute the admitted frame so this also exercises the real full-resolution raster path.
    let prepared = renderer
        .prepare_frame(&source, 0)
        .expect("moderate 1080p filtered scene should fit its budget");
    let frame = renderer.render_prepared(&source, &prepared).unwrap();
    assert_eq!(frame.rgba.len(), 1920 * 1080 * 4);
    let center = &frame.rgba[(540 * 1920 + 960) * 4..(540 * 1920 + 960) * 4 + 4];
    assert_eq!(center[3], 255);
    assert_eq!(center[0], center[1]);
    assert_eq!(center[1], center[2]);
}

#[cfg(all(
    feature = "experimental-native3d-mip-gpu",
    not(feature = "gpu-canonical-raster")
))]
fn compare_moving_1080p_with_texture(texture_side: u32) {
    // Only a supported hardware adapter establishes GPU evidence.
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no GPU adapter");
        return;
    };
    let required = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu
        || !adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::FRAGMENT_WRITABLE_STORAGE)
        || !adapter
            .get_texture_format_features(wgpu::TextureFormat::Rgba32Float)
            .allowed_usages
            .contains(required)
    {
        eprintln!("SKIP: hardware filtered GPU requirements unavailable");
        return;
    }
    eprintln!("1080p filtered GPU adapter: {:?}", adapter.get_info());
    let (source, mut inputs) = fixture();
    if texture_side != 1024 {
        // Retain the same checker pattern while changing the admitted texture size.
        let pixels: Vec<u8> = (0..texture_side * texture_side)
            .flat_map(|i| {
                let code = if (i / texture_side + i % texture_side).is_multiple_of(2) {
                    0
                } else {
                    255
                };
                [code, code, code, 255]
            })
            .collect();
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, texture_side, texture_side);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&pixels).unwrap();
        }
        inputs
            .asset_bytes
            .insert("pattern".into(), Arc::from(bytes));
    }
    let mut cpu = Renderer::new_with_inputs(&source, inputs.clone(), Backend::Cpu).unwrap();
    let mut gpu = Renderer::new_with_inputs(&source, inputs, Backend::Gpu).unwrap();
    for frame in 0..2 {
        let expected = cpu.render(&source, frame).unwrap();
        let actual = gpu.render(&source, frame).unwrap();
        assert_eq!(actual.rgba.len(), expected.rgba.len());
        let mut max_diff = 0_u8;
        let mut pixels_over_four = 0_usize;
        let mut interior_over_four = 0_usize;
        let mut bounds = [usize::MAX, usize::MAX, 0, 0];
        let mut first = None;
        // Measure the complete composed image, including silhouette pixels.
        for (pixel, (left, right)) in expected
            .rgba
            .chunks_exact(4)
            .zip(actual.rgba.chunks_exact(4))
            .enumerate()
        {
            let diff = left
                .iter()
                .zip(right)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            max_diff = max_diff.max(diff);
            pixels_over_four += usize::from(diff > 4);
            if diff > 4 {
                let (x, y) = (pixel % 1920, pixel / 1920);
                // The inset excludes this fixture's observed outer-pixel rectangle.
                interior_over_four +=
                    usize::from((529..1392).contains(&x) && (217..863).contains(&y));
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x),
                    bounds[3].max(y),
                ];
                first.get_or_insert((x, y, left.to_vec(), right.to_vec()));
            }
        }
        eprintln!(
            "frame={frame} max_channel_diff={max_diff} pixels_over_four={pixels_over_four} interior_over_four={interior_over_four} bounds={bounds:?} first={first:?}"
        );
        assert!(
            max_diff <= 4,
            "frame {frame}: max channel difference {max_diff}"
        );
        let center = (540 * 1920 + 960) * 4;
        assert_eq!(actual.rgba[center + 3], 255);
    }
}

#[cfg(all(
    feature = "experimental-native3d-mip-gpu",
    not(feature = "gpu-canonical-raster")
))]
#[test]
#[ignore = "production-resolution hardware GPU comparison"]
fn moving_1080p_filtered_1024_texture_matches_cpu() {
    compare_moving_1080p_with_texture(1024);
}

#[cfg(all(
    feature = "experimental-native3d-mip-gpu",
    not(feature = "gpu-canonical-raster")
))]
#[test]
#[ignore = "production-resolution hardware GPU comparison"]
fn moving_1080p_filtered_512_texture_matches_cpu() {
    compare_moving_1080p_with_texture(512);
}

#[cfg(all(
    feature = "experimental-native3d-mip-gpu",
    not(feature = "gpu-canonical-raster")
))]
#[test]
#[ignore = "production-resolution hardware GPU coverage control"]
fn textured_and_plain_moving_1080p_coverage_control() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no GPU adapter");
        return;
    };
    let required = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu
        || !adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::FRAGMENT_WRITABLE_STORAGE)
        || !adapter
            .get_texture_format_features(wgpu::TextureFormat::Rgba32Float)
            .allowed_usages
            .contains(required)
    {
        eprintln!("SKIP: filtered hardware GPU requirements unavailable");
        return;
    }
    eprintln!("1080p coverage control adapter: {:?}", adapter.get_info());
    let (textured, mut inputs) = fixture();
    let pixels: Vec<u8> = (0_u32..512 * 512)
        .flat_map(|i| {
            let code = if (i / 512 + i % 512).is_multiple_of(2) {
                0
            } else {
                255
            };
            [code, code, code, 255]
        })
        .collect();
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 512, 512);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
    }
    inputs.asset_bytes.insert("pattern".into(), Arc::from(png));
    let mut plain = textured.clone();
    let rve_scene::Content::Scene3dTextured { scene, .. } = &plain.layers[0].content else {
        panic!("expected textured scene");
    };
    // Preserve geometry, animation, lighting and camera while removing texture sampling.
    plain.layers[0].content = rve_scene::Content::Scene3d {
        scene: Arc::clone(scene),
    };
    let mut disagreements = Vec::new();
    for scene in [&textured, &plain] {
        let mut cpu = Renderer::new_with_inputs(scene, inputs.clone(), Backend::Cpu).unwrap();
        let mut gpu = Renderer::new_with_inputs(scene, inputs.clone(), Backend::Gpu).unwrap();
        let a = cpu.render(scene, 1).unwrap();
        let b = gpu.render(scene, 1).unwrap();
        let background = &a.rgba[..4];
        assert_eq!(background, &b.rgba[..4]);
        // Classify coverage relative to the common background, independently of color.
        let different: Vec<usize> = a
            .rgba
            .chunks_exact(4)
            .zip(b.rgba.chunks_exact(4))
            .enumerate()
            .filter_map(|(i, (a, b))| ((a != background) != (b != background)).then_some(i))
            .collect();
        disagreements.push(different);
    }
    let textured_count = disagreements[0].len();
    let plain_count = disagreements[1].len();
    let same = disagreements[0] == disagreements[1];
    eprintln!(
        "textured_coverage_mismatches={textured_count} plain_coverage_mismatches={plain_count} identical_locations={same}"
    );
    assert!(
        textured_count > 0,
        "control requires the known boundary case"
    );
    assert_eq!(disagreements[0], disagreements[1]);
}
