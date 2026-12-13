//! Hardware normal-map shading compared with independently authored surface normals.
use super::{
    cpu::CpuViewport3d,
    gpu::{GpuHeadroom3d, GpuNative3d},
    gpu_texture_resources::GpuTextureSources3d,
    gpu_textured_perspective_tests::{fixture, png},
    prepare::{PreparationBudget3d, PreparedScene3d},
    prepared_texture::{GpuOwnerRequest3d, PreparedTextureOwner3d},
};
use rve_core::FrameSample;
use rve_scene::{
    Scene,
    scene3d::{MeshSource3d, PbrMaterial3d, SourceLimits3d},
    scene3d_eval::sample_scene3d,
    texture3d::MaterialTextureBinding3d,
};
use serde_json::json;
use std::{sync::mpsc, time::Duration};

fn read_pixels(device: &wgpu::Device, queue: &wgpu::Queue, output: &wgpu::Buffer) -> Vec<[f32; 4]> {
    let size = 64 * 64 * 16;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("normal-map test readback"),
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut copy = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    copy.copy_buffer_to_buffer(output, 0, &readback, 0, size);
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
    let result = bytes
        .chunks_exact(16)
        .map(|pixel| {
            std::array::from_fn(|i| f32::from_le_bytes(pixel[i * 4..i * 4 + 4].try_into().unwrap()))
        })
        .collect();
    drop(bytes);
    readback.unmap();
    result
}

#[test]
fn normal_maps_match_independent_tilted_normals_on_gpu_and_filtered_gpu() {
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
        eprintln!("SKIP: hardware adapter required");
        return;
    }
    let Ok((device, queue)) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    })) else {
        eprintln!("SKIP: device unavailable");
        return;
    };
    let limits = device.limits();
    if limits.max_bind_groups < 4
        || limits.max_inter_stage_shader_variables < 7
        || limits.max_sampled_textures_per_shader_stage < 5
        || limits.max_vertex_buffers < 2
        || limits.max_vertex_attributes < 6
        || !adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::FRAGMENT_WRITABLE_STORAGE)
    {
        eprintln!("SKIP: normal-map GPU capabilities unavailable");
        return;
    }
    let gpu = GpuNative3d::new(&device, &adapter).unwrap();
    let (mut scene, mut bindings, mut inputs, _) = fixture();
    let root: Scene = serde_json::from_value(json!({
        "schema_version": 2, "name":"normal GPU", "width":64, "height":64,
        "fps":{"numerator":30,"denominator":1}, "duration_frames":1,
        "background":[0,0,0,0], "fonts":[], "layers":[],
        "assets":[{"id":"checker","path":"checker.png","kind":"png"},
                  {"id":"normal","path":"normal.png","kind":"png"}]
    }))
    .unwrap();
    // The texture is linear data with transparent alpha, which must not affect lighting.
    inputs
        .asset_bytes
        .insert("checker".into(), png(1, 1, &[255, 255, 255, 255]));
    inputs
        .asset_bytes
        .insert("normal".into(), png(1, 1, &[220, 175, 235, 0]));
    scene.materials[0].pbr = Some(PbrMaterial3d {
        metallic: 0.0,
        roughness: 0.7,
        emissive_rgb: [0.0; 3],
        normal_scale: 1.0,
        ..Default::default()
    });
    // A Y-directed component makes opposite tangent handedness measurably different.
    scene.lights[0].rotation_xyzw = [-0.3826834323650898, 0.0, 0.0, 0.9238795325112867];
    bindings.normal_maps.push(MaterialTextureBinding3d {
        material: "mat".into(),
        asset: "normal".into(),
    });
    let mut renderer =
        crate::Renderer::new_with_inputs(&root, inputs.clone(), crate::Backend::Cpu).unwrap();
    let headroom = GpuHeadroom3d {
        owned_bytes: 1 << 30,
        metadata_bytes: 1 << 27,
    };
    let mut sign_results = Vec::new();
    for sign in [1.0_f32, -1.0] {
        bindings.mesh_uvs[0].tangents = vec![[1.0, 0.0, 0.0, sign]; 3];
        bindings.validate(&scene, &root.assets, u64::MAX).unwrap();
        let state = sample_scene3d(
            &scene,
            FrameSample::integer(0),
            1,
            &SourceLimits3d::default(),
            "GPU normal",
        )
        .unwrap();
        let owner = PreparedTextureOwner3d::prepare_filtered(
            &mut renderer,
            &root,
            &state,
            &bindings,
            PreparationBudget3d::default(),
        )
        .unwrap();
        let prepared = owner.footprint_geometry();
        let sources = GpuTextureSources3d {
            prepared: prepared.uv(),
            bindings: &bindings,
            textures: owner.textures(),
            inputs: &inputs,
        };
        let cpu = CpuViewport3d::render_textured(
            prepared.uv(),
            &bindings,
            owner.textures(),
            &inputs,
            u64::MAX,
            u64::MAX,
        )
        .unwrap();
        let encoded = gpu
            .encode_textured(&device, &adapter, sources, headroom, 1_000_000_000)
            .unwrap();
        queue.submit([encoded.commands]);
        let ordinary = read_pixels(&device, &queue, encoded.viewport.output());
        let request = GpuOwnerRequest3d {
            device: &device,
            adapter: &adapter,
            native: &gpu,
            bindings: &bindings,
            inputs: &inputs,
            gpu_bytes: 1 << 30,
            metadata_bytes: 1 << 27,
            work: 1_000_000_000,
        };
        let (pending, _) = owner.encode_gpu_filtered(request).unwrap();
        let mut submitted = pending.submit(&device, &queue);
        let mut ready = Ok(false);
        for _ in 0..4 {
            ready = submitted.poll(&device, Duration::from_secs(30));
            if ready != Ok(false) {
                break;
            }
        }
        assert_eq!(ready, Ok(true));
        let verified = submitted.into_verified().ok().unwrap();
        let filtered = read_pixels(&device, &queue, verified.frame().output());

        // Author the expected normal directly, independent of the tangent-frame implementation.
        let mut reference_scene = scene.clone();
        let MeshSource3d::Indexed { vertices, .. } = &mut reference_scene.meshes[0].source else {
            panic!("indexed fixture")
        };
        let expected = [
            2.0 * 220.0 / 255.0 - 1.0,
            sign as f64 * (2.0 * 175.0 / 255.0 - 1.0),
            2.0 * 235.0 / 255.0 - 1.0,
        ];
        for vertex in vertices {
            vertex.normal = expected;
        }
        let mut reference_bindings = bindings.clone();
        reference_bindings.normal_maps.clear();
        reference_bindings.mesh_uvs[0].tangents.clear();
        let reference_state = sample_scene3d(
            &reference_scene,
            FrameSample::integer(0),
            1,
            &SourceLimits3d::default(),
            "GPU tilted reference",
        )
        .unwrap();
        let reference = PreparedScene3d::prepare_with_texture_uvs(
            &reference_state,
            &reference_bindings,
            PreparationBudget3d::default(),
        )
        .unwrap();
        let reference_sources = GpuTextureSources3d {
            prepared: &reference,
            bindings: &reference_bindings,
            textures: &owner.textures()[..1],
            inputs: &inputs,
        };
        let reference_encoded = gpu
            .encode_textured(
                &device,
                &adapter,
                reference_sources,
                headroom,
                1_000_000_000,
            )
            .unwrap();
        queue.submit([reference_encoded.commands]);
        let reference_pixels = read_pixels(&device, &queue, reference_encoded.viewport.output());
        let mut checked = 0;
        for (((cpu_pixel, gpu_pixel), mip_pixel), reference_pixel) in cpu
            .linear_premultiplied()
            .iter()
            .zip(&ordinary)
            .zip(&filtered)
            .zip(&reference_pixels)
        {
            if cpu_pixel[3] != 1.0 {
                continue;
            }
            checked += 1;
            for channel in 0..4 {
                assert!(
                    (cpu_pixel[channel] - gpu_pixel[channel]).abs() <= 0.003,
                    "CPU/GPU {cpu_pixel:?} {gpu_pixel:?}"
                );
                assert!(
                    (gpu_pixel[channel] - mip_pixel[channel]).abs() <= 0.003,
                    "base/mip {gpu_pixel:?} {mip_pixel:?}"
                );
                assert!(
                    (gpu_pixel[channel] - reference_pixel[channel]).abs() <= 0.003,
                    "mapped/reference {gpu_pixel:?} {reference_pixel:?}"
                );
            }
        }
        assert!(checked > 20);
        sign_results.push(ordinary);
    }
    assert!(
        sign_results[0]
            .iter()
            .zip(&sign_results[1])
            .any(|(a, b)| (a[0] - b[0]).abs() > 0.02)
    );
}
