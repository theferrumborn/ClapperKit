//! Compare the production canonical f32-to-f64 bit widening against Rust on Metal.
#[cfg(all(feature = "gpu", target_os = "macos"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{sync::mpsc, time::Duration};
    use wgpu::util::DeviceExt;

    let mut cases = vec![
        0,
        0x8000_0000,
        1,
        0x8000_0001,
        0x007f_ffff,
        0x807f_ffff,
        0x0080_0000,
        0x8080_0000,
        0x7f7f_ffff,
        0xff7f_ffff,
    ];
    // Exercise every exponent, signs, boundary mantissas and reproducible random encodings.
    for exponent in 0..=254u32 {
        for mantissa in [0, 1, 0x155555, 0x3fffff, 0x7ffffe, 0x7fffff] {
            let bits = exponent << 23 | mantissa;
            cases.extend([bits, bits | 0x8000_0000]);
        }
    }
    let mut state = 0x76d2_a91bu32;
    for _ in 0..200_000 {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        if state & 0x7f80_0000 != 0x7f80_0000 {
            cases.push(state);
        }
    }
    let expected: Vec<u64> = cases
        .iter()
        .map(|&bits| f64::from(f32::from_bits(bits)).to_bits())
        .collect();
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(descriptor);
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
    // Store test inputs at the actual 39-word descriptor stride and 42 packed slots.
    let mut packed = vec![0u32; 2 + cases.len().div_ceil(42) * 78];
    packed[0] = 39;
    for (index, bits) in cases.iter().enumerate() {
        packed[2 + (index / 42) * 78 + 34 + index % 42] = *bits;
    }
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("attribute-widen-input"),
        contents: bytemuck::cast_slice(&packed),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = (cases.len() * 8) as u64;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("attribute-widen-output"),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("attribute-widen-readback"),
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let shader = include_str!("../src/scene3d/gpu_canonical.wgsl");
    // Compile the exact production conversion function, not an independently rewritten approximation.
    let function = shader
        .split("fn finite32_to64(")
        .nth(1)
        .ok_or("missing production function")?
        .split("\nfn negated_vector")
        .next()
        .ok_or("missing function terminator")?;
    let accessor = shader
        .split("fn attribute_bits(")
        .nth(1)
        .ok_or("missing attribute accessor")?
        .split("\n// Convert any finite")
        .next()
        .ok_or("missing accessor terminator")?;
    let source = format!(
        "struct CanonicalTriangle3d {{ base:u32 }}\n@group(0) @binding(0) var<storage,read> canonical_words:array<vec2<u32>>;\nfn triangle_word(triangle:CanonicalTriangle3d,index:u32)->vec2<u32> {{ return canonical_words[triangle.base+index]; }}\nfn attribute_bits({accessor}\nfn finite32_to64({function}\n@group(0) @binding(1) var<storage,read_write> dst:array<vec2<u32>>;\n@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id:vec3<u32>) {{ if id.x<{}u {{ dst[id.x]=finite32_to64(attribute_bits(CanonicalTriangle3d(1u+(id.x/42u)*39u),id.x%42u)); }} }}",
        cases.len()
    );
    let run =
        |source: &str, input: &wgpu::Buffer| -> Result<Vec<u64>, Box<dyn std::error::Error>> {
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
            let mut commands =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            {
                let mut pass = commands.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &bind, &[]);
                pass.dispatch_workgroups((cases.len() as u32).div_ceil(64), 1, 1);
            }
            commands.copy_buffer_to_buffer(&output, 0, &readback, 0, size);
            let submission = queue.submit([commands.finish()]);
            let (sender, receiver) = mpsc::sync_channel(1);
            readback
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |status| {
                    let _ = sender.send(status);
                });
            device.poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(120)),
            })?;
            receiver.recv_timeout(Duration::from_secs(1))??;
            let mapped = readback.slice(..).get_mapped_range()?;
            let words = bytemuck::cast_slice::<u8, u32>(&mapped);
            let values = words
                .chunks_exact(2)
                .map(|w| u64::from(w[0]) | u64::from(w[1]) << 32)
                .collect();
            drop(mapped);
            readback.unmap();
            Ok(values)
        };
    let actual = run(&source, &input)?;
    let mismatches = actual.iter().zip(&expected).filter(|(a, b)| a != b).count();
    println!(
        "adapter={:?} finite_cases={} mismatches={mismatches}",
        adapter.get_info(),
        cases.len()
    );
    if mismatches != 0 {
        return Err("production widening does not match Rust".into());
    }
    // Exercise the compact unlit color slots with the exact same production accessor.
    let mut compact = vec![0u32; 2 + cases.len().div_ceil(12) * 46];
    compact[0] = 23;
    for (index, bits) in cases.iter().enumerate() {
        compact[2 + (index / 12) * 46 + 34 + index % 12] = *bits;
    }
    let compact_input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("unlit-attribute-widen-input"),
        contents: bytemuck::cast_slice(&compact),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let compact_source = source
        .replace("(id.x/42u)*39u", "(id.x/12u)*23u")
        .replace("id.x%42u", "id.x%12u+18u");
    if compact_source == source {
        return Err("compact probe mutation did not apply".into());
    }
    let compact_actual = run(&compact_source, &compact_input)?;
    let compact_mismatches = compact_actual
        .iter()
        .zip(&expected)
        .filter(|(a, b)| a != b)
        .count();
    println!(
        "compact_finite_cases={} mismatches={compact_mismatches}",
        cases.len()
    );
    if compact_mismatches != 0 {
        return Err("compact widening does not match Rust".into());
    }
    // The compact oracle must catch a wrong attribute-base calculation.
    let bad_compact = compact_source.replace("index-18u", "index-17u");
    if bad_compact == compact_source {
        return Err("compact negative-control mutation did not apply".into());
    }
    let rejected = run(&bad_compact, &compact_input)?
        .iter()
        .zip(&expected)
        .filter(|(a, b)| a != b)
        .count();
    println!("compact_slot_negative_mismatches={rejected}");
    if rejected == 0 {
        return Err("compact negative control unexpectedly passed".into());
    }
    // A broken subnormal exponent must be detected by this very same oracle.
    let altered = source.replace("exponent=i32(high)-149", "exponent=i32(high)-148");
    if altered == source {
        return Err("negative-control mutation did not apply".into());
    }
    let negative = run(&altered, &input)?;
    let rejected = negative
        .iter()
        .zip(&expected)
        .filter(|(a, b)| a != b)
        .count();
    println!("subnormal_negative_mismatches={rejected}");
    if rejected == 0 {
        return Err("negative control unexpectedly passed".into());
    }
    // Swapping every packed pair must also be detected, including across triangle boundaries.
    let altered = source.replace("(index&1u)!=0u", "(index&1u)==0u");
    if altered == source {
        return Err("slot-order negative-control mutation did not apply".into());
    }
    let negative = run(&altered, &input)?;
    let rejected = negative
        .iter()
        .zip(&expected)
        .filter(|(a, b)| a != b)
        .count();
    println!("slot_order_negative_mismatches={rejected}");
    if rejected == 0 {
        return Err("slot-order negative control unexpectedly passed".into());
    }
    Ok(())
}
#[cfg(not(all(feature = "gpu", target_os = "macos")))]
fn main() {
    eprintln!("requires macOS and gpu feature");
}
