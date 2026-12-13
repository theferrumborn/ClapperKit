//! Research-only Q54 Metal edge checks against actual prepared UHD triangles.
// This measures a compute predicate, not a production rasterizer or encoded output.

#[cfg(all(feature = "gpu", target_os = "macos"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use rve_render::scene3d::prepare::{PreparationBudget3d, PreparedScene3d};
    use rve_render::scene3d::raster::RasterTriangle3d;
    use rve_scene::{
        Content, FrameSample, Scene, scene3d::SourceLimits3d, scene3d_eval::sample_scene3d,
    };
    use std::{error::Error, fs, sync::mpsc, time::Duration};
    use wgpu::util::DeviceExt;

    let path = std::env::args_os()
        .nth(1)
        .ok_or("expected center-sample scene")?;
    let scene: Scene = rve_scene::parse_scene_bytes(&fs::read(path)?)?;
    let native = scene
        .layers
        .iter()
        .find_map(|layer| match &layer.content {
            Content::Scene3d { scene } => Some(scene),
            _ => None,
        })
        .ok_or("missing native 3D scene")?;
    let state = sample_scene3d(
        native,
        FrameSample::integer(0),
        scene.duration_frames,
        &SourceLimits3d::default(),
        "q54-fixture",
    )?;
    let prepared = PreparedScene3d::prepare(&state, PreparationBudget3d::default())?;
    if prepared.size() != [3840, 2160] || prepared.camera_passes().len() != 1 {
        return Err("expected the recorded center-sample UHD fixture".into());
    }
    // These centers include every >8-code pixel in the independently recorded fixture.
    let mut centers = vec![[1396_u32, 1050_u32], [1127, 863], [926, 1000]];
    for step in 0..9 {
        centers.push([2257 - 9 * step, 667 + 11 * step]);
        centers.push([2185 + 9 * step, 1404 + 11 * step]);
    }
    let pass = &prepared.camera_passes()[0];
    let [width, height] = prepared.size();
    let full_frame = std::env::var_os("RVE_Q54_FULL_FRAME").is_some();
    let mut full_cpu = if full_frame {
        vec![0_u8; width as usize * height as usize]
    } else {
        Vec::new()
    };
    let mut input = Vec::<u32>::new();
    let mut expected_edges = Vec::<u32>::new();
    let mut expected_triangles = Vec::<bool>::new();
    let mut center_groups = Vec::<Option<usize>>::new();
    let mut cpu_coverage = vec![false; centers.len()];
    let mut rectangle_triangles = Vec::<u32>::new();
    let mut candidate_work = 0_u64;
    let mut triangles = 0usize;
    for draw in pass.draws() {
        let start = draw.first_vertex as usize;
        let end = start + draw.vertex_count as usize;
        for vertices in pass.vertices()[start..end].chunks_exact(3) {
            let raster = [
                vertices[0].raster_vertex(),
                vertices[1].raster_vertex(),
                vertices[2].raster_vertex(),
            ];
            let Some(triangle) = RasterTriangle3d::new(
                raster,
                [width, height],
                draw.winding_reversed,
                draw.cull_back,
            )?
            else {
                continue;
            };
            triangles += 1;
            let mut screen = vertices
                .iter()
                .map(|vertex| {
                    let [x, y, _, w] = vertex.clip.map(f64::from);
                    [
                        f64::from(width) * (x / w + 1.0) * 0.5,
                        f64::from(height) * (1.0 - y / w) * 0.5,
                    ]
                })
                .collect::<Vec<_>>();
            let edge = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| {
                (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
            };
            if edge(screen[0], screen[1], screen[2]) < 0.0 {
                screen.swap(1, 2);
            }
            let bounds = triangle.pixel_bounds();
            candidate_work = candidate_work
                .checked_add(triangle.candidate_samples())
                .ok_or("candidate work overflow")?;
            if candidate_work > 1_000_000_000 {
                return Err("rectangle work budget exceeded".into());
            }
            // The raster prototype uses an integer sample-bounds rectangle per triangle.
            for point in &screen {
                for &value in point {
                    let scaled = value * 2_f64.powi(54);
                    let integer = scaled as u128;
                    if !value.is_finite()
                        || !(0.0..=4096.0).contains(&value)
                        || integer as f64 != scaled
                    {
                        return Err("rectangle coordinate outside Q54 domain".into());
                    }
                    rectangle_triangles.extend([
                        integer as u32,
                        (integer >> 32) as u32,
                        (integer >> 64) as u32,
                    ]);
                }
            }
            rectangle_triangles.extend(bounds);
            if full_frame {
                // This union is an opaque coverage oracle only: it does not model depth or color.
                for y in bounds[1]..bounds[3] {
                    for x in bounds[0]..bounds[2] {
                        if triangle.sample(x, y).is_some() {
                            full_cpu[y as usize * width as usize + x as usize] = 1;
                        }
                    }
                }
            }
            for (center_index, center) in centers.iter().enumerate() {
                // A 3x3 neighborhood tests both sides of each recorded disagreement.
                for dy in -1_i32..=1 {
                    for dx in -1_i32..=1 {
                        let x = (center[0] as i32 + dx) as u32;
                        let y = (center[1] as i32 + dy) as u32;
                        if x < bounds[0] || x >= bounds[2] || y < bounds[1] || y >= bounds[3] {
                            continue;
                        }
                        let point = [f64::from(x) + 0.5, f64::from(y) + 0.5];
                        let covered = triangle.sample(x, y).is_some();
                        expected_triangles.push(covered);
                        let group = (dx == 0 && dy == 0).then_some(center_index);
                        center_groups.push(group);
                        if let Some(group) = group {
                            cpu_coverage[group] |= covered;
                            if covered {
                                println!(
                                    "cpu_cover center={:?} triangle={} bounds={bounds:?} screen={screen:?}",
                                    centers[group],
                                    triangles - 1
                                );
                            }
                        }
                        for [a, b] in [[1, 2], [2, 0], [0, 1]] {
                            let (a, b) = (screen[a], screen[b]);
                            let dx = b[0] - a[0];
                            let dy = b[1] - a[1];
                            let e = edge(a, b, point);
                            let sign = if e > 0.0 {
                                1_i32
                            } else if e < 0.0 {
                                -1
                            } else {
                                0
                            };
                            let inside =
                                sign > 0 || (sign == 0 && (dy < 0.0 || (dy == 0.0 && dx > 0.0)));
                            expected_edges.push(((sign + 1) as u32) | if inside { 4 } else { 0 });
                            for v in [a[0], a[1], b[0], b[1], point[0], point[1]] {
                                if !v.is_finite() || !(0.0..=4096.0).contains(&v) {
                                    return Err("coordinate outside Q54 domain".into());
                                }
                                let scaled = v * 2_f64.powi(54);
                                let integer = scaled as u128;
                                if integer as f64 != scaled {
                                    return Err(
                                        "coordinate is not exactly representable on Q54 grid"
                                            .into(),
                                    );
                                }
                                input.extend([
                                    integer as u32,
                                    (integer >> 32) as u32,
                                    (integer >> 64) as u32,
                                ]);
                            }
                        }
                    }
                }
            }
        }
    }
    if expected_triangles.is_empty() || expected_edges.len() != expected_triangles.len() * 3 {
        return Err("fixture produced no bounded candidates".into());
    }
    if candidate_work > 1_000_000_000 || rectangle_triangles.len() != triangles * 22 {
        return Err("rectangle work or metadata budget exceeded".into());
    }
    // Reuse the unchanged earlier research shader, while retaining its original source hash.
    let source_text = include_str!("coverage_q54_probe.rs");
    let shader = source_text
        .split_once("const SHADER: &str = r#\"")
        .ok_or("missing shader start")?
        .1
        .split_once("\"#;")
        .ok_or("missing shader end")?
        .0;
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: false,
        ..Default::default()
    }))?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
    let data = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("uhd-q54-cases"),
        contents: bytemuck::cast_slice(&input),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = (expected_edges.len() * 4) as u64;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("uhd-q54-result"),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("uhd-q54-readback"),
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let run = |shader: String| -> Result<Vec<u32>, Box<dyn Error>> {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("uhd-q54-shader"),
            source: wgpu::ShaderSource::Wgsl(shader.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("uhd-q54-pipeline"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("uhd-q54-bind"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: data.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(u32::try_from(expected_edges.len())?.div_ceil(64), 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, size);
        let submission = queue.submit([encoder.finish()]);
        let (sender, receiver) = mpsc::sync_channel(1);
        staging
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(Duration::from_secs(120)),
        })?;
        receiver.recv_timeout(Duration::from_secs(1))??;
        let mapped = staging.slice(..).get_mapped_range()?;
        let values = bytemuck::cast_slice::<u8, u32>(&mapped).to_vec();
        drop(mapped);
        staging.unmap();
        Ok(values)
    };
    let actual = run(shader.to_owned())?;
    let edge_mismatches = actual
        .iter()
        .zip(&expected_edges)
        .filter(|(a, b)| a != b)
        .count();
    let triangle_mismatches = actual
        .chunks_exact(3)
        .zip(&expected_triangles)
        .filter(|(edges, expected)| edges.iter().all(|edge| edge & 4 != 0) != **expected)
        .count();
    let mut q54_coverage = vec![false; centers.len()];
    for (edges, group) in actual.chunks_exact(3).zip(&center_groups) {
        if let Some(group) = group {
            q54_coverage[*group] |= edges.iter().all(|edge| edge & 4 != 0);
        }
    }
    // Independently classify the two retained real CLI frames at the exact centers.
    // This fixture's two opaque objects are bright against a dark background.
    let read_frame = |path: &str| -> Result<rve_graphics::RasterImage, Box<dyn Error>> {
        let image =
            rve_graphics::rasterize_png(&fs::read(path)?, &rve_graphics::PngLimits::default())?;
        if [image.width, image.height] != [width, height] {
            return Err("unexpected retained PNG dimensions".into());
        }
        Ok(image)
    };
    let cpu_frame = read_frame("artifacts/native3d-uhd-e2e/cpu-center.png")?;
    let gpu_frame = read_frame("artifacts/native3d-uhd-e2e/gpu-center.png")?;
    let classify = |frame: &rve_graphics::RasterImage, [x, y]: [u32; 2]| {
        let offset = (y as usize * width as usize + x as usize) * 4;
        let rgba = &frame.rgba[offset..offset + 4];
        (
            rgba[0] > 80 || rgba[1] > 50,
            [rgba[0], rgba[1], rgba[2], rgba[3]],
        )
    };
    let mut fixture_cpu_mismatches = 0;
    let mut observed_gpu_disagreements = 0;
    let mut q54_cpu_center_mismatches = 0;
    for (i, &center) in centers.iter().enumerate() {
        let (cpu_visible, cpu_pixel) = classify(&cpu_frame, center);
        let (gpu_visible, gpu_pixel) = classify(&gpu_frame, center);
        fixture_cpu_mismatches += usize::from(cpu_visible != cpu_coverage[i]);
        observed_gpu_disagreements += usize::from(cpu_visible != gpu_visible);
        q54_cpu_center_mismatches += usize::from(q54_coverage[i] != cpu_coverage[i]);
        println!(
            "center=({}, {}) cpu_visible={} gpu_visible={} q54_covered={} cpu={cpu_pixel:?} gpu={gpu_pixel:?}",
            center[0], center[1], cpu_visible, gpu_visible, q54_coverage[i]
        );
    }
    let negative = run(shader.replace(
        "let sign=ordering(left,right);",
        "let sign=ordering(right,left);",
    ))?;
    let negative_mismatches = negative
        .iter()
        .zip(&expected_edges)
        .filter(|(a, b)| a != b)
        .count();
    // Rasterize each triangle's integral sample rectangle, then discard fragments
    // outside the original CPU reference triangle using the same Q54 predicates.
    // The default mode scissors to 21 observed pixels. The optional full-frame
    // mode compares opaque coverage across every sample within the work budget.
    let rectangle_shader = shader
        .split_once("@compute @workgroup_size(64)")
        .ok_or("missing compute entry")?
        .0
        .replace(
            "@group(0) @binding(1) var<storage,read_write> output: array<u32>;",
            "",
        );
    let rectangle_shader = format!(
        r#"{rectangle_shader}
struct RasterOut {{ @builtin(position) position: vec4<f32>, @location(0) @interpolate(flat) triangle: u32 }}
@vertex fn raster_vertex(@builtin(vertex_index) vertex:u32, @builtin(instance_index) triangle:u32)->RasterOut {{
  let k=triangle*22u;
  let right=vertex==1u || vertex==4u || vertex==5u;
  let bottom=vertex==2u || vertex==3u || vertex==5u;
  let x=f32(select(input[k+18u], input[k+20u], right));
  let y=f32(select(input[k+19u], input[k+21u], bottom));
  var out:RasterOut;
  out.position=vec4<f32>(x*(2.0/{width}.0)-1.0,1.0-y*(2.0/{height}.0),0.0,1.0);
  out.triangle=triangle;
  return out;
}}
fn pixel_center(pixel:u32)->Wide {{
  var out=zero();
  out.w[1]=(pixel << 22u) | (1u << 21u);
  out.w[2]=pixel >> 10u;
  return out;
}}
fn edge_inside(ax:Wide,ay:Wide,bx:Wide,by:Wide,px:Wide,py:Wide)->bool {{
  let dx=signed_sub(bx,ax); let dy=signed_sub(by,ay);
  let left=product(dx,signed_sub(py,ay)); let right=product(dy,signed_sub(px,ax));
  let sign=ordering(left,right);
  let tl=dy.neg || (cmp(dy.mag,zero())==0 && !dx.neg && cmp(dx.mag,zero())!=0);
  return sign>0 || (sign==0 && tl);
}}
@fragment fn raster_fragment(in:RasterOut)->@location(0) vec4<f32> {{
  let k=in.triangle*22u;
  let ax=coord(k); let ay=coord(k+3u); let bx=coord(k+6u); let by=coord(k+9u);
  let cx=coord(k+12u); let cy=coord(k+15u);
  let px=pixel_center(u32(in.position.x)); let py=pixel_center(u32(in.position.y));
  if !edge_inside(bx,by,cx,cy,px,py) || !edge_inside(cx,cy,ax,ay,px,py) || !edge_inside(ax,ay,bx,by,px,py) {{ discard; }}
  return vec4<f32>(1.0,1.0,1.0,1.0);
}}
"#
    );
    let all_rectangles = std::env::var_os("RVE_Q54_SHOW_ALL_RECTANGLES").is_some();
    let rectangle_shader = if all_rectangles {
        // Diagnostic control: distinguish missing rectangle fragments from edge rejection.
        rectangle_shader.replace(
            "if !edge_inside(bx,by,cx,cy,px,py) || !edge_inside(cx,cy,ax,ay,px,py) || !edge_inside(ax,ay,bx,by,px,py) { discard; }",
            "if false { discard; }",
        )
    } else {
        rectangle_shader
    };
    let rectangle_data = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("uhd-q54-rectangles"),
        contents: bytemuck::cast_slice(&rectangle_triangles),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let rectangle_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("uhd-q54-rectangle-shader"),
        source: wgpu::ShaderSource::Wgsl(rectangle_shader.into()),
    });
    let raster_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("uhd-q54-rectangle-pipeline"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &rectangle_module,
            entry_point: Some("raster_vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &rectangle_module,
            entry_point: Some("raster_fragment"),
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
    let raster_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("uhd-q54-rectangle-bind"),
        layout: &raster_pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: rectangle_data.as_entire_binding(),
        }],
    });
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("uhd-q54-rectangle-target"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let target_view = target.create_view(&Default::default());
    let rectangle_staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("uhd-q54-rectangle-readback"),
        size: if full_frame {
            u64::from(width) * u64::from(height) * 4
        } else {
            (centers.len() * 256) as u64
        },
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let attachments = [Some(wgpu::RenderPassColorAttachment {
            view: &target_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("uhd-q54-rectangle-render"),
            color_attachments: &attachments,
            depth_stencil_attachment: None,
            ..Default::default()
        });
        pass.set_pipeline(&raster_pipeline);
        pass.set_bind_group(0, &raster_bind, &[]);
        if full_frame {
            pass.draw(0..6, 0..u32::try_from(triangles)?);
        } else {
            for &[x, y] in &centers {
                pass.set_scissor_rect(x, y, 1, 1);
                pass.draw(0..6, 0..u32::try_from(triangles)?);
            }
        }
    }
    if full_frame {
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &rectangle_staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    } else {
        for (index, &[x, y]) in centers.iter().enumerate() {
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &target,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &rectangle_staging,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: (index * 256) as u64,
                        bytes_per_row: None,
                        rows_per_image: None,
                    },
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
    let submission = queue.submit([encoder.finish()]);
    let (sender, receiver) = mpsc::sync_channel(1);
    rectangle_staging
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
    device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(Duration::from_secs(50)),
    })?;
    receiver.recv_timeout(Duration::from_secs(1))??;
    let rectangle_values = rectangle_staging.slice(..).get_mapped_range()?;
    if full_frame {
        println!(
            "full_coverage cpu_pixels={} gpu_pixels={}",
            full_cpu.iter().filter(|&&pixel| pixel != 0).count(),
            rectangle_values
                .chunks_exact(4)
                .filter(|pixel| pixel[0] == 255)
                .count()
        );
    }
    let rectangle_mismatches = if full_frame {
        let mut mismatches = 0usize;
        for (i, (pixel, expected)) in rectangle_values.chunks_exact(4).zip(&full_cpu).enumerate() {
            if (pixel[0] == 255) != (*expected != 0) {
                if mismatches < 12 {
                    eprintln!(
                        "full_mismatch x={} y={} pixel={:?} expected={expected}",
                        i % width as usize,
                        i / width as usize,
                        &pixel[..4]
                    );
                }
                mismatches += 1;
            }
        }
        mismatches
    } else {
        let mut mismatches = 0usize;
        for (i, (pixel, expected)) in rectangle_values
            .chunks_exact(256)
            .zip(&cpu_coverage)
            .enumerate()
        {
            if (pixel[0] == 255) != *expected {
                eprintln!(
                    "rectangle_mismatch center={:?} pixel={:?} expected={expected}",
                    centers[i],
                    &pixel[..4]
                );
                mismatches += 1;
            }
        }
        mismatches
    };
    drop(rectangle_values);
    rectangle_staging.unmap();
    println!(
        "adapter={:?} full_frame={full_frame} triangles={triangles} centers={} candidate_samples={} full_rectangle_work={candidate_work} edge_cases={} edge_mismatches={edge_mismatches} triangle_mismatches={triangle_mismatches} negative_mismatches={negative_mismatches} fixture_cpu_mismatches={fixture_cpu_mismatches} observed_gpu_disagreements={observed_gpu_disagreements} q54_cpu_center_mismatches={q54_cpu_center_mismatches} rectangle_mismatches={rectangle_mismatches}",
        adapter.get_info(),
        centers.len(),
        expected_triangles.len(),
        expected_edges.len()
    );
    if edge_mismatches != 0
        || triangle_mismatches != 0
        || negative_mismatches == 0
        || fixture_cpu_mismatches != 0
        || observed_gpu_disagreements != centers.len()
        || q54_cpu_center_mismatches != 0
        || (!all_rectangles && rectangle_mismatches != 0)
        || (all_rectangles && rectangle_mismatches == 0)
    {
        return Err("fixture predicate verification failed".into());
    }
    Ok(())
}

#[cfg(not(all(feature = "gpu", target_os = "macos")))]
fn main() {
    eprintln!("requires macOS and gpu feature");
}
