//! Real GPU textured-triangle integration against the CPU reference; not a video-quality test.

use super::{
    cpu::CpuViewport3d,
    gpu::{GpuHeadroom3d, GpuNative3d},
    gpu_texture_resources::GpuTextureSources3d,
    prepare::{PreparationBudget3d, PreparedScene3d},
    texture::BoundOpaqueTexture3d,
};
use crate::RendererInputs;
use rve_core::FrameSample;
use rve_scene::{
    Scene,
    scene3d::{Scene3d, SourceLimits3d, SpatialSamples3d},
    scene3d_eval::sample_scene3d,
    texture3d::{MaterialTextureBinding3d, MeshUvBinding3d, TextureBindings3d},
};
use serde_json::json;
use std::{
    sync::{Arc, mpsc},
    time::Duration,
};

fn png(width: u32, height: u32, rgba: &[u8]) -> Arc<[u8]> {
    // The CPU and GPU receive decoded texels from the same actual captured PNG bytes.
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(rgba).unwrap();
        writer.finish().unwrap();
    }
    Arc::from(bytes)
}

fn fixture() -> (
    Scene3d,
    TextureBindings3d,
    RendererInputs,
    Vec<BoundOpaqueTexture3d>,
) {
    let native: Scene3d = serde_json::from_value(json!({
        "width":18,"height":6,"clear_rgba":[0,0,0,0],"samples":"center",
        "meshes":[{"id":"quad","source":{"type":"indexed","vertices":[
            {"position":[-1,-1,-4],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[1,-1,-4],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[-1,1,-4],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[1,1,-4],"normal":[0,0,1],"color":[1,1,1,1]}
        ],"triangles":[[0,1,2],[1,3,2]]}}],
        "materials":[
            {"id":"left","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},"diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"},
            {"id":"middle","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},"diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"},
            {"id":"plain","base_rgba":[0,0,1,1],"alpha":{"type":"opaque"},"diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"}
        ],
        "objects":[
            {"id":"culled","mesh":"quad","material":"middle","transform":{"translation":[100,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},"animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false},
            {"id":"left","mesh":"quad","material":"left","transform":{"translation":[-2,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},"animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false},
            {"id":"middle","mesh":"quad","material":"middle","transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},"animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false},
            {"id":"plain","mesh":"quad","material":"plain","transform":{"translation":[2,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},"animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false}
        ],
        "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},"animations":{"translation":[],"rotation":[]},"projection":{"type":"orthographic","vertical_span":2},"near":1,"far":9},
        "ambient_rgb":[1,1,1],"lights":[]
    })).unwrap();
    let root: Scene = serde_json::from_value(json!({
        "schema_version":2,"name":"GPU texture fixture","width":18,"height":6,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,
        "background":[0,0,0,0],"fonts":[],"layers":[],
        "assets":[{"id":"checker","path":"checker.png","kind":"png"},{"id":"pink","path":"pink.png","kind":"png"}]
    })).unwrap();
    let bindings = TextureBindings3d {
        normal_maps: vec![],
        metallic_roughness: vec![],
        emissive: vec![],
        mesh_uvs: vec![MeshUvBinding3d {
            tangents: vec![],
            mesh: "quad".into(),
            uv: vec![[0., 1.], [1., 1.], [0., 0.], [1., 0.]],
        }],
        // Same numerical materials, reversed binding order and a preceding culled object.
        materials: vec![
            MaterialTextureBinding3d {
                material: "middle".into(),
                asset: "pink".into(),
            },
            MaterialTextureBinding3d {
                material: "left".into(),
                asset: "checker".into(),
            },
        ],
    };
    bindings
        .validate(&native, &root.assets, 16 * 1024 * 1024)
        .unwrap();
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("pink".into(), png(1, 1, &[255, 0, 255, 255]));
    inputs.asset_bytes.insert(
        "checker".into(),
        png(
            2,
            2,
            &[
                128, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        ),
    );
    let mut renderer =
        crate::Renderer::new_with_inputs(&root, inputs.clone(), crate::Backend::Cpu).unwrap();
    let textures = bindings
        .materials
        .iter()
        .map(|binding| {
            renderer
                .prepare_bound_native_texture(&root, &binding.asset, u64::MAX, u64::MAX)
                .unwrap()
        })
        .collect();
    (native, bindings, inputs, textures)
}

#[test]
fn actual_gpu_textured_draws_match_cpu_for_center_and_fixed4() {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(descriptor);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no GPU adapter for native textured draw");
        return;
    };
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        // A software adapter cannot establish the requested hardware GPU result.
        eprintln!("SKIP: only a CPU graphics adapter is available");
        return;
    }
    for format in [
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureFormat::Depth32Float,
    ] {
        let required =
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        if !adapter
            .get_texture_format_features(format)
            .allowed_usages
            .contains(required)
        {
            eprintln!("SKIP: required native render format {format:?} unsupported");
            return;
        }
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
    let Ok((device, queue)) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("native textured draw parity"),
        required_limits: adapter.limits(),
        ..Default::default()
    })) else {
        eprintln!("SKIP: native textured draw GPU device unavailable");
        return;
    };
    let limits = device.limits();
    if limits.max_bind_groups < 3
        || limits.max_sampled_textures_per_shader_stage < 2
        || limits.max_inter_stage_shader_variables < 5
    {
        eprintln!("SKIP: native textured draw device limits unavailable");
        return;
    }
    let gpu = GpuNative3d::new(&device, &adapter).unwrap();
    let (mut scene, bindings, inputs, textures) = fixture();
    for samples in [SpatialSamples3d::Center, SpatialSamples3d::Fixed4] {
        scene.samples = samples;
        let state = sample_scene3d(
            &scene,
            FrameSample::integer(0),
            1,
            &SourceLimits3d::default(),
            "gpu textured parity",
        )
        .unwrap();
        let prepared = PreparedScene3d::prepare_with_texture_uvs(
            &state,
            &bindings,
            PreparationBudget3d::default(),
        )
        .unwrap();
        let cpu = CpuViewport3d::render_textured(
            &prepared,
            &bindings,
            &textures,
            &inputs,
            u64::MAX,
            u64::MAX,
        )
        .unwrap();
        let sources = GpuTextureSources3d {
            prepared: &prepared,
            bindings: &bindings,
            textures: &textures,
            inputs: &inputs,
        };
        let headroom = GpuHeadroom3d {
            owned_bytes: 1024 * 1024 * 1024,
            metadata_bytes: 128 * 1024 * 1024,
        };
        // The GPU must reject exhausted work and memory before submitting any commands.
        assert!(
            gpu.encode_textured(&device, &adapter, sources, headroom, 0)
                .is_err()
        );
        assert!(
            gpu.encode_textured(
                &device,
                &adapter,
                sources,
                GpuHeadroom3d {
                    owned_bytes: 0,
                    ..headroom
                },
                u64::MAX
            )
            .is_err()
        );
        // An unchanged asset ID cannot hide a changed captured PNG snapshot.
        let mut changed = inputs.clone();
        changed
            .asset_bytes
            .insert("pink".into(), png(1, 1, &[0, 255, 255, 255]));
        assert!(
            gpu.encode_textured(
                &device,
                &adapter,
                GpuTextureSources3d {
                    inputs: &changed,
                    ..sources
                },
                headroom,
                u64::MAX
            )
            .is_err()
        );
        // A frame's admission includes repeated host scans and one actual GPU sampling pass.
        let preflight = gpu
            .preflight_textured(&device, &adapter, sources, headroom, u64::MAX)
            .unwrap();
        assert!(
            gpu.preflight_textured(
                &device,
                &adapter,
                sources,
                headroom,
                preflight.model_work - 1
            )
            .is_err()
        );
        let exact_preflight = gpu
            .preflight_textured(&device, &adapter, sources, headroom, preflight.model_work)
            .unwrap();
        assert_eq!(exact_preflight.model_work, preflight.model_work);
        let encoded = gpu
            .encode_textured(&device, &adapter, sources, headroom, preflight.model_work)
            .unwrap();
        assert!(encoded.viewport.model_work() <= preflight.model_work);
        // The reported work boundary must admit exactly itself and reject one unit less.
        let required_work = encoded.viewport.model_work();
        assert!(
            gpu.encode_textured(&device, &adapter, sources, headroom, required_work - 1)
                .is_err()
        );
        let exact = gpu
            .encode_textured(&device, &adapter, sources, headroom, required_work)
            .unwrap();
        assert_eq!(exact.viewport.model_work(), required_work);
        drop(exact);
        assert_eq!(encoded.viewport.size(), [scene.width, scene.height]);
        let size = u64::from(scene.width) * u64::from(scene.height) * 16;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test-only textured parity readback"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut copy = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        copy.copy_buffer_to_buffer(encoded.viewport.output(), 0, &staging, 0, size);
        // This readback is diagnostic only; renderer inputs are geometry and PNG texels.
        let submission = queue.submit([encoded.commands, copy.finish()]);
        let (sender, receiver) = mpsc::sync_channel(1);
        staging
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })
            .unwrap();
        receiver
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .unwrap();
        let bytes = staging.slice(..).get_mapped_range().unwrap();
        let actual: Vec<[f32; 4]> = bytes
            .chunks_exact(16)
            .map(|p| {
                std::array::from_fn(|i| f32::from_le_bytes(p[4 * i..4 * i + 4].try_into().unwrap()))
            })
            .collect();
        assert_eq!(actual.len(), cpu.linear_premultiplied().len());
        for (index, (expected, got)) in cpu.linear_premultiplied().iter().zip(&actual).enumerate() {
            for channel in 0..4 {
                assert!(
                    got[channel].is_finite() && (expected[channel] - got[channel]).abs() <= 0.002,
                    "adapter={:?}, samples={samples:?}, pixel={index}, channel={channel}: cpu={} gpu={}",
                    adapter.get_info(),
                    expected[channel],
                    got[channel]
                );
            }
        }
        // Distinct sample pixels prove this was textured geometry, with one ordinary draw too.
        assert!(actual[2 * 18 + 2][0] > 0.02);
        assert_eq!(actual[2 * 18 + 8], [1., 0., 1., 1.]);
        assert_eq!(actual[2 * 18 + 14], [0., 0., 1., 1.]);
        drop(bytes);
        staging.unmap();
        // The returned owner keeps GPU upload resources live through submission completion.
        drop(encoded.viewport);
    }
    eprintln!(
        "native textured GPU draws tested on {:?}",
        adapter.get_info()
    );
}
