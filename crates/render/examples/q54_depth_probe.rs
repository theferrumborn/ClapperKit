//! Experimental Metal Q54 coverage plus depth and perspective attribute oracle.
// This is a diagnostic, not a production rasterizer or quality acceptance gate.

#[cfg(all(feature = "gpu", target_os = "macos"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use rve_render::scene3d::prepare::{PreparationBudget3d, PreparedScene3d};
    use rve_render::scene3d::raster::RasterTriangle3d;
    use rve_scene::{
        Content, FrameSample, Scene, scene3d::SourceLimits3d, scene3d_eval::sample_scene3d,
    };
    use std::{fs::File, io::Read, sync::mpsc, time::Duration};
    use wgpu::util::DeviceExt;

    let path = std::env::args_os().nth(1).ok_or("expected a scene")?;
    // Do not let an untrusted fixture allocate beyond the scene parser's byte budget.
    let mut bytes = Vec::new();
    File::open(path)?
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    let scene: Scene = rve_scene::parse_scene_bytes(&bytes)?;
    let native = scene
        .layers
        .iter()
        .find_map(|layer| match &layer.content {
            Content::Scene3d { scene } => Some(scene),
            _ => None,
        })
        .ok_or("missing 3D layer")?;
    let state = sample_scene3d(
        native,
        FrameSample::integer(0),
        scene.duration_frames,
        &SourceLimits3d::default(),
        "q54-depth-probe",
    )?;
    let prepared = PreparedScene3d::prepare(&state, PreparationBudget3d::default())?;
    let [width, height] = prepared.size();
    if [width, height] != [3840, 2160] || prepared.camera_passes().len() != 1 {
        return Err("expected the center-sampled UHD fixture".into());
    }
    let count = width as usize * height as usize;
    let mut cpu_depth = vec![1.0_f32; count];
    let mut cpu = vec![[0_u8; 4]; count];
    let mut records = Vec::<u32>::new();
    let mut candidates = 0_u64;
    let mut triangle_count = 0_u32;
    let mut source_triangle_count = 0_u32;
    let depth_control = std::env::var("RVE_Q54_DEPTH_CONTROL").unwrap_or_default();
    if !matches!(
        depth_control.as_str(),
        "" | "tie" | "near" | "reverse" | "zfight" | "overlap" | "zero"
    ) {
        return Err("unknown depth control".into());
    }
    let pass = &prepared.camera_passes()[0];
    for draw in pass.draws() {
        let start = draw.first_vertex as usize;
        let end = start + draw.vertex_count as usize;
        for vertices in pass.vertices()[start..end].chunks_exact(3) {
            source_triangle_count += 1;
            if depth_control == "overlap" && source_triangle_count > 100 {
                continue;
            }
            let variants = if depth_control == "overlap" { 2 } else { 1 };
            for variant in 0..variants {
                let mut rv = [
                    vertices[0].raster_vertex(),
                    vertices[1].raster_vertex(),
                    vertices[2].raster_vertex(),
                ];
                if depth_control == "tie" || depth_control == "near" || depth_control == "zero" {
                    // Force exact or adjacent f32 depth planes without changing screen positions.
                    let depth = if depth_control == "zero" {
                        0.0
                    } else if depth_control == "near" && source_triangle_count.is_multiple_of(2) {
                        f32::from_bits(0.5_f32.to_bits() + 1)
                    } else {
                        0.5_f32
                    };
                    for vertex in &mut rv {
                        vertex.clip[2] = vertex.clip[3] * depth;
                    }
                }
                if depth_control == "zfight" {
                    // Closely overlapping varying depths stress represented-depth ordering and interpolation.
                    for (index, vertex) in rv.iter_mut().enumerate() {
                        let step = (source_triangle_count * 17 + index as u32 * 11) % 32;
                        let depth = f32::from_bits(0.5_f32.to_bits() + step);
                        vertex.clip[2] = vertex.clip[3] * depth;
                    }
                }
                if depth_control == "overlap" {
                    // Two coincident varying-depth triangles differ by one represented f32 step.
                    for (index, vertex) in rv.iter_mut().enumerate() {
                        let step = (source_triangle_count * 17 + index as u32 * 11) % 32 + variant;
                        let depth = f32::from_bits(0.5_f32.to_bits() + step);
                        vertex.clip[2] = vertex.clip[3] * depth;
                    }
                }
                if depth_control == "reverse" {
                    // Invert winding before the unchanged CPU culling/orientation logic.
                    rv.swap(1, 2);
                }
                // A deliberately varying synthetic vertex attribute exposes interpolation, independently of shading.
                for (vertex, value) in rv.iter_mut().zip([0.125_f32, 0.5, 0.875]) {
                    vertex.attributes[0] = value;
                }
                let winding_reversed = draw.winding_reversed ^ (depth_control == "reverse");
                let Some(reference) =
                    RasterTriangle3d::new(rv, [width, height], winding_reversed, draw.cull_back)?
                else {
                    continue;
                };
                triangle_count += 1;
                if triangle_count > 254 {
                    return Err("fixture exceeds unique triangle IDs".into());
                }
                let mut screen = rv.map(|vertex| {
                    let [x, y, _, w] = vertex.clip.map(f64::from);
                    [
                        f64::from(width) * (x / w + 1.0) * 0.5,
                        f64::from(height) * (1.0 - y / w) * 0.5,
                    ]
                });
                let edge = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| {
                    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
                };
                if edge(screen[0], screen[1], screen[2]) < 0.0 {
                    screen.swap(1, 2);
                    rv.swap(1, 2);
                }
                let bounds = reference.pixel_bounds();
                candidates = candidates
                    .checked_add(reference.candidate_samples())
                    .ok_or("work overflow")?;
                if candidates > 1_000_000_000 {
                    return Err("candidate work budget".into());
                }
                for point in screen {
                    for value in point {
                        let scaled = value * 2_f64.powi(54);
                        let integer = scaled as u128;
                        if !value.is_finite()
                            || !(0.0..=4096.0).contains(&value)
                            || integer as f64 != scaled
                        {
                            return Err("screen coordinate not on supported Q54 grid".into());
                        }
                        records.extend([
                            integer as u32,
                            (integer >> 32) as u32,
                            (integer >> 64) as u32,
                        ]);
                    }
                }
                records.extend(bounds);
                records.extend(
                    rv.map(|v| (1.0_f64 / f64::from(v.clip[3])) as f32)
                        .map(f32::to_bits),
                );
                records.extend(
                    rv.map(|v| (f64::from(v.clip[2]) / f64::from(v.clip[3])) as f32)
                        .map(f32::to_bits),
                );
                records.extend(rv.map(|v| v.attributes[0].to_bits()));
                for point in screen {
                    records.extend(point.map(|value| (value as f32).to_bits()));
                }
                records.push(triangle_count);
                // Reproduce production CPU depth write ordering using the actual raster reference.
                for y in bounds[1]..bounds[3] {
                    for x in bounds[0]..bounds[2] {
                        if let Some(fragment) = reference.sample(x, y) {
                            let index = y as usize * width as usize + x as usize;
                            if x == 1151
                                && y == 1558
                                && (triangle_count == 165 || triangle_count == 166)
                            {
                                println!(
                                    "candidate id={triangle_count} depth={} bits={:#010x} previous={} screen={screen:?} clip={:?}",
                                    fragment.depth,
                                    fragment.depth.to_bits(),
                                    cpu_depth[index],
                                    rv.map(|v| v.clip)
                                );
                            }
                            if fragment.depth <= cpu_depth[index] {
                                cpu_depth[index] = fragment.depth;
                                cpu[index] = [
                                    triangle_count as u8,
                                    (fragment.attributes[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                                    0,
                                    255,
                                ];
                            }
                        }
                    }
                }
            }
        }
    }
    if triangle_count == 0 || records.len() != triangle_count as usize * 38 {
        return Err("metadata mismatch".into());
    }
    let source = include_str!("coverage_q54_probe.rs");
    let shader = source
        .split_once("const SHADER: &str = r#\"")
        .ok_or("shader start")?
        .1
        .split_once("\"#;")
        .ok_or("shader end")?
        .0
        .split_once("@compute @workgroup_size(64)")
        .ok_or("shader compute")?
        .0
        .replace(
            "@group(0) @binding(1) var<storage,read_write> output: array<u32>;",
            "",
        );
    let mut shader = format!(
        r#"{shader}
struct Output {{ @builtin(position) position:vec4<f32>, @location(0) @interpolate(flat) triangle:u32 }}
@vertex fn vertex(@builtin(vertex_index) v:u32,@builtin(instance_index) t:u32)->Output {{
 let k=t*38u; let right=v==1u||v==4u||v==5u; let bottom=v==2u||v==3u||v==5u;
 let x=f32(select(input[k+18u],input[k+20u],right)); let y=f32(select(input[k+19u],input[k+21u],bottom));
 var o:Output; o.position=vec4<f32>(x*(2.0/{width}.0)-1.0,1.0-y*(2.0/{height}.0),0.0,1.0); o.triangle=t; return o;
}}
fn pixel_center(pixel:u32)->Wide {{ var o=zero(); o.w[1]=(pixel<<22u)|(1u<<21u); o.w[2]=pixel>>10u; return o; }}
fn inside(ax:Wide,ay:Wide,bx:Wide,by:Wide,px:Wide,py:Wide)->bool {{
 let dx=signed_sub(bx,ax); let dy=signed_sub(by,ay); let s=ordering(product(dx,signed_sub(py,ay)),product(dy,signed_sub(px,ax)));
 let tl=dy.neg||(cmp(dy.mag,zero())==0&&!dx.neg&&cmp(dx.mag,zero())!=0); return s>0||(s==0&&tl);
}}
fn edge(a:vec2<f32>,b:vec2<f32>,p:vec2<f32>)->f32 {{return (b.x-a.x)*(p.y-a.y)-(b.y-a.y)*(p.x-a.x);}}
struct Pixel {{ @location(0) color:vec4<f32>, @builtin(frag_depth) depth:f32 }}
@fragment fn fragment(in:Output)->Pixel {{
 let k=in.triangle*38u; let px=pixel_center(u32(in.position.x)); let py=pixel_center(u32(in.position.y));
 let ax=coord(k);let ay=coord(k+3u);let bx=coord(k+6u);let by=coord(k+9u);let cx=coord(k+12u);let cy=coord(k+15u);
 if !inside(bx,by,cx,cy,px,py)||!inside(cx,cy,ax,ay,px,py)||!inside(ax,ay,bx,by,px,py) {{discard;}}
 let a=vec2<f32>(bitcast<f32>(input[k+31u]),bitcast<f32>(input[k+32u]));
 let b=vec2<f32>(bitcast<f32>(input[k+33u]),bitcast<f32>(input[k+34u]));
 let c=vec2<f32>(bitcast<f32>(input[k+35u]),bitcast<f32>(input[k+36u]));
 let p=in.position.xy; let area=edge(a,b,c); let l=vec3<f32>(edge(b,c,p),edge(c,a,p),edge(a,b,p))/area;
 let inv=vec3<f32>(bitcast<f32>(input[k+22u]),bitcast<f32>(input[k+23u]),bitcast<f32>(input[k+24u]));
 let z=vec3<f32>(bitcast<f32>(input[k+25u]),bitcast<f32>(input[k+26u]),bitcast<f32>(input[k+27u]));
 let val=vec3<f32>(bitcast<f32>(input[k+28u]),bitcast<f32>(input[k+29u]),bitcast<f32>(input[k+30u]));
 var o:Pixel; o.depth=clamp(dot(l,z),0.0,1.0); o.color=vec4<f32>(f32(input[k+37u])/255.0,clamp(dot(l*inv,val)/dot(l,inv),0.0,1.0),0.0,1.0); return o;
}}
"#
    );
    let diagnostic_triangle = std::env::var("RVE_Q54_DEPTH_TRIANGLE")
        .ok()
        .map(|value| value.parse::<u32>())
        .transpose()?;
    let diagnostic_depth_all = std::env::var_os("RVE_Q54_DEPTH_ALL").is_some();
    if std::env::var_os("RVE_Q54_REQUIRE_DEPTH_MATCH").is_some() && !diagnostic_depth_all {
        return Err("RVE_Q54_REQUIRE_DEPTH_MATCH requires RVE_Q54_DEPTH_ALL".into());
    }
    if std::env::var_os("RVE_Q54_STABLE_DEPTH").is_some() {
        // Numerically stable f32 control; it is not the CPU's ordered f64 computation.
        shader = shader.replace("dot(l,z)", "z.x + l.y * (z.y-z.x) + l.z * (z.z-z.x)");
    }
    if diagnostic_triangle.is_some_and(|value| value == 0 || value > triangle_count) {
        return Err("diagnostic triangle ID outside fixture".into());
    }
    if diagnostic_triangle.is_some() || diagnostic_depth_all {
        // Canonicalize signed zero, then flip the sign bit to reserve the clear word.
        shader = shader.replace(
            "o.color=vec4<f32>(f32(input[k+37u])/255.0,clamp(dot(l*inv,val)/dot(l,inv),0.0,1.0),0.0,1.0);",
            "let bits=select(bitcast<u32>(o.depth),0u,o.depth==0.0) ^ 0x80000000u; o.color=vec4<f32>(f32(bits & 255u),f32((bits >> 8u) & 255u),f32((bits >> 16u) & 255u),f32((bits >> 24u) & 255u))/255.0;",
        );
    }
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(descriptor);
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("q54-depth-triangles"),
        contents: bytemuck::cast_slice(&records),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("q54-depth"),
        source: wgpu::ShaderSource::Wgsl(shader.into()),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("q54-depth"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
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
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("q54-depth-input"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }],
    });
    let texture = |label, format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let output = texture(
        "q54-depth-output",
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let depth = texture(
        "q54-depth-target",
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("q54-depth-readback"),
        size: count as u64 * 4,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let attachments = [Some(wgpu::RenderPassColorAttachment {
            view: &output.create_view(&Default::default()),
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("q54-depth-render"),
            color_attachments: &attachments,
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth.create_view(&Default::default()),
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        if let Some(id) = diagnostic_triangle {
            pass.draw(0..6, id - 1..id);
        } else {
            pass.draw(0..6, 0..triangle_count);
        }
    }
    encoder.copy_texture_to_buffer(
        output.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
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
    let submission = queue.submit([encoder.finish()]);
    let (tx, rx) = mpsc::sync_channel(1);
    staging
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(Duration::from_secs(50)),
    })?;
    rx.recv_timeout(Duration::from_secs(1))??;
    let mapped = staging.slice(..).get_mapped_range()?;
    if let Some(id) = diagnostic_triangle {
        let offset = (1558_usize * width as usize + 1151) * 4;
        let encoded = u32::from_le_bytes(mapped[offset..offset + 4].try_into()?);
        if encoded == 0 {
            return Err("diagnostic pixel is not covered".into());
        }
        let value = encoded ^ 0x8000_0000;
        println!(
            "diagnostic id={id} gpu_depth={} bits={value:#010x}",
            f32::from_bits(value)
        );
        return Ok(());
    }
    if diagnostic_depth_all {
        let mut compared = 0_u64;
        let mut depth_mismatches = 0_u64;
        let mut max_ulp = 0_u32;
        let mut coverage_mismatches = 0_u64;
        for ((expected, &expected_depth), actual) in
            cpu.iter().zip(&cpu_depth).zip(mapped.chunks_exact(4))
        {
            let bits = u32::from_le_bytes(actual.try_into()?);
            if expected[3] == 0 {
                if bits != 0 {
                    coverage_mismatches += 1;
                }
            } else if bits == 0 {
                coverage_mismatches += 1;
            } else {
                compared += 1;
                // Decode covered pixels only; a zero encoded word is reserved for the clear color.
                let decoded_bits = bits ^ 0x8000_0000;
                let delta = expected_depth.to_bits().abs_diff(decoded_bits);
                if delta > 0 {
                    depth_mismatches += 1;
                }
                max_ulp = max_ulp.max(delta);
            }
        }
        println!(
            "depth_control={depth_control:?} compared={compared} coverage_mismatches={coverage_mismatches} depth_mismatches={depth_mismatches} max_ulp={max_ulp}"
        );
        // Allow automation to require exact bits as well as matching coverage.
        if std::env::var_os("RVE_Q54_REQUIRE_DEPTH_MATCH").is_some()
            && (depth_mismatches != 0 || coverage_mismatches != 0)
        {
            return Err("depth or coverage differs from CPU reference".into());
        }
        return Ok(());
    }
    let mut id_mismatches = 0_u64;
    let mut attr_max = 0_u8;
    let mut attr_mismatches = 0_u64;
    for (index, (expected, actual)) in cpu.iter().zip(mapped.chunks_exact(4)).enumerate() {
        if expected[0] != actual[0] || expected[3] != actual[3] {
            id_mismatches += 1;
            if id_mismatches <= 16 {
                println!(
                    "id_difference xy=({}, {}) cpu={expected:?} gpu={actual:?} cpu_depth={}",
                    index % width as usize,
                    index / width as usize,
                    cpu_depth[index]
                );
            }
        } else if expected[3] != 0 {
            let difference = expected[1].abs_diff(actual[1]);
            attr_max = attr_max.max(difference);
            if difference != 0 {
                attr_mismatches += 1;
            }
        }
    }
    println!(
        "triangles={triangle_count} candidates={candidates} pixels={count} triangle_id_mismatches={id_mismatches} attribute_mismatches={attr_mismatches} attribute_max_code={attr_max}"
    );
    // This assertion is a diagnostic gate, never the engine's general parity tolerance.
    if std::env::var_os("RVE_Q54_REQUIRE_OWNER_MATCH").is_some() && id_mismatches != 0 {
        return Err("triangle ownership differs from CPU reference".into());
    }
    Ok(())
}

#[cfg(not(all(feature = "gpu", target_os = "macos")))]
fn main() {
    eprintln!("This research probe requires macOS Metal and the gpu feature.");
}
