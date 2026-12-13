//! Research-only GPU raster test for clipped geometry and mip footprints.
use super::{
    cpu::CpuViewport3d,
    gpu_footprint_pack::GpuFootprintPack3d,
    gpu_footprint_upload::{FootprintHeadroom3d, GpuFootprintUpload3d},
    gpu_mip_upload::{GpuMipHeadroom3d, GpuMipUpload3d},
    gpu_textured_perspective_tests::{fixture, png},
    mipmap::MipChain3d,
    prepare::{PreparationBudget3d, PreparedScene3d},
};
use rve_core::FrameSample;
use rve_scene::{
    Scene,
    scene3d::{SourceLimits3d, SpatialSamples3d},
    scene3d_eval::sample_scene3d,
};
use serde_json::json;
use std::{sync::mpsc, time::Duration};
use wgpu::util::DeviceExt;

const DRAW: &str = r#"
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var<storage, read> mapping: array<u32>;
@group(0) @binding(2) var<storage, read> planes: array<vec4<f32>>;
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) plane: u32,
};
@vertex fn vs_main(@location(0) clip: vec4<f32>, @builtin(vertex_index) index: u32) -> VertexOutput {
    var result: VertexOutput;
    result.position = clip;
    result.plane = mapping[index / 3u];
    return result;
}
@fragment fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let index = input.plane * 3u;
    let footprint = native_texture_footprint(planes[index].xyz, planes[index+1u].xyz,
        planes[index+2u].xyz, input.position.xy, textureDimensions(image, 0u), textureNumLevels(image));
    if footprint.uv_lod_valid.w == 0.0 { return vec4<f32>(1.0, 0.0, 1.0, 1.0); }
    return native_sample_opaque_texture_mip(image, footprint.uv_lod_valid.xy, footprint.uv_lod_valid.z);
}
"#;

#[test]
fn clipped_fan_uses_source_plane_for_gpu_mip_raster() {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(descriptor);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: GPU adapter unavailable");
        return;
    };
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        eprintln!("SKIP: software adapter is not hardware GPU evidence");
        return;
    }
    // Skip explicitly when the device cannot provide the formats used by this probe.
    for (format, usage) in [
        (
            wgpu::TextureFormat::Rgba32Float,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        ),
        (
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        ),
    ] {
        if !adapter
            .get_texture_format_features(format)
            .allowed_usages
            .contains(usage)
        {
            eprintln!("SKIP: required format {format:?} unavailable");
            return;
        }
    }
    let Ok((device, queue)) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        eprintln!("SKIP: GPU device unavailable");
        return;
    };
    // Construct one actual captured PNG and retain its decoded linear owner.
    let (mut scene, bindings, mut inputs, _) = fixture();
    scene.ambient_rgb = [1., 1., 1.];
    scene.lights.clear();
    scene.materials[0].base_rgba = [1., 1., 1., 1.];
    scene.materials[0].specular_rgb = [0., 0., 0.];
    let mut rgba = Vec::new();
    for y in 0..64 {
        for x in 0..64 {
            let v = if (x + y) % 2 == 0 { 0 } else { 255 };
            rgba.extend_from_slice(&[v, v, v, 255]);
        }
    }
    inputs
        .asset_bytes
        .insert("checker".into(), png(64, 64, &rgba));
    let root: Scene = serde_json::from_value(json!({
        "schema_version":2,"name":"mip raster","width":64,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,
        "background":[0,0,0,0],"fonts":[],"layers":[],
        "assets":[{"id":"checker","path":"checker.png","kind":"png"}]
    }))
    .unwrap();
    let mut renderer =
        crate::Renderer::new_with_inputs(&root, inputs.clone(), crate::Backend::Cpu).unwrap();
    let textures = vec![
        renderer
            .prepare_bound_native_texture(&root, "checker", u64::MAX, u64::MAX)
            .unwrap(),
    ];
    let tex = textures[0].texture();
    let chain = MipChain3d::build(64, 64, tex.linear_rgba(), u64::MAX, u64::MAX).unwrap();
    let chain_views = [&chain];
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("experimental-mip-raster"),
        source: wgpu::ShaderSource::Wgsl(
            format!(
                "{}\n{}\n{}",
                include_str!("gpu_texture_mip.wgsl"),
                include_str!("gpu_texture_footprint.wgsl"),
                DRAW
            )
            .into(),
        ),
    });
    let vertex_attributes = [wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 0,
        shader_location: 0,
    }];
    // RGBA32Float is sampled with textureLoad and need not be hardware-filterable.
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("experimental-mip-raster-bindings"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("experimental-mip-raster"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 16,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &vertex_attributes,
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba16Float,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });
    let headroom = GpuMipHeadroom3d {
        resource_bytes: 1024 * 1024 * 1024,
        host_metadata_bytes: 128 * 1024 * 1024,
        work: 1_000_000_000,
    };
    for samples in [SpatialSamples3d::Center, SpatialSamples3d::Fixed4] {
        scene.samples = samples;
        let state = sample_scene3d(
            &scene,
            FrameSample::integer(0),
            1,
            &SourceLimits3d::default(),
            "mip raster",
        )
        .unwrap();
        let prepared = PreparedScene3d::prepare_with_texture_footprints(
            &state,
            &bindings,
            PreparationBudget3d::default(),
        )
        .unwrap();
        let cpu = CpuViewport3d::render_filtered(
            &prepared,
            &bindings,
            &textures,
            &chain_views,
            &inputs,
            u64::MAX,
            u64::MAX,
        )
        .unwrap();
        let legacy = CpuViewport3d::render_textured(
            prepared.uv(),
            &bindings,
            &textures,
            &inputs,
            u64::MAX,
            u64::MAX,
        )
        .unwrap();
        // Confirm that this scene actually exercises filtering, not only LOD zero.
        assert!(
            cpu.linear_premultiplied()
                .iter()
                .zip(legacy.linear_premultiplied())
                .any(|(a, b)| a[3] == 1.0 && (a[0] - b[0]).abs() > 0.01)
        );
        let packed = GpuFootprintPack3d::build(
            &prepared,
            device.limits().max_storage_buffer_binding_size,
            128 * 1024 * 1024,
            1_000_000_000,
        )
        .unwrap();
        // Admission and ownership cover every pass before the first render submission.
        let large = FootprintHeadroom3d {
            resource_bytes: 1 << 30,
            metadata_bytes: 1 << 27,
            work: 1_000_000_000,
        };
        let receipt = GpuFootprintUpload3d::preflight(&device, &packed, large).unwrap();
        assert!(receipt.work > receipt.preflight_work);
        let exact = FootprintHeadroom3d {
            resource_bytes: receipt.resource_bytes,
            metadata_bytes: receipt.metadata_bytes,
            work: receipt.work,
        };
        assert!(
            GpuFootprintUpload3d::preflight(
                &device,
                &packed,
                FootprintHeadroom3d {
                    resource_bytes: exact.resource_bytes - 1,
                    ..exact
                }
            )
            .is_err()
        );
        assert!(
            GpuFootprintUpload3d::preflight(
                &device,
                &packed,
                FootprintHeadroom3d {
                    metadata_bytes: exact.metadata_bytes - 1,
                    ..exact
                }
            )
            .is_err()
        );
        assert!(
            GpuFootprintUpload3d::preflight(
                &device,
                &packed,
                FootprintHeadroom3d {
                    work: exact.work - 1,
                    ..exact
                }
            )
            .is_err()
        );
        assert!(
            GpuFootprintUpload3d::create(
                &device,
                &packed,
                FootprintHeadroom3d {
                    work: exact.work - 1,
                    ..exact
                }
            )
            .is_err()
        );
        let footprint_upload = GpuFootprintUpload3d::create(&device, &packed, exact).unwrap();
        assert_eq!(footprint_upload.receipt(), receipt);
        assert_eq!(footprint_upload.source(), prepared.digest());
        let mut accumulated = vec![[0.0_f32; 4]; 64 * 64];
        for (pass_index, pass) in prepared.uv().scene().camera_passes().iter().enumerate() {
            // The outside source vertex clips into a fan; every emitted triangle shares its source plane.
            assert_eq!(pass.vertices().len(), 6);
            let plane_mapping = prepared.mapping(pass_index).unwrap();
            assert_eq!(plane_mapping, &[Some(0), Some(0)]);
            let clip: Vec<[f32; 4]> = pass.vertices().iter().map(|v| v.clip).collect();
            let (indices, plane_buffer) = footprint_upload.pass(pass_index).unwrap();
            let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&clip),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let target = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 64,
                    height: 64,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 64 * 64 * 8,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut commands =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            let upload =
                GpuMipUpload3d::encode(&device, &adapter, &mut commands, &chain, headroom).unwrap();
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(upload.view()),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: indices.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: plane_buffer.as_entire_binding(),
                    },
                ],
            });
            {
                let view = target.create_view(&Default::default());
                let mut draw = commands.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                draw.set_pipeline(&pipeline);
                draw.set_bind_group(0, &bind, &[]);
                draw.set_vertex_buffer(0, vertices.slice(..));
                draw.draw(0..clip.len() as u32, 0..1);
            }
            commands.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &target,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(512),
                        rows_per_image: Some(64),
                    },
                },
                wgpu::Extent3d {
                    width: 64,
                    height: 64,
                    depth_or_array_layers: 1,
                },
            );
            let submission = queue.submit([commands.finish()]);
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
            let bytes = readback.slice(..).get_mapped_range().unwrap();
            for (pixel, dest) in bytes.chunks_exact(8).zip(&mut accumulated) {
                for c in 0..4 {
                    let v =
                        half::f16::from_bits(u16::from_le_bytes([pixel[2 * c], pixel[2 * c + 1]]))
                            .to_f32();
                    dest[c] += v / prepared.uv().scene().camera_passes().len() as f32;
                }
            }
            drop(bytes);
            readback.unmap();
            drop(upload);
        }
        let mut interiors = 0usize;
        for (i, (expected, got)) in cpu
            .linear_premultiplied()
            .iter()
            .zip(&accumulated)
            .enumerate()
        {
            // Compare fully covered samples separately from hardware edge ownership.
            if expected[3] == 1.0 && got[3] == 1.0 {
                interiors += 1;
                for c in 0..4 {
                    assert!(
                        (expected[c] - got[c]).abs() <= 0.002,
                        "adapter={:?} {samples:?} pixel={i} channel={c} cpu={} gpu={}",
                        adapter.get_info(),
                        expected[c],
                        got[c]
                    );
                }
            }
        }
        assert!(interiors > 50, "insufficient covered samples: {interiors}");
        eprintln!(
            "mip clipped raster {samples:?}: {interiors} fully covered pixels on {:?}",
            adapter.get_info()
        );
    }
}
