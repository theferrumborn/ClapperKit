//! Research-only coverage union for a prepared 3D grid on CPU and Metal.
#[cfg(all(feature = "gpu", target_os = "macos"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use rve_render::scene3d::{
        prepare::{PreparationBudget3d, PreparedScene3d},
        raster::RasterTriangle3d,
    };
    use rve_scene::{Content, FrameSample, scene3d::SourceLimits3d, scene3d_eval::sample_scene3d};
    use serde_json::{Value, json};
    use std::{fs, sync::mpsc, time::Duration};
    use wgpu::util::DeviceExt;

    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() != 2 {
        return Err("usage: synthwave_coverage_probe SCENE SELECTION.json".into());
    }
    let scene = rve_scene::parse_scene_bytes(&fs::read(&args[0])?)?;
    let selection: Value = serde_json::from_slice(&fs::read(&args[1])?)?;
    let frame = selection["frame"].as_u64().ok_or("invalid frame")?;
    if frame >= scene.duration_frames {
        return Err("frame outside scene".into());
    }
    let mut points = Vec::new();
    for kind in ["mismatch", "control"] {
        for item in selection[kind].as_array().ok_or("invalid points")? {
            let x = u32::try_from(item["x"].as_u64().ok_or("invalid x")?)?;
            let y = u32::try_from(item["y"].as_u64().ok_or("invalid y")?)?;
            if x >= scene.width || y >= scene.height || points.len() >= 64 {
                return Err("coordinate or point count exceeds bound".into());
            }
            points.push((kind, x, y));
        }
    }
    if points.is_empty() || scene.width > 1024 || scene.height > 1024 {
        return Err("empty points or viewport too large".into());
    }
    let native = scene
        .layers
        .iter()
        .find_map(|layer| match &layer.content {
            Content::Scene3d { scene } => Some(scene),
            _ => None,
        })
        .ok_or("missing native scene")?;
    let evaluated = sample_scene3d(
        native,
        FrameSample::integer(frame),
        scene.duration_frames,
        &SourceLimits3d::default(),
        "coverage-probe",
    )?;
    let prepared = PreparedScene3d::prepare(&evaluated, PreparationBudget3d::default())?;
    if prepared.size() != [scene.width, scene.height] || prepared.camera_passes().len() != 4 {
        return Err("expected matching fixed-four viewport".into());
    }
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
        label: Some("synthwave-coverage-probe"),
        required_limits: adapter.limits(),
        ..Default::default()
    }))?;
    // Only binary coverage is measured: no lighting, blend, depth, or material shader.
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("coverage-only"),
        source: wgpu::ShaderSource::Wgsl(
            "@vertex fn vertex(@location(0) p: vec4<f32>) -> @builtin(position) vec4<f32> { return p; }
             @fragment fn fragment() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }".into(),
        ),
    });
    let attributes = wgpu::vertex_attr_array![0 => Float32x4];
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("coverage-only"),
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
        width: scene.width,
        height: scene.height,
        depth_or_array_layers: 1,
    };
    let row_bytes = (scene.width * 4).div_ceil(256) * 256;
    let mut observations = Vec::new();
    for (pass_index, pass) in prepared.camera_passes().iter().enumerate() {
        let mut clips = Vec::<[f32; 4]>::new();
        let mut covered = vec![0_u32; points.len()];
        for draw in pass.draws() {
            let start = draw.first_vertex as usize;
            let end = start
                .checked_add(draw.vertex_count as usize)
                .ok_or("range overflow")?;
            for vertices in pass
                .vertices()
                .get(start..end)
                .ok_or("vertex range")?
                .chunks_exact(3)
            {
                let raster = [
                    vertices[0].raster_vertex(),
                    vertices[1].raster_vertex(),
                    vertices[2].raster_vertex(),
                ];
                // Apply CPU triangle admission first, then draw its clip coordinates without GPU culling.
                if let Some(tri) = RasterTriangle3d::new(
                    raster,
                    prepared.size(),
                    draw.winding_reversed,
                    draw.cull_back,
                )? {
                    for (index, &(_, x, y)) in points.iter().enumerate() {
                        covered[index] += u32::from(tri.sample(x, y).is_some());
                    }
                    clips.extend(vertices.iter().map(|v| v.clip));
                }
            }
        }
        if clips.is_empty() {
            return Err("no admitted triangles".into());
        }
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("coverage-vertices"),
            contents: bytemuck::cast_slice(&clips),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("coverage-texture"),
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
            label: Some("coverage-readback"),
            size: u64::from(row_bytes) * u64::from(scene.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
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
            let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &attachments,
                ..Default::default()
            });
            render.set_pipeline(&pipeline);
            render.set_vertex_buffer(0, vertices.slice(..));
            render.draw(0..u32::try_from(clips.len())?, 0..1);
        }
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: Some(scene.height),
                },
            },
            extent,
        );
        let submitted = queue.submit([encoder.finish()]);
        let (sender, receiver) = mpsc::sync_channel(1);
        staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = sender.send(r);
        });
        device.poll(wgpu::PollType::Wait {
            submission_index: Some(submitted),
            timeout: Some(Duration::from_secs(30)),
        })?;
        receiver.recv_timeout(Duration::from_secs(1))??;
        let mapped = staging.slice(..).get_mapped_range()?;
        for (index, &(kind, x, y)) in points.iter().enumerate() {
            let alpha = mapped[(y * row_bytes + x * 4 + 3) as usize];
            if !matches!(alpha, 0 | 255) {
                return Err("nonbinary coverage".into());
            }
            observations.push(json!({"kind":kind,"x":x,"y":y,"pass":pass_index,
                "cpu_covered_triangles":covered[index],"gpu_covered":alpha==255}));
        }
        drop(mapped);
        staging.unmap();
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({"adapter":format!("{:?}",adapter.get_info()),
        "scope":"CPU-admitted triangle coverage union; no depth, material, lighting or blending", "observations":observations}))?
    );
    Ok(())
}
#[cfg(not(all(feature = "gpu", target_os = "macos")))]
fn main() {
    eprintln!("this diagnostic requires macOS and the gpu feature");
}
