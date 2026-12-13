//! GPU uniform parameter packing for built-in linear compositing and effect kernels.

use super::*;

pub(super) struct Parameters {
    pub(super) bytes: [u8; PARAMETER_BYTES],
}

// Nearest has discontinuous texel selection, so a merely small f32 error is not sufficient.
pub(super) fn nearest_region_has_exact_grid(
    source: &[f64; 4],
    destination: &[f64; 4],
    affine: Affine,
    anchor: [f64; 2],
    dimensions: [f64; 2],
) -> bool {
    pub(super) fn integral(value: f64, bound: f64) -> bool {
        value.is_finite() && value.abs() <= bound && value.fract() == 0.0
    }
    pub(super) fn power_exponent(value: f64, minimum: i32, maximum: i32) -> Option<i32> {
        let bits = value.abs().to_bits();
        let exponent = ((bits >> 52) & 0x7ff) as i32;
        if exponent == 0 || exponent == 0x7ff || bits & ((1_u64 << 52) - 1) != 0 {
            return None;
        }
        let power = exponent - 1023;
        (minimum..=maximum).contains(&power).then_some(power)
    }
    if affine.b != 0.0
        || affine.c != 0.0
        || dimensions.iter().any(|value| *value > 16_384.0)
        || ![
            affine.x,
            affine.y,
            anchor[0],
            anchor[1],
            destination[0],
            destination[1],
        ]
        .into_iter()
        .all(|value| integral(value, 65_536.0))
    {
        return false;
    }
    for (axis, scale) in [affine.a, affine.d].into_iter().enumerate() {
        if source[axis] < 0.0 || !integral(source[axis], 65_536.0) {
            return false;
        }
        let Some(scale_exp) = power_exponent(scale, -8, 8) else {
            return false;
        };
        let Some(destination_exp) = power_exponent(destination[axis + 2], -8, 16) else {
            return false;
        };
        let Some(source_exp) = power_exponent(source[axis + 2], 0, 16) else {
            return false;
        };
        // With bounded half-integer screen deltas, this range fits the final sum in f32's 24-bit significand.
        if !(-6..=6).contains(&(-scale_exp - destination_exp + source_exp)) {
            return false;
        }
    }
    true
}

impl Parameters {
    pub(super) fn new(width: u32, height: u32) -> Self {
        let mut result = Self {
            bytes: [0; PARAMETER_BYTES],
        };
        result.u32(16, width);
        result.u32(20, height);
        result.f32(104, 1.0);
        result
    }
    pub(super) fn u32(&mut self, offset: usize, value: u32) {
        self.bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    pub(super) fn f32(&mut self, offset: usize, value: f32) {
        self.bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    pub(super) fn i32(&mut self, offset: usize, value: i32) {
        self.u32(offset, value as u32);
    }
    pub(super) fn color(&mut self, offset: usize, color: [f32; 4]) {
        for (index, value) in color.iter().enumerate() {
            self.f32(offset + index * 4, *value);
        }
    }

    pub(super) fn content(
        visual: VisualView<'_>,
        evaluated: &Evaluated<'_>,
        mask: bool,
        asset_size: (u32, u32),
    ) -> Result<Self, RenderError> {
        let mut result = Self::new(visual.width, visual.height);
        let (content, transform, affine) = evaluated.source(mask)?;
        result.color(
            0,
            if mask {
                [1.0; 4]
            } else {
                premultiply_srgb(evaluated.layer.color)
            },
        );
        result.u32(24, asset_size.0);
        result.u32(28, asset_size.1);
        if affine.determinant().abs() < f64::MIN_POSITIVE {
            result.u32(92, 2);
        } else {
            let inverse = inverse(affine)?;
            result.color(32, [inverse[0], inverse[1], inverse[2], inverse[3]]);
            result.f32(48, inverse[4]);
            result.f32(52, inverse[5]);
            if let Content::Svg { width, height, .. }
            | Content::Image { width, height, .. }
            | Content::ImageRegion { width, height, .. }
            | Content::IndexedImage { width, height, .. }
            | Content::VideoClip { width, height, .. } = content
            {
                result.f32(56, *width as f32);
                result.f32(60, *height as f32);
                result.u32(92, 1);
            } else if matches!(content, Content::Composition { .. }) {
                // Child accumulators use their native pixel rectangle as the sampled local extent.
                result.f32(56, asset_size.0 as f32);
                result.f32(60, asset_size.1 as f32);
                result.u32(92, 4);
            } else if let Content::Scene3d { scene } | Content::Scene3dTextured { scene, .. } =
                content
            {
                // The native float viewport occupies its authored rectangle in ordinary layer space.
                result.f32(56, scene.width as f32);
                result.f32(60, scene.height as f32);
                result.u32(92, 1);
            } else if let Content::Scene3dAsset(model) = content {
                result.f32(56, model.width as f32);
                result.f32(60, model.height as f32);
                result.u32(92, 1);
            }
        }
        let mut liquid_scale = 1.0;
        if matches!(content, Content::LiquidField { .. }) && result.bytes[92] != 2 {
            let prepared = if mask {
                evaluated.mask_liquid
            } else {
                evaluated.liquid
            }
            .ok_or_else(|| RenderError::Graph("missing prepared liquid field".into()))?;
            let field = &prepared.field;
            liquid_scale = prepared.scale;
            result.color(
                32,
                [
                    prepared.inverse[0],
                    prepared.inverse[1],
                    prepared.inverse[2],
                    prepared.inverse[3],
                ],
            );
            result.f32(48, prepared.inverse[4]);
            result.f32(52, prepared.inverse[5]);
            result.u32(92, 3);
            result.u32(FX_BASE + 40, field.blobs.len() as u32);
            result.f32(FX_BASE + 48, field.smoothness);
            result.f32(FX_BASE + 52, field.soft_edge);
            // Bound first so Metal never divides by huge distances whose reciprocal flushes to zero.
            let extent = field
                .blobs
                .iter()
                .map(|blob| blob.center[0].abs().max(blob.center[1].abs()) + blob.radius)
                .fold(0.0_f32, f32::max);
            result.f32(
                FX_BASE + 56,
                2.0 * (extent
                    + field.smoothness * field.blobs.len() as f32
                    + field.soft_edge
                    + 1.0),
            );
            for (index, blob) in field.blobs.iter().enumerate() {
                result.color(
                    FX_BASE + 64 + index * 16,
                    [blob.center[0], blob.center[1], blob.radius, 0.0],
                );
            }
        }
        if mask {
            // A fused mask can finish source-over after the mask's own opacity.
            result.f32(104, evaluated.transform.opacity as f32);
            result.f32(96, transform.opacity as f32);
            result.f32(
                100,
                if evaluated.layer.mask.as_ref().unwrap().invert {
                    1.0
                } else {
                    0.0
                },
            );
        } else {
            result.f32(104, transform.opacity as f32);
            if let Some(paint) = &evaluated.layer.gradient {
                result.gradient_scaled(paint, liquid_scale, [0.0, 0.0])?;
            }
        }
        Ok(result)
    }

    pub(super) fn gradient_scaled(
        &mut self,
        gradient: &Gradient,
        scale: f64,
        origin: [f64; 2],
    ) -> Result<(), RenderError> {
        let stops = match gradient {
            Gradient::Linear { start, end, stops } | Gradient::LinearSrgb { start, end, stops } => {
                let dx = end[0] - start[0];
                let dy = end[1] - start[1];
                let length = dx.hypot(dy);
                let geometry = [
                    ((start[0] - origin[0]) * scale) as f32,
                    ((start[1] - origin[1]) * scale) as f32,
                    (dx / length) as f32,
                    (dy / length) as f32,
                ];
                let inverse = (1.0 / (length * scale)) as f32;
                if geometry.iter().any(|value| !value.is_finite()) || !inverse.is_finite() {
                    return Err(RenderError::InvalidGeometry);
                }
                self.color(64, geometry);
                self.f32(108, inverse);
                // Canvas interpolates straight sRGB stops before linear compositing.
                self.u32(
                    80,
                    if matches!(gradient, Gradient::LinearSrgb { .. }) {
                        3
                    } else {
                        1
                    },
                );
                stops
            }
            Gradient::Radial {
                center,
                radius,
                stops,
            } => {
                let inverse = (1.0 / (radius * scale)) as f32;
                let geometry = [
                    ((center[0] - origin[0]) * scale) as f32,
                    ((center[1] - origin[1]) * scale) as f32,
                    inverse,
                    0.0,
                ];
                if geometry.iter().any(|value| !value.is_finite()) {
                    return Err(RenderError::InvalidGeometry);
                }
                self.color(64, geometry);
                self.u32(80, 2);
                stops
            }
        };
        self.u32(84, stops.len() as u32);
        let mut previous: Option<(f64, f32)> = None;
        for (index, stop) in stops.iter().enumerate() {
            let offset = stop.offset as f32;
            if let Some((previous_source, previous_gpu)) = previous {
                // Distinct f64 offsets collapsing to one f32 must not become a false hard stop.
                if offset < previous_gpu
                    || stop.offset < previous_source
                    || (offset == previous_gpu
                        && (!matches!(gradient, Gradient::LinearSrgb { .. })
                            || stop.offset != previous_source))
                {
                    return Err(RenderError::InvalidGeometry);
                }
            }
            previous = Some((stop.offset, offset));
            self.f32(128 + index * 32, offset);
            let color = if matches!(gradient, Gradient::LinearSrgb { .. }) {
                stop.color
            } else {
                premultiply_srgb(stop.color)
            };
            self.color(128 + index * 32 + 16, color);
        }
        Ok(())
    }

    pub(super) fn gaussian(&mut self, sigma: f64) -> Result<u32, RenderError> {
        let weights = gaussian_kernel(sigma)?;
        let radius = (weights.len() - 1) as u32;
        self.u32(88, radius);
        for (index, weight) in weights.iter().enumerate() {
            self.f32(640 + index * 16, *weight);
        }
        Ok(radius)
    }

    pub(super) fn field(&mut self, seed: u64, tick: u64) {
        for (index, value) in [
            seed as u32,
            (seed >> 32) as u32,
            tick as u32,
            (tick >> 32) as u32,
        ]
        .into_iter()
        .enumerate()
        {
            self.u32(FX_BASE + index * 4, value);
        }
    }

    pub(super) fn displacement(&mut self, amplitude: [f64; 2], cell: f64, edge: SampleEdge) {
        self.color(
            FX_BASE + 16,
            [amplitude[0] as f32, amplitude[1] as f32, cell as f32, 0.0],
        );
        self.u32(FX_BASE + 36, u32::from(edge == SampleEdge::Clamp));
    }

    pub(super) fn raster(&mut self, raster: Option<&PreparedRaster>) {
        if let Some(raster) = raster {
            self.u32(
                PIXEL_BASE,
                if raster.strict.is_some() {
                    2
                } else {
                    u32::from(raster.filter == RasterFilter::Nearest)
                },
            );
            self.u32(PIXEL_BASE + 4, u32::from(raster.indexed.is_some()));
            if let Some(palette) = &raster.palette {
                self.u32(PIXEL_BASE + 8, palette.entries.len() as u32);
            }
            if let Some(map) = raster.strict {
                for (index, axis) in map.axes.iter().enumerate() {
                    let offset = PIXEL_BASE + 48 + index * 16;
                    self.u32(offset, axis.destination_axis);
                    self.i32(offset + 4, axis.step_px);
                    self.u32(offset + 8, axis.native_cell);
                    self.i32(offset + 12, axis.translation);
                }
            }
        }
    }

    pub(super) fn coverage_region(
        &mut self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        source: [u32; 2],
    ) {
        self.i32(PIXEL_BASE + 48, x as i32);
        self.i32(PIXEL_BASE + 52, y as i32);
        self.i32(PIXEL_BASE + 56, width as i32);
        self.i32(PIXEL_BASE + 60, height as i32);
        // Texture origin is independent of the destination for cropped glyphs.
        self.i32(PIXEL_BASE + 64, source[0] as i32);
        self.i32(PIXEL_BASE + 68, source[1] as i32);
    }

    pub(super) fn image_region(
        &mut self,
        raster: &PreparedRaster,
        affine: Affine,
        gradient: Option<&Gradient>,
    ) -> Result<(), RenderError> {
        let Some(region) = raster.region.as_ref() else {
            return Err(RenderError::Graph("missing prepared image region".into()));
        };
        // A collapsed affine already has a defined transparent result and must stay collapsed.
        let mode = u32::from_le_bytes([
            self.bytes[92],
            self.bytes[93],
            self.bytes[94],
            self.bytes[95],
        ]);
        if mode == 2 {
            return Ok(());
        }
        if mode != 1 || raster.strict.is_some() || raster.indexed.is_some() {
            return Err(RenderError::Graph(
                "unsupported image region raster state".into(),
            ));
        }
        self.u32(92, 5);
        if let PreparedImageRegion::Window {
            source,
            destination,
        } = region
        {
            let src = source.map(|value| value as f32);
            let dst = [0.0, 0.0, destination[2] as f32, destination[3] as f32];
            // Tiny positive values that Metal can flush to zero cannot form stable region ratios.
            for (value, converted) in source
                .iter()
                .zip(&src)
                .chain(destination[2..].iter().zip(&dst[2..]))
            {
                if !converted.is_finite()
                    || (*value != 0.0 && converted.abs() < f32::MIN_POSITIVE)
                    || *converted < 0.0
                {
                    return Err(RenderError::InvalidGeometry);
                }
            }
            for axis in 0..2 {
                let src_end = src[axis] + src[axis + 2];
                if src[axis + 2] < f32::MIN_POSITIVE
                    || dst[axis + 2] < f32::MIN_POSITIVE
                    || !src_end.is_finite()
                    || src_end <= src[axis]
                {
                    return Err(RenderError::InvalidGeometry);
                }
            }
            // Subtract a screen-space anchor before multiplying by the inverse. This retains
            // subpixel centers when a large crop origin cancels a large layer translation.
            let (anchor_x, anchor_y) = affine.point(destination[0], destination[1]);
            let anchor = [anchor_x as f32, anchor_y as f32];
            if !anchor_x.is_finite()
                || !anchor_y.is_finite()
                || anchor.iter().any(|value| !value.is_finite())
            {
                return Err(RenderError::InvalidGeometry);
            }
            // Some GPUs flush subnormal inputs to zero rather than preserving their f32 bits.
            if [anchor_x, anchor_y]
                .iter()
                .zip(&anchor)
                .any(|(original, value)| *original != 0.0 && value.abs() < f32::MIN_POSITIVE)
            {
                return Err(RenderError::InvalidGeometry);
            }
            let read = |offset: usize| {
                f32::from_le_bytes([
                    self.bytes[offset],
                    self.bytes[offset + 1],
                    self.bytes[offset + 2],
                    self.bytes[offset + 3],
                ])
            };
            let width = f64::from(u32::from_le_bytes([
                self.bytes[16],
                self.bytes[17],
                self.bytes[18],
                self.bytes[19],
            ]));
            let height = f64::from(u32::from_le_bytes([
                self.bytes[20],
                self.bytes[21],
                self.bytes[22],
                self.bytes[23],
            ]));
            // Pixel centers must remain distinguishable when WGSL converts their integer coordinates.
            if width > 8_388_608.0 || height > 8_388_608.0 {
                return Err(RenderError::InvalidGeometry);
            }
            if raster.filter == RasterFilter::Nearest
                && !nearest_region_has_exact_grid(
                    source,
                    destination,
                    affine,
                    [anchor_x, anchor_y],
                    [width, height],
                )
            {
                return Err(RenderError::Validation(
                    "GPU nearest image region requires a bounded axis-aligned exact dyadic pixel grid".into(),
                ));
            }
            let determinant = affine.determinant();
            let inverse = [
                affine.d / determinant,
                -affine.b / determinant,
                -affine.c / determinant,
                affine.a / determinant,
            ];
            let anchor_exact = [anchor_x, anchor_y];
            let anchor_error = [
                (anchor_exact[0] - f64::from(anchor[0])).abs(),
                (anchor_exact[1] - f64::from(anchor[1])).abs(),
            ];
            let delta = [
                f64::from(anchor[0])
                    .abs()
                    .max((width - f64::from(anchor[0])).abs()),
                f64::from(anchor[1])
                    .abs()
                    .max((height - f64::from(anchor[1])).abs()),
            ];
            let limit = f64::from(f32::MAX) / 4.0;
            for (axis, (first, second)) in [(32, 40), (36, 44)].into_iter().enumerate() {
                let a = f64::from(read(first)).abs();
                let b = f64::from(read(second)).abs();
                let coefficients = [inverse[axis], inverse[axis + 2]];
                let gpu_coefficients = [f64::from(read(first)), f64::from(read(second))];
                if coefficients
                    .iter()
                    .zip(gpu_coefficients)
                    .any(|(exact, value)| {
                        *exact != 0.0 && value.abs() < f64::from(f32::MIN_POSITIVE)
                    })
                {
                    return Err(RenderError::InvalidGeometry);
                }
                let local_bound =
                    a * (delta[0] + anchor_error[0]) + b * (delta[1] + anchor_error[1]);
                let inverse_extent = 1.0 / f64::from(dst[axis + 2]);
                let normalized_bound = local_bound * inverse_extent;
                let mapped_bound =
                    normalized_bound * f64::from(src[axis + 2]) + f64::from(src[axis]);
                // Reciprocal lowering and overflow behavior vary by GPU; reject unsafe intermediates.
                if !local_bound.is_finite()
                    || a + b > limit
                    || local_bound > limit
                    || inverse_extent > limit
                    || normalized_bound > limit
                    || mapped_bound > limit
                {
                    return Err(RenderError::InvalidGeometry);
                }
                // Bound coefficient, anchor, shader arithmetic and CPU-reference cancellation error.
                let coefficient_error = (coefficients[0] - gpu_coefficients[0]).abs() * delta[0]
                    + (coefficients[1] - gpu_coefficients[1]).abs() * delta[1];
                let anchor_roundoff = coefficients[0].abs() * anchor_error[0]
                    + coefficients[1].abs() * anchor_error[1];
                let shader_roundoff = 4.0 * f64::from(f32::EPSILON) * local_bound;
                let cpu_roundoff = 16.0
                    * f64::EPSILON
                    * (coefficients[0].abs() * (width + affine.x.abs())
                        + coefficients[1].abs() * (height + affine.y.abs())
                        + destination[axis].abs());
                let local_error = coefficient_error
                    + anchor_roundoff
                    + shader_roundoff
                    + cpu_roundoff
                    + 8.0 * f64::from(f32::MIN_POSITIVE);
                let extent_error = (destination[axis + 2] - f64::from(dst[axis + 2])).abs();
                let footprint = 0.5 * (coefficients[0].abs() + coefficients[1].abs());
                let footprint_error = 0.5
                    * ((coefficients[0] - gpu_coefficients[0]).abs()
                        + (coefficients[1] - gpu_coefficients[1]).abs())
                    + f64::from(f32::EPSILON) * footprint;
                if !footprint.is_finite()
                    || footprint < f64::from(f32::MIN_POSITIVE)
                    || local_error + extent_error + footprint_error > footprint / 256.0
                {
                    return Err(RenderError::InvalidGeometry);
                }
                // Even subpixel geometry can amplify rounding when a large source is scaled down.
                let normalized_visible = 1.0 + (footprint + local_error) / destination[axis + 2];
                let source_error = (source[axis] - f64::from(src[axis])).abs()
                    + (source[axis + 2] - f64::from(src[axis + 2])).abs() * normalized_visible
                    + f64::from(src[axis + 2])
                        * (local_error + extent_error * normalized_visible)
                        * inverse_extent
                    + 4.0
                        * f64::from(f32::EPSILON)
                        * (f64::from(src[axis]) + f64::from(src[axis + 2]) * normalized_visible);
                if !source_error.is_finite() || source_error > 1.0 / 128.0 {
                    return Err(RenderError::InvalidGeometry);
                }
            }
            self.color(IMAGE_REGION_BASE, src);
            self.color(IMAGE_REGION_BASE + 16, dst);
            self.color(IMAGE_REGION_BASE + 32, [anchor[0], anchor[1], 0.0, 0.0]);
            if let Some(gradient) = gradient {
                // Gradient coordinates share the image's local basis without subtracting large f32 values.
                self.gradient_scaled(gradient, 1.0, [destination[0], destination[1]])?;
            }
        }
        // Empty has zero extents and is still dispatched, overwriting any previous target pixels.
        Ok(())
    }

    pub(super) fn grid(&mut self, cell: [u16; 2], origin: [i32; 2], edge: SampleEdge) {
        for axis in 0..2 {
            self.i32(PIXEL_BASE + 16 + axis * 4, i32::from(cell[axis]));
            self.i32(
                PIXEL_BASE + 24 + axis * 4,
                origin[axis].rem_euclid(i32::from(cell[axis])),
            );
        }
        self.f32(PIXEL_BASE + 44, u32::from(edge == SampleEdge::Clamp) as f32);
    }

    pub(super) fn palette(&mut self, palette: &PreparedPalette, threshold: Option<f32>) {
        self.u32(PIXEL_BASE + 8, palette.entries.len() as u32);
        self.u32(PIXEL_BASE + 12, u32::from(threshold.is_some()));
        self.f32(PIXEL_BASE + 32, threshold.unwrap_or(0.0));
    }
}
