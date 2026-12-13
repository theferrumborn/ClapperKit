//! Internal, explicitly selected linear-light mip chain; not wired to Scene23.
// The borrowed base remains owned and budgeted by the caller.

use std::mem::size_of;

const MAX_AXIS: u32 = 4096;
const MAX_PIXELS: u64 = 16_777_216;
// Logical work allowances: four source visits at 12 units plus 16 for the
// destination loop/store; the general overlap path retains its existing 128.
const POWER_OF_TWO_PIXEL_WORK: u64 = 64;
const GENERAL_PIXEL_WORK: u64 = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MipError3d {
    Dimensions,
    InvalidTexels,
    InvalidSample,
    Bytes,
    Work,
    Allocation,
}

#[derive(Debug)]
struct Level3d {
    width: u32,
    height: u32,
    pixels: Vec<[f32; 4]>,
}

// A chain borrows its base; receipts exclude that storage and allocator metadata.
// Allocator over-reservation can transiently exceed the limit before rejection.
#[derive(Debug)]
pub(crate) struct MipChain3d<'a> {
    width: u32,
    height: u32,
    base: &'a [[f32; 4]],
    levels: Vec<Level3d>,
    owned_bytes: u64,
    model_work: u64,
}

fn add(a: u64, b: u64) -> Result<u64, MipError3d> {
    a.checked_add(b).ok_or(MipError3d::Bytes)
}

fn count(width: u32, height: u32) -> Result<u64, MipError3d> {
    u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or(MipError3d::Dimensions)
}

fn bytes<T>(capacity: usize) -> Result<u64, MipError3d> {
    (capacity as u64)
        .checked_mul(size_of::<T>() as u64)
        .ok_or(MipError3d::Bytes)
}

// Allocation-free lower bound; actual vector capacities are checked during build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MipPreflight3d {
    pub nominal_bytes: u64,
    pub work: u64,
    level_count: usize,
}

impl<'a> MipChain3d<'a> {
    pub(super) fn preflight(
        width: u32,
        height: u32,
        base_len: usize,
        max_bytes: u64,
        max_work: u64,
    ) -> Result<MipPreflight3d, MipError3d> {
        if width == 0 || height == 0 || width > MAX_AXIS || height > MAX_AXIS {
            return Err(MipError3d::Dimensions);
        }
        let base_count = count(width, height)?;
        if base_count > MAX_PIXELS || usize::try_from(base_count).ok() != Some(base_len) {
            return Err(MipError3d::Dimensions);
        }
        let (mut w, mut h) = (width, height);
        let mut level_count = 0usize;
        let mut pixel_count = 0u64;
        let mut level_work = 0u64;
        while w > 1 || h > 1 {
            // Floor-halving matches GPU texture mip extents, including odd sizes.
            let power_of_two = w.is_power_of_two() && h.is_power_of_two();
            w = (w / 2).max(1);
            h = (h / 2).max(1);
            level_count += 1;
            let pixels = count(w, h)?;
            pixel_count = pixel_count.checked_add(pixels).ok_or(MipError3d::Bytes)?;
            // A power-of-two destination reads at most four source pixels;
            // the general path also computes fractional overlap weights.
            level_work = level_work
                .checked_add(
                    pixels
                        .checked_mul(if power_of_two {
                            POWER_OF_TWO_PIXEL_WORK
                        } else {
                            GENERAL_PIXEL_WORK
                        })
                        .ok_or(MipError3d::Work)?,
                )
                .ok_or(MipError3d::Work)?;
        }
        let work = base_count
            .checked_mul(4)
            .and_then(|v| v.checked_add(level_work))
            .and_then(|v| {
                (level_count as u64)
                    .checked_mul(128)
                    .and_then(|p| v.checked_add(p))
            })
            .ok_or(MipError3d::Work)?;
        if work > max_work {
            return Err(MipError3d::Work);
        }
        let nominal = add(
            add(size_of::<Self>() as u64, bytes::<Level3d>(level_count)?)?,
            pixel_count
                .checked_mul(size_of::<[f32; 4]>() as u64)
                .ok_or(MipError3d::Bytes)?,
        )?;
        if nominal > max_bytes {
            return Err(MipError3d::Bytes);
        }
        Ok(MipPreflight3d {
            nominal_bytes: nominal,
            work,
            level_count,
        })
    }

    // Each output cell covers an equal-area box in the preceding level. Fractional
    // weights at odd edges retain the complete source domain, including 1xN.
    // Work is a conservative logical model, not measured CPU instructions.
    pub(super) fn build(
        width: u32,
        height: u32,
        base: &'a [[f32; 4]],
        max_bytes: u64,
        max_work: u64,
    ) -> Result<Self, MipError3d> {
        let plan = Self::preflight(width, height, base.len(), max_bytes, max_work)?;
        let level_count = plan.level_count;
        let work = plan.work;
        // Check all base values before allocating or constructing derived texels.
        if base.iter().any(|p| {
            p[3] != 1.0
                || p[..3]
                    .iter()
                    .any(|c| !c.is_finite() || !(0.0..=1.0).contains(c))
        }) {
            return Err(MipError3d::InvalidTexels);
        }
        let mut levels: Vec<Level3d> = Vec::new();
        levels
            .try_reserve_exact(level_count)
            .map_err(|_| MipError3d::Allocation)?;
        let mut owned = add(
            size_of::<Self>() as u64,
            bytes::<Level3d>(levels.capacity())?,
        )?;
        if owned > max_bytes {
            return Err(MipError3d::Bytes);
        }
        let (mut sw, mut sh) = (width, height);
        while sw > 1 || sh > 1 {
            let (dw, dh) = ((sw / 2).max(1), (sh / 2).max(1));
            let n = usize::try_from(count(dw, dh)?).map_err(|_| MipError3d::Bytes)?;
            // Earlier Vec capacity may exceed its nominal size; check remaining
            // headroom again before requesting the next level's allocation.
            if add(owned, bytes::<[f32; 4]>(n)?)? > max_bytes {
                return Err(MipError3d::Bytes);
            }
            let mut pixels = Vec::new();
            pixels
                .try_reserve_exact(n)
                .map_err(|_| MipError3d::Allocation)?;
            owned = add(owned, bytes::<[f32; 4]>(pixels.capacity())?)?;
            if owned > max_bytes {
                return Err(MipError3d::Bytes);
            }
            let source = levels.last().map_or(base, |level| level.pixels.as_slice());
            if sw.is_power_of_two() && sh.is_power_of_two() {
                // Equal 2×2 (or 1×2) areas let us omit integer overlap math.
                // Accumulate in the original order and f64, preserving mip bits.
                let sx_count = if sw == 1 { 1 } else { 2 };
                let sy_count = if sh == 1 { 1 } else { 2 };
                let inverse = 1.0 / f64::from(sx_count * sy_count);
                for y in 0..dh {
                    for x in 0..dw {
                        let mut sums = [0.0_f64; 3];
                        for dy in 0..sy_count {
                            for dx in 0..sx_count {
                                let index = ((y * sy_count + dy) * sw + x * sx_count + dx) as usize;
                                let pixel = source[index];
                                for c in 0..3 {
                                    sums[c] += f64::from(pixel[c]);
                                }
                            }
                        }
                        pixels.push([
                            (sums[0] * inverse) as f32,
                            (sums[1] * inverse) as f32,
                            (sums[2] * inverse) as f32,
                            1.0,
                        ]);
                    }
                }
                levels.push(Level3d {
                    width: dw,
                    height: dh,
                    pixels,
                });
                (sw, sh) = (dw, dh);
                continue;
            }
            for y in 0..dh {
                for x in 0..dw {
                    // Integer overlaps specify the exact area, independent of float coordinate rounding.
                    let (x0, x1) = (
                        u64::from(x) * u64::from(sw),
                        u64::from(x + 1) * u64::from(sw),
                    );
                    let (y0, y1) = (
                        u64::from(y) * u64::from(sh),
                        u64::from(y + 1) * u64::from(sh),
                    );
                    let mut sums = [0.0f64; 3];
                    for sy in y0 / u64::from(dh)..y1.div_ceil(u64::from(dh)) {
                        let wy = y1.min((sy + 1) * u64::from(dh)) - y0.max(sy * u64::from(dh));
                        for sx in x0 / u64::from(dw)..x1.div_ceil(u64::from(dw)) {
                            let wx = x1.min((sx + 1) * u64::from(dw)) - x0.max(sx * u64::from(dw));
                            let pixel = source[(sy * u64::from(sw) + sx) as usize];
                            let weight = (wx * wy) as f64;
                            for c in 0..3 {
                                sums[c] += f64::from(pixel[c]) * weight;
                            }
                        }
                    }
                    let area = f64::from(sw) * f64::from(sh);
                    pixels.push([
                        (sums[0] / area) as f32,
                        (sums[1] / area) as f32,
                        (sums[2] / area) as f32,
                        1.0,
                    ]);
                }
            }
            levels.push(Level3d {
                width: dw,
                height: dh,
                pixels,
            });
            (sw, sh) = (dw, dh);
        }
        Ok(Self {
            width,
            height,
            base,
            levels,
            owned_bytes: owned,
            model_work: work,
        })
    }

    pub(super) fn owned_bytes(&self) -> u64 {
        self.owned_bytes
    }
    pub(super) fn model_work(&self) -> u64 {
        self.model_work
    }
    pub(super) fn level_count(&self) -> usize {
        self.levels.len() + 1
    }

    // Borrowing keeps the base and derived levels owned by the chain's caller.
    pub(super) fn level(&self, index: usize) -> Option<([u32; 2], &[[f32; 4]])> {
        if index == 0 {
            Some(([self.width, self.height], self.base))
        } else {
            let level = self.levels.get(index - 1)?;
            Some(([level.width, level.height], &level.pixels))
        }
    }

    // Explicit LOD is clamped to available levels; deriving a footprint is a separate contract.
    pub(super) fn sample(&self, uv: [f32; 2], lod: f32) -> Result<[f32; 4], MipError3d> {
        if !lod.is_finite() || !uv.iter().all(|v| v.is_finite()) {
            return Err(MipError3d::InvalidSample);
        }
        let l = lod.clamp(0.0, self.levels.len() as f32);
        let lo = l.floor() as usize;
        let hi = (lo + 1).min(self.levels.len());
        let level = |index: usize| {
            if index == 0 {
                (self.width, self.height, self.base)
            } else {
                let v = &self.levels[index - 1];
                (v.width, v.height, v.pixels.as_slice())
            }
        };
        let (w0, h0, p0) = level(lo);
        let a = sample_level(w0, h0, p0, uv);
        if lo == hi {
            return Ok(a);
        }
        let (w1, h1, p1) = level(hi);
        let b = sample_level(w1, h1, p1, uv);
        let t = l - lo as f32;
        Ok(std::array::from_fn(|c| {
            if c == 3 {
                1.0
            } else {
                a[c] * (1.0 - t) + b[c] * t
            }
        }))
    }
}

fn sample_level(width: u32, height: u32, pixels: &[[f32; 4]], uv: [f32; 2]) -> [f32; 4] {
    // The same top-left normalized texel-center convention as the base sampler.
    let x = (uv[0].clamp(0.0, 1.0) * width as f32 - 0.5).clamp(0.0, (width - 1) as f32);
    let y = (uv[1].clamp(0.0, 1.0) * height as f32 - 0.5).clamp(0.0, (height - 1) as f32);
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(width - 1), (y0 + 1).min(height - 1));
    let (tx, ty) = (x - x0 as f32, y - y0 as f32);
    let at = |x: u32, y: u32| pixels[y as usize * width as usize + x as usize];
    let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    std::array::from_fn(|i| {
        if i == 3 {
            1.0
        } else {
            let top = a[i] * (1.0 - tx) + b[i] * tx;
            let bottom = c[i] * (1.0 - tx) + d[i] * tx;
            top * (1.0 - ty) + bottom * ty
        }
    })
}

#[cfg(test)]
#[path = "mipmap_tests.rs"]
mod tests;
