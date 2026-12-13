//! Research-only isolated prepared-triangle coverage on CPU and Metal.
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
        return Err("usage: synthwave_triangle_probe SCENE CASES.json".into());
    }
    let scene = rve_scene::parse_scene_bytes(&fs::read(&args[0])?)?;
    let selection: Value = serde_json::from_slice(&fs::read(&args[1])?)?;
    let frame = selection["frame"].as_u64().ok_or("invalid frame")?;
    if frame >= scene.duration_frames {
        return Err("frame outside scene".into());
    }
    let mut points = Vec::new();
    let mut unique = std::collections::BTreeSet::new();
    for item in selection["cases"].as_array().ok_or("invalid cases")? {
        let x = u32::try_from(item["x"].as_u64().ok_or("invalid x")?)?;
        let y = u32::try_from(item["y"].as_u64().ok_or("invalid y")?)?;
        let pass = usize::try_from(item["pass"].as_u64().ok_or("invalid pass")?)?;
        let draw = usize::try_from(item["draw"].as_u64().ok_or("invalid draw")?)?;
        let triangle = usize::try_from(item["triangle"].as_u64().ok_or("invalid triangle")?)?;
        if x >= scene.width
            || y >= scene.height
            || pass >= 4
            || points.len() >= 64
            || !unique.insert((x, y))
        {
            return Err("invalid or duplicate case".into());
        }
        points.push((x, y, pass, draw, triangle));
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
        let mut admitted = Vec::new();
        for (case_index, &(x, y, selected_pass, draw_index, triangle_index)) in
            points.iter().enumerate()
        {
            if selected_pass != pass_index {
                continue;
            }
            let draw = pass.draws().get(draw_index).ok_or("draw outside pass")?;
            let start = draw.first_vertex as usize;
            let end = start
                .checked_add(draw.vertex_count as usize)
                .ok_or("range overflow")?;
            let vertices = pass
                .vertices()
                .get(start..end)
                .ok_or("vertex range")?
                .chunks_exact(3)
                .nth(triangle_index)
                .ok_or("triangle outside draw")?;
            let raster = [
                vertices[0].raster_vertex(),
                vertices[1].raster_vertex(),
                vertices[2].raster_vertex(),
            ];
            // Admission and CPU coverage are computed before the single-triangle GPU draw.
            let tri = RasterTriangle3d::new(
                raster,
                prepared.size(),
                draw.winding_reversed,
                draw.cull_back,
            )?
            .ok_or("selected nearest triangle not admitted")?;
            let covered = tri.sample(x, y).is_some();
            let first = u32::try_from(clips.len())?;
            clips.extend(vertices.iter().map(|v| v.clip));
            admitted.push((case_index, x, y, first, covered));
        }
        if clips.is_empty() {
            continue;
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
            // Scissoring keeps each candidate triangle confined to its unique selected pixel.
            for &(_, x, y, first, _) in &admitted {
                render.set_scissor_rect(x, y, 1, 1);
                render.draw(first..first + 3, 0..1);
            }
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
        for &(case_index, x, y, _, covered) in &admitted {
            let alpha = mapped[(y * row_bytes + x * 4 + 3) as usize];
            if !matches!(alpha, 0 | 255) {
                return Err("nonbinary coverage".into());
            }
            observations.push(json!({"case":case_index,"x":x,"y":y,"pass":pass_index,
                "cpu_covered":covered,"gpu_covered":alpha==255}));
        }
        drop(mapped);
        staging.unmap();
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({"adapter":format!("{:?}",adapter.get_info()),
        "scope":"One CPU-admitted triangle per pixel; scissored coverage without depth, material, lighting or blending", "observations":observations}))?
    );
    Ok(())
}
#[cfg(not(all(feature = "gpu", target_os = "macos")))]
fn main() {
    eprintln!("this diagnostic requires macOS and the gpu feature");
}
