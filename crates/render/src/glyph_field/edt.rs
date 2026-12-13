//! Exact squared Euclidean transforms of bounded binary sample grids.

use crate::RenderError;

pub(super) const UNREACHABLE: u32 = u32::MAX;
pub(super) const MAX_AXIS: usize = 2048;
pub(super) const MAX_PIXELS: usize = 1_048_576;
pub(super) const MAX_SCRATCH_BYTES: usize = std::mem::size_of::<EdtScratch>()
    + MAX_AXIS
        * (2 * std::mem::size_of::<u32>()
            + std::mem::size_of::<usize>()
            + std::mem::size_of::<i64>());

#[derive(Default)]
pub(super) struct EdtScratch {
    input: Vec<u32>,
    output: Vec<u32>,
    sites: Vec<usize>,
    starts: Vec<i64>,
}

fn limit() -> RenderError {
    RenderError::ResourceLimit("glyph squared-distance transform bounds or arithmetic")
}

fn dimensions(width: usize, height: usize) -> Result<usize, RenderError> {
    if width == 0 || height == 0 || width > MAX_AXIS || height > MAX_AXIS {
        return Err(limit());
    }
    width
        .checked_mul(height)
        .filter(|pixels| *pixels <= MAX_PIXELS)
        .ok_or_else(limit)
}

fn line_buffer<T: Clone>(values: &mut Vec<T>, length: usize, value: T) -> Result<(), RenderError> {
    if values.capacity() < length {
        // Release the old buffer before replacement so construction has no old/new growth overlap.
        *values = Vec::new();
        values.try_reserve_exact(length).map_err(|_| limit())?;
        if values.capacity() > MAX_AXIS {
            *values = Vec::new();
            return Err(limit());
        }
    }
    values.resize(length, value);
    Ok(())
}

impl EdtScratch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reserve(&mut self, width: usize, height: usize) -> Result<(), RenderError> {
        dimensions(width, height)?;
        let length = width.max(height);
        line_buffer(&mut self.input, length, UNREACHABLE)?;
        line_buffer(&mut self.output, length, UNREACHABLE)?;
        line_buffer(&mut self.sites, length, 0)?;
        line_buffer(&mut self.starts, length, 0)?;
        if self.capacity_bytes() > MAX_SCRATCH_BYTES {
            return Err(limit());
        }
        Ok(())
    }

    pub fn capacity_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + (self.input.capacity() + self.output.capacity()) * std::mem::size_of::<u32>()
            + self.sites.capacity() * std::mem::size_of::<usize>()
            + self.starts.capacity() * std::mem::size_of::<i64>()
    }
}

fn strict_win(q: usize, q_cost: u32, p: usize, p_cost: u32) -> Result<i64, RenderError> {
    // Costs at UNREACHABLE are never ordinary parabola candidates or arithmetic operands.
    if q <= p || q_cost == UNREACHABLE || p_cost == UNREACHABLE {
        return Err(limit());
    }
    let (q, p) = (
        i64::try_from(q).map_err(|_| limit())?,
        i64::try_from(p).map_err(|_| limit())?,
    );
    let numerator = q
        .checked_mul(q)
        .and_then(|value| value.checked_add(i64::from(q_cost)))
        .and_then(|value| value.checked_sub(p.checked_mul(p)?))
        .and_then(|value| value.checked_sub(i64::from(p_cost)))
        .ok_or_else(limit)?;
    let denominator = q
        .checked_sub(p)
        .and_then(|value| value.checked_mul(2))
        .filter(|value| *value > 0)
        .ok_or_else(limit)?;
    // Euclidean division is floor division for this positive denominator, including negative starts.
    numerator
        .div_euclid(denominator)
        .checked_add(1)
        .ok_or_else(limit)
}

fn transform_line(
    input: &[u32],
    output: &mut [u32],
    sites: &mut [usize],
    starts: &mut [i64],
) -> Result<(), RenderError> {
    let length = input.len();
    if length == 0
        || length > MAX_AXIS
        || output.len() != length
        || sites.len() < length
        || starts.len() < length
    {
        return Err(limit());
    }
    let mut count = 0_usize;
    for (q, &cost) in input.iter().enumerate() {
        if cost == UNREACHABLE {
            continue;
        }
        let mut start = i64::MIN;
        while count != 0 {
            let p = sites[count - 1];
            start = strict_win(q, cost, p, input[p])?;
            if start > starts[count - 1] {
                break;
            }
            count -= 1;
        }
        if count == 0 {
            start = i64::MIN;
        }
        sites[count] = q;
        starts[count] = start;
        count += 1;
    }
    if count == 0 {
        output.fill(UNREACHABLE);
        return Ok(());
    }
    let mut active = 0_usize;
    for (x, destination) in output.iter_mut().enumerate() {
        let x_signed = i64::try_from(x).map_err(|_| limit())?;
        while active + 1 < count && starts[active + 1] <= x_signed {
            active += 1;
        }
        let p = sites[active];
        let delta = u64::try_from(x.abs_diff(p)).map_err(|_| limit())?;
        let value = delta
            .checked_mul(delta)
            .and_then(|squared| squared.checked_add(u64::from(input[p])))
            .filter(|value| *value < u64::from(UNREACHABLE))
            .ok_or_else(limit)?;
        *destination = u32::try_from(value).map_err(|_| limit())?;
    }
    Ok(())
}

pub(super) fn squared_distance_transform(
    width: usize,
    height: usize,
    seeds: &[bool],
    destination: &mut [u32],
    scratch: &mut EdtScratch,
) -> Result<(), RenderError> {
    let pixels = dimensions(width, height)?;
    if seeds.len() != pixels || destination.len() != pixels {
        return Err(limit());
    }
    scratch.reserve(width, height)?;
    for (value, &seed) in destination.iter_mut().zip(seeds) {
        *value = if seed { 0 } else { UNREACHABLE };
    }
    let EdtScratch {
        input,
        output,
        sites,
        starts,
    } = scratch;
    for row in destination.chunks_exact_mut(width) {
        input[..width].copy_from_slice(row);
        transform_line(&input[..width], &mut output[..width], sites, starts)?;
        row.copy_from_slice(&output[..width]);
    }
    // Columns reuse line buffers; the row result stays in the caller-owned destination grid.
    for x in 0..width {
        for y in 0..height {
            input[y] = destination[y * width + x];
        }
        transform_line(&input[..height], &mut output[..height], sites, starts)?;
        for y in 0..height {
            destination[y * width + x] = output[y];
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brute_force(width: usize, height: usize, seeds: &[bool]) -> Vec<u32> {
        // Independent direct minimization uses no envelope or intermediate row/column transform.
        (0..width * height)
            .map(|pixel| {
                let (x, y) = (pixel % width, pixel / width);
                seeds
                    .iter()
                    .enumerate()
                    .filter(|(_, seed)| **seed)
                    .map(|(site, _)| {
                        let dx = x.abs_diff(site % width);
                        let dy = y.abs_diff(site / width);
                        u32::try_from(dx * dx + dy * dy).unwrap()
                    })
                    .min()
                    .unwrap_or(UNREACHABLE)
            })
            .collect()
    }

    fn check(width: usize, height: usize, seeds: &[bool], scratch: &mut EdtScratch) {
        let mut observed = vec![123; width * height];
        squared_distance_transform(width, height, seeds, &mut observed, scratch).unwrap();
        assert_eq!(observed, brute_force(width, height, seeds));
        assert!(scratch.capacity_bytes() <= MAX_SCRATCH_BYTES);
    }

    #[test]
    fn all_binary_grids_through_three_by_three_match_independent_minima() {
        let mut scratch = EdtScratch::new();
        for height in 1..=3 {
            for width in 1..=3 {
                for mask in 0_u32..(1 << (width * height)) {
                    let seeds = (0..width * height)
                        .map(|pixel| mask & (1 << pixel) != 0)
                        .collect::<Vec<_>>();
                    check(width, height, &seeds, &mut scratch);
                }
            }
        }
    }

    #[test]
    fn seedless_lines_and_asymmetric_sparse_grids_match_direct_minima() {
        let mut scratch = EdtScratch::new();
        for (width, height) in [(67, 43), (1, 257), (257, 1), (17, 31)] {
            let seeds = (0..width * height)
                .map(|pixel| {
                    let (x, y) = (pixel % width, pixel / width);
                    (x * 13 + y * 37 + x * y) % 117 == 19
                })
                .collect::<Vec<_>>();
            check(width, height, &seeds, &mut scratch);
        }
        let mut seeds = vec![false; 9 * 7];
        seeds[3 * 9 + 4] = true;
        check(9, 7, &seeds, &mut scratch);
        check(9, 7, &[false; 9 * 7], &mut scratch);
        check(9, 7, &[true; 9 * 7], &mut scratch);
    }

    #[test]
    fn weighted_negative_breakpoints_preserve_exact_integer_distances() {
        let mut scratch = EdtScratch::new();
        for input in [
            vec![6, UNREACHABLE, 0],
            vec![7, 2, UNREACHABLE, 0, 9, 0],
            vec![4, UNREACHABLE, 0],
        ] {
            scratch.reserve(input.len(), 1).unwrap();
            let mut result = vec![0; input.len()];
            transform_line(&input, &mut result, &mut scratch.sites, &mut scratch.starts).unwrap();
            for (x, observed) in result.into_iter().enumerate() {
                let expected = input
                    .iter()
                    .enumerate()
                    .filter(|(_, cost)| **cost != UNREACHABLE)
                    .map(|(site, cost)| u64::from(*cost) + x.abs_diff(site).pow(2) as u64)
                    .min()
                    .unwrap();
                assert_eq!(u64::from(observed), expected);
            }
        }
    }

    #[test]
    fn maximum_axes_and_native_sample_count_remain_exact() {
        let (width, height) = (MAX_AXIS, MAX_PIXELS / MAX_AXIS);
        let mut seeds = vec![false; width * height];
        seeds[0] = true;
        let mut destination = vec![UNREACHABLE; seeds.len()];
        let mut scratch = EdtScratch::new();
        squared_distance_transform(width, height, &seeds, &mut destination, &mut scratch).unwrap();
        for (pixel, &distance) in destination.iter().enumerate() {
            let (x, y) = (pixel % width, pixel / width);
            assert_eq!(distance as usize, x * x + y * y);
        }
        check(1, MAX_AXIS, &vec![true; MAX_AXIS], &mut scratch);
    }

    #[test]
    fn invalid_dimensions_and_buffer_lengths_fail_before_destination_changes() {
        let mut scratch = EdtScratch::new();
        let mut destination = [17];
        for (width, height) in [
            (0, 1),
            (1, 0),
            (MAX_AXIS + 1, 1),
            (1, MAX_AXIS + 1),
            (MAX_AXIS, MAX_AXIS),
            (usize::MAX, usize::MAX),
        ] {
            assert!(
                squared_distance_transform(width, height, &[false], &mut destination, &mut scratch)
                    .is_err()
            );
            assert_eq!(destination, [17]);
            assert_eq!(scratch.capacity_bytes(), std::mem::size_of::<EdtScratch>());
        }
        assert!(squared_distance_transform(1, 1, &[], &mut destination, &mut scratch).is_err());
        assert_eq!(destination, [17]);
        assert!(squared_distance_transform(1, 1, &[true], &mut [], &mut scratch).is_err());
    }

    #[test]
    fn scratch_growth_and_shrink_reuse_stay_within_the_declared_capacity() {
        let mut scratch = EdtScratch::new();
        scratch.reserve(2, 3).unwrap();
        let small = scratch.capacity_bytes();
        scratch.reserve(MAX_AXIS, 1).unwrap();
        let maximum = scratch.capacity_bytes();
        assert!(maximum > small);
        assert!(maximum <= MAX_SCRATCH_BYTES);
        scratch.reserve(1, 1).unwrap();
        assert_eq!(scratch.capacity_bytes(), maximum);
        assert!(scratch.reserve(MAX_AXIS + 1, 1).is_err());
        assert_eq!(scratch.capacity_bytes(), maximum);
    }

    #[test]
    fn finite_distance_cannot_alias_the_unreachable_sentinel() {
        let mut output = [0; 2];
        assert!(
            transform_line(
                &[UNREACHABLE - 1, UNREACHABLE],
                &mut output,
                &mut [0; 2],
                &mut [0; 2],
            )
            .is_err()
        );
    }
}
