//! Executed Metal diagnostics for native 3D geometry, depth, alpha and actual shadow maps.
#![cfg(all(feature = "gpu", target_os = "macos"))]
use rve_render::scene3d::gpu::*;
use std::{sync::mpsc, time::Duration};

fn vertex(x: f32, y: f32, z: f32, alpha: f32) -> GpuVertex3d {
    GpuVertex3d {
        clip: [x, y, z, 1.0],
        view_position: [0.0, 0.0, -1.0, 0.0],
        view_normal: [0.0, 0.0, 1.0, 0.0],
        linear_vertex_rgba: [1.0, 1.0, 1.0, alpha],
        shadow_clip: [x, y, 0.75, 1.0],
    }
}

fn quad(left: f32, right: f32, depth: f32, alpha: f32) -> [GpuVertex3d; 6] {
    [
        vertex(left, -1.0, depth, alpha),
        vertex(right, -1.0, depth, alpha),
        vertex(left, 1.0, depth, alpha),
        vertex(right, -1.0, depth, alpha),
        vertex(right, 1.0, depth, alpha),
        vertex(left, 1.0, depth, alpha),
    ]
}

fn draw(start: u32, rgb: [f32; 3], alpha: GpuAlpha3d, receives_shadow: bool) -> GpuDraw3d {
    GpuDraw3d {
        // Each six-vertex quad in these diagnostic inputs is a separate authored object.
        object_id: start / 6 + 1,
        first_vertex: start,
        vertex_count: 6,
        material: GpuMaterial3d {
            normal_scale: 1.0,
            pbr: None,
            emissive_rgb: [0.0; 3],
            style: [0.0, 0.0, 8.0, 0.0],
            optics: [0.0, 1.5],
            linear_base_rgba: [rgb[0], rgb[1], rgb[2], 1.0],
            diffuse: 1.0,
            specular_rgb: [0.0; 3],
            shininess: 1.0,
            alpha,
        },
        receives_shadow,
        winding_reversed: false,
        cull_back: true,
    }
}

fn run(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &GpuNative3d,
    input: &GpuInput3d<'_>,
) -> Vec<[f32; 4]> {
    let encoded = renderer
        .encode(
            device,
            input,
            GpuHeadroom3d {
                owned_bytes: 1024 * 1024 * 1024,
                metadata_bytes: 128 * 1024 * 1024,
            },
        )
        .unwrap();
    let size = u64::from(input.size[0]) * u64::from(input.size[1]) * 16;
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test-only 3d readback"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut copy = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("test-only 3d copy"),
    });
    copy.copy_buffer_to_buffer(encoded.viewport.output(), 0, &staging, 0, size);
    // Production composition consumes the GPU buffer directly; this extra readback is diagnostic only.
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
    let data = staging.slice(..).get_mapped_range().unwrap();
    let result = data
        .chunks_exact(16)
        .map(|pixel| {
            std::array::from_fn(|i| f32::from_le_bytes(pixel[i * 4..i * 4 + 4].try_into().unwrap()))
        })
        .collect();
    drop(data);
    staging.unmap();
    result
}

#[test]
fn real_metal_depth_mask_and_shadow() {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        ..Default::default()
    }))
    .unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("native-3d-test"),
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .unwrap();
    eprintln!("actual Metal adapter: {:?}", adapter.get_info());
    let renderer = GpuNative3d::new(&device, &adapter).unwrap();
    alpha_arithmetic_oracle(&device, &queue);
    alpha_mask_boundary_controls(&device, &queue, &renderer);
    let mut vertices = Vec::new();
    vertices.extend(quad(-1.0, 1.0, 0.25, 1.0));
    vertices.extend(quad(-1.0, 1.0, 0.75, 1.0));
    let draws = [
        draw(0, [0.0, 0.0, 1.0], GpuAlpha3d::Opaque, false),
        draw(6, [1.0, 0.0, 0.0], GpuAlpha3d::Opaque, false),
    ];
    let passes = [GpuPass3d {
        vertices: &vertices,
        draws: &draws,
    }];
    let mut input = GpuInput3d {
        lens_offsets: [[0.0; 2]; 4],
        post_process_dof: None,
        outline_strength: 0.0,
        atmosphere: None,
        environment: None,
        size: [4, 4],
        clear_linear_rgba: [0.0; 4],
        ambient_rgb: [1.0; 3],
        lights: &[],
        camera_passes: &passes,
        shadow: None,
    };
    let pixels = run(&device, &queue, &renderer, &input);
    assert!(
        pixels.iter().all(|p| *p == [0.0, 0.0, 1.0, 1.0]),
        "near blue triangle must occlude later far red: {pixels:?}"
    );

    // The nearer masked geometry contributes neither color nor depth; farther red must remain visible.
    let masked_vertices = [quad(-1.0, 1.0, 0.25, 0.0), quad(-1.0, 1.0, 0.75, 1.0)].concat();
    let masked_draws = [
        draw(0, [0.0, 0.0, 1.0], GpuAlpha3d::Mask { cutoff: 0.5 }, false),
        draws[1],
    ];
    let masked_pass = [GpuPass3d {
        vertices: &masked_vertices,
        draws: &masked_draws,
    }];
    input.camera_passes = &masked_pass;
    let pixels = run(&device, &queue, &renderer, &input);
    assert!(
        pixels.iter().all(|p| *p == [1.0, 0.0, 0.0, 1.0]),
        "alpha discard must precede depth: {pixels:?}"
    );

    // A real half-width caster writes a depth map; an illuminated receiver samples its own light-space coordinate.
    let receiver = quad(-1.0, 1.0, 0.75, 1.0);
    let receiver_draws = [draw(0, [1.0; 3], GpuAlpha3d::Opaque, true)];
    let receiver_pass = [GpuPass3d {
        vertices: &receiver,
        draws: &receiver_draws,
    }];
    let caster = quad(-1.0, 0.0, 0.25, 1.0);
    let caster_draws = [draw(0, [1.0; 3], GpuAlpha3d::Opaque, false)];
    let lights = [GpuLight3d {
        emitter: None,
        view_direction: [0.0, 0.0, 1.0],
        linear_rgb: [1.0; 3],
        intensity: 1.0,
    }];
    input.camera_passes = &receiver_pass;
    input.ambient_rgb = [0.0; 3];
    input.lights = &lights;
    input.shadow = Some(GpuShadow3d {
        pass: GpuPass3d {
            vertices: &caster,
            draws: &caster_draws,
        },
        resolution: 4,
        bias_ndc: 0.0,
        pcf3: false,
        light_index: 0,
    });
    let pixels = run(&device, &queue, &renderer, &input);
    assert_eq!(pixels[4], [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(pixels[7], [1.0, 1.0, 1.0, 1.0]);

    // At interior receiver pixels the 3×3 taps span two shadowed columns versus one lit column.
    let mut pcf = input.shadow.unwrap();
    pcf.pcf3 = true;
    input.shadow = Some(pcf);
    let pcf_pixels = run(&device, &queue, &renderer, &input);
    assert!((pcf_pixels[5][0] - 1.0 / 3.0).abs() < 0.001);
    assert!((pcf_pixels[6][0] - 2.0 / 3.0).abs() < 0.001);

    // A fully transparent alpha-masked caster cannot write even the shadow depth attachment.
    let transparent_caster = quad(-1.0, 0.0, 0.25, 0.0);
    let transparent_draw = [draw(0, [1.0; 3], GpuAlpha3d::Mask { cutoff: 0.5 }, false)];
    input.shadow = Some(GpuShadow3d {
        pass: GpuPass3d {
            vertices: &transparent_caster,
            draws: &transparent_draw,
        },
        pcf3: false,
        ..pcf
    });
    let transparent_pixels = run(&device, &queue, &renderer, &input);
    assert_eq!(transparent_pixels[4], [1.0; 4]);

    // Independent perspective oracle: screen barycentrics at (0,0) are (3/4,1/8,1/8).
    // Reciprocal W is (1,1/2,1/4), so the varying red value is (1/16)/(27/32) = 2/27.
    let mut foreshortened = [
        vertex(-1.0, 1.0, 0.0, 1.0),
        vertex(1.0, 1.0, 1.0, 1.0),
        vertex(-1.0, -1.0, 0.5, 1.0),
    ];
    foreshortened[0].linear_vertex_rgba = [0.0, 0.0, 0.0, 1.0];
    foreshortened[1].clip = [2.0, 2.0, 2.0, 2.0];
    foreshortened[1].linear_vertex_rgba = [1.0, 0.0, 0.0, 1.0];
    foreshortened[2].clip = [-4.0, -4.0, 2.0, 4.0];
    foreshortened[2].linear_vertex_rgba = [0.0, 0.0, 0.0, 1.0];
    let mut triangle_draw = draw(0, [1.0; 3], GpuAlpha3d::Opaque, false);
    triangle_draw.vertex_count = 3;
    triangle_draw.cull_back = false;
    let triangle_draws = [triangle_draw];
    let triangle_pass = [GpuPass3d {
        vertices: &foreshortened,
        draws: &triangle_draws,
    }];
    input.camera_passes = &triangle_pass;
    input.ambient_rgb = [1.0; 3];
    input.lights = &[];
    input.shadow = None;
    let pixels = run(&device, &queue, &renderer, &input);
    // Metal may differ from the analytic value by one binary16 step after interpolation/attachment
    // conversion. This independently distinguishes perspective interpolation from affine 1/8.
    assert!(
        (pixels[0][0] - 2.0 / 27.0).abs() <= 1.0 / 16_384.0,
        "{pixels:?}"
    );
    assert!((pixels[0][0] - 1.0 / 8.0).abs() > 0.04);
    assert_eq!(&pixels[0][1..], &[0.0, 0.0, 1.0]);
    #[cfg(feature = "gpu-canonical-raster")]
    canonical_ordered_coverage_parity(&device, &queue, &renderer);
}

#[cfg(feature = "gpu-canonical-raster")]
fn canonical_ordered_coverage_parity(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &GpuNative3d,
) {
    use rve_render::scene3d::raster::RasterTriangle3d;
    // The production encoder receives exact half-pixel edges, ties and adjacent float depths.
    let raw = [
        ([[0.5, 0.5], [30.5, 0.5], [0.5, 30.5]], [0.5, 0.5, 0.5]),
        ([[30.5, 30.5], [0.5, 30.5], [30.5, 0.5]], [0.5, 0.5, 0.5]),
        ([[3.5, 3.5], [28.5, 5.5], [12.5, 29.5]], [0.25, 0.75, 0.5]),
        ([[3.5, 3.5], [28.5, 5.5], [12.5, 29.5]], [0.25, 0.75, 0.5]),
        ([[28.5, 5.5], [3.5, 3.5], [12.5, 29.5]], [0.25, 0.25, 0.25]),
        (
            [[1.5, 16.5], [30.5, 16.5], [15.5, 1.5]],
            [f32::from_bits(0.5f32.to_bits() - 1), 0.5, 0.5],
        ),
        (
            [[1.5, 16.5], [15.5, 1.5], [30.5, 16.5]],
            [f32::from_bits(0.5f32.to_bits() + 1), 0.5, 0.5],
        ),
    ];
    let triangles: Vec<[GpuVertex3d; 3]> = raw
        .into_iter()
        .map(|(points, depths)| {
            std::array::from_fn(|i| {
                vertex(
                    points[i][0] / 16.0 - 1.0,
                    1.0 - points[i][1] / 16.0,
                    depths[i],
                    1.0,
                )
            })
        })
        .collect();
    for order in [
        [0, 1, 2, 3, 4, 5, 6],
        [6, 5, 4, 3, 2, 1, 0],
        [2, 0, 5, 3, 1, 6, 4],
    ] {
        let mut vertices = Vec::new();
        let mut draws = Vec::new();
        let mut references = Vec::new();
        for (index, id) in order.into_iter().enumerate() {
            let triangle = triangles[id];
            vertices.extend(triangle);
            let mut descriptor = draw(
                index as u32 * 3,
                [
                    f32::from(u8::from(((id + 1) & 1) != 0)),
                    f32::from(u8::from(((id + 1) & 2) != 0)),
                    f32::from(u8::from(((id + 1) & 4) != 0)),
                ],
                GpuAlpha3d::Opaque,
                false,
            );
            descriptor.vertex_count = 3;
            descriptor.cull_back = false;
            draws.push(descriptor);
            references.push(
                RasterTriangle3d::new(triangle.map(|v| v.raster_vertex()), [32, 32], false, false)
                    .unwrap()
                    .unwrap(),
            );
        }
        let passes = [GpuPass3d {
            vertices: &vertices,
            draws: &draws,
        }];
        let input = GpuInput3d {
            lens_offsets: [[0.0; 2]; 4],
            post_process_dof: None,
            outline_strength: 0.0,
            atmosphere: None,
            environment: None,
            size: [32, 32],
            clear_linear_rgba: [0.0; 4],
            ambient_rgb: [1.0; 3],
            lights: &[],
            camera_passes: &passes,
            shadow: None,
        };
        let pixels = run(device, queue, renderer, &input);
        for y in 0..32 {
            for x in 0..32 {
                let mut depth = 1.0;
                let mut expected = [0.0; 4];
                for (triangle, draw) in references.iter().zip(&draws) {
                    if let Some(fragment) = triangle.sample(x, y)
                        && fragment.depth <= depth
                    {
                        depth = fragment.depth;
                        expected = draw.material.linear_base_rgba;
                    }
                }
                assert_eq!(
                    pixels[(y * 32 + x) as usize],
                    expected,
                    "order {order:?}, pixel {x},{y}"
                );
            }
        }
    }
}

fn alpha_arithmetic_oracle(device: &wgpu::Device, queue: &wgpu::Queue) {
    use wgpu::util::DeviceExt;
    // Exercise actual shared production WGSL against native CPU f32 rounding and comparisons.
    let mut cases = Vec::<[u32; 8]>::new();
    let boundaries = [
        0u32,
        0x8000_0000,
        1,
        2,
        3,
        5,
        0x007f_fffd,
        0x007f_fffe,
        0x007f_ffff,
        0x0080_0000,
        0x0080_0001,
        0x0080_0003,
        0.1f32.to_bits(),
        0.3f32.to_bits(),
        0.5f32.to_bits(),
        // These values produce both nearest-even tie directions and a rounded exponent carry.
        0x3f00_0001,
        0x3f00_0003,
        0.75f32.to_bits(),
        0x3f7f_fffe,
        0x3f7f_ffff,
        1.0f32.to_bits(),
    ];
    let mut append = |a: u32, b: u32, c: u32, exponent: u32| {
        let scale = f32::from_bits((exponent + 127) << 23);
        let scaled = f32::from_bits(b) * scale;
        assert!(scaled.is_finite());
        cases.push([a, b, c, 0, scaled.to_bits(), exponent, 0, 0]);
    };
    for &a in &boundaries {
        for &b in &boundaries {
            let product = (f32::from_bits(a) * f32::from_bits(b)).to_bits() & 0x7fff_ffff;
            for cutoff in [
                product.saturating_sub(1),
                product,
                (product + 1).min(0x3f80_0000),
            ] {
                for exponent in [24, 55, 60, 94, 126] {
                    append(a, b, cutoff, exponent);
                }
            }
        }
    }
    let mut state = 0x13a4_87cdu32;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };
    for index in 0..65_536 {
        let a = next() % 0x3f80_0001;
        let b = next() % 0x3f80_0001;
        let c = next() % 0x3f80_0001;
        append(a, b, c, 24 + index % 103);
    }
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("alpha-oracle-input"),
        contents: bytemuck::cast_slice(&cases),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = cases.len() as u64 * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("alpha-oracle-output"),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("alpha-oracle-readback"),
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let source = format!(
        "{}\n{}",
        include_str!("../src/scene3d/gpu_alpha.wgsl"),
        r#"
struct AlphaCase { args:vec4<u32>, scale:vec4<u32> }
@group(0) @binding(0) var<storage,read> alpha_cases:array<AlphaCase>;
@group(0) @binding(1) var<storage,read_write> alpha_results:array<vec4<u32>>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id:vec3<u32>) {
    let i=id.x;
    if i>=arrayLength(&alpha_cases) { return; }
    let a=alpha_cases[i];
    alpha_results[i]=vec4<u32>(alpha_product_bits(a.args.x,a.args.y),
        select(0u,1u,alpha_below_cutoff(a.args.x,a.args.y,a.args.z)),
        alpha_unscale_bits(a.scale.x,a.scale.y),0u);
}"#
    );
    let rounding = "guard&&(sticky||(quotient&1u)!=0u)";
    assert!(source.contains(rounding));
    for negative_control in [false, true] {
        // Disable only rounding in the control; the production functions and all inputs otherwise match.
        let selected = if negative_control {
            source.replace(rounding, "false")
        } else {
            source.clone()
        };
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("production-alpha-oracle"),
            source: wgpu::ShaderSource::Wgsl(selected.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("alpha-oracle"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("alpha-oracle-binding"),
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
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &binding, &[]);
            pass.dispatch_workgroups((cases.len() as u32).div_ceil(64), 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, size);
        let submission = queue.submit([encoder.finish()]);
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
        let data = staging.slice(..).get_mapped_range().unwrap();
        let mut differences = 0usize;
        for (index, (case, result)) in cases.iter().zip(data.chunks_exact(16)).enumerate() {
            let actual: [u32; 4] = std::array::from_fn(|i| {
                u32::from_le_bytes(result[i * 4..i * 4 + 4].try_into().unwrap())
            });
            let product = f32::from_bits(case[0]) * f32::from_bits(case[1]);
            let expected = [
                product.to_bits() & 0x7fff_ffff,
                u32::from(product < f32::from_bits(case[2])),
                case[1] & 0x7fff_ffff,
                0,
            ];
            if negative_control {
                differences += usize::from(actual != expected);
            } else {
                assert_eq!(actual, expected, "alpha case {index}: {case:x?}");
            }
        }
        if negative_control {
            assert!(
                differences > 0,
                "rounding-disabled control did not observe rounding"
            );
            eprintln!(
                "rounding-disabled alpha control: {differences}/{} cases differ",
                cases.len()
            );
        } else {
            eprintln!("shared alpha arithmetic: {} cases passed", cases.len());
        }
        drop(data);
        staging.unmap();
    }
}

fn alpha_mask_boundary_controls(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &GpuNative3d,
) {
    // Constant alpha must survive or discard identically even at the admitted clip-W extremes.
    let alphas = [
        0u32,
        1,
        0x007f_ffff,
        0x0080_0000,
        0.1f32.to_bits(),
        0.37f32.to_bits(),
        1.0f32.to_bits(),
    ];
    let minimum = 2.0f32.powi(-32);
    let maximum = 2.0f32.powi(32);
    let mut camera_cases = 0;
    for ws in [
        [1.0, 1.0, 1.0],
        [0.75, 1.25, 2.5],
        [minimum, 1.0, maximum],
        [minimum, minimum, minimum],
        [maximum, maximum, maximum],
    ] {
        for alpha_bits in alphas {
            for base in [0.1f32, 1.0] {
                let alpha = f32::from_bits(alpha_bits);
                let product = (base * alpha).to_bits();
                for cutoff_bits in [
                    product.saturating_sub(1),
                    product,
                    (product + 1).min(0x3f80_0000),
                ] {
                    let mut vertices = quad(-1.0, 1.0, 0.5, alpha);
                    for (index, vertex) in vertices.iter_mut().enumerate() {
                        let w = ws[index % 3];
                        for component in &mut vertex.clip[..3] {
                            *component *= w;
                        }
                        vertex.clip[3] = w;
                    }
                    let cutoff = f32::from_bits(cutoff_bits);
                    let mut descriptor = draw(0, [1.0; 3], GpuAlpha3d::Mask { cutoff }, false);
                    descriptor.material.linear_base_rgba[3] = base;
                    let draws = [descriptor];
                    let passes = [GpuPass3d {
                        vertices: &vertices,
                        draws: &draws,
                    }];
                    let input = GpuInput3d {
                        lens_offsets: [[0.0; 2]; 4],
                        post_process_dof: None,
                        outline_strength: 0.0,
                        atmosphere: None,
                        environment: None,
                        size: [4, 4],
                        clear_linear_rgba: [0.0; 4],
                        ambient_rgb: [1.0; 3],
                        lights: &[],
                        camera_passes: &passes,
                        shadow: None,
                    };
                    let pixels = run(device, queue, renderer, &input);
                    camera_cases += 1;
                    let expected = if base * alpha < cutoff {
                        [0.0; 4]
                    } else {
                        [1.0; 4]
                    };
                    assert!(
                        pixels.iter().all(|pixel| *pixel == expected),
                        "alpha {alpha_bits:x}, base {base}, cutoff {cutoff_bits:x}, W {ws:?}: {pixels:?}"
                    );
                }
            }
        }
    }
    eprintln!("alpha camera/clip-W boundary controls: {camera_cases} cases passed");
    // The same subnormal predicate must also decide actual caster-depth writes.
    let receiver = quad(-1.0, 1.0, 0.75, 1.0);
    let receiver_draws = [draw(0, [1.0; 3], GpuAlpha3d::Opaque, true)];
    let passes = [GpuPass3d {
        vertices: &receiver,
        draws: &receiver_draws,
    }];
    let caster = quad(-1.0, 1.0, 0.25, 1e-40);
    let lights = [GpuLight3d {
        emitter: None,
        view_direction: [0.0, 0.0, 1.0],
        linear_rgb: [1.0; 3],
        intensity: 1.0,
    }];
    for cutoff in [1e-39f32, 1e-40] {
        let caster_draws = [draw(0, [1.0; 3], GpuAlpha3d::Mask { cutoff }, false)];
        let input = GpuInput3d {
            lens_offsets: [[0.0; 2]; 4],
            post_process_dof: None,
            outline_strength: 0.0,
            atmosphere: None,
            environment: None,
            size: [4, 4],
            clear_linear_rgba: [0.0; 4],
            ambient_rgb: [0.0; 3],
            lights: &lights,
            camera_passes: &passes,
            shadow: Some(GpuShadow3d {
                pass: GpuPass3d {
                    vertices: &caster,
                    draws: &caster_draws,
                },
                resolution: 4,
                bias_ndc: 0.0,
                pcf3: false,
                light_index: 0,
            }),
        };
        let pixels = run(device, queue, renderer, &input);
        let expected = if 1e-40f32 < cutoff {
            [1.0; 4]
        } else {
            [0.0, 0.0, 0.0, 1.0]
        };
        assert!(
            pixels.iter().all(|pixel| *pixel == expected),
            "caster cutoff {cutoff:e}: {pixels:?}"
        );
    }
}
