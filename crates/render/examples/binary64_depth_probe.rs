//! Research-only composed CPU-order binary64 barycentric depth on a native GPU.
// This does not implement full rasterization, clipping, shading, or production parity.

#[cfg(feature = "gpu")]
#[path = "binary64/fixture.rs"]
mod fixture;
#[cfg(feature = "gpu")]
#[path = "binary64/readback.rs"]
mod readback;
#[cfg(feature = "gpu")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let prepared = fixture::prepare("binary64-depth")?;
    let [width, height] = prepared.size();
    let edge = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| {
        (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
    };
    let mut cases = Vec::<[f64; 11]>::new();
    let mut expected = Vec::<u64>::new();
    let mut words = Vec::<[u32; 22]>::new();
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
                        let edges = [
                            edge(screen[1], screen[2], point),
                            edge(screen[2], screen[0], point),
                            edge(screen[0], screen[1], point),
                        ];
                        if edges.iter().any(|e| *e < 0.0) {
                            continue;
                        }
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
                        pixel_centers += usize::from(point_index == 1);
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
                        ];
                        let mut record = [0u32; 22];
                        for (pair, value) in record.chunks_exact_mut(2).zip(case) {
                            let bits = value.to_bits();
                            pair[0] = bits as u32;
                            pair[1] = (bits >> 32) as u32;
                        }
                        cases.push(case);
                        words.push(record);
                        expected.push(depth.to_bits());
                    }
                }
            }
        }
    }
    let fixture_cases = cases.len();
    if cases.is_empty() {
        return Err("no eligible depth samples".into());
    }
    assert_eq!(cases.len(), words.len());
    assert_eq!(cases.len(), expected.len());
    let (adapter, run) = readback::setup::<u64>("depth", &words)?;
    let shader = fixture::shader(include_str!("binary64_depth_probe.wgsl"), true);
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
        return Err("binary64 depth mismatch".into());
    }
    // A disabled rounding branch is a negative control for the test distribution.
    let negative = run(shader.replace("if guard && (lower", "if false && guard && (lower"))?;
    let rejected = negative
        .iter()
        .zip(&expected)
        .filter(|(a, b)| a != b)
        .count();
    println!("truncation_negative_mismatches={rejected}");
    if rejected == 0 {
        return Err("negative control unexpectedly passed".into());
    }
    Ok(())
}

#[cfg(not(feature = "gpu"))]
fn main() {
    eprintln!("requires gpu feature");
}
