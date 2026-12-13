//! Public Scene23 texture masks and composition parity; this is a technical test.
use rve_render::{Backend, Frame, Renderer, RendererInputs};
use rve_scene::{Scene, parse_scene_bytes};
use serde_json::{Value, json};
use std::sync::Arc;

fn png(texels: &[u8; 16]) -> Arc<[u8]> {
    // Both the child and mask use actual captured opaque PNG bytes.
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

fn native(asset: &str, half_width: f64) -> Value {
    // The mask quad occupies the central quarter of the native viewport.
    json!({"type":"scene3d_textured","scene":{
        "width":32,"height":32,"clear_rgba":[0,0,0,0],"samples":"center",
        "meshes":[{"id":"quad","source":{"type":"indexed","vertices":[
            {"position":[-half_width,-half_width,-3],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[half_width,-half_width,-3],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[-half_width,half_width,-3],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[half_width,half_width,-3],"normal":[0,0,1],"color":[1,1,1,1]}],
            "triangles":[[0,1,2],[1,3,2]]}}],
        "materials":[{"id":"material","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},
            "diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"}],
        "objects":[{"id":"object","mesh":"quad","material":"material",
            "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
            "animations":{"translation":[],"rotation":[],"scale":[]},
            "casts_shadow":false,"receives_shadow":false}],
        "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},
            "animations":{"translation":[],"rotation":[]},
            "projection":{"type":"orthographic","vertical_span":2},"near":1,"far":9},
        "ambient_rgb":[1,1,1],"lights":[]},
        "textures":{"mesh_uvs":[{"mesh":"quad","uv":[[0,1],[1,1],[0,0],[1,0]]}],
            "materials":[{"material":"material","asset":asset}]}})
}

fn scene(masked: bool) -> Scene {
    let mut container = json!({"id":"container","color":[1,1,1,1],
        "content":{"type":"composition","composition":"child"}});
    if masked {
        container["mask"] = json!({"content":native("mask", 0.5)});
    }
    let wire = json!({"schema_version":23,"name":"texture composition and mask",
        "width":32,"height":32,"fps":{"numerator":30,"denominator":1},
        "duration_frames":1,"background":[0,0,0,1],"fonts":[],
        "assets":[{"id":"image","path":"image.png","kind":"png"},
            {"id":"mask","path":"mask.png","kind":"png"}],
        "compositions":[{"id":"child","width":32,"height":32,"duration_frames":1,
            "background":[0,0,0,0],"layers":[{"id":"textured",
                "color":[1,1,1,1],"content":native("image",1.0)}]}],
        "layers":[container]});
    let scene = parse_scene_bytes(&serde_json::to_vec(&wire).unwrap()).unwrap();
    scene.validate().unwrap();
    scene
}

fn inputs() -> RendererInputs {
    let mut inputs = RendererInputs::default();
    inputs.asset_bytes.insert(
        "image".into(),
        png(&[
            255, 80, 50, 255, 50, 255, 80, 255, 80, 50, 255, 255, 220, 220, 220, 255,
        ]),
    );
    inputs.asset_bytes.insert(
        "mask".into(),
        png(&[
            255, 255, 255, 255, 180, 180, 180, 255, 180, 180, 180, 255, 255, 255, 255, 255,
        ]),
    );
    inputs
}

fn render(scene: &Scene, backend: Backend) -> Frame {
    Renderer::new_with_inputs(scene, inputs(), backend)
        .unwrap()
        .render(scene, 0)
        .unwrap()
}

fn assert_mask_changes_output(masked: &Frame, control: &Frame) {
    // The control is visible outside the mask and both retain the center.
    let outside = (4 * 32 + 4) * 4;
    let center = (16 * 32 + 16) * 4;
    assert!(
        control.rgba[outside..outside + 3]
            .iter()
            .any(|value| *value > 20)
    );
    assert!(
        masked.rgba[outside..outside + 3]
            .iter()
            .all(|value| *value <= 1)
    );
    assert!(
        masked.rgba[center..center + 3]
            .iter()
            .any(|value| *value > 20)
    );
    assert_ne!(masked.rgba, control.rgba);
}

#[test]
fn textured_mask_on_composition_matches_hardware_gpu() {
    let masked = scene(true);
    let control = scene(false);
    let cpu = render(&masked, Backend::Cpu);
    let cpu_control = render(&control, Backend::Cpu);
    assert_mask_changes_output(&cpu, &cpu_control);

    #[cfg(all(
        feature = "gpu",
        not(feature = "gpu-canonical-raster"),
        any(
            not(feature = "experimental-native3d-mip-cpu"),
            feature = "experimental-native3d-mip-gpu"
        )
    ))]
    {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::METAL;
        let instance = wgpu::Instance::new(descriptor);
        let Ok(adapter) =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        else {
            eprintln!("SKIP: no Metal adapter for textured composition/mask parity");
            return;
        };
        if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
            eprintln!("SKIP: only a CPU graphics adapter is available");
            return;
        }
        let required = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        if !adapter
            .get_texture_format_features(wgpu::TextureFormat::Rgba32Float)
            .allowed_usages
            .contains(required)
        {
            eprintln!("SKIP: RGBA32Float texture upload/sampling unsupported");
            return;
        }
        // A supported adapter must execute both scenes; renderer errors fail the test.
        let gpu = render(&masked, Backend::Gpu);
        let gpu_control = render(&control, Backend::Gpu);
        assert_mask_changes_output(&gpu, &gpu_control);
        for (label, expected, actual) in [
            ("masked", &cpu, &gpu),
            ("control", &cpu_control, &gpu_control),
        ] {
            assert_eq!(
                (expected.width, expected.height),
                (actual.width, actual.height)
            );
            assert_eq!(expected.rgba.len(), actual.rgba.len());
            for (offset, (&cpu, &gpu)) in expected.rgba.iter().zip(&actual.rgba).enumerate() {
                assert!(
                    cpu.abs_diff(gpu) <= 4,
                    "adapter={:?} {label} byte={offset}: CPU={cpu} GPU={gpu}",
                    adapter.get_info()
                );
            }
        }
        eprintln!(
            "textured composition/mask adapter: {:?}",
            adapter.get_info()
        );
    }
    #[cfg(not(all(
        feature = "gpu",
        not(feature = "gpu-canonical-raster"),
        any(
            not(feature = "experimental-native3d-mip-cpu"),
            feature = "experimental-native3d-mip-gpu"
        )
    )))]
    eprintln!("SKIP: hardware GPU parity requires the noncanonical gpu feature");
}
