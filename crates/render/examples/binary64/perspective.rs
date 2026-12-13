#[path = "fixture.rs"]
mod fixture;
#[path = "readback.rs"]
mod readback;
pub fn check(narrow: bool) -> Result<(), Box<dyn std::error::Error>> {
    use rve_render::scene3d::raster::RasterTriangle3d;
    let prepared = fixture::prepare("binary64-perspective")?;
    let [width, height] = prepared.size();
    let edge = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| {
        (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
    };
    let mut cases = Vec::<[f64; 14]>::new();
    let mut expected = Vec::<u64>::new();
    let mut words = Vec::<[u32; 28]>::new();
    let mut pixel_centers = 0usize;
    let mut clamped = 0usize;
    let mut state = 0x7391_a2bc_d942_e651u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut triangles = 0usize;
    for pass in prepared.camera_passes() {
        for draw in pass.draws() {
            let start = draw.first_vertex as usize;
            let end = start + draw.vertex_count as usize;
            for vertices in pass.vertices()[start..end].chunks_exact(3) {
                triangles += 1;
                // Keep the experiment bounded independently of scene preparation.
                if triangles > 256 {
                    return Err("research triangle limit exceeded".into());
                }
                let mut screen = [[0.0; 2]; 3];
                let mut reciprocal_w = [0.0; 3];
                let mut attributes = [[0.0; 6]; 3];
                for (i, vertex) in vertices.iter().enumerate() {
                    let raster = vertex.raster_vertex();
                    let [x, y, _, w] = raster.clip.map(f64::from);
                    screen[i] = [
                        f64::from(width) * (x / w + 1.0) * 0.5,
                        f64::from(height) * (1.0 - y / w) * 0.5,
                    ];
                    reciprocal_w[i] = w.recip();
                    // Test every view-position and normal component used for lighting.
                    attributes[i] =
                        std::array::from_fn(|channel| f64::from(raster.attributes[channel]));
                }
                let raster = RasterTriangle3d::new(
                    std::array::from_fn(|i| vertices[i].raster_vertex()),
                    [width, height],
                    draw.winding_reversed,
                    draw.cull_back,
                )?;
                let Some(raster) = raster else {
                    continue;
                };
                let signed = edge(screen[0], screen[1], screen[2]);
                if signed == 0.0 {
                    continue;
                }
                let original_screen = screen;
                let original_w = reciprocal_w;
                let original_attributes = attributes;
                if signed < 0.0 {
                    screen.swap(1, 2);
                    reciprocal_w.swap(1, 2);
                    attributes.swap(1, 2);
                }
                let area = signed.abs();
                for _ in 0..32 {
                    // Samples within each triangle, plus neighboring integer pixel centers.
                    let u = (next() % 1024) as f64 / 1024.0;
                    let v = (next() % 1024) as f64 / 1024.0;
                    let a = (1.0 - u) * (1.0 - v);
                    let b = u * (1.0 - v);
                    let c = v;
                    let p = [
                        screen[0][0] * a + screen[1][0] * b + screen[2][0] * c,
                        screen[0][1] * a + screen[1][1] * b + screen[2][1] * c,
                    ];
                    for (point_index, point) in [p, [p[0].floor() + 0.5, p[1].floor() + 0.5]]
                        .into_iter()
                        .enumerate()
                    {
                        let edges = [
                            edge(screen[1], screen[2], point),
                            edge(screen[2], screen[0], point),
                            edge(screen[0], screen[1], point),
                        ];
                        if edges.iter().any(|e| *e < 0.0) {
                            continue;
                        }
                        let lambda = edges.map(|e| e / area);
                        let perspective =
                            std::array::from_fn::<_, 3, _>(|i| lambda[i] * reciprocal_w[i]);
                        let denominator: f64 = perspective.into_iter().sum();
                        if denominator == 0.0 {
                            continue;
                        }
                        let center_oracle =
                            if point_index == 1 && point[0] >= 0.5 && point[1] >= 0.5 {
                                raster.sample((point[0] - 0.5) as u32, (point[1] - 0.5) as u32)
                            } else {
                                None
                            };
                        // The reused experimental arithmetic excludes subnormal inputs/results.
                        if !screen
                            .iter()
                            .flatten()
                            .copied()
                            .chain(point)
                            .chain(reciprocal_w)
                            .chain(edges)
                            .chain([area])
                            .chain(lambda)
                            .chain(perspective)
                            .chain([denominator])
                            .all(|x| x == 0.0 || x.is_normal())
                        {
                            continue;
                        }
                        // Verify every intermediate used by the imported edge kernels.
                        let valid_edge = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| {
                            let dx = b[0] - a[0];
                            let dy = b[1] - a[1];
                            let px = p[0] - a[0];
                            let py = p[1] - a[1];
                            [dx, dy, px, py, dx * py, dy * px, edge(a, b, p)]
                                .into_iter()
                                .all(|x| x == 0.0 || x.is_normal())
                        };
                        if !valid_edge(original_screen[0], original_screen[1], original_screen[2])
                            || !valid_edge(screen[1], screen[2], point)
                            || !valid_edge(screen[2], screen[0], point)
                            || !valid_edge(screen[0], screen[1], point)
                        {
                            continue;
                        }
                        // Binary64 probes cover view X and normal X. The final f32 cast covers all six.
                        let channels: &[usize] = if narrow { &[0, 1, 2, 3, 4, 5] } else { &[0, 3] };
                        for &channel in channels {
                            let vals = attributes.map(|v| v[channel]);
                            let terms =
                                std::array::from_fn::<_, 3, _>(|i| perspective[i] * vals[i]);
                            let numerator: f64 = terms.into_iter().sum();
                            let attribute = numerator / denominator;
                            if !vals
                                .into_iter()
                                .chain(terms)
                                .chain([numerator, attribute])
                                .all(|x| x == 0.0 || x.is_normal())
                            {
                                continue;
                            }
                            let low = vals.into_iter().fold(f64::INFINITY, f64::min);
                            let high = vals.into_iter().fold(f64::NEG_INFINITY, f64::max);
                            clamped += usize::from(attribute < low || attribute > high);
                            if let Some(fragment) = center_oracle {
                                let cpu = fragment.attributes[channel];
                                if (attribute.clamp(low, high) as f32).to_bits() != cpu.to_bits() {
                                    return Err("independent raster attribute mismatch".into());
                                }
                                pixel_centers += 1;
                            }
                            let case = [
                                original_screen[0][0],
                                original_screen[0][1],
                                original_screen[1][0],
                                original_screen[1][1],
                                original_screen[2][0],
                                original_screen[2][1],
                                point[0],
                                point[1],
                                original_w[0],
                                original_w[1],
                                original_w[2],
                                original_attributes[0][channel],
                                original_attributes[1][channel],
                                original_attributes[2][channel],
                            ];
                            let mut record = [0u32; 28];
                            for (pair, value) in record.chunks_exact_mut(2).zip(case) {
                                let bits = value.to_bits();
                                pair[0] = bits as u32;
                                pair[1] = (bits >> 32) as u32;
                            }
                            cases.push(case);
                            words.push(record);
                            // Match the production CPU's convex clamp and final f32 cast.
                            expected.push(if narrow {
                                u64::from((attribute.clamp(low, high) as f32).to_bits())
                            } else {
                                attribute.to_bits()
                            });
                        }
                    }
                }
            }
        }
    }
    let fixture_cases = cases.len();
    if cases.is_empty() {
        return Err("no eligible perspective samples".into());
    }
    assert_eq!(cases.len(), words.len());
    assert_eq!(cases.len(), expected.len());
    let (adapter, run) = readback::setup::<u64>("perspective", &words)?;
    let shader = fixture::shader(
        if narrow {
            include_str!("../binary64_perspective_f32_probe.wgsl")
        } else {
            include_str!("../binary64_perspective_probe.wgsl")
        },
        true,
    );
    let actual = run(shader.clone())?;
    let mismatches = readback::mismatches(&actual, &expected, 8, |i, actual, expected| {
        eprintln!("{i}: {:?}: {actual:016x} != {expected:016x}", cases[i]);
    });
    let report = if narrow {
        format!(" clamped={clamped}")
    } else {
        String::new()
    };
    println!(
        "adapter={:?} triangles={triangles} fixture_cases={fixture_cases} pixel_centers={pixel_centers}{report} cases={} mismatches={mismatches}",
        adapter.get_info(),
        cases.len()
    );
    if mismatches != 0 {
        return Err("binary64 perspective mismatch".into());
    }
    // Disable the rounding step belonging to the precision under test.
    let guard = if narrow { "sticky" } else { "lower" };
    let negative = run(shader.replace(
        &format!("if guard && ({guard}"),
        &format!("if false && guard && ({guard}"),
    ))?;
    let rejected = negative
        .iter()
        .zip(&expected)
        .filter(|(a, b)| a != b)
        .count();
    println!("truncation_negative_mismatches={rejected}");
    if rejected == 0 {
        return Err("negative control unexpectedly passed".into());
    }
    // Remove reciprocal W to ensure this fixture detects affine interpolation.
    let affine_shader = shader
        .replace("let p0=fmul(vec4<u32>(l0,c[8]));", "let p0=l0;")
        .replace("let p1=fmul(vec4<u32>(l1,c[9]));", "let p1=l1;")
        .replace("let p2=fmul(vec4<u32>(l2,c[10]));", "let p2=l2;");
    if affine_shader == shader {
        return Err("affine negative control was not applied".into());
    }
    let affine = run(affine_shader)?;
    let affine_rejected = affine.iter().zip(&expected).filter(|(a, b)| a != b).count();
    println!("affine_negative_mismatches={affine_rejected}");
    if affine_rejected == 0 {
        return Err("affine negative control unexpectedly passed".into());
    }
    Ok(())
}
