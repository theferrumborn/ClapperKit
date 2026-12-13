//! Actual GPU upload and texture sharing checks; not a textured 3D draw test.

use super::{
    gpu_texture_resources::{GpuTextureHeadroom3d, GpuTextureResources3d, GpuTextureSources3d},
    prepare::{PreparationBudget3d, PreparedScene3d},
    texture::OpaqueTexture3d,
};
use crate::RendererInputs;
use rve_core::FrameSample;
use rve_scene::{
    Scene,
    scene3d::{Scene3d, SourceLimits3d},
    scene3d_eval::sample_scene3d,
    texture3d::{MaterialTextureBinding3d, MeshUvBinding3d, TextureBindings3d},
};
use serde_json::json;
use std::{
    sync::{Arc, mpsc},
    time::Duration,
};

const ENTRY: &str = r#"
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> output: array<vec4<f32>>;
@compute @workgroup_size(1)
fn sample_one() { output[0] = native_sample_opaque_texture(source, vec2<f32>(0.5, 0.5)); }
"#;

#[test]
fn gpu_upload_shares_texture_and_matches_cpu_sampler() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no GPU adapter for native texture resource test");
        return;
    };
    let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
    if !adapter
        .get_texture_format_features(wgpu::TextureFormat::Rgba32Float)
        .allowed_usages
        .contains(usage)
    {
        eprintln!("SKIP: RGBA32Float upload or sampling unsupported");
        return;
    }
    let Ok((device, queue)) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        eprintln!("SKIP: cannot create device for native texture resource test");
        return;
    };
    if device.limits().max_sampled_textures_per_shader_stage < 2
        || device.limits().max_bind_groups < 3
    {
        eprintln!("SKIP: GPU device limits cannot support native texture path");
        return;
    }
    let native: Scene3d = serde_json::from_value(json!({
        "width":8,"height":8,"clear_rgba":[0,0,0,0],"samples":"center",
        "meshes":[{"id":"mesh","source":{"type":"indexed","vertices":[
            {"position":[-0.5,-0.5,-2],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0.5,-0.5,-2],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0,0.5,-2],"normal":[0,0,1],"color":[1,1,1,1]}],"triangles":[[0,1,2]]}}],
        "materials":[
            {"id":"one","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},"diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"},
            {"id":"two","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},"diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"}],
        "objects":[{"id":"object","mesh":"mesh","material":"one",
            "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
            "animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false}],
        "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},"animations":{"translation":[],"rotation":[]},
            "projection":{"type":"orthographic","vertical_span":2},"near":1,"far":9},
        "ambient_rgb":[1,1,1],"lights":[]
    })).unwrap();
    let root: Scene = serde_json::from_value(json!({
        "schema_version":2,"name":"GPU resource fixture","width":8,"height":8,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,"background":[0,0,0,0],"fonts":[],"layers":[],
        "assets":[{"id":"texture","path":"texture.png","kind":"png"}]
    })).unwrap();
    let bindings = TextureBindings3d {
        normal_maps: vec![],
        metallic_roughness: vec![],
        emissive: vec![],
        mesh_uvs: vec![MeshUvBinding3d {
            tangents: vec![],
            mesh: "mesh".into(),
            uv: vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
        }],
        materials: vec![
            MaterialTextureBinding3d {
                material: "one".into(),
                asset: "texture".into(),
            },
            MaterialTextureBinding3d {
                material: "two".into(),
                asset: "texture".into(),
            },
        ],
    };
    bindings.validate(&native, &root.assets, u64::MAX).unwrap();
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "texture",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let rgba = [
        128, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
    ];
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 2, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&rgba).unwrap();
        writer.finish().unwrap();
    }
    let mut inputs = RendererInputs::default();
    inputs.asset_bytes.insert("texture".into(), Arc::from(png));
    let mut renderer =
        crate::Renderer::new_with_inputs(&root, inputs.clone(), crate::Backend::Cpu).unwrap();
    let texture = renderer
        .prepare_bound_native_texture(&root, "texture", u64::MAX, u64::MAX)
        .unwrap();
    let textures = [texture.clone(), texture];
    let sources = GpuTextureSources3d {
        prepared: &prepared,
        bindings: &bindings,
        textures: &textures,
        inputs: &inputs,
    };
    let full = GpuTextureHeadroom3d {
        resource_bytes: u64::MAX,
        host_metadata_bytes: u64::MAX,
        work: u64::MAX,
    };
    let mut commands = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    // All rejected preflights happen before any upload command is recorded.
    let none = GpuTextureHeadroom3d {
        resource_bytes: 0,
        ..full
    };
    assert!(
        GpuTextureResources3d::encode(&device, &adapter, &mut commands, sources, none).is_err()
    );
    let none = GpuTextureHeadroom3d { work: 0, ..full };
    assert!(
        GpuTextureResources3d::encode(&device, &adapter, &mut commands, sources, none).is_err()
    );
    let mut changed = inputs.clone();
    changed
        .asset_bytes
        .insert("texture".into(), Arc::from(&b"different snapshot"[..]));
    assert!(
        GpuTextureResources3d::encode(
            &device,
            &adapter,
            &mut commands,
            GpuTextureSources3d {
                inputs: &changed,
                ..sources
            },
            full
        )
        .is_err()
    );
    let gpu =
        GpuTextureResources3d::encode(&device, &adapter, &mut commands, sources, full).unwrap();
    let receipt = gpu.receipt();
    // Both material bindings share one 2×2 texture and one padded staging upload.
    assert_eq!(receipt.staging_bytes, 2 * 256);
    assert_eq!(receipt.texture_bytes, 64 * 256);
    assert!(receipt.host_packing_bytes >= receipt.staging_bytes);
    // The receipt is a usable shared budget boundary, not only a zero-limit check.
    let mut rejected = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let tight_work = GpuTextureHeadroom3d {
        work: receipt.work - 1,
        ..full
    };
    assert!(
        GpuTextureResources3d::encode(&device, &adapter, &mut rejected, sources, tight_work)
            .is_err()
    );
    let tight_bytes = GpuTextureHeadroom3d {
        resource_bytes: receipt.tracked_total_bytes - 1,
        ..full
    };
    assert!(
        GpuTextureResources3d::encode(&device, &adapter, &mut rejected, sources, tight_bytes)
            .is_err()
    );
    let tight_host = GpuTextureHeadroom3d {
        host_metadata_bytes: receipt.host_metadata_bytes - 1,
        ..full
    };
    assert!(
        GpuTextureResources3d::encode(&device, &adapter, &mut rejected, sources, tight_host)
            .is_err()
    );
    assert!(std::ptr::eq(
        gpu.view_for_binding(0).unwrap(),
        gpu.view_for_binding(1).unwrap()
    ));
    assert!(gpu.view_for_binding(2).is_none());
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("gpu-upload-test-layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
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
        label: Some("gpu-upload-test-pipeline-layout"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("gpu-upload-test-shader"),
        source: wgpu::ShaderSource::Wgsl(
            format!("{}\n{}", include_str!("gpu_texture.wgsl"), ENTRY).into(),
        ),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("gpu-upload-test-pipeline"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("sample_one"),
        compilation_options: Default::default(),
        cache: None,
    });
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(gpu.view_for_binding(1).unwrap()),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: output.as_entire_binding(),
            },
        ],
    });
    {
        let mut pass = commands.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    commands.copy_buffer_to_buffer(&output, 0, &readback, 0, 16);
    let submission = queue.submit([commands.finish()]);
    let (sender, receiver) = mpsc::sync_channel(1);
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |status| {
            let _ = sender.send(status);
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
    let mapped = readback.slice(..).get_mapped_range().unwrap();
    let result = bytemuck::cast_slice::<u8, [f32; 4]>(&mapped)[0];
    let reference = OpaqueTexture3d::from_rgba8(2, 2, &rgba, 1024 * 1024)
        .unwrap()
        .sample_clamped([0.5, 0.5])
        .unwrap();
    for i in 0..4 {
        assert!(
            (result[i] - reference[i]).abs() <= 3.0e-6,
            "channel {i}: {} != {}",
            result[i],
            reference[i]
        );
    }
    drop(mapped);
    readback.unmap();
    eprintln!("native texture resource tested on {:?}", adapter.get_info());
}
