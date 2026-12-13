#[path = "driver.rs"]
mod driver;
#[path = "scene.rs"]
mod scene;
pub fn check(production: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut state = 0x7391_a2bc_d942_e651u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    // Signed-zero and normal exponent/mantissa boundaries, with ties and carries.
    let mut cases = vec![
        (0.0, 1.0),
        (-0.0, 1.0),
        (0.0, -1.0),
        (-0.0, -1.0),
        (1.0, 1.0),
        (-1.0, 1.0),
        (f64::MIN_POSITIVE, 1.0),
        (f64::MAX, 1.0),
        (
            f64::from_bits(1.0f64.to_bits() + 1),
            f64::from_bits(1.0f64.to_bits() + 1),
        ),
    ];
    // Reuse the prepared UHD scene to sample the actual edge/area ratio domain.
    let prepared = scene::prepare(
        "fixtures/native3d-uhd-parity-v1/scene-center.json",
        "binary64-divide",
    )?;
    let [width, height] = prepared.size();
    let edge = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| {
        (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
    };
    let mut triangles = 0usize;
    let mut fixture_cases = 0usize;
    for pass in prepared.camera_passes() {
        for draw in pass.draws() {
            let start = draw.first_vertex as usize;
            let end = start + draw.vertex_count as usize;
            for vertices in pass.vertices()[start..end].chunks_exact(3) {
                triangles += 1;
                if triangles > 256 {
                    return Err("research triangle limit exceeded".into());
                }
                let points: Vec<_> = vertices
                    .iter()
                    .map(|vertex| {
                        let [x, y, _, w] = vertex.raster_vertex().clip.map(f64::from);
                        [
                            f64::from(width) * (x / w + 1.0) * 0.5,
                            f64::from(height) * (1.0 - y / w) * 0.5,
                        ]
                    })
                    .collect();
                let area = edge(points[0], points[1], points[2]);
                if !area.is_normal() {
                    continue;
                }
                for _ in 0..64 {
                    let sample = [
                        (next() % u64::from(width)) as f64 + 0.5,
                        (next() % u64::from(height)) as f64 + 0.5,
                    ];
                    for index in 0..3 {
                        let numerator = edge(points[index], points[(index + 1) % 3], sample);
                        let result = numerator / area;
                        if (numerator == 0.0 && result == 0.0)
                            || (numerator.is_normal() && result.is_normal())
                        {
                            cases.push((numerator, area));
                            fixture_cases += 1;
                        }
                    }
                }
            }
        }
    }
    println!("fixture_triangles={triangles} fixture_ratios={fixture_cases}");
    for _ in 0..150_000 {
        let a =
            ((500 + next() % 1047) << 52) | (next() & ((1u64 << 52) - 1)) | ((next() & 1) << 63);
        let b =
            ((500 + next() % 1047) << 52) | (next() & ((1u64 << 52) - 1)) | ((next() & 1) << 63);
        let (a, b) = (f64::from_bits(a), f64::from_bits(b));
        let value = a / b;
        if value.is_normal() {
            cases.push((a, b));
        }
    }
    // Adjacent representable inputs and extreme output exponents expose rounding carries.
    for exponent in [1u64, 2, 500, 1022, 1023, 1024, 1500, 2045, 2046] {
        for other in [1u64, 2, 500, 1022, 1023, 1024, 1500, 2045, 2046] {
            for x in [
                0u64,
                1,
                2,
                (1u64 << 51) - 1,
                (1u64 << 52) - 2,
                (1u64 << 52) - 1,
            ] {
                for y in [0u64, 1, (1u64 << 51), (1u64 << 52) - 1] {
                    let a = f64::from_bits((exponent << 52) | x);
                    let b = f64::from_bits((other << 52) | y);
                    if (a / b).is_normal() {
                        cases.extend([(a, b), (-a, b), (a, -b), (-a, -b)]);
                    }
                }
            }
        }
    }
    let mut words = Vec::<[u32; 4]>::with_capacity(cases.len());
    let mut expected = Vec::<u64>::with_capacity(cases.len());
    for &(a, b) in &cases {
        let value = a / b;
        assert!(
            b.is_normal() && ((a == 0.0 && value == 0.0) || (a.is_normal() && value.is_normal()))
        );
        let (x, y) = (a.to_bits(), b.to_bits());
        words.push([x as u32, (x >> 32) as u32, y as u32, (y >> 32) as u32]);
        expected.push(value.to_bits());
    }

    let shader = if production {
        driver::production_shader("fdiv")?
    } else {
        include_str!("../binary64_divide_probe.wgsl").to_owned()
    };
    driver::verify("divide", &cases, &words, &expected, shader)
}
