//! Research-only Q12 edge predicate compared on real Metal and an f64 oracle.
// This deliberately does not alter production rasterization or claim general Q54 parity.

#[cfg(all(feature = "gpu", target_os = "macos"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{sync::mpsc, time::Duration};
    use wgpu::util::DeviceExt;

    const SCALE: i32 = 4096;
    const AXIS: i32 = 4096 * SCALE;
    const SHADER: &str = r#"
struct EdgeCase { ax:i32, ay:i32, bx:i32, by:i32, px:i32, py:i32 }
@group(0) @binding(0) var<storage, read> cases: array<EdgeCase>;
@group(0) @binding(1) var<storage, read_write> output: array<u32>;

// Inputs are bounded to +/-2^24. Split into 16-bit digits; every intermediate fits u32.
fn signed_product(a:i32, b:i32) -> vec3<u32> {
    let x = u32(select(a, -a, a < 0));
    let y = u32(select(b, -b, b < 0));
    let x0 = x & 65535u;
    let x1 = x >> 16u;
    let y0 = y & 65535u;
    let y1 = y >> 16u;
    let lo0 = x0 * y0;
    let mid = (lo0 >> 16u) + x0 * y1 + x1 * y0;
    let low = (lo0 & 65535u) | (mid << 16u);
    let high = x1 * y1 + (mid >> 16u);
    let negative = select(0u, 1u, ((a < 0) != (b < 0)) && (x != 0u) && (y != 0u));
    return vec3<u32>(low, high, negative);
}
fn ordering(a:vec3<u32>, b:vec3<u32>) -> i32 {
    if a.z != b.z { return select(1, -1, a.z != 0u); }
    var order:i32 = 0;
    if a.y != b.y { order = select(-1, 1, a.y > b.y); }
    else if a.x != b.x { order = select(-1, 1, a.x > b.x); }
    return select(order, -order, a.z != 0u);
}
@compute @workgroup_size(128)
fn main(@builtin(global_invocation_id) id:vec3<u32>) {
    let i = id.x;
    if i >= arrayLength(&cases) { return; }
    let c = cases[i];
    let dx = c.bx - c.ax;
    let dy = c.by - c.ay;
    let left = signed_product(dx, c.py - c.ay);
    let right = signed_product(dy, c.px - c.ax);
    let sign = ordering(left, right);
    let top_left = (dy < 0) || ((dy == 0) && (dx > 0));
    let inside = (sign > 0) || ((sign == 0) && top_left);
    output[i] = u32(sign + 1) | select(0u, 4u, inside);
}
"#;

    // Coordinates are exact Q12 lattice points in [0,4096]; f64 products fit <= 49 bits.
    let mut cases: Vec<[i32; 6]> = Vec::with_capacity(100_100);
    let p = 2048 * SCALE + SCALE / 2;
    let py = 1024 * SCALE + SCALE / 2;
    for offset in -16..=16 {
        // Canonical f32 clip coordinates with w=1 project exactly onto this Q12 grid.
        let clip = (2048 + offset) as f32 / 8_388_608.0;
        let screen = 2048.0 * (f64::from(clip) + 1.0);
        let x = (screen * f64::from(SCALE)) as i32;
        assert_eq!(f64::from(x) / f64::from(SCALE), screen);
        // This vertical segment fits the admitted 4096×2048 native viewport ceiling.
        cases.push([x, 0, x, AXIS / 2, p, py]);
        cases.push([x, AXIS / 2, x, 0, p, py]);
    }
    cases.extend_from_slice(&[
        [0, 0, AXIS, AXIS, p, p],
        [AXIS, AXIS, 0, 0, p, p],
        [0, p, AXIS, p, p, p],
        [AXIS, p, 0, p, p, p],
        [0, 0, AXIS, AXIS - 1, p, p],
        [0, 0, AXIS - 1, AXIS, p, p],
        [0, 0, AXIS, AXIS, p, p + 1],
        [0, 0, AXIS, AXIS, p, p - 1],
    ]);
    let mut random = 0xb153_37db_e975_28a1_u64;
    for _ in 0..100_000 {
        let mut next = || {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            (random % (AXIS as u64 + 1)) as i32
        };
        cases.push([next(), next(), next(), next(), next(), next()]);
    }
    let oracle = |c: [i32; 6]| {
        let [ax, ay, bx, by, px, py] = c.map(|v| f64::from(v) / f64::from(SCALE));
        let dx = bx - ax;
        let dy = by - ay;
        let edge = dx * (py - ay) - dy * (px - ax);
        let sign = if edge > 0.0 {
            1_i32
        } else if edge < 0.0 {
            -1
        } else {
            0
        };
        let inside = sign > 0 || (sign == 0 && (dy < 0.0 || (dy == 0.0 && dx > 0.0)));
        ((sign + 1) as u32) | if inside { 4 } else { 0 }
    };
    let expected: Vec<u32> = cases.iter().copied().map(oracle).collect();
    // This known inversion control demonstrates that the oracle comparison detects a wrong result.
    assert_ne!(expected[0], expected[1]);

    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: false,
        ..Default::default()
    }))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("q12-edge-prototype"),
        ..Default::default()
    }))?;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("q12-limb-edge"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("q12-limb-edge"),
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("q12-cases"),
        contents: bytemuck::cast_slice(&cases),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = (expected.len() * std::mem::size_of::<u32>()) as u64;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("q12-results"),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("q12-readback"),
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("q12-bindings"),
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
        pass.set_bind_group(0, &bindings, &[]);
        pass.dispatch_workgroups((cases.len() as u32).div_ceil(128), 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, size);
    let submission = queue.submit([encoder.finish()]);
    let (sender, receiver) = mpsc::sync_channel(1);
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |value| {
            let _ = sender.send(value);
        });
    device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(Duration::from_secs(60)),
    })?;
    receiver.recv_timeout(Duration::from_secs(1))??;
    let mapped = readback.slice(..).get_mapped_range()?;
    let got: &[u32] = bytemuck::cast_slice(&mapped);
    let mut mismatches = 0;
    for (index, (&actual, &want)) in got.iter().zip(&expected).enumerate() {
        if actual != want {
            if mismatches < 5 {
                eprintln!(
                    "mismatch {index} {:?}: got {actual}, want {want}",
                    cases[index]
                );
            }
            mismatches += 1;
        }
    }
    println!("adapter={:?}", adapter.get_info());
    println!(
        "q12_cases={} canonical_f32_vertical=66 explicit_tie_and_near=8 random=100000 mismatches={mismatches}",
        cases.len()
    );
    if mismatches != 0 {
        return Err("GPU predicate mismatches f64 oracle".into());
    }
    drop(mapped);
    readback.unmap();

    // Reversing the two products is a real shader mutation that the independent oracle must reject.
    let negative_shader = SHADER.replace(
        "let sign = ordering(left, right);",
        "let sign = ordering(right, left);",
    );
    assert_ne!(negative_shader, SHADER);
    let negative = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("q12-reversed-product-negative-control"),
        source: wgpu::ShaderSource::Wgsl(negative_shader.into()),
    });
    let negative_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("q12-reversed-product-negative-control"),
        layout: None,
        module: &negative,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let negative_bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("q12-negative-bindings"),
        layout: &negative_pipeline.get_bind_group_layout(0),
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
        pass.set_pipeline(&negative_pipeline);
        pass.set_bind_group(0, &negative_bindings, &[]);
        pass.dispatch_workgroups((cases.len() as u32).div_ceil(128), 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, size);
    let submission = queue.submit([encoder.finish()]);
    let (sender, receiver) = mpsc::sync_channel(1);
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |value| {
            let _ = sender.send(value);
        });
    device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(Duration::from_secs(60)),
    })?;
    receiver.recv_timeout(Duration::from_secs(1))??;
    let mapped = readback.slice(..).get_mapped_range()?;
    let negative: &[u32] = bytemuck::cast_slice(&mapped);
    let rejected = negative
        .iter()
        .zip(&expected)
        .filter(|(got, want)| got != want)
        .count();
    println!("reversed_product_negative_control_mismatches={rejected}");
    if rejected == 0 {
        return Err("negative shader control was not rejected".into());
    }
    Ok(())
}

#[cfg(not(all(feature = "gpu", target_os = "macos")))]
fn main() {
    eprintln!("requires macOS and the gpu feature");
}
