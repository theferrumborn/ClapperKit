//! Production-sized plain-geometry control for the opt-in canonical raster path.
#![cfg(all(feature = "gpu-canonical-raster", target_os = "macos"))]

use rve_render::{Backend, Renderer, RendererInputs};
use rve_scene::{Content, parse_scene_bytes};
use serde_json::{Value, json};
use std::sync::Arc;

#[test]
#[ignore = "production-resolution hardware GPU comparison"]
fn moving_plain_1080p_canonical_matches_cpu() {
    // A software adapter or a non-Metal backend cannot establish this Metal result.
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no Metal adapter");
        return;
    };
    let info = adapter.get_info();
    if info.backend != wgpu::Backend::Metal || info.device_type == wgpu::DeviceType::Cpu {
        eprintln!("SKIP: no hardware Metal adapter: {info:?}");
        return;
    }
    eprintln!("canonical 1080p control adapter: {info:?}");

    // Reproduce the geometry and center sampling of the existing mip control.
    let mut value: Value = serde_json::from_slice(include_bytes!(
        "../../../fixtures/native3d-texture-minification-v1/scene.json"
    ))
    .unwrap();
    let native = &mut value["layers"][0]["content"]["scene"];
    native["samples"] = json!("center");
    for (vertex, position) in native["meshes"][0]["source"]["vertices"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip([
            [-0.8, -0.6, -3.0],
            [0.8, -0.6, -3.0],
            [-0.8, 0.6, -3.0],
            [0.8, 0.6, -3.0],
        ])
    {
        vertex["position"] = json!(position);
    }
    let mut source = parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap();
    let Content::Scene3dTextured { scene, .. } = &source.layers[0].content else {
        panic!("expected textured fixture");
    };
    // Retain the exact source geometry, animation, lighting and camera without texturing.
    source.layers[0].content = Content::Scene3d {
        scene: Arc::clone(scene),
    };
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
    let mut cpu = Renderer::new_with_inputs(&source, inputs.clone(), Backend::Cpu).unwrap();
    let mut gpu = Renderer::new_with_inputs(&source, inputs, Backend::Gpu).unwrap();
    let mut failures = Vec::new();
    let mut first_frame = None;
    for frame in 0..2 {
        let expected = cpu.render(&source, frame).unwrap();
        let actual = gpu.render(&source, frame).unwrap();
        assert_eq!(expected.rgba.len(), 1920 * 1080 * 4);
        assert_eq!(actual.rgba.len(), expected.rgba.len());
        // A blank or static fixture would make the parity control vacuous.
        let background = &expected.rgba[..4];
        let foreground = expected
            .rgba
            .chunks_exact(4)
            .filter(|pixel| *pixel != background)
            .count();
        assert!(foreground > 0, "frame {frame} has no visible geometry");
        if let Some(previous) = &first_frame {
            assert_ne!(previous, &expected.rgba, "fixture did not move");
        } else {
            first_frame = Some(expected.rgba.clone());
        }
        let mut histogram = [0usize; 256];
        let mut bounds = [usize::MAX, usize::MAX, 0, 0];
        let mut first = None;
        // Compare every composed pixel, including the moving silhouette.
        for (index, (left, right)) in expected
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
            histogram[usize::from(diff)] += 1;
            if diff > 4 {
                let (x, y) = (index % 1920, index / 1920);
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x),
                    bounds[3].max(y),
                ];
                first.get_or_insert((x, y, left.to_vec(), right.to_vec()));
            }
        }
        let over_four: usize = histogram[5..].iter().sum();
        let max = histogram.iter().rposition(|count| *count != 0).unwrap();
        eprintln!(
            "frame={frame} max_channel_diff={max} pixels_over_four={over_four} bounds={bounds:?} first={first:?} histogram={histogram:?}"
        );
        if over_four != 0 {
            failures.push((frame, max, over_four));
        }
    }
    assert!(
        failures.is_empty(),
        "canonical CPU/GPU mismatches: {failures:?}"
    );
}
