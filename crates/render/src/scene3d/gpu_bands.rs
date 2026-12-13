//! Bounded conservative bands for opt-in canonical triangle carriers.
// The same per-band cap is charged by the shared and local work gates.
pub(super) const QUERIES_PER_BAND: u32 = 64;
#[cfg(test)]
const MASK: u32 = (1 << 13) - 1;
#[derive(Clone, Copy, Debug)]
struct Interval {
    lo: f64,
    hi: f64,
}
impl Interval {
    fn point(x: f64) -> Self {
        Self { lo: x, hi: x }
    }
    fn sub(self, b: Self) -> Self {
        Self {
            lo: (self.lo - b.hi).next_down(),
            hi: (self.hi - b.lo).next_up(),
        }
    }
    fn mul(self, b: Self) -> Self {
        let p = [
            self.lo * b.lo,
            self.lo * b.hi,
            self.hi * b.lo,
            self.hi * b.hi,
        ];
        Self {
            lo: p.into_iter().fold(f64::INFINITY, f64::min).next_down(),
            hi: p.into_iter().fold(f64::NEG_INFINITY, f64::max).next_up(),
        }
    }
}
fn edge(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}
#[cfg(test)]
fn top_left(a: [f64; 2], b: [f64; 2]) -> bool {
    let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
    dy < 0.0 || (dy == 0.0 && dx > 0.0)
}
#[cfg(test)]
fn covered(p: [[f64; 2]; 3], x: u32, y: u32) -> bool {
    let point = [f64::from(x) + 0.5, f64::from(y) + 0.5];
    (0..3).all(|i| {
        let a = p[i];
        let b = p[(i + 1) % 3];
        let v = edge(a, b, point);
        v > 0.0 || (v == 0.0 && top_left(a, b))
    })
}
fn maybe_covered(p: [[f64; 2]; 3], x0: u32, x1: u32, y0: u32, y1: u32) -> bool {
    if x0 >= x1 || y0 >= y1 {
        return false;
    }
    let x = Interval {
        lo: f64::from(x0) + 0.5,
        hi: f64::from(x1 - 1) + 0.5,
    };
    let y = Interval {
        lo: f64::from(y0) + 0.5,
        hi: f64::from(y1 - 1) + 0.5,
    };
    (0..3).all(|i| {
        let a = p[i];
        let b = p[(i + 1) % 3];
        let dx = Interval::point(b[0] - a[0]);
        let dy = Interval::point(b[1] - a[1]);
        dx.mul(y.sub(Interval::point(a[1])))
            .sub(dy.mul(x.sub(Interval::point(a[0]))))
            .hi
            >= 0.0
    })
}
// A single outward-rounded interval query can safely remove a whole carrier
// only when an edge excludes every pixel center in its rectangle.
pub(super) fn definitely_empty(points: [[f64; 2]; 3], bounds: [u32; 4]) -> bool {
    let [x0, y0, x1, y1] = bounds;
    !maybe_covered(points, x0, x1, y0, y1)
}
fn boundary(
    p: [[f64; 2]; 3],
    r: [u32; 4],
    reverse: bool,
    budget: &mut u32,
) -> Result<Option<u32>, ()> {
    if *budget == 0 {
        return Err(());
    }
    *budget -= 1;
    let [x0, y0, x1, y1] = r;
    if x0 == x1 || !maybe_covered(p, x0, x1, y0, y1) {
        return Ok(None);
    }
    if x1 - x0 == 1 {
        return Ok(Some(x0));
    }
    let mid = x0 + (x1 - x0) / 2;
    let (a, b) = if reverse {
        ([mid, y0, x1, y1], [x0, y0, mid, y1])
    } else {
        ([x0, y0, mid, y1], [mid, y0, x1, y1])
    };
    match boundary(p, a, reverse, budget)? {
        Some(x) => Ok(Some(x)),
        None => boundary(p, b, reverse, budget),
    }
}
// Failure or exhausted search conservatively keeps the original full-width band.
fn bands(mut p: [[f64; 2]; 3], bounds: [u32; 4], budget_per_band: u32) -> ([[u32; 2]; 4], u32) {
    if edge(p[0], p[1], p[2]) < 0.0 {
        p.swap(1, 2);
    }
    let [x0, y0, x1, y1] = bounds;
    let mut out = [[x0, x1]; 4];
    let mut queries = 0;
    for (i, slot) in out.iter_mut().enumerate() {
        let a = y0 + (y1 - y0) * i as u32 / 4;
        let b = y0 + (y1 - y0) * (i as u32 + 1) / 4;
        if a == b {
            *slot = [x0, x0];
            continue;
        }
        let mut budget = budget_per_band;
        let left = boundary(p, [x0, a, x1, b], false, &mut budget);
        let right = boundary(p, [x0, a, x1, b], true, &mut budget);
        queries += budget_per_band - budget;
        match (left, right) {
            (Ok(Some(l)), Ok(Some(r))) => *slot = [l, r + 1],
            (Ok(None), Ok(None)) => *slot = [x0, x0],
            _ => {}
        }
    }
    (out, queries)
}
// Six existing coordinates occupy low 13 bits; eight additional x values need 104 of the 114 spare bits.
fn pack(base: [u32; 6], x: [[u32; 2]; 4]) -> Option<[u32; 6]> {
    if base.iter().chain(x.iter().flatten()).any(|v| *v > 4096) {
        return None;
    }
    let mut out = base;
    for (i, v) in x.into_iter().flatten().enumerate() {
        // Each 13-bit endpoint spans at most two 19-bit payload fields.
        let offset = i * 13;
        let word = offset / 19;
        let shift = offset % 19;
        out[word] |= v << (13 + shift);
        if shift > 6 {
            out[word + 1] |= (v >> (19 - shift)) << 13;
        }
    }
    Some(out)
}

// If interval admission cannot optimize a valid descriptor, preserve every
// original pixel by giving all bands the full horizontal extent.
pub(super) fn full(size: [u32; 2], bounds: [u32; 4]) -> Option<[u32; 6]> {
    let [x0, y0, x1, y1] = bounds;
    pack([size[0], size[1], x0, y0, x1, y1], [[x0, x1]; 4])
}
#[cfg(test)]
fn unpack(words: [u32; 6]) -> ([u32; 6], [[u32; 2]; 4]) {
    let base = words.map(|v| v & MASK);
    let mut flat = [0u32; 8];
    for (i, v) in flat.iter_mut().enumerate() {
        for bit in 0..13 {
            let n = i * 13 + bit;
            if words[n / 19] & (1 << (13 + n % 19)) != 0 {
                *v |= 1 << bit;
            }
        }
    }
    (
        base,
        std::array::from_fn(|i| [flat[i * 2], flat[i * 2 + 1]]),
    )
}
// Invalid input returns None so the caller retains full-width bands.
pub(super) fn plan(
    size: [u32; 2],
    bounds: [u32; 4],
    points: [[f64; 2]; 3],
    budget: u32,
) -> Option<([u32; 6], [[u32; 2]; 4], u32)> {
    let [w, h] = size;
    let [x0, y0, x1, y1] = bounds;
    if w == 0
        || h == 0
        || w > 4096
        || h > 4096
        || x0 > x1
        || y0 > y1
        || x1 > w
        || y1 > h
        || budget > 256
        || points.iter().any(|p| {
            !p[0].is_finite()
                || !p[1].is_finite()
                || p[0] < 0.0
                || p[0] > f64::from(w)
                || p[1] < 0.0
                || p[1] > f64::from(h)
        })
    {
        return None;
    }
    let (result, queries) = bands(points, bounds, budget);
    let base = [w, h, x0, y0, x1, y1];
    Some((pack(base, result)?, result, queries))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wordwise_endpoint_unpack_matches_every_packed_13_bit_value() {
        // Mirror the shader's at-most-two-word extraction and compare it to
        // the independent bit-by-bit unpacker across every endpoint value.
        for slot in 0..8usize {
            for value in 0..=4096u32 {
                let mut endpoints = [[17, 19]; 4];
                endpoints[slot / 2][slot % 2] = value;
                let encoded = pack([4096, 4096, 7, 11, 4000, 4001], endpoints).unwrap();
                // Decode independently bit by bit to check every valid slot
                // and endpoint, including neighboring nonzero payload fields.
                assert_eq!(unpack(encoded).1, endpoints);
                let offset = slot * 13;
                let word = offset / 19;
                let shift = offset % 19;
                let mut decoded = encoded[word] >> (13 + shift);
                if shift > 6 {
                    decoded |= (encoded[word + 1] >> 13) << (19 - shift);
                }
                assert_eq!(decoded & MASK, unpack(encoded).1[slot / 2][slot % 2]);
            }
        }
    }

    #[test]
    fn pixel_center_ulp_edges_never_lose_covered_samples() {
        let mut seed = 0x2d98_a3b1_c72e_654fu64;
        for _ in 0..8_000 {
            let mut points = [[0.0; 2]; 3];
            for point in &mut points {
                for coordinate in point {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    let center = f64::from((seed % 8) as u32) + 0.5;
                    // Probe both neighboring representable values, not only
                    // arbitrary points far away from raster sample centers.
                    *coordinate = match (seed >> 8) % 3 {
                        0 => center.next_down(),
                        1 => center,
                        _ => center.next_up(),
                    };
                }
            }
            let mut oriented = points;
            if edge(oriented[0], oriented[1], oriented[2]) < 0.0 {
                oriented.swap(1, 2);
            }
            let (_, regions, _) = plan([8, 8], [0, 0, 8, 8], points, 256).unwrap();
            let empty = definitely_empty(oriented, [0, 0, 8, 8]);
            for y in 0..8 {
                let [left, right] = regions[(y / 2) as usize];
                for x in 0..8 {
                    if covered(oriented, x, y) {
                        assert!(!empty, "empty culling rejected covered sample");
                        assert!(
                            !definitely_empty(oriented, [x, y, x + 1, y + 1]),
                            "one-pixel empty culling rejected covered sample"
                        );
                        assert!((left..right).contains(&x), "points={points:?} x={x} y={y}");
                    }
                }
            }
        }
    }

    #[test]
    fn packing_boundaries_and_invalid() {
        let base = [4096, 4096, 0, 0, 4096, 4096];
        let x = [[0, 4096], [1, 4095], [4096, 4096], [0, 0]];
        assert_eq!(unpack(pack(base, x).unwrap()), (base, x));
        assert!(pack([4097, 0, 0, 0, 0, 0], x).is_none());
        assert!(pack(base, [[0, 4097]; 4]).is_none());
        // An interval planning failure must preserve the original horizontal
        // rectangle in every y band, including the maximum 4096 boundary.
        assert_eq!(
            unpack(full([4096, 4096], [0, 3, 4096, 9]).unwrap()).1,
            [[0, 4096]; 4]
        );
    }
    #[test]
    fn randomized_pixel_coverage_and_fallback() {
        let mut seed = 0x123456789abcdef0u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for case in 0..1000 {
            let mut p =
                std::array::from_fn(|_| std::array::from_fn(|_| (next() % 65537) as f64 / 1024.0));
            if edge(p[0], p[1], p[2]) < 0.0 {
                p.swap(1, 2);
            }
            if edge(p[0], p[1], p[2]) == 0.0 {
                continue;
            }
            let rect = [0, 0, 64, 64];
            let (strip, queries) = bands(p, rect, QUERIES_PER_BAND);
            assert!(queries <= 4 * QUERIES_PER_BAND);
            // Force mid-search exhaustion as well as a zero-budget failure.
            let (fallback, used) = bands(p, rect, 1);
            assert_eq!(used, 4);
            assert_eq!(fallback, [[0, 64]; 4]);
            let (fallback, _) = bands(p, rect, 0);
            assert_eq!(fallback, [[0, 64]; 4]);
            let (original, decoded) = unpack(pack([64, 64, 0, 0, 64, 64], strip).unwrap());
            assert_eq!(original, [64, 64, 0, 0, 64, 64]);
            assert_eq!(decoded, strip);
            for y in 0..64 {
                for x in 0..64 {
                    if covered(p, x, y) {
                        let b = (y / 16) as usize;
                        assert!(
                            x >= strip[b][0] && x < strip[b][1],
                            "case {case} at {x},{y}"
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn degenerate_and_sentinel_bands() {
        let p = [[0.0, 0.0], [4096.0, 4096.0], [4096.0, 4096.0]];
        let (out, _) = bands(p, [0, 4095, 4096, 4096], 256);
        // Zero-height bands emit empty x-ranges; the single active band stays bounded.
        assert_eq!(out[0], [0, 0]);
        assert_eq!(out[1], [0, 0]);
        assert_eq!(out[2], [0, 0]);
        assert!(out[3][1] <= 4096);
    }
    #[test]
    fn uneven_short_band_partitions_cover_each_sample_once() {
        let p = [[0.0, 0.0], [64.0, 0.0], [0.0, 64.0]];
        for height in 1..60u32 {
            let bounds = [3, 2, 61, 2 + height];
            let (_, spans, _) = plan([64, 64], bounds, p, 256).unwrap();
            for y in bounds[1]..bounds[3] {
                let owners: Vec<_> = (0..4u32)
                    .filter(|band| {
                        let first = bounds[1] + height * band / 4;
                        let end = bounds[1] + height * (band + 1) / 4;
                        first <= y && y < end
                    })
                    .collect();
                // Integer seams never duplicate or omit a sample row, even
                // when one or more bands have zero height.
                assert_eq!(owners.len(), 1);
                let [left, right] = spans[owners[0] as usize];
                for x in bounds[0]..bounds[2] {
                    if covered(p, x, y) {
                        assert!(left <= x && x < right, "height={height}, x={x}, y={y}");
                    }
                }
            }
        }
    }
    #[test]
    fn invalid_input_requires_original_rectangle_fallback() {
        let p = [[0.0, 0.0], [20.0, 0.0], [0.0, 20.0]];
        assert!(plan([0, 20], [0, 0, 20, 20], p, 256).is_none());
        assert!(plan([20, 20], [0, 0, 21, 20], p, 256).is_none());
        assert!(plan([20, 20], [0, 0, 20, 20], p, 257).is_none());
        let mut bad = p;
        bad[0][0] = f64::NAN;
        assert!(plan([20, 20], [0, 0, 20, 20], bad, 256).is_none());
        let (packed, bands, queries) = plan([20, 20], [0, 0, 20, 20], p, 0).unwrap();
        assert_eq!(queries, 0);
        assert_eq!(bands, [[0, 20]; 4]);
        assert_eq!(unpack(packed).1, bands);
    }

    #[test]
    fn near_edge_controls_and_shrinking_negative_control() {
        let near = 32.5f64;
        let cases = [
            [[0.0, 0.0], [64.0, 0.0], [0.0, 64.0]],
            [
                [near.next_down(), 0.0],
                [near.next_up(), 64.0],
                [64.0, 32.5],
            ],
            [[0.0, 31.5], [64.0, 31.5], [32.5, 31.5f64.next_up()]],
        ];
        for mut p in cases {
            if edge(p[0], p[1], p[2]) < 0.0 {
                p.swap(1, 2);
            }
            let (_, bands, _) = plan([64, 64], [0, 0, 64, 64], p, 256).unwrap();
            for y in 0..64 {
                for x in 0..64 {
                    if covered(p, x, y) {
                        let [left, right] = bands[(y / 16) as usize];
                        assert!(x >= left && x < right);
                    }
                }
            }
        }
        // Removing a covered sample must be observable by the same coverage oracle.
        let p = cases[0];
        let (_, mut bands, _) = plan([64, 64], [0, 0, 64, 64], p, 256).unwrap();
        assert!(covered(p, bands[0][0], 0));
        bands[0][0] += 1;
        assert!(covered(p, 0, 0) && bands[0][0] > 0);
    }
}
