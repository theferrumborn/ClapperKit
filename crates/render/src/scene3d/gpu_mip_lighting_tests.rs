//! Research-only lit GPU mip raster compared with the CPU reference.
use super::{
    cpu::CpuViewport3d,
    gpu::{GpuHeadroom3d, GpuNative3d},
    gpu_filtered_resources::{FilteredHeadroom3d, FilteredSources3d, GpuFilteredResources3d},
    gpu_footprint_pack::GpuFootprintPack3d,
    gpu_footprint_upload::GpuFootprintUpload3d,
    gpu_texture_resources::GpuTextureSources3d,
    gpu_textured_perspective_tests::{fixture, png},
    mipmap::MipChain3d,
    prepare::{PreparationBudget3d, PreparedScene3d},
    prepared_texture::{GpuOwnerRequest3d, PreparedTextureOwner3d},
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

#[test]
fn clipped_mip_geometry_uses_real_material_and_directional_light() {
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
    // This research shader needs four groups, six varyings and vertex storage.
    let limits = device.limits();
    if limits.max_bind_groups < 4
        || limits.max_inter_stage_shader_variables < 6
        || limits.max_storage_buffers_per_shader_stage < 3
        || !adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::FRAGMENT_WRITABLE_STORAGE)
    {
        eprintln!("SKIP: device limits do not support lit mip research pipeline");
        return;
    }
    // Construct one actual captured PNG and retain its decoded linear owner.
    let (mut scene, bindings, mut inputs, _) = fixture();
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
    let textures = [renderer
        .prepare_bound_native_texture(&root, "checker", u64::MAX, u64::MAX)
        .unwrap()];
    let tex = textures[0].texture();
    let chain = MipChain3d::build(64, 64, tex.linear_rgba(), u64::MAX, u64::MAX).unwrap();
    let chain_views = [&chain];
    // Bind the same WGSL material and light code as the scene renderer.
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("experimental-lit-mip"),
        source: wgpu::ShaderSource::Wgsl(
            format!(
                "{}\n{}\n{}\n{}\n{}\n{}\n{}",
                super::gpu::SURFACE_COMMON_WGSL,
                include_str!("gpu.wgsl"),
                include_str!("gpu_texture.wgsl"),
                include_str!("gpu_textured.wgsl"),
                include_str!("gpu_texture_mip.wgsl"),
                include_str!("gpu_texture_footprint.wgsl"),
                include_str!("gpu_textured_mip.wgsl")
            )
            .into(),
        ),
    });
    let uniform = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let storage = |binding, visibility| wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            uniform(0),
            texture(1, wgpu::TextureSampleType::Depth),
            storage(2, wgpu::ShaderStages::FRAGMENT),
        ],
    });
    let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[uniform(0)],
    });
    let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[texture(
            0,
            wgpu::TextureSampleType::Float { filterable: false },
        )],
    });
    let footprint_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            storage(0, wgpu::ShaderStages::VERTEX),
            storage(1, wgpu::ShaderStages::FRAGMENT),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[
            Some(&globals_layout),
            Some(&material_layout),
            Some(&texture_layout),
            Some(&footprint_layout),
        ],
        immediate_size: 0,
    });
    let attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4];
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("experimental-lit-mip"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vertex_textured_mip"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 80,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attributes,
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            // This draw binds one color map, as the production single-map layout does.
            entry_point: Some("fragment_textured_mip_single"),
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
    let native = GpuNative3d::new(&device, &adapter).unwrap();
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
        // Exercise the owner that couples the captured PNG handles to filtered geometry.
        let owner = PreparedTextureOwner3d::prepare_filtered(
            &mut renderer,
            &root,
            &state,
            &bindings,
            PreparationBudget3d::default(),
        )
        .unwrap();
        let prepared = owner.footprint_geometry();
        let owner_textures = owner.textures();
        let cpu = CpuViewport3d::render_filtered(
            prepared,
            &bindings,
            owner_textures,
            &chain_views,
            &inputs,
            u64::MAX,
            u64::MAX,
        )
        .unwrap();
        // The fixture must actually exercise specular lighting with mip filtering.
        let mut matte_scene = scene.clone();
        matte_scene.materials[0].specular_rgb = [0.0; 3];
        let matte_state = sample_scene3d(
            &matte_scene,
            FrameSample::integer(0),
            1,
            &SourceLimits3d::default(),
            "mip lighting without specular",
        )
        .unwrap();
        let matte_prepared = PreparedScene3d::prepare_with_texture_footprints(
            &matte_state,
            &bindings,
            PreparationBudget3d::default(),
        )
        .unwrap();
        let matte = CpuViewport3d::render_filtered(
            &matte_prepared,
            &bindings,
            owner_textures,
            &chain_views,
            &inputs,
            u64::MAX,
            u64::MAX,
        )
        .unwrap();
        assert!(
            cpu.linear_premultiplied()
                .iter()
                .zip(matte.linear_premultiplied())
                .any(|(a, b)| (0..3).any(|c| (a[c] - b[c]).abs() > 0.001)),
            "specular term was not exercised"
        );
        let legacy = CpuViewport3d::render_textured(
            prepared.uv(),
            &bindings,
            owner_textures,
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
            prepared,
            device.limits().max_storage_buffer_binding_size,
            128 * 1024 * 1024,
            1_000_000_000,
        )
        .unwrap();
        // All filtered resources share one admitted snapshot and one GPU submission.
        let sources = FilteredSources3d {
            textures: GpuTextureSources3d {
                prepared: prepared.uv(),
                bindings: &bindings,
                textures: owner_textures,
                inputs: &inputs,
            },
            footprint: prepared,
            packed: &packed,
            chains: &chain_views,
        };
        // Admit the retained owner, both chain/pack builds and the GPU draw together.
        let admission = |gpu_bytes, metadata_bytes, work| {
            owner.preflight_gpu_filtered(GpuOwnerRequest3d {
                device: &device,
                adapter: &adapter,
                native: &native,
                bindings: &bindings,
                inputs: &inputs,
                gpu_bytes,
                metadata_bytes,
                work,
            })
        };
        let combined = admission(1 << 30, 1 << 27, 1_000_000_000).unwrap();
        // Whole-frame preparation performs one additional owner-level check.
        let exposure_work = combined.work + combined.repeat_work;
        assert_eq!(
            combined.work_with_extra_checks(1, exposure_work).unwrap(),
            exposure_work
        );
        assert!(
            combined
                .work_with_extra_checks(1, exposure_work - 1)
                .is_err()
        );
        assert!(combined.work_with_extra_checks(u64::MAX, u64::MAX).is_err());
        assert!(admission(combined.gpu_bytes, combined.metadata_bytes, combined.work).is_ok());
        assert!(
            admission(
                combined.gpu_bytes - 1,
                combined.metadata_bytes,
                combined.work
            )
            .is_err()
        );
        assert!(
            admission(
                combined.gpu_bytes,
                combined.metadata_bytes - 1,
                combined.work
            )
            .is_err()
        );
        assert!(
            admission(
                combined.gpu_bytes,
                combined.metadata_bytes,
                combined.work - 1
            )
            .is_err()
        );
        // Exercise the real native viewport and keep it gated until its status is checked.
        let native_room = GpuHeadroom3d {
            owned_bytes: 1 << 30,
            metadata_bytes: 1 << 27,
        };
        assert!(
            native
                .encode_filtered(
                    &device,
                    &adapter,
                    sources,
                    GpuHeadroom3d {
                        owned_bytes: 0,
                        ..native_room
                    },
                    1_000_000_000
                )
                .is_err()
        );
        // Exact admission boundaries must still reject before yielding a frame.
        // These checks guard against making reuse bypass resource admission.
        for (gpu_bytes, metadata_bytes, work) in [
            (
                combined.gpu_bytes - 1,
                combined.metadata_bytes,
                combined.work,
            ),
            (
                combined.gpu_bytes,
                combined.metadata_bytes - 1,
                combined.work,
            ),
            (
                combined.gpu_bytes,
                combined.metadata_bytes,
                combined.work - 1,
            ),
        ] {
            assert!(
                owner
                    .encode_gpu_filtered(GpuOwnerRequest3d {
                        device: &device,
                        adapter: &adapter,
                        native: &native,
                        bindings: &bindings,
                        inputs: &inputs,
                        gpu_bytes,
                        metadata_bytes,
                        work,
                    })
                    .is_err()
            );
        }
        // A complete admit-and-encode must construct exactly one real mip set.
        // The external frame preflight remains separately budgeted and tested.
        let mip_builds_before = super::prepared_texture::test_filtered_mip_build_count();
        let packs_before = super::gpu_footprint_pack::test_footprint_pack_build_count();
        // The owner reserves the full operation and returns an unverified GPU frame.
        let (pending, admitted) = owner
            .encode_gpu_filtered(GpuOwnerRequest3d {
                device: &device,
                adapter: &adapter,
                native: &native,
                bindings: &bindings,
                inputs: &inputs,
                gpu_bytes: combined.gpu_bytes,
                metadata_bytes: combined.metadata_bytes,
                work: combined.work,
            })
            .unwrap();
        assert_eq!(
            super::prepared_texture::test_filtered_mip_build_count(),
            mip_builds_before + 1,
            "admit-and-encode rebuilt mip levels",
        );
        assert_eq!(
            super::gpu_footprint_pack::test_footprint_pack_build_count(),
            packs_before + 1,
            "admit-and-encode rebuilt its footprint pack",
        );
        assert_eq!(admitted.gpu_bytes, combined.gpu_bytes);
        assert_eq!(admitted.metadata_bytes, combined.metadata_bytes);
        assert_eq!(admitted.work, combined.work);
        let mut submitted = pending.submit(&device, &queue);
        let mut status = Ok(false);
        for _ in 0..4 {
            status = submitted.poll(&device, Duration::from_secs(30));
            if status != Ok(false) {
                break;
            }
        }
        assert_eq!(status, Ok(true));
        let verified = match submitted.into_verified() {
            Ok(frame) => frame,
            Err(_) => panic!("native filtered viewport not verified"),
        };
        let native_readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("native filtered output readback"),
            size: 64 * 64 * 16,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut copy = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        copy.copy_buffer_to_buffer(
            verified.frame().output(),
            0,
            &native_readback,
            0,
            64 * 64 * 16,
        );
        let submission = queue.submit([copy.finish()]);
        let (send, recv) = mpsc::sync_channel(1);
        native_readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| {
                let _ = send.send(r);
            });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })
            .unwrap();
        recv.recv_timeout(Duration::from_secs(1)).unwrap().unwrap();
        let native_bytes = native_readback.slice(..).get_mapped_range().unwrap();
        let native_pixels = bytemuck::cast_slice::<u8, [f32; 4]>(&native_bytes);
        let mut checked = 0;
        for (i, (expected, actual)) in cpu
            .linear_premultiplied()
            .iter()
            .zip(native_pixels)
            .enumerate()
        {
            if expected[3] == 1.0 && actual[3] == 1.0 {
                checked += 1;
                for c in 0..4 {
                    assert!(
                        (expected[c] - actual[c]).abs() <= 0.002,
                        "native filtered {samples:?} pixel={i} channel={c} cpu={} gpu={}",
                        expected[c],
                        actual[c]
                    );
                }
            }
        }
        assert!(checked > 50);
        eprintln!(
            "native gated filtered {samples:?}: {checked} pixels on {:?}",
            adapter.get_info()
        );
        drop(native_bytes);
        native_readback.unmap();
        let exact_native = GpuHeadroom3d {
            owned_bytes: verified.frame().peak_bound_bytes(),
            metadata_bytes: verified.frame().metadata_bytes(),
        };
        let exact_work = verified.frame().model_work();
        // The allocation-free preflight must predict the actual gated viewport receipt.
        let preflight = native
            .preflight_filtered(&device, &adapter, sources, native_room, 1_000_000_000)
            .unwrap();
        assert_eq!(preflight.peak_bound_bytes, exact_native.owned_bytes);
        assert_eq!(preflight.metadata_bytes, exact_native.metadata_bytes);
        assert_eq!(preflight.model_work, exact_work);
        // The exposure budget must include every extra validation without charging a second draw.
        assert!(preflight.preflight_work > 0);
        let combined = exact_work + 2 * preflight.preflight_work;
        assert_eq!(
            preflight.work_with_extra_preflights(2, combined).unwrap(),
            combined
        );
        assert!(
            preflight
                .work_with_extra_preflights(2, combined - 1)
                .is_err()
        );
        assert_eq!(
            preflight.work_with_extra_preflights(0, exact_work).unwrap(),
            exact_work
        );
        assert!(
            preflight
                .work_with_extra_preflights(u64::MAX, u64::MAX)
                .is_err()
        );
        assert!(
            native
                .preflight_filtered(&device, &adapter, sources, exact_native, exact_work)
                .is_ok()
        );
        assert!(
            native
                .preflight_filtered(&device, &adapter, sources, exact_native, exact_work - 1)
                .is_err()
        );
        drop(verified);
        if samples == SpatialSamples3d::Center {
            // A full native admission accepts its recorded limits and rejects each one-less limit.
            assert!(
                native
                    .encode_filtered(&device, &adapter, sources, exact_native, exact_work)
                    .is_ok()
            );
            assert!(
                native
                    .encode_filtered(
                        &device,
                        &adapter,
                        sources,
                        GpuHeadroom3d {
                            owned_bytes: exact_native.owned_bytes - 1,
                            ..exact_native
                        },
                        exact_work
                    )
                    .is_err()
            );
            assert!(
                native
                    .encode_filtered(
                        &device,
                        &adapter,
                        sources,
                        GpuHeadroom3d {
                            metadata_bytes: exact_native.metadata_bytes - 1,
                            ..exact_native
                        },
                        exact_work
                    )
                    .is_err()
            );
            assert!(
                native
                    .encode_filtered(&device, &adapter, sources, exact_native, exact_work - 1)
                    .is_err()
            );
        }
        // Equal pixels in a different owner do not prove captured-source identity.
        let foreign_pixels = tex.linear_rgba().to_vec();
        let foreign_chain = MipChain3d::build(64, 64, &foreign_pixels, u64::MAX, u64::MAX).unwrap();
        let large = FilteredHeadroom3d {
            resource_bytes: 1 << 30,
            metadata_bytes: 1 << 27,
            work: 1_000_000_000,
        };
        assert!(
            GpuFilteredResources3d::preflight(
                &device,
                &adapter,
                FilteredSources3d {
                    chains: &[&foreign_chain],
                    ..sources
                },
                large
            )
            .is_err()
        );
        let mut stale_inputs = inputs.clone();
        stale_inputs
            .asset_bytes
            .insert("checker".into(), png(1, 1, &[0, 0, 0, 255]));
        assert!(
            GpuFilteredResources3d::preflight(
                &device,
                &adapter,
                FilteredSources3d {
                    textures: GpuTextureSources3d {
                        inputs: &stale_inputs,
                        ..sources.textures
                    },
                    ..sources
                },
                large
            )
            .is_err()
        );
        let receipt = GpuFilteredResources3d::preflight(&device, &adapter, sources, large).unwrap();
        let exact = FilteredHeadroom3d {
            resource_bytes: receipt.resource_bytes,
            metadata_bytes: receipt.metadata_bytes,
            work: receipt.work,
        };
        assert!(
            GpuFilteredResources3d::preflight(
                &device,
                &adapter,
                sources,
                FilteredHeadroom3d {
                    resource_bytes: exact.resource_bytes - 1,
                    ..exact
                }
            )
            .is_err()
        );
        assert!(
            GpuFilteredResources3d::preflight(
                &device,
                &adapter,
                sources,
                FilteredHeadroom3d {
                    metadata_bytes: exact.metadata_bytes - 1,
                    ..exact
                }
            )
            .is_err()
        );
        assert!(
            GpuFilteredResources3d::preflight(
                &device,
                &adapter,
                sources,
                FilteredHeadroom3d {
                    work: exact.work - 1,
                    ..exact
                }
            )
            .is_err()
        );
        let mut upload_commands =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let resources =
            GpuFilteredResources3d::encode(&device, &adapter, &mut upload_commands, sources, exact)
                .unwrap();
        assert_eq!(resources.receipt(), receipt);
        assert_eq!(resources.source(), prepared.digest());
        queue.submit([upload_commands.finish()]);
        let footprint_upload = resources.footprint();
        let mut accumulated = vec![[0.0_f32; 4]; 64 * 64];
        for (pass_index, pass) in prepared.uv().scene().camera_passes().iter().enumerate() {
            // The outside source vertex clips into a fan; every emitted triangle shares its source plane.
            assert_eq!(pass.vertices().len(), 6);
            let plane_mapping = prepared.mapping(pass_index).unwrap();
            assert_eq!(plane_mapping, &[Some(0), Some(0)]);
            let clip: Vec<[f32; 20]> = pass
                .vertices()
                .iter()
                .map(|v| {
                    let mut fields = [0.0; 20];
                    fields[0..4].copy_from_slice(&v.clip);
                    fields[4..8].copy_from_slice(&v.view_position);
                    fields[8..12].copy_from_slice(&v.view_normal);
                    fields[12..16].copy_from_slice(&v.linear_vertex_rgba);
                    fields[16..20].copy_from_slice(&v.shadow_clip);
                    fields
                })
                .collect();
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
            // Uniform bytes reproduce the prepared material and one directional light.
            let state = prepared.uv().scene();
            assert_eq!(state.lights().len(), 1);
            let light = state.lights()[0];
            let material = pass.draws()[0].material;
            let mut globals = [0u8; super::gpu::GLOBAL_BYTES as usize];
            for (offset, value) in [(0, 64u32), (4, 64), (8, 1), (12, u32::MAX)] {
                globals[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            }
            let put = |out: &mut [u8], offset: usize, value: f32| {
                out[offset..offset + 4].copy_from_slice(&value.to_le_bytes())
            };
            for (i, v) in state.ambient_rgb().into_iter().enumerate() {
                put(&mut globals, 16 + 4 * i, v);
            }
            for (i, v) in light.view_direction.into_iter().enumerate() {
                put(&mut globals, 48 + 4 * i, v);
            }
            put(&mut globals, 60, light.intensity);
            for (i, v) in light.linear_rgb.into_iter().enumerate() {
                put(&mut globals, 64 + 4 * i, v);
            }
            let mut mat = [0u8; 112];
            for (i, v) in material.linear_base_rgba.into_iter().enumerate() {
                put(&mut mat, 4 * i, v);
            }
            for (i, v) in material.specular_rgb.into_iter().enumerate() {
                put(&mut mat, 16 + 4 * i, v);
            }
            put(&mut mat, 28, material.shininess);
            put(&mut mat, 32, material.diffuse);
            for (i, v) in material.style.into_iter().enumerate() {
                put(&mut mat, 80 + 4 * i, v);
            }
            for (i, v) in material.optics.into_iter().enumerate() {
                put(&mut mat, 96 + 4 * i, v);
            }
            let global_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: &globals,
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let material_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: &mat,
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let shadow = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let shadow_view = shadow.create_view(&Default::default());
            let environment_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: &[0; 16],
                usage: wgpu::BufferUsages::STORAGE,
            });
            let global_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &globals_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: global_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&shadow_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: environment_buffer.as_entire_binding(),
                    },
                ],
            });
            let material_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &material_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: material_buffer.as_entire_binding(),
                }],
            });
            let texture_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &texture_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(resources.view(0).unwrap()),
                }],
            });
            let footprint_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &footprint_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: indices.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: plane_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: footprint_upload.error_status().as_entire_binding(),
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
                draw.set_bind_group(0, &global_bind, &[]);
                draw.set_bind_group(1, &material_bind, &[]);
                draw.set_bind_group(2, &texture_bind, &[]);
                draw.set_bind_group(3, &footprint_bind, &[]);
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
            // The frame cannot be accepted until the status from this submission is read.
            let status_readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("test-footprint-status-readback"),
                size: 4,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            commands.copy_buffer_to_buffer(
                footprint_upload.error_status(),
                0,
                &status_readback,
                0,
                4,
            );
            let submission = queue.submit([commands.finish()]);
            let (send, recv) = mpsc::sync_channel(1);
            readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                let _ = send.send(r);
            });
            let (status_send, status_recv) = mpsc::sync_channel(1);
            status_readback
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |r| {
                    let _ = status_send.send(r);
                });
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(Duration::from_secs(30)),
                })
                .unwrap();
            recv.recv_timeout(Duration::from_secs(1)).unwrap().unwrap();
            status_recv
                .recv_timeout(Duration::from_secs(1))
                .unwrap()
                .unwrap();
            let status = status_readback.slice(..).get_mapped_range().unwrap();
            GpuFootprintUpload3d::validate_status(&status).unwrap();
            drop(status);
            status_readback.unmap();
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
            if pass_index + 1 == state.camera_passes().len() {
                // Deliberately exercise missing mapping, bad plane index and invalid Q.
                let missing = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::cast_slice(&[u32::MAX; 2]),
                    usage: wgpu::BufferUsages::STORAGE,
                });
                let out_of_range = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::cast_slice(&[1u32; 2]),
                    usage: wgpu::BufferUsages::STORAGE,
                });
                let bad_planes = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::cast_slice(&[[0.0f32; 4], [0.0; 4], [-1.0, 0.0, 0.0, 0.0]]),
                    usage: wgpu::BufferUsages::STORAGE,
                });
                let make_bind = |map: &wgpu::Buffer, planes: &wgpu::Buffer| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: None,
                        layout: &footprint_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: map.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: planes.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: footprint_upload.error_status().as_entire_binding(),
                            },
                        ],
                    })
                };
                let bad_bindings = [
                    make_bind(&missing, plane_buffer),
                    make_bind(&out_of_range, plane_buffer),
                    make_bind(indices, &bad_planes),
                ];
                let mut commands =
                    device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                {
                    let view = target.create_view(&Default::default());
                    let mut draw = commands.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("footprint error injection"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        ..Default::default()
                    });
                    draw.set_pipeline(&pipeline);
                    draw.set_bind_group(0, &global_bind, &[]);
                    draw.set_bind_group(1, &material_bind, &[]);
                    draw.set_bind_group(2, &texture_bind, &[]);
                    draw.set_vertex_buffer(0, vertices.slice(..));
                    for bind in &bad_bindings {
                        draw.set_bind_group(3, bind, &[]);
                        draw.draw(0..clip.len() as u32, 0..1);
                    }
                }
                commands.copy_buffer_to_buffer(
                    footprint_upload.error_status(),
                    0,
                    &status_readback,
                    0,
                    4,
                );
                let submission = queue.submit([commands.finish()]);
                let (send, recv) = mpsc::sync_channel(1);
                status_readback
                    .slice(..)
                    .map_async(wgpu::MapMode::Read, move |r| {
                        let _ = send.send(r);
                    });
                device
                    .poll(wgpu::PollType::Wait {
                        submission_index: Some(submission),
                        timeout: Some(Duration::from_secs(30)),
                    })
                    .unwrap();
                recv.recv_timeout(Duration::from_secs(1)).unwrap().unwrap();
                let status = status_readback.slice(..).get_mapped_range().unwrap();
                assert_eq!(&*status, &[7, 0, 0, 0]);
                assert!(GpuFootprintUpload3d::validate_status(&status).is_err());
                assert!(GpuFootprintUpload3d::validate_status(&status[..3]).is_err());
                drop(status);
                status_readback.unmap();
            }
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
            "lit mip clipped raster {samples:?}: {interiors} fully covered pixels on {:?}",
            adapter.get_info()
        );
    }
}
