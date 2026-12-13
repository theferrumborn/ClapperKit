//! Experimental f32 GPU footprint arithmetic against the f64 CPU reference.
use super::texture_footprint::TextureFootprint3d;
use std::{sync::mpsc, time::Duration};
use wgpu::util::DeviceExt;

const ENTRY: &str = r#"
@group(0) @binding(0) var<storage, read> input: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read_write> output: array<vec4<f32>>;
@compute @workgroup_size(64)
fn test_footprint(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x * 5u;
    if i + 4u >= arrayLength(&input) { return; }
    let point = input[i + 3u];
    let dimensions = input[i + 4u];
    let r = native_texture_footprint(input[i].xyz, input[i + 1u].xyz,
        input[i + 2u].xyz, point.xy, vec2<u32>(dimensions.xy), u32(dimensions.z));
    output[id.x * 2u] = r.uv_lod_valid;
    output[id.x * 2u + 1u] = r.derivatives;
}
"#;

#[test]
fn perspective_footprints_match_cpu_on_hardware_with_documented_tolerance() {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(descriptor);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no hardware adapter for footprint probe");
        return;
    };
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        eprintln!("SKIP: software adapter cannot establish GPU behavior");
        return;
    }
    let Ok((device, queue)) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        eprintln!("SKIP: GPU device unavailable");
        return;
    };
    // This source has perspective-varying w; one plane remains valid across any clipped fan.
    let plane = TextureFootprint3d::new(
        [[-1., 1., 0., 1.], [2., 2., 0., 2.], [-4., -4., 0., 4.]],
        [[0., 0.], [1., 0.], [0., 1.]],
        [100, 100],
    )
    .unwrap();
    let coefficients = plane.gpu_coefficients().unwrap();
    let cases = [
        ([10.5, 10.5], [64, 32], 7),
        ([45.5, 15.5], [64, 32], 7),
        ([15.5, 45.5], [64, 32], 7),
        ([40.5, 35.5], [1, 32], 6),
        ([4.5, 7.5], [1, 1], 1),
    ];
    let mut input: Vec<[f32; 4]> = Vec::new();
    for (point, size, levels) in cases {
        for row in coefficients {
            input.push([row[0], row[1], row[2], 0.]);
        }
        input.push([point[0] as f32, point[1] as f32, 0., 0.]);
        input.push([size[0] as f32, size[1] as f32, levels as f32, 0.]);
    }
    // Negative reciprocal w must explicitly report failure rather than sample a texture.
    input.extend_from_slice(&[
        [0., 0., 0., 0.],
        [0., 0., 0., 0.],
        [-1., 0., 0., 0.],
        [1., 1., 0., 0.],
        [64., 32., 7., 0.],
    ]);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("experimental-footprint"),
        source: wgpu::ShaderSource::Wgsl(
            format!("{}\n{}", include_str!("gpu_texture_footprint.wgsl"), ENTRY).into(),
        ),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("experimental-footprint"),
        layout: None,
        module: &shader,
        entry_point: Some("test_footprint"),
        compilation_options: Default::default(),
        cache: None,
    });
    let query = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&input),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let bytes = ((cases.len() + 1) * 2 * std::mem::size_of::<[f32; 4]>()) as u64;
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
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: query.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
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
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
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
    for (i, (point, size, levels)) in cases.into_iter().enumerate() {
        let reference = plane.sample(point).unwrap();
        let expected = [
            reference.uv[0],
            reference.uv[1],
            reference.lod(size, levels).unwrap(),
            1.,
            reference.dx[0],
            reference.dx[1],
            reference.dy[0],
            reference.dy[1],
        ];
        for (channel, (&got, want)) in actual[2 * i]
            .iter()
            .chain(actual[2 * i + 1].iter())
            .zip(expected)
            .enumerate()
        {
            assert!(
                got.is_finite() && (f64::from(got) - want).abs() <= 2e-5,
                "adapter={:?} case={i} channel={channel} gpu={got} cpu={want}",
                adapter.get_info()
            );
        }
    }
    assert_eq!(actual[cases.len() * 2][3], 0.0);
    drop(mapped);
    readback.unmap();
    eprintln!(
        "f32 footprint tested on {:?}; tolerance=2e-5",
        adapter.get_info()
    );
}
