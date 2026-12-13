//! Research-only composed CPU-order binary64 edge magnitudes on a native GPU.
// This does not implement depth, full rasterization, or production parity.

#[cfg(feature = "gpu")]
#[path = "binary64/fixture.rs"]
mod fixture;
#[cfg(feature = "gpu")]
#[path = "binary64/readback.rs"]
mod readback;
#[cfg(feature = "gpu")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let prepared = fixture::prepare("binary64-edge")?;
    let [width, height] = prepared.size();
    let mut cases = Vec::<[f64; 6]>::new();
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
                // Cap generated cases independently of the production preparation budget.
                if triangles > 256 {
                    return Err("research triangle limit exceeded".into());
                }
                let screen = vertices
                    .iter()
                    .map(|vertex| {
                        let [x, y, _, w] = vertex.raster_vertex().clip.map(f64::from);
                        [
                            f64::from(width) * (x / w + 1.0) * 0.5,
                            f64::from(height) * (1.0 - y / w) * 0.5,
                        ]
                    })
                    .collect::<Vec<_>>();
                for edge in 0..3 {
                    let a = screen[edge];
                    let b = screen[(edge + 1) % 3];
                    // Include vertices, neighboring representable coordinates, known disagreement
                    // centers, and deterministic real pixel centers from this viewport.
                    let mut points = vec![
                        a,
                        b,
                        [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5],
                        [1151.5, 1558.5],
                        [2195.5, 570.5],
                    ];
                    for _ in 0..64 {
                        points.push([
                            (next() % u64::from(width)) as f64 + 0.5,
                            (next() % u64::from(height)) as f64 + 0.5,
                        ]);
                    }
                    for t in [0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875] {
                        let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                        points.extend([
                            p,
                            [p[0].next_up(), p[1]],
                            [p[0].next_down(), p[1]],
                            [p[0], p[1].next_up()],
                            [p[0], p[1].next_down()],
                        ]);
                    }
                    for p in points {
                        cases.push([a[0], a[1], b[0], b[1], p[0], p[1]]);
                    }
                }
            }
        }
    }
    let fixture_cases = cases.len();
    // Coordinates remain in the raster domain; deliberately almost-collinear edges
    // stress independent product rounding followed by severe cancellation.
    for _ in 0..50_000 {
        let a = [(next() % 8192) as f64 * 0.5, (next() % 8192) as f64 * 0.5];
        let b = [(next() % 8192) as f64 * 0.5, (next() % 8192) as f64 * 0.5];
        let t = (next() % 1024) as f64 / 1024.0;
        let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
        cases.push([a[0], a[1], b[0], b[1], p[0].next_up(), p[1]]);
        cases.push([a[0], a[1], b[0], b[1], p[0], p[1].next_down()]);
    }
    let mut words = Vec::<[u32; 12]>::with_capacity(cases.len());
    let mut expected = Vec::<u64>::with_capacity(cases.len());
    for &c in &cases {
        let terms = [c[2] - c[0], c[5] - c[1], c[3] - c[1], c[4] - c[0]];
        let products = [terms[0] * terms[1], terms[2] * terms[3]];
        let value = products[0] - products[1];
        // The arithmetic kernels explicitly exclude subnormal/nonfinite operations.
        assert!(
            c.into_iter()
                .chain(terms)
                .chain(products)
                .chain([value])
                .all(|v| v == 0.0 || v.is_normal())
        );
        let mut record = [0u32; 12];
        for (pair, value) in record.chunks_exact_mut(2).zip(c) {
            let bits = value.to_bits();
            pair[0] = bits as u32;
            pair[1] = (bits >> 32) as u32;
        }
        words.push(record);
        expected.push(value.to_bits());
    }
    assert_eq!(cases.len(), words.len());
    assert_eq!(cases.len(), expected.len());
    let (adapter, run) = readback::setup::<u64>("edge", &words)?;
    let shader = fixture::shader(include_str!("binary64_edge_probe.wgsl"), false);
    let actual = run(shader.clone())?;
    let mismatches = readback::mismatches(&actual, &expected, 8, |i, actual, expected| {
        eprintln!("{i}: {:?}: {actual:016x} != {expected:016x}", cases[i]);
    });
    println!(
        "adapter={:?} triangles={triangles} fixture_cases={fixture_cases} cases={} mismatches={mismatches}",
        adapter.get_info(),
        cases.len()
    );
    if mismatches != 0 {
        return Err("binary64 edge magnitude mismatch".into());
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
