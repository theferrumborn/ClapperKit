//! Explicit-LOD sampler parity with real uploaded mip texels; not scene rendering.
use super::mipmap::MipChain3d;
use std::{sync::mpsc, time::Duration};
use wgpu::util::DeviceExt;

const ENTRY: &str = r#"
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<storage, read> queries: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> result: array<vec4<f32>>;
@compute @workgroup_size(64)
fn test_sample(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= arrayLength(&queries) { return; }
    let q = queries[gid.x];
    result[gid.x] = native_sample_opaque_texture_mip(source, q.xy, q.z);
}
"#;

// The RGB channels exercise filtering independently while keeping opaque linear texels.
fn pixel(v: f32) -> [f32; 4] {
    [v, 1.0 - v, v * 0.5, 1.0]
}

type MipFixture = (u32, u32, Vec<Vec<[f32; 4]>>);

#[test]
fn explicit_mip_sampling_matches_cpu_on_real_gpu() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no GPU adapter for mip sampling");
        return;
    };
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        eprintln!("SKIP: software graphics adapter cannot establish hardware GPU parity");
        return;
    }
    let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
    if !adapter
        .get_texture_format_features(wgpu::TextureFormat::Rgba32Float)
        .allowed_usages
        .contains(usage)
    {
        eprintln!("SKIP: RGBA32Float mip upload/sampling unsupported");
        return;
    }
    let Ok((device, queue)) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        eprintln!("SKIP: unable to create mip sampling GPU device");
        return;
    };
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("mip-parity-layout"),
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
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("mip-parity-pipeline-layout"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("mip-parity-shader"),
        source: wgpu::ShaderSource::Wgsl(
            format!("{}\n{}", include_str!("gpu_texture_mip.wgsl"), ENTRY).into(),
        ),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("mip-parity-pipeline"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("test_sample"),
        compilation_options: Default::default(),
        cache: None,
    });
    let queries: [[f32; 4]; 12] = [
        [0.0, 0.0, -2.0, 0.0],
        [1.0, 1.0, 0.0, 0.0],
        [0.5, 0.5, 0.0, 0.0],
        [0.13, 0.77, 0.5, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [1.0, 1.0, 1.0, 0.0],
        [0.75, 0.25, 1.5, 0.0],
        [-2.0, 3.0, 2.0, 0.0],
        [3.0, -2.0, 100.0, 0.0],
        [0.34, 0.43, 0.999, 0.0],
        [0.9, 0.2, 1.001, 0.0],
        [0.1, 0.7, 2.0, 0.0],
    ];
    let coords = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mip-parity-queries"),
        contents: bytemuck::cast_slice(&queries),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = (queries.len() * std::mem::size_of::<[f32; 4]>()) as u64;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("mip-parity-output"),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("mip-parity-readback"),
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    // These analytical levels are independent of the production mip builder.
    // The odd 3×3 and thin 1×5 levels include the complete source area.
    let fixtures: Vec<MipFixture> = vec![
        (
            4,
            4,
            vec![
                (0..16).map(|i| pixel(i as f32 / 16.0)).collect(),
                [2.5, 4.5, 10.5, 12.5]
                    .into_iter()
                    .map(|v| pixel(v / 16.0))
                    .collect(),
                vec![pixel(7.5 / 16.0)],
            ],
        ),
        (
            3,
            3,
            vec![
                (0..9).map(|i| pixel(i as f32 / 8.0)).collect(),
                vec![pixel(0.5)],
            ],
        ),
        (
            1,
            5,
            vec![
                [0.0, 0.25, 0.5, 0.75, 1.0].into_iter().map(pixel).collect(),
                vec![pixel(0.2), pixel(0.8)],
                vec![pixel(0.5)],
            ],
        ),
    ];
    for (width, height, levels) in fixtures {
        let reference = MipChain3d::build(width, height, &levels[0], u64::MAX, u64::MAX).unwrap();
        assert_eq!(reference.level_count(), levels.len());
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mip-parity-texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: levels.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage,
            view_formats: &[],
        });
        for (index, data) in levels.iter().enumerate() {
            let w = (width >> index).max(1);
            let h = (height >> index).max(1);
            assert_eq!(data.len(), (w * h) as usize);
            // Real mip levels are uploaded, never precomputed output samples.
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: index as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(data),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 16),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mip-parity-bind"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: coords.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, size);
        let submission = queue.submit([encoder.finish()]);
        let (send, recv) = mpsc::sync_channel(1);
        readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = send.send(r);
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })
            .unwrap();
        recv.recv_timeout(Duration::from_secs(1)).unwrap().unwrap();
        let mapped = readback.slice(..).get_mapped_range().unwrap();
        let actual = bytemuck::cast_slice::<u8, [f32; 4]>(&mapped);
        assert_eq!(actual.len(), queries.len());
        for (index, (q, got)) in queries.iter().zip(actual).enumerate() {
            let expected = reference.sample([q[0], q[1]], q[2]).unwrap();
            for c in 0..4 {
                assert!(
                    got[c].is_finite() && (got[c] - expected[c]).abs() <= 3.0e-6,
                    "adapter={:?} size={width}x{height} query={index} {q:?} channel={c}: GPU={} CPU={}",
                    adapter.get_info(),
                    got[c],
                    expected[c]
                );
            }
        }
        drop(mapped);
        readback.unmap();
    }
    eprintln!("explicit mip sampler tested on {:?}", adapter.get_info());
}
