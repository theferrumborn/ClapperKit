//! Research-only per-pass CPU/GPU coverage observation; not a production renderer.

#[cfg(all(feature = "gpu", target_os = "macos"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use rve_render::scene3d::{
        gpu::{GpuHeadroom3d, GpuInput3d, GpuNative3d, GpuPass3d},
        prepare::{PreparationBudget3d, PreparedScene3d},
        raster::RasterTriangle3d,
    };
    use rve_scene::{Content, FrameSample, scene3d::SourceLimits3d, scene3d_eval::sample_scene3d};
    use serde_json::{Value, json};
    use std::{fs, path::PathBuf, sync::mpsc, time::Duration};

    let mut arguments = std::env::args_os().skip(1);
    let variants = PathBuf::from(arguments.next().ok_or("expected variant directory")?);
    let report: Value = serde_json::from_slice(&fs::read(
        arguments.next().ok_or("expected isolation report")?,
    )?)?;
    if arguments.next().is_some() {
        return Err("unexpected argument".into());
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
        label: Some("scene21-pass-coverage-probe"),
        required_limits: adapter.limits(),
        ..Default::default()
    }))?;
    let gpu = GpuNative3d::new(&device, &adapter)?;
    let mut observations = Vec::new();
    let records = report["records"].as_array().ok_or("missing records")?;
    for record in records
        .iter()
        .filter(|record| record["object"] == "receiver")
    {
        let frame = record["frame"].as_u64().ok_or("invalid frame")?;
        let triangle = record["triangle"].as_u64().ok_or("invalid triangle")?;
        if triangle > 1 {
            return Err("invalid receiver triangle".into());
        }
        let mismatches: Vec<_> = record["locations"]
            .as_array()
            .ok_or("missing locations")?
            .iter()
            .filter(|item| {
                item["absolute_error"]["hardware"]
                    .as_array()
                    .is_some_and(|values| values.iter().any(|v| v.as_u64().is_some_and(|x| x > 8)))
            })
            .collect();
        if mismatches.is_empty() {
            continue;
        }
        let scene_path = variants.join(format!("receiver-{triangle}.scene.json"));
        let scene = rve_scene::parse_scene_bytes(&fs::read(scene_path)?)?;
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
            "coverage-probe",
        )?;
        let prepared = PreparedScene3d::prepare(&state, PreparationBudget3d::default())?;
        if prepared.size() != [128, 128] || prepared.camera_passes().len() != 4 {
            return Err("expected fixed-four 128x128 fixture".into());
        }
        for item in mismatches {
            let coordinates = item["xy"].as_array().ok_or("missing coordinates")?;
            let x = u32::try_from(coordinates.first().and_then(Value::as_u64).ok_or("bad x")?)?;
            let y = u32::try_from(coordinates.get(1).and_then(Value::as_u64).ok_or("bad y")?)?;
            if x >= 128 || y >= 128 {
                return Err("coordinate outside viewport".into());
            }
            for (pass_index, pass) in prepared.camera_passes().iter().enumerate() {
                let mut cpu_covered = 0_u32;
                for draw in pass.draws() {
                    let start = draw.first_vertex as usize;
                    let end = start + draw.vertex_count as usize;
                    for vertices in pass.vertices()[start..end].chunks_exact(3) {
                        let raster = [
                            vertices[0].raster_vertex(),
                            vertices[1].raster_vertex(),
                            vertices[2].raster_vertex(),
                        ];
                        if RasterTriangle3d::new(
                            raster,
                            prepared.size(),
                            draw.winding_reversed,
                            draw.cull_back,
                        )?
                        .and_then(|triangle| triangle.sample(x, y))
                        .is_some()
                        {
                            cpu_covered += 1;
                        }
                    }
                }
                // Borrow one already-jittered prepared pass; transparent clear exposes coverage in alpha.
                let gpu_pass = [GpuPass3d {
                    vertices: pass.vertices(),
                    draws: pass.draws(),
                }];
                let input = GpuInput3d {
                    lens_offsets: [[0.0; 2]; 4],
                    post_process_dof: None,
                    outline_strength: 0.0,
                    atmosphere: None,
                    environment: None,
                    size: prepared.size(),
                    clear_linear_rgba: [0.0; 4],
                    ambient_rgb: [1.0; 3],
                    lights: &[],
                    camera_passes: &gpu_pass,
                    shadow: None,
                };
                let encoded = gpu.encode(
                    &device,
                    &input,
                    GpuHeadroom3d {
                        owned_bytes: u64::MAX,
                        metadata_bytes: u64::MAX,
                    },
                )?;
                let bytes = 128 * 128 * 16;
                let staging = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("scene21-pass-coverage-readback"),
                    size: bytes,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                let mut copy =
                    device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                copy.copy_buffer_to_buffer(encoded.viewport.output(), 0, &staging, 0, bytes);
                let submission = queue.submit([encoded.commands, copy.finish()]);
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
                let offset = ((y * 128 + x) * 16 + 12) as usize;
                let alpha = f32::from_le_bytes(mapped[offset..offset + 4].try_into()?);
                if !alpha.is_finite() || !(0.0..=1.0).contains(&alpha) {
                    return Err("invalid GPU alpha".into());
                }
                drop(mapped);
                staging.unmap();
                observations.push(json!({"frame":frame,"triangle":triangle,"xy":[x,y],
                    "pass":pass_index,"cpu_covered_triangles":cpu_covered,
                    "gpu_alpha":alpha,"gpu_covered":alpha > 0.000001}));
            }
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({"adapter":format!("{:?}",adapter.get_info()),
            "mode":if cfg!(feature="gpu-canonical-raster") {"canonical"} else {"hardware"},
            "observations":observations,"scope":"One prepared jittered pass and isolated receiver triangle; transparent clear, altered lighting and no shadow. Not full-scene output."}))?
    );
    Ok(())
}

#[cfg(not(all(feature = "gpu", target_os = "macos")))]
fn main() {
    eprintln!("this diagnostic requires macOS and the gpu feature");
}
