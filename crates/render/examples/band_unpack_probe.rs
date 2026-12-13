//! Verify the production band endpoint decoder on Metal against independent packing.
#[cfg(all(feature = "gpu", target_os = "macos"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{sync::mpsc, time::Duration};
    use wgpu::util::DeviceExt;

    // Fill every legal endpoint at every slot, with nonzero adjacent payloads.
    let mut words = Vec::<u32>::new();
    let mut expected = Vec::<u32>::new();
    for slot in 0..8u32 {
        for value in 0..=4096u32 {
            let mut fields = [0x1555u32; 6];
            for index in 0..8u32 {
                let endpoint = if index == slot {
                    value
                } else {
                    (index * 401 + value * 7) % 4097
                };
                for bit in 0..13u32 {
                    let offset = index * 13 + bit;
                    fields[(offset / 19) as usize] |= ((endpoint >> bit) & 1) << (13 + offset % 19);
                }
            }
            words.extend(fields);
            expected.push(value);
        }
    }
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(descriptor);
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("band-unpack-input"),
        contents: bytemuck::cast_slice(&words),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let bytes = (expected.len() * 4) as u64;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("band-unpack-output"),
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("band-unpack-readback"),
        size: bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    // Extract the exact function used by the production vertex shader.
    let shader = include_str!("../src/scene3d/gpu_canonical.wgsl");
    let function = shader
        .split("fn band_endpoint(")
        .nth(1)
        .ok_or("missing function")?
        .split("\n@vertex")
        .next()
        .ok_or("missing terminator")?;
    let source = format!(
        "fn band_endpoint({function}\nstruct Fields {{ words:array<u32,6> }}\n@group(0) @binding(0) var<storage,read> src:array<Fields>;\n@group(0) @binding(1) var<storage,read_write> dst:array<u32>;\n@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id:vec3<u32>) {{ if id.x<{}u {{ dst[id.x]=band_endpoint(src[id.x].words,id.x/4097u); }} }}",
        expected.len()
    );
    let run = |source: &str| -> Result<Vec<u32>, Box<dyn std::error::Error>> {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input.as_entire_binding(),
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
            pass.dispatch_workgroups((expected.len() as u32).div_ceil(64), 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
        let submission = queue.submit([encoder.finish()]);
        let (send, receive) = mpsc::sync_channel(1);
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |status| {
                let _ = send.send(status);
            });
        device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(Duration::from_secs(30)),
        })?;
        receive.recv_timeout(Duration::from_secs(1))??;
        let mapped = readback.slice(..).get_mapped_range()?;
        let actual = bytemuck::cast_slice::<u8, u32>(&mapped).to_vec();
        drop(mapped);
        readback.unmap();
        Ok(actual)
    };
    let actual = run(&source)?;
    let mismatches = actual.iter().zip(&expected).filter(|(a, b)| a != b).count();
    if mismatches != 0 {
        return Err("endpoint mismatch".into());
    }
    // A deliberate broken cross-word join must fail the same oracle.
    let negative = source.replace("19u-shift", "18u-shift");
    if negative == source {
        return Err("negative mutation not applied".into());
    }
    let failures = run(&negative)?
        .iter()
        .zip(&expected)
        .filter(|(a, b)| a != b)
        .count();
    if failures == 0 {
        return Err("negative mutation was not detected".into());
    }
    println!(
        "adapter={:?} cases={} mismatches={mismatches} negative_mismatches={failures}",
        adapter.get_info(),
        expected.len()
    );
    Ok(())
}
#[cfg(not(all(feature = "gpu", target_os = "macos")))]
fn main() {
    eprintln!("requires macOS and the gpu feature");
}
