//! Research-only top-left coverage and Depth32Float/LessEqual ownership on a native GPU.
// CPU-prepared triangle coordinates are used; this is not a production rasterizer.

#[cfg(feature = "gpu")]
#[path = "binary64/fixture.rs"]
mod fixture;
#[cfg(feature = "gpu")]
#[path = "binary64/readback.rs"]
mod readback;
#[cfg(feature = "gpu")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let prepared = fixture::prepare("binary64-ownership")?;
    let [width, height] = prepared.size();
    let edge = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| {
        (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
    };
    let mut cases = Vec::<[f64; 12]>::new();
    let mut expected = Vec::<u64>::new();
    let mut words = Vec::<[u32; 24]>::new();
    let mut pixel_centers = 0usize;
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
                let mut depths = [0.0; 3];
                for (i, vertex) in vertices.iter().enumerate() {
                    let [x, y, z, w] = vertex.raster_vertex().clip.map(f64::from);
                    screen[i] = [
                        f64::from(width) * (x / w + 1.0) * 0.5,
                        f64::from(height) * (1.0 - y / w) * 0.5,
                    ];
                    depths[i] = z / w;
                }
                let signed = edge(screen[0], screen[1], screen[2]);
                if signed == 0.0 {
                    continue;
                }
                let original_screen = screen;
                let original_depths = depths;
                if signed < 0.0 {
                    screen.swap(1, 2);
                    depths.swap(1, 2);
                }
                let area = signed.abs();
                let raster = rve_render::scene3d::raster::RasterTriangle3d::new(
                    std::array::from_fn(|i| vertices[i].raster_vertex()),
                    [width, height],
                    false,
                    false,
                )?
                .ok_or("unexpected degenerate triangle")?;
                for _ in 0..128 {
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
                        // Only integer pixel centers can be compared with the real CPU oracle.
                        if point_index == 0
                            || point[0] < 0.5
                            || point[1] < 0.5
                            || point[0] >= f64::from(width)
                            || point[1] >= f64::from(height)
                        {
                            continue;
                        }
                        let edges = [
                            edge(screen[1], screen[2], point),
                            edge(screen[2], screen[0], point),
                            edge(screen[0], screen[1], point),
                        ];
                        let lambda = edges.map(|e| e / area);
                        let terms = [
                            lambda[0] * depths[0],
                            lambda[1] * depths[1],
                            lambda[2] * depths[2],
                        ];
                        let depth = terms.into_iter().sum::<f64>();
                        // The reused experimental arithmetic excludes subnormal inputs/results.
                        if !screen
                            .iter()
                            .flatten()
                            .copied()
                            .chain(point)
                            .chain(depths)
                            .chain(edges)
                            .chain([area])
                            .chain(lambda)
                            .chain(terms)
                            .chain([depth])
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
                        let pixel = raster.sample(point[0] as u32, point[1] as u32);
                        let depth_bits = pixel.map_or(0, |fragment| fragment.depth.to_bits());
                        // Cycle through closer, equal and farther existing Depth32 values.
                        let prior = if pixel.is_some() {
                            match cases.len() % 3 {
                                0 => depth_bits.saturating_sub(1),
                                1 => depth_bits,
                                _ => depth_bits.saturating_add(1),
                            }
                        } else {
                            1.0_f32.to_bits()
                        };
                        let flags = u64::from(pixel.is_some())
                            | (u64::from(pixel.is_some() && depth_bits <= prior) << 1);
                        pixel_centers += 1;
                        let case = [
                            original_screen[0][0],
                            original_screen[0][1],
                            original_screen[1][0],
                            original_screen[1][1],
                            original_screen[2][0],
                            original_screen[2][1],
                            point[0],
                            point[1],
                            original_depths[0],
                            original_depths[1],
                            original_depths[2],
                            f64::from_bits(u64::from(prior)),
                        ];
                        let mut record = [0u32; 24];
                        for (pair, value) in record.chunks_exact_mut(2).zip(case) {
                            let bits = value.to_bits();
                            pair[0] = bits as u32;
                            pair[1] = (bits >> 32) as u32;
                        }
                        cases.push(case);
                        words.push(record);
                        expected.push((flags << 32) | u64::from(depth_bits));
                    }
                }
            }
        }
    }
    let fixture_cases = cases.len();
    // Deliberately place centers exactly on shared edges and vertices, including
    // both windings; real scene samples alone rarely exercise exact ties.
    let screen_sets = [
        [[0.5, 0.5], [3.5, 0.5], [0.5, 3.5]],
        [[3.5, 3.5], [0.5, 3.5], [3.5, 0.5]],
    ];
    for mut screen in screen_sets {
        for winding in 0..2 {
            if winding != 0 {
                screen.swap(1, 2);
            }
            let vertices = screen.map(|[x, y]| rve_render::scene3d::raster::RasterVertex3d::<0> {
                clip: [(x / 2.0 - 1.0) as f32, (1.0 - y / 2.0) as f32, 0.25, 1.0],
                attributes: [],
            });
            let triangle =
                rve_render::scene3d::raster::RasterTriangle3d::new(vertices, [4, 4], false, false)?
                    .ok_or("degenerate synthetic triangle")?;
            for y in 0..4u32 {
                for x in 0..4u32 {
                    let fragment = triangle.sample(x, y);
                    let depth_bits = fragment.map_or(0, |f| f.depth.to_bits());
                    let prior = 0.25_f32.to_bits();
                    let flags = u64::from(fragment.is_some())
                        | (u64::from(fragment.is_some() && depth_bits <= prior) << 1);
                    let case = [
                        screen[0][0],
                        screen[0][1],
                        screen[1][0],
                        screen[1][1],
                        screen[2][0],
                        screen[2][1],
                        f64::from(x) + 0.5,
                        f64::from(y) + 0.5,
                        0.25,
                        0.25,
                        0.25,
                        f64::from_bits(u64::from(prior)),
                    ];
                    let mut record = [0u32; 24];
                    for (pair, value) in record.chunks_exact_mut(2).zip(case) {
                        let bits = value.to_bits();
                        pair[0] = bits as u32;
                        pair[1] = (bits >> 32) as u32;
                    }
                    cases.push(case);
                    words.push(record);
                    expected.push((flags << 32) | u64::from(depth_bits));
                }
            }
        }
    }
    println!("synthetic_edge_cases={}", cases.len() - fixture_cases);
    if cases.is_empty() {
        return Err("no eligible depth samples".into());
    }
    assert_eq!(cases.len(), words.len());
    assert_eq!(cases.len(), expected.len());
    let (adapter, run) = readback::setup::<u64>("ownership", &words)?;
    let shader = fixture::shader(include_str!("binary64_ownership_probe.wgsl"), true);
    let actual = run(shader.clone())?;
    let mismatches = readback::mismatches(&actual, &expected, 8, |i, actual, expected| {
        eprintln!("{i}: {:?}: {actual:016x} != {expected:016x}", cases[i]);
    });
    println!(
        "adapter={:?} triangles={triangles} fixture_cases={fixture_cases} pixel_centers={pixel_centers} cases={} mismatches={mismatches}",
        adapter.get_info(),
        cases.len()
    );
    if mismatches != 0 {
        return Err("coverage or depth ownership mismatch".into());
    }
    // A disabled rounding branch is a negative control for the test distribution.
    let negative = run(shader.replace("depth_bits <= c[11].x", "depth_bits < c[11].x"))?;
    let rejected = negative
        .iter()
        .zip(&expected)
        .filter(|(a, b)| a != b)
        .count();
    println!("less_instead_of_less_equal_negative_mismatches={rejected}");
    if rejected == 0 {
        return Err("negative control unexpectedly passed".into());
    }
    // Inclusive-all-edges must disagree on the shared-edge/vertex controls.
    let inclusive = run(shader.replace("&& !top_left(", "&& false && !top_left("))?;
    let rejected = inclusive
        .iter()
        .zip(&expected)
        .filter(|(a, b)| a != b)
        .count();
    println!("inclusive_edges_negative_mismatches={rejected}");
    if rejected == 0 {
        return Err("inclusive-edge negative control unexpectedly passed".into());
    }
    Ok(())
}

#[cfg(not(feature = "gpu"))]
fn main() {
    eprintln!("requires gpu feature");
}
