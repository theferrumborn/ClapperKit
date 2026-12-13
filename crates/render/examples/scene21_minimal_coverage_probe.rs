//! Research-only fixed-function coverage probe without material, shadow or depth.

#[cfg(all(feature = "gpu", target_os = "macos"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use rve_render::scene3d::{
        prepare::{PreparationBudget3d, PreparedScene3d},
        raster::RasterTriangle3d,
    };
    use rve_scene::{Content, FrameSample, scene3d::SourceLimits3d, scene3d_eval::sample_scene3d};
    use serde_json::{Value, json};
    use std::{fs, path::PathBuf, sync::mpsc, time::Duration};
    use wgpu::util::DeviceExt;

    let mut args = std::env::args_os().skip(1);
    let variants = PathBuf::from(args.next().ok_or("expected variant directory")?);
    let report: Value = serde_json::from_slice(&fs::read(args.next().ok_or("expected report")?)?)?;
    // Keep the original report unchanged unless coordinates are explicitly requested.
    let include_clips = match args.next() {
        None => false,
        Some(flag) if flag == "--include-clips" && args.next().is_none() => true,
        Some(_) => return Err("unexpected argument".into()),
    };
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        ..Default::default()
    }))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("minimal-coverage-probe"),
        required_limits: adapter.limits(),
        ..Default::default()
    }))?;
    // The vertex shader copies prepared clip positions verbatim; fragments write opaque white.
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("minimal-coverage"),
        source: wgpu::ShaderSource::Wgsl(
            "@vertex fn vertex(@location(0) p: vec4<f32>) -> @builtin(position) vec4<f32> { return p; }
             @fragment fn fragment() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }"
                .into(),
        ),
    });
    let attributes = wgpu::vertex_attr_array![0 => Float32x4];
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("minimal-coverage"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 16,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attributes,
            })],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fragment"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    let extent = wgpu::Extent3d {
        width: 128,
        height: 128,
        depth_or_array_layers: 1,
    };
    let mut observations = Vec::new();
    for record in report["records"]
        .as_array()
        .ok_or("missing records")?
        .iter()
        .filter(|record| record["object"] == "receiver")
    {
        let frame = record["frame"].as_u64().ok_or("invalid frame")?;
        let triangle = record["triangle"].as_u64().ok_or("invalid triangle")?;
        if triangle > 1 {
            return Err("invalid receiver triangle".into());
        }
        let selected: Vec<_> = record["locations"]
            .as_array()
            .ok_or("missing locations")?
            .iter()
            .filter(|item| {
                item["absolute_error"]["hardware"]
                    .as_array()
                    .is_some_and(|values| values.iter().any(|v| v.as_u64().is_some_and(|n| n > 8)))
            })
            .collect();
        if selected.is_empty() {
            continue;
        }
        let scene = rve_scene::parse_scene_bytes(&fs::read(
            variants.join(format!("receiver-{triangle}.scene.json")),
        )?)?;
        let native = scene
            .layers
            .iter()
            .find_map(|layer| match &layer.content {
                Content::Scene3d { scene } => Some(scene),
                _ => None,
            })
            .ok_or("missing native scene")?;
        let state = sample_scene3d(
            native,
            FrameSample::integer(frame),
            scene.duration_frames,
            &SourceLimits3d::default(),
            "minimal-probe",
        )?;
        let prepared = PreparedScene3d::prepare(&state, PreparationBudget3d::default())?;
        if prepared.size() != [128, 128] || prepared.camera_passes().len() != 4 {
            return Err("expected fixed-four 128x128 fixture".into());
        }
        for location in selected {
            let xy = location["xy"].as_array().ok_or("missing coordinates")?;
            let x = u32::try_from(xy.first().and_then(Value::as_u64).ok_or("bad x")?)?;
            let y = u32::try_from(xy.get(1).and_then(Value::as_u64).ok_or("bad y")?)?;
            if x >= 128 || y >= 128 {
                return Err("coordinate outside viewport".into());
            }
            for (pass_index, pass) in prepared.camera_passes().iter().enumerate() {
                let mut cpu_covered = 0_u32;
                let mut cpu_words = if include_clips {
                    vec![0_u32; 128 * 128 / 32]
                } else {
                    Vec::new()
                };
                let mut clips = Vec::<[f32; 4]>::new();
                for draw in pass.draws() {
                    let start = draw.first_vertex as usize;
                    let end = start + draw.vertex_count as usize;
                    for vertices in pass.vertices()[start..end].chunks_exact(3) {
                        let raster = [
                            vertices[0].raster_vertex(),
                            vertices[1].raster_vertex(),
                            vertices[2].raster_vertex(),
                        ];
                        // Use CPU admission for winding/cull, then remove culling from the minimal GPU pipeline.
                        if let Some(tri) = RasterTriangle3d::new(
                            raster,
                            prepared.size(),
                            draw.winding_reversed,
                            draw.cull_back,
                        )? {
                            cpu_covered += u32::from(tri.sample(x, y).is_some());
                            if include_clips {
                                // Capture the CPU reference union over the complete viewport.
                                let [x0, y0, x1, y1] = tri.pixel_bounds();
                                for py in y0..y1 {
                                    for px in x0..x1 {
                                        if tri.sample(px, py).is_some() {
                                            let index = (py * 128 + px) as usize;
                                            cpu_words[index / 32] |= 1 << (index % 32);
                                        }
                                    }
                                }
                            }
                            clips.extend(vertices.iter().map(|vertex| vertex.clip));
                        }
                    }
                }
                if clips.is_empty() {
                    return Err("no admitted triangles in selected pass".into());
                }
                let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("minimal-coverage-vertices"),
                    contents: bytemuck::cast_slice(&clips),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("minimal-coverage-output"),
                    size: extent,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                });
                let view = texture.create_view(&Default::default());
                let staging = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("minimal-coverage-readback"),
                    size: 128 * 128 * 4,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                let mut encoder =
                    device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                {
                    let attachments = [Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })];
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        color_attachments: &attachments,
                        ..Default::default()
                    });
                    pass.set_pipeline(&pipeline);
                    pass.set_vertex_buffer(0, vertices.slice(..));
                    pass.draw(0..u32::try_from(clips.len())?, 0..1);
                }
                encoder.copy_texture_to_buffer(
                    texture.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &staging,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(128 * 4),
                            rows_per_image: Some(128),
                        },
                    },
                    extent,
                );
                let submission = queue.submit([encoder.finish()]);
                let (sender, receiver) = mpsc::sync_channel(1);
                staging
                    .slice(..)
                    .map_async(wgpu::MapMode::Read, move |result| {
                        let _ = sender.send(result);
                    });
                device.poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(Duration::from_secs(30)),
                })?;
                receiver.recv_timeout(Duration::from_secs(1))??;
                let mapped = staging.slice(..).get_mapped_range()?;
                let alpha = mapped[((y * 128 + x) * 4 + 3) as usize];
                if !matches!(alpha, 0 | 255) {
                    return Err("unexpected binary coverage alpha".into());
                }
                let coverage_words = if include_clips {
                    // Store all 128×128 binary decisions in a bounded little-bit-order bitmap.
                    let mut words = vec![0_u32; 128 * 128 / 32];
                    for (index, pixel) in mapped.chunks_exact(4).enumerate() {
                        match pixel[3] {
                            0 => {}
                            255 => words[index / 32] |= 1 << (index % 32),
                            _ => return Err("unexpected full-image coverage alpha".into()),
                        }
                    }
                    Some(words)
                } else {
                    None
                };
                drop(mapped);
                staging.unmap();
                let mut observation = json!({"frame":frame,"triangle":triangle,"xy":[x,y],"pass":pass_index,
                    "cpu_covered_triangles":cpu_covered,"gpu_alpha_code":alpha,"gpu_covered":alpha==255});
                if include_clips {
                    // Retain the actual f32 clip inputs for offline viewport-precision hypotheses.
                    observation["clip_vertex_bits"] = json!(
                        clips
                            .iter()
                            .map(|clip| clip.map(f32::to_bits))
                            .collect::<Vec<_>>()
                    );
                    observation["gpu_coverage_words"] = json!(coverage_words);
                    observation["cpu_coverage_words"] = json!(cpu_words);
                }
                observations.push(observation);
            }
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({"adapter":format!("{:?}",adapter.get_info()),
        "observations":observations,"scope":"Minimal clip-coordinate raster; CPU admission, no cull, depth, material, lighting or blending."}))?
    );
    Ok(())
}

#[cfg(not(all(feature = "gpu", target_os = "macos")))]
fn main() {
    eprintln!("this diagnostic requires macOS and the gpu feature");
}
