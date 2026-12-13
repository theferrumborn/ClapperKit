//! Real GPU/CPU textured receiver and opaque caster shadow comparison.
// This is a technical fixture, not a production visual-quality demonstration.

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

fn fixture() -> (
    Scene3d,
    TextureBindings3d,
    RendererInputs,
    Vec<BoundOpaqueTexture3d>,
) {
    // The light points toward (+X,+Z), so the caster shadows the receiver to its left.
    let native: Scene3d = serde_json::from_value(json!({
        "width":16,"height":16,"clear_rgba":[0,0,0,0],"samples":"center",
        "meshes":[{"id":"quad","source":{"type":"indexed","vertices":[
            {"position":[-1,-1,0],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[1,-1,0],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[-1,1,0],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[1,1,0],"normal":[0,0,1],"color":[1,1,1,1]}
        ],"triangles":[[0,1,2],[1,3,2]]}}],
        "materials":[
            {"id":"receiver","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},"diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"back"},
            {"id":"caster","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},"diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"back"}
        ],
        "objects":[
            {"id":"receiver","mesh":"quad","material":"receiver","transform":{"translation":[0,0,-3],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},"animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":true},
            {"id":"caster","mesh":"quad","material":"caster","transform":{"translation":[0,0,-2.5],"rotation_xyzw":[0,0,0,1],"scale":[0.25,0.25,0.25]},"animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":true,"receives_shadow":false}
        ],
        "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},"animations":{"translation":[],"rotation":[]},"projection":{"type":"orthographic","vertical_span":2},"near":1,"far":9},
        "ambient_rgb":[0.1,0.1,0.1],"lights":[{"id":"light",
            "rotation_xyzw":[0,0.3826834323650898,0,0.9238795325112867],"rotation_keys":[],"linear_rgb":[1,1,1],"intensity":1,"intensity_keys":[],
            "shadow":{"type":"orthographic","origin":[2,0,2],"origin_translation_tracks":[],"vertical_span":4,"near":0.1,"far":10,"resolution":64,"bias_ndc":0.001,"filter":"one"}}]
    })).unwrap();
    let root: Scene = serde_json::from_value(json!({
        "schema_version":2,"name":"textured shadow parity","width":16,"height":16,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,
        "background":[0,0,0,0],"fonts":[],"layers":[],
        "assets":[{"id":"image","path":"image.png","kind":"png"}]
    }))
    .unwrap();
    let bindings = TextureBindings3d {
        normal_maps: vec![],
        metallic_roughness: vec![],
        emissive: vec![],
        mesh_uvs: vec![MeshUvBinding3d {
            tangents: vec![],
            mesh: "quad".into(),
            uv: vec![[0., 1.], [1., 1.], [0., 0.], [1., 0.]],
        }],
        materials: vec![MaterialTextureBinding3d {
            material: "receiver".into(),
            asset: "image".into(),
        }],
    };
    bindings
        .validate(&native, &root.assets, 16 * 1024 * 1024)
        .unwrap();
    let mut png_bytes = Vec::new();
    {
        // Use different non-dark texels to exercise receiver texture lookup under shadows.
        let mut encoder = png::Encoder::new(&mut png_bytes, 2, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_image_data(&[
                255, 160, 200, 255, 180, 255, 160, 255, 200, 180, 255, 255, 255, 255, 255, 255,
            ])
            .unwrap();
        writer.finish().unwrap();
    }
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("image".into(), Arc::from(png_bytes));
    let mut renderer =
        crate::Renderer::new_with_inputs(&root, inputs.clone(), crate::Backend::Cpu).unwrap();
    let textures = vec![
        renderer
            .prepare_bound_native_texture(&root, "image", u64::MAX, u64::MAX)
            .unwrap(),
    ];
    (native, bindings, inputs, textures)
}

#[test]
fn textured_receiver_shadow_matches_cpu_for_center_and_fixed4() {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(descriptor);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no GPU adapter for native textured shadow");
        return;
    };
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        eprintln!("SKIP: only a CPU graphics adapter is available");
        return;
    }
    for format in [
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureFormat::Depth32Float,
    ] {
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        if !adapter
            .get_texture_format_features(format)
            .allowed_usages
            .contains(usage)
        {
            eprintln!("SKIP: required render format {format:?} unsupported");
            return;
        }
    }
    let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
    if !adapter
        .get_texture_format_features(wgpu::TextureFormat::Rgba32Float)
        .allowed_usages
        .contains(usage)
    {
        eprintln!("SKIP: RGBA32Float texture upload/sampling unsupported");
        return;
    }
    let Ok((device, queue)) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("native textured shadow parity"),
        required_limits: adapter.limits(),
        ..Default::default()
    })) else {
        eprintln!("SKIP: native textured shadow device unavailable");
        return;
    };
    let limits = device.limits();
    if limits.max_bind_groups < 3
        || limits.max_sampled_textures_per_shader_stage < 2
        || limits.max_inter_stage_shader_variables < 5
    {
        eprintln!("SKIP: native textured shadow device limits unavailable");
        return;
    }
    eprintln!("textured shadow parity adapter: {:?}", adapter.get_info());
    let gpu = GpuNative3d::new(&device, &adapter).unwrap();
    let (mut scene, bindings, inputs, textures) = fixture();
    for samples in [SpatialSamples3d::Center, SpatialSamples3d::Fixed4] {
        scene.samples = samples;
        let mut references = Vec::new();
        let mut outputs = Vec::new();
        for casts_shadow in [true, false] {
            scene.objects[1].casts_shadow = casts_shadow;
            let state = sample_scene3d(
                &scene,
                FrameSample::integer(0),
                1,
                &SourceLimits3d::default(),
                "textured shadow",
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
            let encoded = gpu
                .encode_textured(&device, &adapter, sources, headroom, u64::MAX)
                .unwrap();
            let size = u64::from(scene.width) * u64::from(scene.height) * 16;
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("textured shadow readback"),
                size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut copy =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            copy.copy_buffer_to_buffer(encoded.viewport.output(), 0, &staging, 0, size);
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
                .map(|pixel| {
                    std::array::from_fn(|i| {
                        f32::from_le_bytes(pixel[4 * i..4 * i + 4].try_into().unwrap())
                    })
                })
                .collect();
            assert_eq!(actual.len(), cpu.linear_premultiplied().len());
            for (index, (expected, got)) in
                cpu.linear_premultiplied().iter().zip(&actual).enumerate()
            {
                for channel in 0..4 {
                    assert!(
                        got[channel].is_finite()
                            && (expected[channel] - got[channel]).abs() <= 0.002,
                        "adapter={:?}, samples={samples:?}, casts_shadow={casts_shadow}, pixel={index}, channel={channel}: cpu={} gpu={}",
                        adapter.get_info(),
                        expected[channel],
                        got[channel]
                    );
                }
            }
            references.push(cpu.linear_premultiplied().to_vec());
            outputs.push(actual);
            drop(bytes);
            staging.unmap();
            // Keep the encoded owner live until GPU execution and readback complete.
            drop(encoded.viewport);
        }
        // This receiver point lies outside the visible caster but inside its projected shadow.
        let receiver = 8 * 16 + 3;
        for images in [&references, &outputs] {
            assert!(
                images[1][receiver][0] - images[0][receiver][0] > 0.1,
                "caster must visibly darken the textured receiver, samples={samples:?}"
            );
        }
    }
    eprintln!("textured shadow draws tested on {:?}", adapter.get_info());
}

#[test]
fn filtered_textured_receiver_shadow_matches_cpu_for_center_and_fixed4() {
    use super::{
        gpu_filtered_resources::FilteredSources3d, gpu_footprint_pack::GpuFootprintPack3d,
        mipmap::MipChain3d,
    };

    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(descriptor);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: GPU adapter unavailable");
        return;
    };
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        eprintln!("SKIP: software adapter is not GPU evidence");
        return;
    }
    for (format, usage) in [
        (
            wgpu::TextureFormat::Rgba32Float,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        ),
        (
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        ),
        (
            wgpu::TextureFormat::Depth32Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        ),
    ] {
        if !adapter
            .get_texture_format_features(format)
            .allowed_usages
            .contains(usage)
        {
            eprintln!("SKIP: required format {format:?} unavailable");
            return;
        }
    }
    let Ok((device, queue)) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        eprintln!("SKIP: GPU device unavailable");
        return;
    };
    let limits = device.limits();
    if limits.max_bind_groups < 4
        || limits.max_sampled_textures_per_shader_stage < 2
        || limits.max_inter_stage_shader_variables < 6
        || limits.max_storage_buffers_per_shader_stage < 3
        || !adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::FRAGMENT_WRITABLE_STORAGE)
    {
        eprintln!("SKIP: filtered shadow device capabilities unavailable");
        return;
    }
    let gpu = GpuNative3d::new(&device, &adapter).unwrap();
    let (mut scene, bindings, mut inputs, _) = fixture();
    // A 63×63 checker on a 16×16 viewport forces actual texture minification.
    let mut png_bytes = Vec::new();
    {
        let mut pixels = Vec::with_capacity(63 * 63 * 4);
        for y in 0..63 {
            for x in 0..63 {
                let value = if (x + y) % 2 == 0 { 192 } else { 255 };
                pixels.extend_from_slice(&[value, value, value, 255]);
            }
        }
        let mut encoder = png::Encoder::new(&mut png_bytes, 63, 63);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
        writer.finish().unwrap();
    }
    inputs
        .asset_bytes
        .insert("image".into(), Arc::from(png_bytes));
    let root: Scene = serde_json::from_value(json!({
        "schema_version":2,"name":"filtered shadow fixture","width":16,"height":16,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,
        "background":[0,0,0,0],"fonts":[],"layers":[],
        "assets":[{"id":"image","path":"image.png","kind":"png"}]
    }))
    .unwrap();
    let mut renderer =
        crate::Renderer::new_with_inputs(&root, inputs.clone(), crate::Backend::Cpu).unwrap();
    let textures = vec![
        renderer
            .prepare_bound_native_texture(&root, "image", u64::MAX, u64::MAX)
            .unwrap(),
    ];
    let tex = textures[0].texture();
    let chain = MipChain3d::build(63, 63, tex.linear_rgba(), u64::MAX, u64::MAX).unwrap();
    let chains = [&chain];
    for samples in [SpatialSamples3d::Center, SpatialSamples3d::Fixed4] {
        scene.samples = samples;
        let mut references = Vec::new();
        let mut outputs = Vec::new();
        for casts_shadow in [true, false] {
            scene.objects[1].casts_shadow = casts_shadow;
            let state = sample_scene3d(
                &scene,
                FrameSample::integer(0),
                1,
                &SourceLimits3d::default(),
                "filtered shadow",
            )
            .unwrap();
            let prepared = PreparedScene3d::prepare_with_texture_footprints(
                &state,
                &bindings,
                PreparationBudget3d::default(),
            )
            .unwrap();
            let cpu = CpuViewport3d::render_filtered(
                &prepared,
                &bindings,
                &textures,
                &chains,
                &inputs,
                u64::MAX,
                u64::MAX,
            )
            .unwrap();
            // The fixture must distinguish mip filtering from legacy base-level sampling.
            let legacy = CpuViewport3d::render_textured(
                prepared.uv(),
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
                    .zip(legacy.linear_premultiplied())
                    .any(|(filtered, plain)| (filtered[0] - plain[0]).abs() > 0.01)
            );
            let packed = GpuFootprintPack3d::build(
                &prepared,
                limits.max_storage_buffer_binding_size,
                128 * 1024 * 1024,
                1_000_000_000,
            )
            .unwrap();
            let sources = FilteredSources3d {
                textures: GpuTextureSources3d {
                    prepared: prepared.uv(),
                    bindings: &bindings,
                    textures: &textures,
                    inputs: &inputs,
                },
                footprint: &prepared,
                packed: &packed,
                chains: &chains,
            };
            let pending = gpu
                .encode_filtered(
                    &device,
                    &adapter,
                    sources,
                    GpuHeadroom3d {
                        owned_bytes: 1 << 30,
                        metadata_bytes: 1 << 27,
                    },
                    1_000_000_000,
                )
                .unwrap();
            // Never expose filtered output before its GPU error flag is checked.
            let mut submitted = pending.submit(&device, &queue);
            let mut status = Ok(false);
            for _ in 0..4 {
                status = submitted.poll(&device, Duration::from_secs(30));
                if status != Ok(false) {
                    break;
                }
            }
            assert_eq!(status, Ok(true));
            let verified = match submitted.into_verified() {
                Ok(frame) => frame,
                Err(_) => panic!("filtered shadow output was not verified"),
            };
            let size = 16 * 16 * 16;
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("filtered shadow output readback"),
                size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut copy =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            copy.copy_buffer_to_buffer(verified.frame().output(), 0, &readback, 0, size);
            let submission = queue.submit([copy.finish()]);
            let (send, recv) = mpsc::sync_channel(1);
            readback
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = send.send(result);
                });
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(Duration::from_secs(30)),
                })
                .unwrap();
            recv.recv_timeout(Duration::from_secs(1)).unwrap().unwrap();
            let bytes = readback.slice(..).get_mapped_range().unwrap();
            let actual: Vec<[f32; 4]> = bytes
                .chunks_exact(16)
                .map(|p| {
                    std::array::from_fn(|i| {
                        f32::from_le_bytes(p[4 * i..4 * i + 4].try_into().unwrap())
                    })
                })
                .collect();
            for (index, (expected, got)) in
                cpu.linear_premultiplied().iter().zip(&actual).enumerate()
            {
                for channel in 0..4 {
                    assert!(
                        got[channel].is_finite()
                            && (expected[channel] - got[channel]).abs() <= 0.002,
                        "adapter={:?} samples={samples:?} shadow={casts_shadow} pixel={index} channel={channel}: CPU={} GPU={}",
                        adapter.get_info(),
                        expected[channel],
                        got[channel]
                    );
                }
            }
            references.push(cpu.linear_premultiplied().to_vec());
            outputs.push(actual);
            drop(bytes);
            readback.unmap();
        }
        let receiver = 8 * 16 + 3;
        // Require a visible shadow, not merely agreement between two unshadowed paths.
        for images in [&references, &outputs] {
            assert!(
                images[1][receiver][0] - images[0][receiver][0] > 0.1,
                "shadow missing for {samples:?}"
            );
        }
    }
    eprintln!(
        "filtered textured shadow tested on {:?}",
        adapter.get_info()
    );
}
