//! Experimental perspective-correct texture planes, not connected to rendering.
// Source clip coordinates and UVs remain owned and budgeted by the caller.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FootprintError3d {
    Dimensions,
    NonFinite,
    IllConditioned,
    InvalidReciprocalW,
    Arithmetic,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct TextureFootprint3d {
    // Each plane is [constant, screen-x coefficient, screen-y coefficient].
    planes: [[f64; 3]; 3],
}

#[derive(Debug, Clone, Copy)]
pub(super) struct TextureFootprintSample3d {
    pub uv: [f64; 2],
    pub dx: [f64; 2],
    pub dy: [f64; 2],
}

impl TextureFootprintSample3d {
    /// Isotropic explicit LOD from analytic UV derivatives in texel units.
    ///
    /// This experimental rule does not perform anisotropic filtering. Valid
    /// extreme footprints saturate to the coarsest supplied level.
    pub(super) fn lod(&self, size: [u32; 2], levels: usize) -> Result<f64, FootprintError3d> {
        if size[0] == 0 || size[1] == 0 || levels == 0 {
            return Err(FootprintError3d::Dimensions);
        }
        let possible_levels = (u32::BITS - size[0].max(size[1]).leading_zeros()) as usize;
        if levels > possible_levels {
            return Err(FootprintError3d::Dimensions);
        }
        if self.dx.iter().chain(self.dy.iter()).any(|v| !v.is_finite()) {
            return Err(FootprintError3d::NonFinite);
        }
        // hypot is stable for unequal components; multiplication overflow is
        // a valid extreme footprint and therefore selects the coarsest level.
        // A singleton axis has no varying texels and must not blur the other axis.
        let scale = size.map(|axis| if axis == 1 { 0.0 } else { f64::from(axis) });
        let x = (self.dx[0] * scale[0]).hypot(self.dx[1] * scale[1]);
        let y = (self.dy[0] * scale[0]).hypot(self.dy[1] * scale[1]);
        let maximum = (levels - 1) as f64;
        let rho = x.max(y);
        if rho.is_infinite() {
            return Ok(maximum);
        }
        Ok(rho.max(1.0).log2().clamp(0.0, maximum))
    }
}

impl TextureFootprint3d {
    // Stable plane values are needed for bounded prepared-state identity.
    pub(super) fn coefficients(&self) -> [[f64; 3]; 3] {
        self.planes
    }

    // GPU f32 coefficients must not overflow or become subnormal/zero on upload;
    // hardware may flush subnormals, so rejecting them keeps failure explicit.
    #[cfg(feature = "gpu")]
    pub(super) fn gpu_coefficients(&self) -> Result<[[f32; 3]; 3], FootprintError3d> {
        let mut packed = [[0.0; 3]; 3];
        for (source, target) in self.planes.iter().zip(packed.iter_mut()) {
            for (&value, output) in source.iter().zip(target.iter_mut()) {
                let converted = value as f32;
                if !converted.is_finite() || (value != 0.0 && converted.abs() < f32::MIN_POSITIVE) {
                    return Err(FootprintError3d::Arithmetic);
                }
                *output = converted;
            }
        }
        Ok(packed)
    }

    /// Solve U=u/w, V=v/w, Q=1/w in screen space from one source triangle.
    ///
    /// The homogeneous system does not divide by source w: a source vertex at
    /// or behind the eye may be accepted if the system is well-conditioned.
    /// Reuse one result for all clipped fan triangles of the same source pass.
    /// A conservative relative pivot threshold rejects poorly conditioned input;
    /// rejection is explicit and is not a request to silently cull geometry.
    pub(super) fn new(
        clip: [[f64; 4]; 3],
        uv: [[f64; 2]; 3],
        size: [u32; 2],
    ) -> Result<Self, FootprintError3d> {
        if size[0] == 0 || size[1] == 0 {
            return Err(FootprintError3d::Dimensions);
        }
        if clip
            .iter()
            .flatten()
            .chain(uv.iter().flatten())
            .any(|v| !v.is_finite())
        {
            return Err(FootprintError3d::NonFinite);
        }
        // Solve in normalized-device coordinates to avoid viewport-dependent conditioning.
        let mut m = [[0.0; 6]; 3];
        let mut scale: f64 = 0.0;
        for i in 0..3 {
            m[i] = [clip[i][3], clip[i][0], clip[i][1], uv[i][0], uv[i][1], 1.0];
            for value in &m[i][..3] {
                scale = scale.max(value.abs());
            }
        }
        if scale == 0.0 {
            return Err(FootprintError3d::IllConditioned);
        }
        for row in &mut m {
            for v in row {
                let original = *v;
                *v /= scale;
                // Reject lost nonzero terms instead of silently changing UVs.
                if !v.is_finite() || (original != 0.0 && *v == 0.0) {
                    return Err(FootprintError3d::Arithmetic);
                }
            }
        }
        // Partial pivoting rejects numerical degeneracy instead of emitting unstable planes.
        for col in 0..3 {
            let pivot = (col..3)
                .max_by(|&a, &b| m[a][col].abs().total_cmp(&m[b][col].abs()))
                .unwrap();
            if m[pivot][col].abs() <= 1e-12 {
                return Err(FootprintError3d::IllConditioned);
            }
            m.swap(col, pivot);
            let divisor = m[col][col];
            for v in &mut m[col][col..] {
                *v /= divisor;
            }
            let pivot_row = m[col];
            for (index, row) in m.iter_mut().enumerate() {
                if index == col {
                    continue;
                }
                let factor = row[col];
                for (value, pivot) in row[col..].iter_mut().zip(&pivot_row[col..]) {
                    *value -= factor * pivot;
                }
            }
            if m.iter().flatten().any(|v| !v.is_finite()) {
                return Err(FootprintError3d::Arithmetic);
            }
        }
        let mut planes = [[0.0; 3]; 3];
        for i in 0..3 {
            let (a, b, c) = (m[0][i + 3], m[1][i + 3], m[2][i + 3]);
            // NDC x=2*x/width-1; NDC y=1-2*y/height.
            planes[i] = [
                a - b + c,
                2.0 * b / f64::from(size[0]),
                -2.0 * c / f64::from(size[1]),
            ];
        }
        if planes.iter().flatten().any(|v| !v.is_finite()) {
            return Err(FootprintError3d::Arithmetic);
        }
        Ok(Self { planes })
    }

    // Coordinates are continuous screen pixels; no UV clamp is applied here.
    pub(super) fn sample(
        &self,
        point: [f64; 2],
    ) -> Result<TextureFootprintSample3d, FootprintError3d> {
        if point.iter().any(|v| !v.is_finite()) {
            return Err(FootprintError3d::NonFinite);
        }
        let eval = |p: [f64; 3]| p[0] + p[1] * point[0] + p[2] * point[1];
        let u = eval(self.planes[0]);
        let v = eval(self.planes[1]);
        let q = eval(self.planes[2]);
        if !u.is_finite() || !v.is_finite() || !q.is_finite() {
            return Err(FootprintError3d::Arithmetic);
        }
        if q <= 0.0 {
            return Err(FootprintError3d::InvalidReciprocalW);
        }
        let uv = [u / q, v / q];
        // Quotient rule in factored form avoids forming Q² for extreme values.
        let dx = std::array::from_fn(|i| (self.planes[i][1] - uv[i] * self.planes[2][1]) / q);
        let dy = std::array::from_fn(|i| (self.planes[i][2] - uv[i] * self.planes[2][2]) / q);
        if uv
            .iter()
            .chain(dx.iter())
            .chain(dy.iter())
            .any(|v| !v.is_finite())
        {
            return Err(FootprintError3d::Arithmetic);
        }
        Ok(TextureFootprintSample3d { uv, dx, dy })
    }
}

#[cfg(test)]
#[path = "texture_footprint_tests.rs"]
mod tests;
