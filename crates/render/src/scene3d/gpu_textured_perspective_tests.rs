//! Real GPU perspective-clipped textured lighting versus CPU; not a video-quality test.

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

pub(super) fn png(width: u32, height: u32, rgba: &[u8]) -> Arc<[u8]> {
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

pub(super) fn fixture() -> (
    Scene3d,
    TextureBindings3d,
    RendererInputs,
    Vec<BoundOpaqueTexture3d>,
) {
    // A frustum-clipped corner and unequal depths exercise clipping and reciprocal-W UVs.
    let native: Scene3d = serde_json::from_value(json!({
        "width":64,"height":64,"clear_rgba":[0,0,0,0],"samples":"center",
        "meshes":[{"id":"mesh","source":{"type":"indexed","vertices":[
            {"position":[-4,0,-2],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0,-0.8,-4],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0,0.8,-4],"normal":[0,0,1],"color":[1,1,1,1]}
        ],"triangles":[[0,1,2]]}}],
        "materials":[{"id":"mat","base_rgba":[0.8,0.9,1,1],"alpha":{"type":"opaque"},
            "diffuse":0.6,"specular_rgb":[0.2,0.1,0.15],"shininess":8,"cull":"none"}],
        "objects":[{"id":"object","mesh":"mesh","material":"mat",
            "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
            "animations":{"translation":[],"scale":[],"rotation":[]},
            "casts_shadow":false,"receives_shadow":false}],
        "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},
            "animations":{"translation":[],"rotation":[]},
            "projection":{"type":"perspective","vertical_fov_degrees":90},"near":1,"far":9},
        "ambient_rgb":[0.2,0.2,0.2],"lights":[{"id":"sun",
            "rotation_xyzw":[0,0,0,1],"rotation_keys":[],"linear_rgb":[0.7,0.8,0.9],
            "intensity":0.8,"intensity_keys":[],"shadow":{"type":"none"}}]
    }))
    .unwrap();
    let root: Scene = serde_json::from_value(json!({
        "schema_version":2,"name":"GPU perspective texture fixture","width":64,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,
        "background":[0,0,0,0],"fonts":[],"layers":[],
        "assets":[{"id":"checker","path":"checker.png","kind":"png"}]
    }))
    .unwrap();
    let bindings = TextureBindings3d {
        normal_maps: vec![],
        metallic_roughness: vec![],
        emissive: vec![],
        mesh_uvs: vec![MeshUvBinding3d {
            tangents: vec![],
            mesh: "mesh".into(),
            uv: vec![[0., 0.], [1., 0.], [1., 1.]],
        }],
        materials: vec![MaterialTextureBinding3d {
            material: "mat".into(),
            asset: "checker".into(),
        }],
    };
    bindings
        .validate(&native, &root.assets, 16 * 1024 * 1024)
        .unwrap();
    let mut inputs = RendererInputs::default();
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
fn clipped_perspective_textured_directional_light_matches_cpu() {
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
    eprintln!(
        "perspective textured parity adapter: {:?}",
        adapter.get_info()
    );
    // Compile the research mip entry points against the actual material/light/shadow shader.
    // This only validates pipeline linkage; the existing draw below tests legacy behavior.
    if limits.max_bind_groups >= 4
        && limits.max_inter_stage_shader_variables >= 6
        && limits.max_storage_buffers_per_shader_stage >= 3
        && adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::FRAGMENT_WRITABLE_STORAGE)
    {
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let source = format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n{}",
            super::gpu::SURFACE_COMMON_WGSL,
            include_str!("gpu.wgsl"),
            include_str!("gpu_texture.wgsl"),
            include_str!("gpu_textured.wgsl"),
            include_str!("gpu_texture_mip.wgsl"),
            include_str!("gpu_texture_footprint.wgsl"),
            include_str!("gpu_textured_mip.wgsl")
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("research native mip lighting"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("research native mip lighting"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex_textured_mip"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 80,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attributes,
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(if limits.max_sampled_textures_per_shader_stage >= 3 {
                    "fragment_textured_mip"
                } else {
                    "fragment_textured_mip_single"
                }),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba16Float,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let result = pollster::block_on(validation.pop());
        assert!(
            result.is_none(),
            "mip material pipeline validation: {result:?}"
        );
        drop(pipeline);
        eprintln!(
            "experimental mip lighting pipeline compiled on {:?}",
            adapter.get_info()
        );
    } else {
        eprintln!(
            "SKIP: experimental mip lighting requires four bind groups, six varyings and two storage buffers"
        );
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
        // One outside vertex must become two fan triangles after frustum clipping.
        assert_eq!(prepared.test_scene().camera_passes()[0].vertices().len(), 6);
        let cpu = CpuViewport3d::render_textured(
            &prepared,
            &bindings,
            &textures,
            &inputs,
            u64::MAX,
            u64::MAX,
        )
        .unwrap();
        // Confirm the nonzero specular term actually affects at least one reference pixel.
        let mut no_specular = scene.clone();
        no_specular.materials[0].specular_rgb = [0.0; 3];
        let no_specular_state = sample_scene3d(
            &no_specular,
            FrameSample::integer(0),
            1,
            &SourceLimits3d::default(),
            "gpu textured perspective without specular",
        )
        .unwrap();
        let no_specular_prepared = PreparedScene3d::prepare_with_texture_uvs(
            &no_specular_state,
            &bindings,
            PreparationBudget3d::default(),
        )
        .unwrap();
        let no_specular_cpu = CpuViewport3d::render_textured(
            &no_specular_prepared,
            &bindings,
            &textures,
            &inputs,
            u64::MAX,
            u64::MAX,
        )
        .unwrap();
        assert!(
            cpu.linear_premultiplied()
                .iter()
                .zip(no_specular_cpu.linear_premultiplied())
                .any(|(a, b)| (0..3).any(|c| (a[c] - b[c]).abs() > 0.001)),
            "fixture must exercise specular lighting"
        );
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
        let encoded = gpu
            .encode_textured(&device, &adapter, sources, headroom, u64::MAX)
            .unwrap();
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
        // Ensure the comparison includes a substantial shaded primitive, not just clear pixels.
        assert!(actual.iter().filter(|p| p[3] > 0.5).count() > 50);
        drop(bytes);
        staging.unmap();
        // The returned owner keeps GPU upload resources live through submission completion.
        drop(encoded.viewport);
    }
    eprintln!(
        "perspective textured GPU draws tested on {:?}",
        adapter.get_info()
    );
}
