//! Reproducible 1080p minification diagnostic; no video or visual approval.
use super::{
    cpu::CpuViewport3d,
    gpu::{GpuHeadroom3d, GpuNative3d},
    gpu_filtered_resources::FilteredSources3d,
    gpu_footprint_pack::GpuFootprintPack3d,
    gpu_texture_resources::GpuTextureSources3d,
    mipmap::MipChain3d,
    prepare::{PreparationBudget3d, PreparedScene3d},
};
use crate::{Backend, Renderer, RendererInputs};
use rve_core::FrameSample;
use rve_scene::{
    Content, parse_scene_bytes, scene3d::SourceLimits3d, scene3d_eval::sample_scene3d,
};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    time::Duration,
};

fn write_png(path: &std::path::Path, rgba: &[u8]) {
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(file, 1920, 1080);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(rgba).unwrap();
    writer.finish().unwrap();
}

fn rgba8(pixels: &[[f32; 4]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() * 4);
    for pixel in pixels {
        let alpha = pixel[3].clamp(0.0, 1.0);
        // PNG stores straight sRGB, while native viewport pixels are linear premultiplied.
        for &v in &pixel[..3] {
            let straight = if alpha > 0.0 { v / alpha } else { 0.0 };
            out.push((crate::linear_to_srgb(straight).clamp(0.0, 1.0) * 255.0).round() as u8);
        }
        out.push((alpha * 255.0).round() as u8);
    }
    out
}

#[test]
#[ignore = "bounded 1080p hardware diagnostic writes still frames to KIOXIA"]
fn actual_1080p_checker_minification_cpu_gpu_two_frames() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let input_dir = root.join("fixtures/native3d-texture-minification-v1");
    let output_dir = root.join("fixtures/native3d-mip-1080-v1");
    std::fs::create_dir_all(&output_dir).unwrap();
    let scene = parse_scene_bytes(&std::fs::read(input_dir.join("scene.json")).unwrap()).unwrap();
    scene.validate().unwrap();
    let (native_scene, bindings) = match &scene.layers[0].content {
        Content::Scene3dTextured { scene, textures } => (scene.as_ref(), textures.as_ref()),
        _ => panic!("expected the retained Scene23 textured diagnostic"),
    };
    assert_eq!([native_scene.width, native_scene.height], [1920, 1080]);
    let mut inputs = RendererInputs::default();
    inputs.asset_bytes.insert(
        "pattern".into(),
        Arc::from(std::fs::read(input_dir.join("pattern.png")).unwrap()),
    );
    let mut renderer = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu).unwrap();
    let texture = renderer
        .prepare_bound_native_texture(&scene, "pattern", u64::MAX, u64::MAX)
        .unwrap();
    let textures = [texture];
    let texture = textures[0].texture();
    let size = texture.size();
    let chain =
        MipChain3d::build(size[0], size[1], texture.linear_rgba(), u64::MAX, u64::MAX).unwrap();
    let chain_views = [&chain];
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(desc);
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("a hardware adapter is required");
    assert_ne!(
        adapter.get_info().device_type,
        wgpu::DeviceType::Cpu,
        "software adapter cannot prove GPU behavior"
    );
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .unwrap();
    let gpu = GpuNative3d::new(&device, &adapter).unwrap();
    let mut images = Vec::new();
    let mut reports = Vec::new();
    for frame in 0..2 {
        let sampled = sample_scene3d(
            native_scene,
            FrameSample::integer(frame),
            2,
            &SourceLimits3d::default(),
            "1080 mip diagnostic",
        )
        .unwrap();
        let prepared = PreparedScene3d::prepare_with_texture_footprints(
            &sampled,
            bindings,
            PreparationBudget3d::default(),
        )
        .unwrap();
        let cpu = CpuViewport3d::render_filtered(
            &prepared,
            bindings,
            &textures,
            &chain_views,
            &inputs,
            u64::MAX,
            u64::MAX,
        )
        .unwrap();
        let packed = GpuFootprintPack3d::build(
            &prepared,
            device.limits().max_storage_buffer_binding_size,
            128 * 1024 * 1024,
            1_000_000_000,
        )
        .unwrap();
        let sources = FilteredSources3d {
            textures: GpuTextureSources3d {
                prepared: prepared.uv(),
                bindings,
                textures: &textures,
                inputs: &inputs,
            },
            footprint: &prepared,
            packed: &packed,
            chains: &chain_views,
        };
        let pending = gpu
            .encode_filtered(
                &device,
                &adapter,
                sources,
                GpuHeadroom3d {
                    owned_bytes: 1 << 30,
                    metadata_bytes: 1 << 27,
                },
                1_000_000_000,
            )
            .unwrap();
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
            Err(_) => panic!("status not verified"),
        };
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("1080 diagnostic readback"),
            size: 1920 * 1080 * 16,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut copy = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        copy.copy_buffer_to_buffer(verified.frame().output(), 0, &readback, 0, 1920 * 1080 * 16);
        let submission = queue.submit([copy.finish()]);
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
        let map = readback.slice(..).get_mapped_range().unwrap();
        let gpu_pixels = bytemuck::cast_slice::<u8, [f32; 4]>(&map);
        let gpu_rgba = rgba8(gpu_pixels);
        let cpu_rgba = rgba8(cpu.linear_premultiplied());
        write_png(&output_dir.join(format!("gpu-{frame}.png")), &gpu_rgba);
        write_png(&output_dir.join(format!("cpu-{frame}.png")), &cpu_rgba);
        let mut min = 255u8;
        let mut max = 0u8;
        let mut sum = 0u64;
        let mut sumsq = 0u64;
        let mut max_difference = 0u8;
        for y in 515..565 {
            for x in 910..1010 {
                let index = (y * 1920 + x) * 4;
                assert_eq!(gpu_rgba[index + 3], 255, "ROI must be fully covered");
                let v = gpu_rgba[index];
                min = min.min(v);
                max = max.max(v);
                sum += u64::from(v);
                sumsq += u64::from(v) * u64::from(v);
                for c in 0..4 {
                    max_difference =
                        max_difference.max(gpu_rgba[index + c].abs_diff(cpu_rgba[index + c]));
                }
            }
        }
        let mean = sum as f64 / 5000.0;
        let variance = (sumsq as f64 / 5000.0 - mean * mean).max(0.0);
        reports.push(serde_json::json!({"frame":frame,"min":min,"max":max,"mean":mean,"stddev":variance.sqrt(),"roi_max_cpu_gpu_code_difference":max_difference,
            "gpu_peak_modeled_bytes":verified.frame().peak_bound_bytes(),"gpu_work_modeled":verified.frame().model_work()}));
        images.push(gpu_rgba);
        drop(map);
        readback.unmap();
    }
    let mut changed = 0u32;
    let mut sumdiff = 0u64;
    let mut maxdiff = 0u8;
    for y in 515..565 {
        for x in 910..1010 {
            let i = (y * 1920 + x) * 4;
            let d = images[0][i].abs_diff(images[1][i]);
            changed += u32::from(d != 0);
            sumdiff += u64::from(d);
            maxdiff = maxdiff.max(d);
        }
    }
    let report = serde_json::json!({"scope":"two raw 1920x1080 Fixed4 native viewport stills, interior ROI; not a video or visual approval",
        "adapter":format!("{:?}", adapter.get_info()), "roi":[910,515,1010,565], "frames":reports,
        "temporal":{"changed_pixels":changed,"max_code_difference":maxdiff,"mean_abs_code_difference":sumdiff as f64 / 5000.0}});
    std::fs::write(
        output_dir.join("metrics.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    eprintln!("{report}");
}
