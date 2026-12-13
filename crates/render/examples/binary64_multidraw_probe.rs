//! Multi-draw hardware depth research probe, not production rasterization.
#[cfg(feature = "gpu")]
#[path = "binary64/device.rs"]
mod device;
#[cfg(feature = "gpu")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use rve_render::scene3d::raster::{RasterTriangle3d, RasterVertex3d};
    use std::{sync::mpsc, time::Duration};
    use wgpu::util::DeviceExt;
    const W: u32 = 32;
    // Exact half-integer pixel boundaries, both windings and coincident near/tied layers.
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
    let mut records = Vec::<[u32; 24]>::new();
    let mut references = Vec::new();
    for (points, depths) in raw {
        let vertices = std::array::from_fn(|i| RasterVertex3d::<0> {
            clip: [
                (points[i][0] / 16.0 - 1.0) as f32,
                (1.0 - points[i][1] / 16.0) as f32,
                depths[i],
                1.0,
            ],
            attributes: [],
        });
        let tri = RasterTriangle3d::new(vertices, [W, W], false, false)?.ok_or("degenerate")?;
        let mut case = [0.0f64; 12];
        for i in 0..3 {
            // Reproduce the exact clip-to-screen order used by the CPU reference.
            case[2 * i] = f64::from(W) * (f64::from(vertices[i].clip[0]) + 1.0) * 0.5;
            case[2 * i + 1] = f64::from(W) * (1.0 - f64::from(vertices[i].clip[1])) * 0.5;
            case[8 + i] = f64::from(vertices[i].clip[2]);
        }
        let mut words = [0u32; 24];
        for (pair, value) in words.chunks_exact_mut(2).zip(case) {
            let b = value.to_bits();
            pair[0] = b as u32;
            pair[1] = (b >> 32) as u32;
        }
        records.push(words);
        references.push(tri);
    }
    let centers: Vec<[u32; 4]> = (0..W * W)
        .map(|i| {
            let x = (f64::from(i % W) + 0.5).to_bits();
            let y = (f64::from(i / W) + 0.5).to_bits();
            [x as u32, (x >> 32) as u32, y as u32, (y >> 32) as u32]
        })
        .collect();
    let callable = |source: &str, name: &str| {
        let (prefix, body) = source.split_once("@compute @workgroup_size(64)").unwrap();
        let prefix = prefix
            .lines()
            .filter(|line| !line.starts_with("@group"))
            .collect::<Vec<_>>()
            .join("\n");
        let body = body
            .split_once("    let bits = input[i];")
            .unwrap()
            .1
            .replace("output[i] = ", "return ")
            .replace("; return;", ";")
            .replace(";\n        return;", ";");
        format!("{prefix}\nfn {name}(bits:vec4<u32>)->vec2<u32> {{ {body}\n")
    };
    let shader = format!(
        "{}\n{}\n{}\n{}",
        callable(include_str!("binary64_add_probe.wgsl"), "fadd"),
        callable(include_str!("binary64_multiply_probe.wgsl"), "fmul"),
        callable(include_str!("binary64_divide_probe.wgsl"), "fdiv"),
        include_str!("binary64_multidraw_probe.wgsl")
    );
    let (adapter, device, queue) = device::open("binary64-multidraw")?;
    let buffer = |label, bytes: &[u8]| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytes,
            usage: wgpu::BufferUsages::STORAGE,
        })
    };
    let data = buffer("triangles", bytemuck::cast_slice(&records));
    let grid = buffer("pixel-centers", bytemuck::cast_slice(&centers));
    let run = |order: &[usize],
               compare: wgpu::CompareFunction,
               inclusive: bool|
     -> Result<(Vec<u32>, Vec<u32>), Box<dyn std::error::Error>> {
        let source = if inclusive {
            shader
                .replace("&& !top_left(", "&& false && !top_left(")
                .replace("&&!top_left(", "&&false&&!top_left(")
        } else {
            shader.clone()
        };
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("multidraw-shader"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let target = Some(wgpu::ColorTargetState {
            format: wgpu::TextureFormat::Rgba8Uint,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("multidraw"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(compare),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[target.clone(), target],
            }),
            multiview_mask: None,
            cache: None,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: data.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: grid.as_entire_binding(),
                },
            ],
        });
        let texture = |format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: W,
                    height: W,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let owner = texture(
            wgpu::TextureFormat::Rgba8Uint,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let bits = texture(
            wgpu::TextureFormat::Rgba8Uint,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let depth = texture(
            wgpu::TextureFormat::Depth32Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let size = 256u64 * u64::from(W);
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: size * 2,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let views = [
                owner.create_view(&Default::default()),
                bits.create_view(&Default::default()),
            ];
            let att = views.each_ref().map(|view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })
            });
            let dv = depth.create_view(&Default::default());
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &att,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &dv,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            // Separate draw calls deliberately exercise depth persistence and draw order.
            for &triangle in order {
                pass.draw(0..3, triangle as u32..triangle as u32 + 1);
            }
        }
        for (idx, tex) in [&owner, &bits].into_iter().enumerate() {
            enc.copy_texture_to_buffer(
                tex.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &staging,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: size * idx as u64,
                        bytes_per_row: Some(256),
                        rows_per_image: Some(W),
                    },
                },
                wgpu::Extent3d {
                    width: W,
                    height: W,
                    depth_or_array_layers: 1,
                },
            );
        }
        let submission = queue.submit([enc.finish()]);
        let (tx, rx) = mpsc::sync_channel(1);
        staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(Duration::from_secs(120)),
        })?;
        rx.recv_timeout(Duration::from_secs(1))??;
        let mapped = staging.slice(..).get_mapped_range()?;
        let mut owners = vec![];
        let mut depths = vec![];
        for y in 0..W as usize {
            for x in 0..W as usize {
                let pos = y * 256 + x * 4;
                owners.push(u32::from(mapped[pos]));
                depths.push(u32::from_le_bytes(
                    mapped[size as usize + pos..size as usize + pos + 4].try_into()?,
                ));
            }
        }
        drop(mapped);
        staging.unmap();
        Ok((owners, depths))
    };
    let orders = [
        vec![0, 1, 2, 3, 4, 5, 6],
        vec![6, 5, 4, 3, 2, 1, 0],
        vec![0, 1, 2, 3],
    ];
    let mut pixels = 0usize;
    let mut less_mismatch = 0usize;
    let mut edge_mismatch = 0usize;
    for order in &orders {
        let mut expected_owner = vec![0u32; (W * W) as usize];
        let mut expected_depth = vec![0u32; (W * W) as usize];
        let mut depth = vec![1.0f32; (W * W) as usize];
        for &i in order {
            for y in 0..W {
                for x in 0..W {
                    if let Some(pixel) = references[i].sample(x, y) {
                        let at = (y * W + x) as usize;
                        if pixel.depth <= depth[at] {
                            depth[at] = pixel.depth;
                            expected_owner[at] = i as u32 + 1;
                            expected_depth[at] = pixel.depth.to_bits();
                        }
                    }
                }
            }
        }
        let actual = run(order, wgpu::CompareFunction::LessEqual, false)?;
        let bad = actual
            .0
            .iter()
            .zip(&expected_owner)
            .zip(actual.1.iter().zip(&expected_depth))
            .filter(|((a, b), (c, d))| a != b || c != d)
            .count();
        println!("order={order:?} pixels={} mismatches={bad}", W * W);
        if bad != 0 {
            return Err("hardware multi-draw mismatch".into());
        }
        pixels += (W * W) as usize;
        let less = run(order, wgpu::CompareFunction::Less, false)?;
        less_mismatch += less
            .0
            .iter()
            .zip(&expected_owner)
            .filter(|(a, b)| a != b)
            .count();
        let inclusive = run(order, wgpu::CompareFunction::LessEqual, true)?;
        edge_mismatch += inclusive
            .0
            .iter()
            .zip(&expected_owner)
            .filter(|(a, b)| a != b)
            .count();
    }
    println!(
        "adapter={:?} draws={} checked_pixels={pixels} less_negative={less_mismatch} inclusive_negative={edge_mismatch}",
        adapter.get_info(),
        records.len()
    );
    if less_mismatch == 0 || edge_mismatch == 0 {
        return Err("negative control failed to detect a fault".into());
    }
    Ok(())
}
#[cfg(not(feature = "gpu"))]
fn main() {
    eprintln!("requires gpu feature");
}
