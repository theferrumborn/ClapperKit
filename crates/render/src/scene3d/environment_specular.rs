//! Fixed-size filtered panorama used for image-based specular lighting.
use super::{EnvironmentError, LinearLatLong};
use std::f64::consts::PI;

#[derive(Clone, Copy, Default)]
struct Complex {
    re: f64,
    im: f64,
}

impl Complex {
    fn multiply(self, other: Self) -> Self {
        Self {
            re: self.re * other.re - self.im * other.im,
            im: self.re * other.im + self.im * other.re,
        }
    }
}

// Fixed radix-two transform with a shared twiddle table and deterministic
// operation order. Inverse output includes the 1/64 normalization.
fn transform(values: &mut [Complex; 64], twiddles: &[Complex; 32], inverse: bool) {
    for index in 0..64_usize {
        let reversed = index.reverse_bits() >> (usize::BITS - 6);
        if reversed > index {
            values.swap(index, reversed);
        }
    }
    let mut width = 2;
    while width <= 64 {
        for base in (0..64).step_by(width) {
            for offset in 0..width / 2 {
                let mut weight = twiddles[offset * (64 / width)];
                if inverse {
                    weight.im = -weight.im;
                }
                let a = values[base + offset];
                let b = values[base + offset + width / 2].multiply(weight);
                values[base + offset] = Complex {
                    re: a.re + b.re,
                    im: a.im + b.im,
                };
                values[base + offset + width / 2] = Complex {
                    re: a.re - b.re,
                    im: a.im - b.im,
                };
            }
        }
        width *= 2;
    }
    if inverse {
        for value in values {
            value.re /= 64.0;
            value.im /= 64.0;
        }
    }
}

/// Level-major linear RGBA radiance. Longitude wraps and latitude clamps.
#[derive(Debug, Clone)]
pub struct SpecularRadiance3d {
    texels: Vec<[f32; 4]>,
}

impl SpecularRadiance3d {
    pub const WIDTH: usize = 64;
    pub const HEIGHT: usize = 32;
    pub const LEVELS: usize = 6;
    pub const TEXEL_COUNT: usize = Self::WIDTH * Self::HEIGHT * Self::LEVELS;
    pub const BYTES: usize = Self::TEXEL_COUNT * std::mem::size_of::<[f32; 4]>();
    pub const OWNED_BYTES: usize = Self::BYTES + std::mem::size_of::<Self>();
    // Spectral source rows, one output accumulator, one kernel and tables.
    pub const BUILD_STACK_BYTES: usize =
        (Self::HEIGHT * 3 * Self::WIDTH + 3 * Self::WIDTH + Self::WIDTH + Self::WIDTH / 2)
            * std::mem::size_of::<Complex>()
            + Self::HEIGHT * std::mem::size_of::<[f64; 3]>()
            + Self::WIDTH * std::mem::size_of::<f64>();
    pub const BUILD_PEAK_BYTES: usize = Self::OWNED_BYTES + Self::BUILD_STACK_BYTES;
    const FILTER_WORK: u64 =
        // The exact 64-point transform performs 192 complex butterflies.
        (Self::HEIGHT as u64 * 3
            + (Self::LEVELS - 1) as u64 * Self::HEIGHT as u64 * Self::HEIGHT as u64
            + (Self::LEVELS - 1) as u64 * Self::HEIGHT as u64 * 3) * 192 * 24
        // One kernel per latitude pair and complex RGB spectrum products.
        + (Self::LEVELS - 1) as u64 * Self::HEIGHT as u64 * Self::HEIGHT as u64 * Self::WIDTH as u64 * (32 + 3 * 12);
    pub const BUILD_WORK: u64 =
        (2048 + Self::WIDTH) as u64 * (2048 + Self::HEIGHT) as u64 * 16 + Self::FILTER_WORK;

    /// Conservative preparation work for the admitted source dimensions.
    pub fn work_for_dimensions(width: usize, height: usize) -> Option<u64> {
        let source_work = if width < Self::WIDTH {
            (Self::WIDTH * Self::HEIGHT * 128) as u64
        } else {
            (width as u64)
                .checked_add(Self::WIDTH as u64)?
                .checked_mul((height as u64).checked_add(Self::HEIGHT as u64)?)?
                .checked_mul(16)?
        };
        source_work.checked_add(Self::FILTER_WORK)
    }

    pub fn texels(&self) -> &[[f32; 4]] {
        &self.texels
    }

    pub(super) fn build(
        image: &LinearLatLong,
        max_owned_bytes: usize,
    ) -> Result<Self, EnvironmentError> {
        if Self::BUILD_PEAK_BYTES > max_owned_bytes {
            return Err(EnvironmentError::Budget);
        }
        let mut texels = Vec::new();
        texels
            .try_reserve_exact(Self::TEXEL_COUNT)
            .map_err(|_| EnvironmentError::Budget)?;
        let actual_bytes = texels
            .capacity()
            .checked_mul(std::mem::size_of::<[f32; 4]>())
            .and_then(|n| n.checked_add(std::mem::size_of::<Self>()))
            .and_then(|n| n.checked_add(Self::BUILD_STACK_BYTES))
            .ok_or(EnvironmentError::Budget)?;
        if actual_bytes > max_owned_bytes {
            return Err(EnvironmentError::Budget);
        }

        if image.width < Self::WIDTH {
            // Magnification follows the admitted source sampler, including its
            // wrapped seam and clamped poles.
            for y in 0..Self::HEIGHT {
                let theta = PI * (y as f64 + 0.5) / Self::HEIGHT as f64;
                let (sin_theta, cos_theta) = theta.sin_cos();
                for x in 0..Self::WIDTH {
                    let phi = 2.0 * PI * ((x as f64 + 0.5) / Self::WIDTH as f64 - 0.5);
                    let (sin_phi, cos_phi) = phi.sin_cos();
                    let rgb = image.sample_direction([
                        sin_theta * cos_phi,
                        cos_theta,
                        sin_theta * sin_phi,
                    ])?;
                    texels.push([rgb[0], rgb[1], rgb[2], 1.0]);
                }
            }
        } else {
            // Exact source-cell overlap keeps the solid-angle energy of emitters
            // even if no output pixel center lands inside a bright source pixel.
            for y in 0..Self::HEIGHT {
                let top = y * image.height;
                let bottom = (y + 1) * image.height;
                let source_y0 = top / Self::HEIGHT;
                let source_y1 = bottom.div_ceil(Self::HEIGHT);
                for x in 0..Self::WIDTH {
                    let left = x * image.width;
                    let right = (x + 1) * image.width;
                    let source_x0 = left / Self::WIDTH;
                    let source_x1 = right.div_ceil(Self::WIDTH);
                    let mut sum = [0.0_f64; 3];
                    let mut total = 0.0_f64;
                    for sy in source_y0..source_y1 {
                        let y0 = top.max(sy * Self::HEIGHT);
                        let y1 = bottom.min((sy + 1) * Self::HEIGHT);
                        let theta0 = PI * y0 as f64 / (image.height * Self::HEIGHT) as f64;
                        let theta1 = PI * y1 as f64 / (image.height * Self::HEIGHT) as f64;
                        let row_weight = theta0.cos() - theta1.cos();
                        for sx in source_x0..source_x1 {
                            let x0 = left.max(sx * Self::WIDTH);
                            let x1 = right.min((sx + 1) * Self::WIDTH);
                            let weight = row_weight * (x1 - x0) as f64;
                            let value = image.pixels[sy * image.width + sx];
                            for channel in 0..3 {
                                sum[channel] += f64::from(value[channel]) * weight;
                            }
                            total += weight;
                        }
                    }
                    let rgb = sum.map(|value| (value / total) as f32);
                    texels.push([rgb[0], rgb[1], rgb[2], 1.0]);
                }
            }
        }

        // The longitudinal GGX kernel is circulant: transform each captured
        // source row once, then correlate it with each latitude-pair kernel.
        let mut latitude = [[0.0_f64; 3]; Self::HEIGHT];
        for (y, row) in latitude.iter_mut().enumerate() {
            let theta = PI * (y as f64 + 0.5) / Self::HEIGHT as f64;
            let (sin_theta, cos_theta) = theta.sin_cos();
            let area = (PI * y as f64 / Self::HEIGHT as f64).cos()
                - (PI * (y + 1) as f64 / Self::HEIGHT as f64).cos();
            *row = [sin_theta, cos_theta, area];
        }
        let mut longitude_cos = [0.0_f64; Self::WIDTH];
        for (dx, value) in longitude_cos.iter_mut().enumerate() {
            *value = (2.0 * PI * dx as f64 / Self::WIDTH as f64).cos();
        }
        let mut twiddles = [Complex::default(); Self::WIDTH / 2];
        for (i, value) in twiddles.iter_mut().enumerate() {
            let (sin, cos) = (-2.0 * PI * i as f64 / Self::WIDTH as f64).sin_cos();
            *value = Complex { re: cos, im: sin };
        }
        let mut source_spectra = [[[Complex::default(); Self::WIDTH]; 3]; Self::HEIGHT];
        for (y, row) in source_spectra.iter_mut().enumerate() {
            for (channel, spectrum) in row.iter_mut().enumerate() {
                for (x, value) in spectrum.iter_mut().enumerate() {
                    value.re = f64::from(texels[y * Self::WIDTH + x][channel]);
                }
                transform(spectrum, &twiddles, false);
            }
        }
        for level in 1..Self::LEVELS {
            let roughness = level as f64 / (Self::LEVELS - 1) as f64;
            let alpha2 = roughness.powi(4);
            for target_y in 0..Self::HEIGHT {
                let mut accumulated = [[Complex::default(); Self::WIDTH]; 3];
                let mut total = 0.0_f64;
                for (source_y, source) in source_spectra.iter().enumerate() {
                    let mut kernel = [Complex::default(); Self::WIDTH];
                    for (dx, weight) in kernel.iter_mut().enumerate() {
                        let nl = latitude[target_y][0] * latitude[source_y][0] * longitude_cos[dx]
                            + latitude[target_y][1] * latitude[source_y][1];
                        if nl <= 0.0 {
                            continue;
                        }
                        // For N=V, the GGX half-vector Jacobian reduces the
                        // normalized reflected-radiance kernel to D(h) * N.L.
                        let nh2 = (1.0 + nl) * 0.5;
                        let denom = nh2 * (alpha2 - 1.0) + 1.0;
                        weight.re = latitude[source_y][2] * nl * alpha2 / (denom * denom);
                        total += weight.re;
                    }
                    transform(&mut kernel, &twiddles, false);
                    for channel in 0..3 {
                        for frequency in 0..Self::WIDTH {
                            // Correlation uses the conjugate of the kernel FFT.
                            let weight = Complex {
                                re: kernel[frequency].re,
                                im: -kernel[frequency].im,
                            };
                            let product = source[channel][frequency].multiply(weight);
                            accumulated[channel][frequency].re += product.re;
                            accumulated[channel][frequency].im += product.im;
                        }
                    }
                }
                for channel in &mut accumulated {
                    transform(channel, &twiddles, true);
                }
                let [red, green, blue] = &accumulated;
                for ((r, g), b) in red.iter().zip(green).zip(blue) {
                    texels.push([
                        (r.re / total).max(0.0) as f32,
                        (g.re / total).max(0.0) as f32,
                        (b.re / total).max(0.0) as f32,
                        1.0,
                    ]);
                }
            }
        }

        // This is the sole constructor. Validate immutable GGX texels once, before
        // sharing them across cameras and GPU passes, including after FFT filtering.
        if texels.len() != Self::TEXEL_COUNT
            || !texels
                .iter()
                .flatten()
                .all(|value| (0.0..=64.0).contains(value))
        {
            return Err(EnvironmentError::Radiance);
        }

        Ok(Self { texels })
    }

    /// Bilinear longitude/latitude sampling, followed by linear roughness blending.
    /// Invalid directions and roughness return zero instead of indexing invalid data.
    pub fn sample(&self, world_direction: [f32; 3], perceptual_roughness: f32) -> [f32; 3] {
        if !world_direction.iter().all(|v| v.is_finite()) || !perceptual_roughness.is_finite() {
            return [0.0; 3];
        }
        let max = world_direction.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
        if max == 0.0 {
            return [0.0; 3];
        }
        let d = world_direction.map(|v| v / max);
        let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let n = d.map(|v| v / length);
        let x = (n[2].atan2(n[0]) / std::f32::consts::TAU + 0.5).rem_euclid(1.0)
            * Self::WIDTH as f32
            - 0.5;
        let y = (n[1].clamp(-1.0, 1.0).acos() / std::f32::consts::PI * Self::HEIGHT as f32 - 0.5)
            .clamp(0.0, (Self::HEIGHT - 1) as f32);
        let xf = x.floor();
        let x0 = (xf as isize).rem_euclid(Self::WIDTH as isize) as usize;
        let x1 = (x0 + 1) % Self::WIDTH;
        let y0 = y.floor() as usize;
        let y1 = (y0 + 1).min(Self::HEIGHT - 1);
        let tx = x - xf;
        let ty = y - y0 as f32;
        let level = perceptual_roughness.clamp(0.0, 1.0) * (Self::LEVELS - 1) as f32;
        let l0 = level.floor() as usize;
        let l1 = (l0 + 1).min(Self::LEVELS - 1);
        let t = level - l0 as f32;
        let at =
            |l: usize, x: usize, y: usize| self.texels[(l * Self::HEIGHT + y) * Self::WIDTH + x];
        std::array::from_fn(|c| {
            let interpolate = |l| {
                let top = at(l, x0, y0)[c] * (1.0 - tx) + at(l, x1, y0)[c] * tx;
                let bottom = at(l, x0, y1)[c] * (1.0 - tx) + at(l, x1, y1)[c] * tx;
                top * (1.0 - ty) + bottom * ty
            };
            interpolate(l0) * (1.0 - t) + interpolate(l1) * t
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(pixels: Vec<[f32; 3]>, width: usize, height: usize) -> LinearLatLong {
        LinearLatLong {
            width,
            height,
            pixels,
            decode_peak_bytes: 0,
        }
    }

    #[test]
    fn uniform_hdr_retains_color_at_every_roughness_and_direction() {
        let source = image(vec![[0.25, 1.0, 5.0]; 32], 8, 4);
        let probe = source
            .specular_radiance(SpecularRadiance3d::BUILD_PEAK_BYTES)
            .unwrap();
        assert_eq!(probe.texels().len(), SpecularRadiance3d::TEXEL_COUNT);
        for direction in [
            [1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, -1.0, 0.0],
        ] {
            for roughness in [0.0, 0.19, 0.5, 0.97, 1.0] {
                let actual = probe.sample(direction, roughness);
                for (a, b) in actual.into_iter().zip([0.25, 1.0, 5.0]) {
                    assert!((a - b).abs() < 1e-5, "{actual:?}");
                }
            }
        }
    }

    #[test]
    fn directional_map_preserves_orientation_and_smooths() {
        let pixels = (0..32)
            .map(|i| {
                let x = i % 8;
                if x == 3 || x == 4 {
                    [4.0, 0.0, 0.0]
                } else {
                    [0.0, 0.0, 0.0]
                }
            })
            .collect();
        let probe = image(pixels, 8, 4)
            .specular_radiance(SpecularRadiance3d::BUILD_PEAK_BYTES)
            .unwrap();
        let center = probe.sample([1.0, 0.0, 0.0], 0.0)[0];
        let opposite = probe.sample([-1.0, 0.0, 0.0], 0.0)[0];
        let rough = probe.sample([1.0, 0.0, 0.0], 1.0)[0];
        assert!(center > 3.5 && opposite < 0.01 && rough > 0.0 && rough < center);
        let seam_a = probe.sample([-1.0, 0.0, 0.00001], 0.4)[0];
        let seam_b = probe.sample([-1.0, 0.0, -0.00001], 0.4)[0];
        assert!((seam_a - seam_b).abs() < 0.001);
        // Pole samples and invalid public input must never form an invalid texel index.
        for direction in [[0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [1e-8, 1.0, 1e-8]] {
            assert!(
                probe
                    .sample(direction, 0.4)
                    .iter()
                    .all(|value| value.is_finite())
            );
        }
        assert_eq!(probe.sample([0.0; 3], 0.0), [0.0; 3]);
        assert_eq!(probe.sample([f32::NAN, 0.0, 1.0], 0.5), [0.0; 3]);
        assert_eq!(probe.sample([1.0, 0.0, 0.0], f32::NAN), [0.0; 3]);
    }

    #[test]
    fn magnification_reconstructs_bilinear_source_including_seam() {
        let pixels = (0..32)
            .map(|i| {
                let x = (i % 8) as f32;
                let y = (i / 8) as f32;
                [x, y, x * 0.5 + y]
            })
            .collect();
        let probe = image(pixels, 8, 4)
            .specular_radiance(SpecularRadiance3d::BUILD_PEAK_BYTES)
            .unwrap();
        for (x, y) in [(0, 15), (3, 15), (15, 15), (33, 7), (63, 31)] {
            let source_x = (x as f64 + 0.5) / 8.0 - 0.5;
            let floor = source_x.floor();
            let x0 = (floor as isize).rem_euclid(8) as f64;
            let x1 = (x0 as usize + 1) % 8;
            let fraction = source_x - floor;
            let expected_x = x0 * (1.0 - fraction) + x1 as f64 * fraction;
            let expected_y = ((y as f64 + 0.5) / 8.0 - 0.5).clamp(0.0, 3.0);
            let actual = probe.texels()[y * SpecularRadiance3d::WIDTH + x];
            for (value, expected) in
                actual[..3]
                    .iter()
                    .zip([expected_x, expected_y, expected_x * 0.5 + expected_y])
            {
                assert!(
                    (f64::from(*value) - expected).abs() < 1e-5,
                    "{x} {y} {actual:?}"
                );
            }
        }
    }

    #[test]
    fn reusable_kernel_matches_direct_spherical_ggx_quadrature() {
        let pixels = (0..128)
            .map(|i| [(i % 13) as f32 / 4.0, (i % 7) as f32 / 3.0, (i % 3) as f32])
            .collect();
        let probe = image(pixels, 16, 8)
            .specular_radiance(SpecularRadiance3d::BUILD_PEAK_BYTES)
            .unwrap();
        let direction = |x: usize, y: usize| {
            let theta = PI * (y as f64 + 0.5) / SpecularRadiance3d::HEIGHT as f64;
            let phi = 2.0 * PI * ((x as f64 + 0.5) / SpecularRadiance3d::WIDTH as f64 - 0.5);
            [
                theta.sin() * phi.cos(),
                theta.cos(),
                theta.sin() * phi.sin(),
            ]
        };
        for (level, x, y) in [(1, 0, 0), (3, 15, 12), (5, 63, 31)] {
            let normal = direction(x, y);
            let alpha2 = (level as f64 / (SpecularRadiance3d::LEVELS - 1) as f64).powi(4);
            let mut sum = [0.0; 3];
            let mut total = 0.0;
            for sy in 0..SpecularRadiance3d::HEIGHT {
                let area = (PI * sy as f64 / SpecularRadiance3d::HEIGHT as f64).cos()
                    - (PI * (sy + 1) as f64 / SpecularRadiance3d::HEIGHT as f64).cos();
                for sx in 0..SpecularRadiance3d::WIDTH {
                    let incident = direction(sx, sy);
                    let nl = normal.iter().zip(incident).map(|(a, b)| a * b).sum::<f64>();
                    if nl <= 0.0 {
                        continue;
                    }
                    let nh2 = (1.0 + nl) * 0.5;
                    let denom = nh2 * (alpha2 - 1.0) + 1.0;
                    let weight = area * nl * alpha2 / (denom * denom);
                    let pixel = probe.texels()[sy * SpecularRadiance3d::WIDTH + sx];
                    for channel in 0..3 {
                        sum[channel] += f64::from(pixel[channel]) * weight;
                    }
                    total += weight;
                }
            }
            let actual = probe.texels()
                [(level * SpecularRadiance3d::HEIGHT + y) * SpecularRadiance3d::WIDTH + x];
            for channel in 0..3 {
                assert!((f64::from(actual[channel]) - sum[channel] / total).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn downsampling_preserves_a_single_bright_source_pixel() {
        let (width, height) = (1024, 512);
        let (bright_x, bright_y) = (1, 20);
        let mut pixels = vec![[0.0; 3]; width * height];
        pixels[bright_y * width + bright_x] = [48.0, 12.0, 3.0];
        let probe = image(pixels, width, height)
            .specular_radiance(SpecularRadiance3d::BUILD_PEAK_BYTES)
            .unwrap();
        let expected_energy = 48.0
            * ((PI * bright_y as f64 / height as f64).cos()
                - (PI * (bright_y + 1) as f64 / height as f64).cos())
            / width as f64;
        let mut measured_energy = 0.0_f64;
        for y in 0..SpecularRadiance3d::HEIGHT {
            let area = (PI * y as f64 / SpecularRadiance3d::HEIGHT as f64).cos()
                - (PI * (y + 1) as f64 / SpecularRadiance3d::HEIGHT as f64).cos();
            for x in 0..SpecularRadiance3d::WIDTH {
                measured_energy += f64::from(probe.texels()[y * SpecularRadiance3d::WIDTH + x][0])
                    * area
                    / SpecularRadiance3d::WIDTH as f64;
            }
        }
        assert!((measured_energy - expected_energy).abs() < expected_energy * 1.0e-6);
        // All prefiltered levels retain the emitter, including when it lies
        // between the old point-sampled panorama directions.
        let level_size = SpecularRadiance3d::WIDTH * SpecularRadiance3d::HEIGHT;
        for level in 0..SpecularRadiance3d::LEVELS {
            assert!(
                probe.texels()[level * level_size..(level + 1) * level_size]
                    .iter()
                    .any(|pixel| pixel[0] > 0.0)
            );
        }
    }

    #[test]
    fn allocation_budget_is_checked_before_build() {
        let source = image(vec![[1.0; 3]; 32], 8, 4);
        assert!(matches!(
            source.specular_radiance(SpecularRadiance3d::BUILD_PEAK_BYTES - 1),
            Err(EnvironmentError::Budget)
        ));
        assert!(
            source
                .specular_radiance(SpecularRadiance3d::BUILD_PEAK_BYTES)
                .is_ok()
        );
    }
}
