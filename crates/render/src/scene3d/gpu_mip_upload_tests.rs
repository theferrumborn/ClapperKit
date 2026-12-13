//! Real mip upload and sampled GPU data; no public scene or video is involved.
use super::*;
use std::{sync::mpsc, time::Duration};
use wgpu::util::DeviceExt;

const ENTRY: &str = r#"
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<storage, read> points: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> result: array<vec4<f32>>;
@compute @workgroup_size(64)
fn sample_mips(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x < arrayLength(&points) {
        let p = points[id.x];
        result[id.x] = native_sample_opaque_texture_mip(source, p.xy, p.z);
    }
}
@compute @workgroup_size(64)
fn sample_footprint_mips(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x * 4u;
    if i + 3u >= arrayLength(&points) { return; }
    let f = native_texture_footprint(points[i].xyz, points[i + 1u].xyz,
        points[i + 2u].xyz, points[i + 3u].xy, textureDimensions(source, 0u), textureNumLevels(source));
    if f.uv_lod_valid.w == 0.0 { result[id.x] = vec4<f32>(-1.0); return; }
    result[id.x] = native_sample_opaque_texture_mip(source, f.uv_lod_valid.xy, f.uv_lod_valid.z);
}
"#;

#[test]
fn bounded_gpu_upload_samples_odd_mips_and_enforces_admission() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no GPU adapter for mip upload");
        return;
    };
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        eprintln!("SKIP: software adapter does not establish hardware GPU behavior");
        return;
    }
    let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
    if !adapter
        .get_texture_format_features(wgpu::TextureFormat::Rgba32Float)
        .allowed_usages
        .contains(usage)
    {
        eprintln!("SKIP: RGBA32Float upload/sampling unsupported");
        return;
    }
    let Ok((device, queue)) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        eprintln!("SKIP: GPU mip test device unavailable");
        return;
    };
    // An odd 5×3 source exercises floor-sized levels and both nonzero copy offsets.
    let base: Vec<[f32; 4]> = (0..15)
        .map(|i| {
            let v = i as f32 / 14.0;
            [v, 1.0 - v, v * 0.5, 1.0]
        })
        .collect();
    let chain = MipChain3d::build(5, 3, &base, u64::MAX, u64::MAX).unwrap();
    assert_eq!(chain.level_count(), 3);
    let large = GpuMipHeadroom3d {
        resource_bytes: 1024 * 1024 * 1024,
        host_metadata_bytes: 128 * 1024 * 1024,
        work: 1_000_000_000,
    };
    let plan = GpuMipUpload3d::preflight(&device, &adapter, &chain, large).unwrap();
    let receipt = plan.receipt;
    // Repeated preflight work is visible for a caller's aggregate exposure budget.
    assert!(receipt.preflight_work > 0 && receipt.work > receipt.preflight_work);
    let exact = GpuMipHeadroom3d {
        resource_bytes: receipt.tracked_total_bytes,
        host_metadata_bytes: receipt.host_metadata_bytes,
        work: receipt.work,
    };
    assert!(GpuMipUpload3d::preflight(&device, &adapter, &chain, exact).is_ok());
    assert!(
        GpuMipUpload3d::preflight(
            &device,
            &adapter,
            &chain,
            GpuMipHeadroom3d {
                resource_bytes: exact.resource_bytes - 1,
                ..exact
            }
        )
        .is_err()
    );
    assert!(
        GpuMipUpload3d::preflight(
            &device,
            &adapter,
            &chain,
            GpuMipHeadroom3d {
                host_metadata_bytes: exact.host_metadata_bytes - 1,
                ..exact
            }
        )
        .is_err()
    );
    assert!(
        GpuMipUpload3d::preflight(
            &device,
            &adapter,
            &chain,
            GpuMipHeadroom3d {
                work: exact.work - 1,
                ..exact
            }
        )
        .is_err()
    );

    let mut commands = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    // Reject insufficient work before recording any GPU copies.
    assert!(
        GpuMipUpload3d::encode(
            &device,
            &adapter,
            &mut commands,
            &chain,
            GpuMipHeadroom3d { work: 0, ..large }
        )
        .is_err()
    );
    let upload = GpuMipUpload3d::encode(&device, &adapter, &mut commands, &chain, large).unwrap();
    assert!(upload.receipt().tracked_total_bytes <= large.resource_bytes);
    // Repeat with the actual admitted capacity and exercise each one-less limit.
    let actual = upload.receipt();
    let actual_limits = GpuMipHeadroom3d {
        resource_bytes: actual.tracked_total_bytes,
        host_metadata_bytes: actual.host_metadata_bytes,
        work: actual.work,
    };
    for insufficient in [
        GpuMipHeadroom3d {
            resource_bytes: actual_limits.resource_bytes - 1,
            ..actual_limits
        },
        GpuMipHeadroom3d {
            host_metadata_bytes: actual_limits.host_metadata_bytes - 1,
            ..actual_limits
        },
        GpuMipHeadroom3d {
            work: actual_limits.work - 1,
            ..actual_limits
        },
    ] {
        let mut rejected =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        assert!(
            GpuMipUpload3d::encode(&device, &adapter, &mut rejected, &chain, insufficient).is_err()
        );
    }
    let mut exact_encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let exact_upload =
        GpuMipUpload3d::encode(&device, &adapter, &mut exact_encoder, &chain, actual_limits)
            .unwrap();
    assert_eq!(exact_upload.receipt(), actual);
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("experimental mip upload parity"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let pipe_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("experimental mip upload parity"),
        source: wgpu::ShaderSource::Wgsl(
            format!(
                "{}\n{}\n{}",
                include_str!("gpu_texture_mip.wgsl"),
                include_str!("gpu_texture_footprint.wgsl"),
                ENTRY
            )
            .into(),
        ),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: Some(&pipe_layout),
        module: &shader,
        entry_point: Some("sample_mips"),
        compilation_options: Default::default(),
        cache: None,
    });
    let points: [[f32; 4]; 8] = [
        [0.0, 0.0, 0.0, 0.0],
        [1.0, 1.0, 0.0, 0.0],
        [0.1, 0.7, 0.5, 0.0],
        [0.9, 0.2, 1.0, 0.0],
        [0.3, 0.6, 1.5, 0.0],
        [-3.0, 2.0, 2.0, 0.0],
        [0.5, 0.5, 20.0, 0.0],
        [0.5, 0.5, -2.0, 0.0],
    ];
    let queries = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&points),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let bytes = (points.len() * size_of::<[f32; 4]>()) as u64;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(upload.view()),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: queries.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: output.as_entire_binding(),
            },
        ],
    });
    {
        let mut pass = commands.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: None,
            timestamp_writes: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    commands.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
    let submission = queue.submit([commands.finish()]);
    let (sender, receiver) = mpsc::sync_channel(1);
    readback.slice(..).map_async(wgpu::MapMode::Read, move |v| {
        let _ = sender.send(v);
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
    let mapped = readback.slice(..).get_mapped_range().unwrap();
    for (index, data) in mapped.chunks_exact(16).enumerate() {
        let expected = chain
            .sample([points[index][0], points[index][1]], points[index][2])
            .unwrap();
        for channel in 0..4 {
            let actual = f32::from_le_bytes(data[channel * 4..channel * 4 + 4].try_into().unwrap());
            assert!(
                actual.is_finite() && (actual - expected[channel]).abs() <= 0.000002,
                "adapter={:?} sample={index} channel={channel}, cpu={} gpu={actual}",
                adapter.get_info(),
                expected[channel]
            );
        }
    }
    drop(mapped);
    readback.unmap();
    // Reuse the real uploaded mip texture with analytic perspective LOD.
    let footprint = crate::scene3d::texture_footprint::TextureFootprint3d::new(
        [[-1., 1., 0., 1.], [2., 2., 0., 2.], [-4., -4., 0., 4.]],
        [[0., 0.], [1., 0.], [0., 1.]],
        [8, 8],
    )
    .unwrap();
    let coefficients = footprint.gpu_coefficients().unwrap();
    let sample_points = [
        [0.5, 0.5],
        [1.5, 1.5],
        [3.5, 1.5],
        [1.5, 3.5],
        [4.5, 1.5],
        [1.5, 4.5],
        [2.5, 2.5],
        [3.5, 3.5],
    ];
    let mut footprint_queries = Vec::new();
    for point in sample_points {
        for row in coefficients {
            footprint_queries.push([row[0], row[1], row[2], 0.]);
        }
        footprint_queries.push([point[0] as f32, point[1] as f32, 0., 0.]);
    }
    let footprint_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("footprint-mip-queries"),
        contents: bytemuck::cast_slice(&footprint_queries),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let footprint_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("footprint-mip-pipeline"),
        layout: Some(&pipe_layout),
        module: &shader,
        entry_point: Some("sample_footprint_mips"),
        compilation_options: Default::default(),
        cache: None,
    });
    let footprint_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("footprint-mip-bind"),
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(upload.view()),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: footprint_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: output.as_entire_binding(),
            },
        ],
    });
    let mut commands = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = commands.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(&footprint_pipeline);
        pass.set_bind_group(0, &footprint_bind, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    commands.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
    let submission = queue.submit([commands.finish()]);
    let (sender, receiver) = mpsc::sync_channel(1);
    readback.slice(..).map_async(wgpu::MapMode::Read, move |v| {
        let _ = sender.send(v);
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
    let mapped = readback.slice(..).get_mapped_range().unwrap();
    let got = bytemuck::cast_slice::<u8, [f32; 4]>(&mapped);
    for (index, point) in sample_points.into_iter().enumerate() {
        let reference = footprint.sample(point).unwrap();
        let lod = reference.lod([5, 3], chain.level_count()).unwrap();
        let expected = chain
            .sample(reference.uv.map(|v| v as f32), lod as f32)
            .unwrap();
        for channel in 0..4 {
            assert!(
                (got[index][channel] - expected[channel]).abs() <= 2e-5,
                "adapter={:?} point={index} channel={channel}: gpu={} cpu={}",
                adapter.get_info(),
                got[index][channel],
                expected[channel]
            );
        }
    }
    drop(mapped);
    readback.unmap();
    // The GPU owner stays charged and live until all commands and readback complete.
    drop(upload);
    eprintln!("mip upload tested on {:?}", adapter.get_info());
}
