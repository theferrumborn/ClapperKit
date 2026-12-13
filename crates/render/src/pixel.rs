//! Prepared palette identities and integer raster maps shared by both renderers.

use crate::{Affine, RenderError};
use rve_core::palette::{linear_f32_to_q15, rgb15_distance, srgb8_linear};
use rve_scene::{CycleDirection, EffectClock, FrameRate, FrameSample, PaletteCycle, RasterFilter};
use std::sync::Arc;

/// An original PNG is retained intact; only its sampling window and local coverage change.
#[derive(Clone, Copy, Debug)]
pub(super) enum PreparedImageRegion {
    Empty,
    Window {
        source: [f64; 4],
        destination: [f64; 4],
    },
}

impl PreparedImageRegion {
    pub fn new(source: [f64; 4], extent: [f64; 2], native: [u32; 2]) -> Result<Self, RenderError> {
        let invalid = || {
            RenderError::Validation(
                "image region has unrepresentable source or destination bounds".into(),
            )
        };
        // Validate both axes before deciding that an otherwise valid draw is outside the PNG.
        for axis in 0..2 {
            let end = source[axis] + source[axis + 2];
            if !source[axis].is_finite()
                || !source[axis + 2].is_finite()
                || source[axis + 2] <= 0.0
                || !end.is_finite()
                || end <= source[axis]
                || !extent[axis].is_finite()
                || extent[axis] <= 0.0
                || native[axis] == 0
            {
                return Err(invalid());
            }
        }
        let mut clipped = [0.0; 4];
        let mut destination = [0.0; 4];
        for axis in 0..2 {
            let start = source[axis];
            let span = source[axis + 2];
            let end = start + span;
            let low = start.max(0.0);
            let high = end.min(f64::from(native[axis]));
            if high <= low {
                return Ok(Self::Empty);
            }
            // Keep the original span for an uncut axis rather than subtracting rounded endpoints.
            let size = if low == start && high == end {
                span
            } else {
                high - low
            };
            let first = if low == start {
                0.0
            } else {
                ((low - start) / span) * extent[axis]
            };
            let last = if high == end {
                extent[axis]
            } else {
                ((high - start) / span) * extent[axis]
            };
            let visible = last - first;
            if !size.is_finite()
                || size <= 0.0
                || !first.is_finite()
                || !last.is_finite()
                || first < 0.0
                || last > extent[axis]
                || !visible.is_finite()
                || visible <= 0.0
                || first + visible <= first
                || low + size <= low
            {
                return Err(invalid());
            }
            clipped[axis] = low;
            clipped[axis + 2] = size;
            destination[axis] = first;
            destination[axis + 2] = visible;
        }
        Ok(Self::Window {
            source: clipped,
            destination,
        })
    }
}

#[derive(Clone, Debug)]
pub(super) struct PreparedRaster {
    pub filter: RasterFilter,
    pub strict: Option<StrictRasterMap>,
    pub native: [u32; 2],
    pub indexed: Option<Arc<rve_graphics::IndexedRasterImage>>,
    pub palette: Option<PreparedPalette>,
    pub region: Option<PreparedImageRegion>,
}

impl PreparedRaster {
    pub fn digest(&self) -> Option<String> {
        if self.filter == RasterFilter::Bilinear
            && self.strict.is_none()
            && self.indexed.is_none()
            && self.region.is_none()
        {
            return None;
        }
        let mut hash = blake3::Hasher::new();
        hash.update(b"rve-pixel-raster-v1");
        hash.update(&[u8::from(self.filter == RasterFilter::Nearest)]);
        for size in self.native {
            hash.update(&size.to_le_bytes());
        }
        hash.update(&[
            u8::from(self.indexed.is_some()),
            u8::from(self.strict.is_some()),
        ]);
        if let Some(map) = self.strict {
            for axis in map.axes {
                hash.update(&axis.destination_axis.to_le_bytes());
                hash.update(&axis.step_px.to_le_bytes());
                hash.update(&axis.native_cell.to_le_bytes());
                hash.update(&axis.translation.to_le_bytes());
            }
        }
        if let Some(palette) = &self.palette {
            // Indexed lookup never performs nearest-color classification against its original palette.
            hash.update(palette.digest(false).as_bytes());
        }
        if let Some(region) = self.region {
            // A source window must remain in the cache identity even for ordinary bilinear PNGs.
            hash.update(b"rve-image-region-v1");
            match region {
                PreparedImageRegion::Empty => {
                    hash.update(&[0]);
                }
                PreparedImageRegion::Window {
                    source,
                    destination,
                } => {
                    hash.update(&[1]);
                    for value in source.into_iter().chain(destination) {
                        hash.update(&value.to_bits().to_le_bytes());
                    }
                }
            }
        }
        Some(hash.finalize().to_hex().to_string())
    }
}

#[derive(Clone, Debug)]
pub(super) struct PaletteEntry {
    pub linear: [f32; 4],
    pub base_rgb15: [u32; 3],
    pub rgba: u32,
}

#[derive(Clone, Debug)]
pub(super) struct PreparedPalette {
    pub entries: Vec<PaletteEntry>,
}

impl PreparedPalette {
    pub fn digest(&self, include_base: bool) -> String {
        let mut hash = blake3::Hasher::new();
        hash.update(rve_core::palette::PALETTE_LUT_VERSION.as_bytes());
        hash.update(&(self.entries.len() as u32).to_le_bytes());
        for entry in &self.entries {
            if include_base {
                for value in entry.base_rgb15 {
                    hash.update(&value.to_le_bytes());
                }
            }
            for value in entry.linear {
                hash.update(&value.to_bits().to_le_bytes());
            }
            hash.update(&entry.rgba.to_le_bytes());
        }
        hash.finalize().to_hex().to_string()
    }
    pub fn new(
        colors: &[[u8; 4]],
        cycle: Option<&PaletteCycle>,
        fps: FrameRate,
        owner: FrameSample,
        local: FrameSample,
    ) -> Result<Self, RenderError> {
        if colors.is_empty() || colors.len() > 256 {
            return Err(RenderError::Validation(
                "palette length must be 1..=256".into(),
            ));
        }
        if let Some(cycle) = cycle {
            let errors = cycle.validation_errors(colors.len(), "palette.cycle");
            if !errors.is_empty() {
                return Err(RenderError::Validation(format!("{errors:?}")));
            }
        }
        let mut offset = 0usize;
        if let Some(cycle) = cycle {
            let sample = match cycle.clock {
                EffectClock::Owner => owner,
                EffectClock::Layer => local,
            };
            // Reduction precedes narrowing, preserving phases above both 2^53 and u64.
            let held = fps
                .sample_ticks_floor_rational(sample, cycle.rate_hz)
                .map_err(|error| RenderError::Validation(error.to_string()))?;
            offset = ((held % u128::from(cycle.length) + u128::from(cycle.phase_offset))
                % u128::from(cycle.length)) as usize;
        }
        let entries = colors
            .iter()
            .enumerate()
            .map(|(index, base)| {
                let selected = if let Some(cycle) = cycle {
                    let start = usize::from(cycle.start);
                    let length = usize::from(cycle.length);
                    if (start..start + length).contains(&index) {
                        let shift = match cycle.direction {
                            CycleDirection::Forward => offset,
                            CycleDirection::Reverse => (length - offset) % length,
                        };
                        start + (index - start + shift) % length
                    } else {
                        index
                    }
                } else {
                    index
                };
                let mut color = colors[selected];
                // Transparent hidden RGB does not change a rendered palette identity.
                if color[3] == 0 {
                    color = [0; 4];
                }
                let alpha = f32::from(color[3]) / 255.0;
                PaletteEntry {
                    linear: [
                        srgb8_linear(color[0]) * alpha,
                        srgb8_linear(color[1]) * alpha,
                        srgb8_linear(color[2]) * alpha,
                        alpha,
                    ],
                    base_rgb15: std::array::from_fn(|channel| {
                        u32::from(rve_core::palette::SRGB8_RGB15[usize::from(base[channel])])
                    }),
                    rgba: u32::from_le_bytes(color),
                }
            })
            .collect();
        Ok(Self { entries })
    }

    pub fn nearest(&self, source: [f32; 4]) -> Result<usize, RenderError> {
        let alpha = source[3];
        let mut query = [0u16; 3];
        for channel in 0..3 {
            query[channel] = linear_f32_to_q15(source[channel] / alpha)
                .ok_or_else(|| RenderError::Validation("nonfinite palette input".into()))?;
        }
        let mut best = 0usize;
        let mut distance = u32::MAX;
        for (index, candidate) in self.entries.iter().enumerate() {
            let value = rgb15_distance(query, candidate.base_rgb15.map(|value| value as u16));
            // Strict comparison preserves the first declared entry on an exact tie.
            if value < distance {
                best = index;
                distance = value;
            }
        }
        Ok(best)
    }

    pub fn quantize(
        &self,
        source: [f32; 4],
        binary_threshold: Option<f32>,
    ) -> Result<[f32; 4], RenderError> {
        if source[3] <= 0.0 || binary_threshold.is_some_and(|limit| source[3] < limit) {
            return Ok([0.0; 4]);
        }
        let entry = &self.entries[self.nearest(source)?];
        let alpha = if binary_threshold.is_some() {
            1.0
        } else {
            source[3]
        };
        Ok([
            entry.linear[0] * alpha,
            entry.linear[1] * alpha,
            entry.linear[2] * alpha,
            alpha,
        ])
    }

    #[cfg(any(feature = "gpu", test))]
    pub fn gpu_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.entries.len() * 32);
        for entry in &self.entries {
            for value in entry.linear {
                bytes.extend_from_slice(&value.to_bits().to_le_bytes());
            }
            for value in entry.base_rgb15 {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            bytes.extend_from_slice(&entry.rgba.to_le_bytes());
        }
        bytes
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct RasterAxis {
    pub destination_axis: u32,
    pub step_px: i32,
    pub native_cell: u32,
    pub translation: i32,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct StrictRasterMap {
    pub axes: [RasterAxis; 2],
}

impl StrictRasterMap {
    pub fn new(
        affine: Affine,
        native: [u32; 2],
        extent: [f64; 2],
        source_cell: [u16; 2],
        owner_cell: [u16; 2],
        owner_size: [u32; 2],
    ) -> Result<Self, RenderError> {
        let error = || {
            RenderError::Validation(
                "pixel canvas requires an exact bounded integer cell lattice".into(),
            )
        };
        if source_cell.contains(&0) || owner_cell.contains(&0) || native.contains(&0) {
            return Err(error());
        }
        let columns = [[affine.a, affine.b], [affine.c, affine.d]];
        let translation = [affine.x, affine.y];
        let mut axes = [RasterAxis {
            destination_axis: 0,
            step_px: 1,
            native_cell: 1,
            translation: 0,
        }; 2];
        for source_axis in 0..2 {
            let column = columns[source_axis];
            let destination_axis = if column[0] != 0.0 && column[1] == 0.0 {
                0
            } else if column[0] == 0.0 && column[1] != 0.0 {
                1
            } else {
                return Err(error());
            };
            let cell = u32::from(source_cell[source_axis]);
            if !native[source_axis].is_multiple_of(cell) {
                return Err(error());
            }
            // Initial strict support accepts integral native display ratios and integral placements.
            // Checking rounded products alone would falsely admit cancelling near-integer factors.
            let coefficient = column[destination_axis];
            let display = extent[source_axis];
            if !coefficient.is_finite()
                || coefficient.fract() != 0.0
                || coefficient.abs() > 1_048_576.0
                || !display.is_finite()
                || display.fract() != 0.0
                || display <= 0.0
                || display > 16_384.0
                || native[source_axis] == 0
                || !(display as u32).is_multiple_of(native[source_axis])
            {
                return Err(RenderError::Validation("pixel canvas requires integral native display ratios and integral placement scales".into()));
            }
            let step_integer = (coefficient as i64)
                .checked_mul(i64::from(display as u32 / native[source_axis]))
                .and_then(|value| value.checked_mul(i64::from(cell)))
                .ok_or_else(error)?;
            let step = step_integer as f64;
            let shift = translation[destination_axis];
            if !step.is_finite()
                || step.fract() != 0.0
                || step == 0.0
                || step.abs() > 1_048_576.0
                || !shift.is_finite()
                || shift.fract() != 0.0
                || shift.abs() > 1_048_576.0
                || (step as i64).rem_euclid(i64::from(owner_cell[destination_axis])) != 0
                || (shift as i64).rem_euclid(i64::from(owner_cell[destination_axis])) != 0
            {
                return Err(error());
            }
            // The WGSL integer sampler uses the identical doubled-center quotient in i32.
            let maximum = (2 * (i64::from(owner_size[destination_axis]) + shift.abs() as i64) + 1)
                * i64::from(cell);
            if maximum > i64::from(i32::MAX) || step.abs() * 2.0 > f64::from(i32::MAX) {
                return Err(error());
            }
            axes[source_axis] = RasterAxis {
                destination_axis: destination_axis as u32,
                step_px: step as i32,
                native_cell: cell,
                translation: shift as i32,
            };
        }
        if axes[0].destination_axis == axes[1].destination_axis {
            return Err(error());
        }
        Ok(Self { axes })
    }

    pub fn texel(self, point: [u32; 2], native: [u32; 2]) -> Option<[u32; 2]> {
        let mut result = [0; 2];
        for source_axis in 0..2 {
            let axis = self.axes[source_axis];
            let numerator = (2
                * (i64::from(point[axis.destination_axis as usize]) - i64::from(axis.translation))
                + 1)
                * i64::from(axis.native_cell);
            let value = if axis.step_px > 0 {
                numerator.div_euclid(2 * i64::from(axis.step_px))
            } else {
                (-numerator).div_euclid(-2 * i64::from(axis.step_px))
            };
            if value < 0 || value >= i64::from(native[source_axis]) {
                return None;
            }
            result[source_axis] = value as u32;
        }
        Some(result)
    }
}

// Spatial grid selection is independent of color quantization and uses signed Euclidean cells.
pub(super) fn grid_source(point: [u32; 2], cell: [u16; 2], origin: [i32; 2]) -> [i64; 2] {
    std::array::from_fn(|axis| {
        let size = i64::from(cell[axis]);
        let origin = i64::from(origin[axis]).rem_euclid(size);
        origin + (i64::from(point[axis]) - origin).div_euclid(size) * size + size / 2
    })
}
