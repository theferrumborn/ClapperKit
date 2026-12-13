//! Real GPU sampling contract checks; these do not exercise 3D draw integration.

use super::texture::OpaqueTexture3d;
use std::{sync::mpsc, time::Duration};
use wgpu::util::DeviceExt;

const TEST_ENTRY: &str = r#"
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<storage, read> coords: array<vec2<f32>>;
@group(0) @binding(2) var<storage, read_write> result: array<vec4<f32>>;
@compute @workgroup_size(64)
fn test_sample(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= arrayLength(&coords) { return; }
    result[gid.x] = native_sample_opaque_texture(source, coords[gid.x]);
}
"#;

#[test]
fn gpu_manual_bilinear_sampling_agrees_with_cpu_reference() {
    // Absence of a GPU or RGBA32Float sampling support is reported as a skip, not a parity pass.
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(descriptor);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no compatible GPU adapter for native texture sampling");
        return;
    };
    let required = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
    if !adapter
        .get_texture_format_features(wgpu::TextureFormat::Rgba32Float)
        .allowed_usages
        .contains(required)
    {
        eprintln!("SKIP: GPU does not support RGBA32Float texture upload and sampling");
        return;
    }
    let Ok((device, queue)) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        eprintln!("SKIP: unable to create a GPU device for native texture sampling");
        return;
    };
    // The 128-valued red channel catches filtering before sRGB-to-linear conversion.
    let source = OpaqueTexture3d::from_rgba8(
        2,
        2,
        &[
            128, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ],
        1024 * 1024,
    )
    .unwrap();
    let singleton = OpaqueTexture3d::from_rgba8(1, 1, &[128, 64, 32, 255], 1024 * 1024).unwrap();
    let uvs: [[f32; 2]; 12] = [
        [0.25, 0.25],
        [0.75, 0.25],
        [0.25, 0.75],
        [0.75, 0.75],
        [0.0, 0.0],
        [1.0, 1.0],
        [0.5, 0.5],
        [0.31, 0.62],
        [-f32::MAX, -f32::MAX],
        [f32::MAX, f32::MAX],
        [-1.0, 0.5],
        [0.5, 2.0],
    ];

    // An explicit unfilterable binding avoids requiring optional float32-filterable support.
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("native-uv-contract-layout"),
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
        label: Some("native-uv-contract-pipeline-layout"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("native-uv-contract-shader"),
        source: wgpu::ShaderSource::Wgsl(
            format!("{}\n{}", include_str!("gpu_texture.wgsl"), TEST_ENTRY).into(),
        ),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("native-uv-contract-pipeline"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("test_sample"),
        compilation_options: Default::default(),
        cache: None,
    });
    let coordinate_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("native-uv-contract-coordinates"),
        contents: bytemuck::cast_slice(&uvs),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let byte_size = (uvs.len() * std::mem::size_of::<[f32; 4]>()) as u64;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("native-uv-contract-output"),
        size: byte_size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("native-uv-contract-readback"),
        size: byte_size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    for reference in [&source, &singleton] {
        let [width, height] = reference.size();
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("native-uv-contract-texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: required,
            view_formats: &[],
        });
        // Upload the actual decoded texels; sampled results are computed only by the GPU shader.
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(reference.linear_rgba()),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 16),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("native-uv-contract-bind"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: coordinate_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        let mut commands =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = commands.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        commands.copy_buffer_to_buffer(&output, 0, &readback, 0, byte_size);
        let submission = queue.submit([commands.finish()]);
        let (sender, receiver) = mpsc::sync_channel(1);
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |status| {
                let _ = sender.send(status);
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
        let actual = bytemuck::cast_slice::<u8, [f32; 4]>(&mapped);
        for (index, (&uv, actual)) in uvs.iter().zip(actual).enumerate() {
            let expected = reference.sample_clamped(uv).unwrap();
            for channel in 0..4 {
                assert!(
                    (actual[channel] - expected[channel]).abs() <= 3.0e-6,
                    "adapter={:?}, size={:?}, case={index}, uv={uv:?}, channel={channel}: {} != {}",
                    adapter.get_info(),
                    reference.size(),
                    actual[channel],
                    expected[channel]
                );
            }
        }
        drop(mapped);
        readback.unmap();
    }
    eprintln!("native texture sampler tested on {:?}", adapter.get_info());
}
