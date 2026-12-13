//! Read native Metal interpolation and normalization before the color compositor.
// This isolates a known parity defect; it is not a replacement rasterizer.

#[cfg(all(feature = "gpu", target_os = "macos"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use rve_render::scene3d::raster::{RasterTriangle3d, RasterVertex3d};
    use std::{sync::mpsc, time::Duration};
    use wgpu::util::DeviceExt;

    // The triangle and pixel match the known 8x8 normal-cancellation fixture.
    let positions = [
        [-0.625_f32, -0.75, 0.5, 1.0],
        [0.875, -0.75, 0.5, 1.0],
        [0.875, 0.75, 0.5, 1.0],
    ];
    let shader = r#"
        struct In { @location(0) clip: vec4<f32>, @location(1) normal: vec4<f32> };
        struct Out { @builtin(position) clip: vec4<f32>, @location(0) normal: vec3<f32> };
        @vertex fn vertex(i: In) -> Out { var o: Out; o.clip = i.clip; o.normal = i.normal.xyz; return o; }
        @fragment fn fragment(i: Out) -> @location(0) vec4<u32> {
            let n = i.normal;
            let m = max(max(abs(n.x), abs(n.y)), abs(n.z));
            var z = 0.0;
            if m != 0.0 {
                let s = n / m;
                z = (s / sqrt(s.x*s.x + s.y*s.y + s.z*s.z)).z;
            }
            return vec4<u32>(bitcast<u32>(n.x), bitcast<u32>(n.y), bitcast<u32>(n.z), bitcast<u32>(z));
        }
    "#;
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("normal-interpolation-diagnostic"),
        source: wgpu::ShaderSource::Wgsl(shader.into()),
    });
    let attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4];
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("normal-interpolation-diagnostic"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 32,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attributes,
            })],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fragment"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba32Uint,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    // Sixteen pixels give the copy operation a naturally aligned 256-byte row.
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("normal-interpolation-output"),
        size: wgpu::Extent3d {
            width: 16,
            height: 8,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Uint,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    for (z, flat) in [
        (0.0_f32, false),
        (1e-40, false),
        (1e-38, false),
        (1.3e-38, false),
        (1e-30, false),
        (1e-8, false),
        (1e-4, false),
        (1.0, true),
    ] {
        // Constant normal is an independent control for attachment readback and normalization.
        let normals = if flat {
            [[0.0, 0.0, 1.0]; 3]
        } else {
            [[1.0, 0.0, z], [-1.0, 0.0, z], [-1.0, 0.0, z]]
        };
        let packed: [[f32; 8]; 3] = std::array::from_fn(|i| {
            [
                positions[i][0],
                positions[i][1],
                positions[i][2],
                positions[i][3],
                normals[i][0],
                normals[i][1],
                normals[i][2],
                0.0,
            ]
        });
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("normal-vertices"),
            contents: bytemuck::cast_slice(&packed),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("normal-readback"),
            size: 256 * 8,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let view = texture.create_view(&Default::default());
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
                label: Some("normal-pass"),
                color_attachments: &attachments,
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_viewport(0.0, 0.0, 8.0, 8.0, 0.0, 1.0);
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(8),
                },
            },
            wgpu::Extent3d {
                width: 16,
                height: 8,
                depth_or_array_layers: 1,
            },
        );
        let submission = queue.submit([encoder.finish()]);
        let (tx, rx) = mpsc::sync_channel(1);
        staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(Duration::from_secs(50)),
        })?;
        rx.recv_timeout(Duration::from_secs(1))??;
        let mapped = staging.slice(..).get_mapped_range()?;
        let offset = 5 * 256 + 4 * 16;
        let gpu: [u32; 4] = std::array::from_fn(|i| {
            u32::from_le_bytes(
                mapped[offset + i * 4..offset + i * 4 + 4]
                    .try_into()
                    .unwrap(),
            )
        });
        let rv = std::array::from_fn(|i| RasterVertex3d {
            clip: positions[i],
            attributes: normals[i],
        });
        let cpu = RasterTriangle3d::new(rv, [8, 8], false, false)?
            .ok_or("degenerate triangle")?
            .sample(4, 5)
            .ok_or("missing CPU sample")?
            .attributes;
        if flat && (cpu != [0.0, 0.0, 1.0] || gpu != [0, 0, 1.0_f32.to_bits(), 1.0_f32.to_bits()]) {
            return Err("constant-normal control failed".into());
        }
        println!(
            "z={z:e} flat={flat} cpu={cpu:?} cpu_bits={:08x?} gpu={:?} gpu_bits={gpu:08x?}",
            cpu.map(f32::to_bits),
            gpu.map(f32::from_bits)
        );
        drop(mapped);
        staging.unmap();
    }
    Ok(())
}

#[cfg(not(all(feature = "gpu", target_os = "macos")))]
fn main() {
    eprintln!("requires the GPU feature and macOS Metal");
    std::process::exit(1);
}
