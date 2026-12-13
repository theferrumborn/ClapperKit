//! Bounded linear HDR equirectangular input and environment probes.
//!
//! The admitted Radiance RGBE subset is modern per-channel scanline RLE with
//! `-Y height +X width`, 2:1 dimensions and linear RGB in [0,64]. Horizontal
//! longitude wraps and latitude clamps. Exposure/primaries metadata is rejected
//! rather than silently misinterpreted. Radiance remains in linear space.
use std::f64::consts::PI;

#[path = "environment_specular.rs"]
mod specular;
pub use specular::SpecularRadiance3d;
#[path = "environment_probe.rs"]
mod probe;
pub use probe::EnvironmentProbe3d;
#[path = "studio_hdr.rs"]
mod studio_hdr;
pub use studio_hdr::{StudioEnvironmentPreset, encode_rgbe_rle, studio_environment_hdr};

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_AXIS: usize = 2048;
const MAX_PIXELS: usize = 1024 * 1024;
const MAX_HEADER: usize = 8192;
const MAX_VALUE: f32 = 64.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvironmentError {
    Header,
    Dimensions,
    Unsupported,
    Truncated,
    Encoding,
    Radiance,
    Budget,
    Direction,
}

/// First-order approximation: `irradiance(n)/pi = max(0, mean + dot(n, moment))`.
/// Higher-frequency detail is not represented in this diffuse probe.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiffuseProbe3d {
    pub mean: [f32; 3],
    pub moment: [[f32; 3]; 3],
}
impl DiffuseProbe3d {
    pub fn evaluate(&self, normal: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|c| {
            (self.mean[c]
                + self.moment[0][c] * normal[0]
                + self.moment[1][c] * normal[1]
                + self.moment[2][c] * normal[2])
                .clamp(0.0, MAX_VALUE)
        })
    }
}

#[derive(Debug)]
pub struct LinearLatLong {
    width: usize,
    height: usize,
    pixels: Vec<[f32; 3]>,
    decode_peak_bytes: usize,
}

impl LinearLatLong {
    pub fn size(&self) -> [usize; 2] {
        [self.width, self.height]
    }
    pub fn pixels(&self) -> &[[f32; 3]] {
        &self.pixels
    }
    pub fn decode_peak_bytes(&self) -> usize {
        self.decode_peak_bytes
    }
    pub fn owned_bytes(&self) -> usize {
        self.pixels.capacity() * std::mem::size_of::<[f32; 3]>()
    }

    /// Build bounded roughness-filtered radiance from the captured panorama.
    pub fn specular_radiance(
        &self,
        max_owned_bytes: usize,
    ) -> Result<SpecularRadiance3d, EnvironmentError> {
        SpecularRadiance3d::build(self, max_owned_bytes)
    }

    // Both work admission and decoding use the same bounded header grammar.
    fn header(bytes: &[u8]) -> Result<(usize, usize, usize), EnvironmentError> {
        if bytes.len() > MAX_BYTES {
            return Err(EnvironmentError::Budget);
        }
        let mut cursor = 0usize;
        let mut lines = 0usize;
        let mut format = false;
        let first = line(bytes, &mut cursor)?;
        if first != b"#?RADIANCE" && first != b"#?RGBE" {
            return Err(EnvironmentError::Header);
        }
        loop {
            let header = line(bytes, &mut cursor)?;
            lines += 1;
            if lines > 64 {
                return Err(EnvironmentError::Header);
            }
            if header.is_empty() {
                break;
            }
            if header == b"FORMAT=32-bit_rle_rgbe" && !format {
                format = true;
            } else if header.starts_with(b"#") || header.starts_with(b"SOFTWARE=") { /* informational only */
            } else {
                return Err(EnvironmentError::Unsupported);
            }
        }
        if !format {
            return Err(EnvironmentError::Unsupported);
        }
        let dimensions =
            std::str::from_utf8(line(bytes, &mut cursor)?).map_err(|_| EnvironmentError::Header)?;
        let mut words = dimensions.split_ascii_whitespace();
        if words.next() != Some("-Y") {
            return Err(EnvironmentError::Unsupported);
        }
        let height = words
            .next()
            .ok_or(EnvironmentError::Header)?
            .parse::<usize>()
            .map_err(|_| EnvironmentError::Dimensions)?;
        if words.next() != Some("+X") {
            return Err(EnvironmentError::Unsupported);
        }
        let width = words
            .next()
            .ok_or(EnvironmentError::Header)?
            .parse::<usize>()
            .map_err(|_| EnvironmentError::Dimensions)?;
        if words.next().is_some()
            || !(8..=MAX_AXIS).contains(&width)
            || height == 0
            || height > MAX_AXIS
            || width != height.checked_mul(2).ok_or(EnvironmentError::Dimensions)?
        {
            return Err(EnvironmentError::Dimensions);
        }
        width
            .checked_mul(height)
            .filter(|&n| n <= MAX_PIXELS)
            .ok_or(EnvironmentError::Dimensions)?;
        Ok((width, height, cursor))
    }

    pub(crate) fn preparation_work(bytes: &[u8]) -> Result<u64, EnvironmentError> {
        let (width, height, _) = Self::header(bytes)?;
        // The diffuse projection and RGBE decode retain their previous conservative ceiling.
        SpecularRadiance3d::work_for_dimensions(width, height)
            .and_then(|n| n.checked_add(32_000_000))
            .ok_or(EnvironmentError::Budget)
    }

    /// Decode the explicitly supported RGBE subset into bounded linear RGB.
    pub fn from_rgbe(bytes: &[u8], max_owned_bytes: usize) -> Result<Self, EnvironmentError> {
        let (width, height, mut cursor) = Self::header(bytes)?;
        let count = width * height;
        // Bound both the decoded image and the temporary planar scanline before allocation.
        let base = std::mem::size_of::<Self>();
        let row_bytes = width.checked_mul(4).ok_or(EnvironmentError::Budget)?;
        let image_bytes = count
            .checked_mul(std::mem::size_of::<[f32; 3]>())
            .ok_or(EnvironmentError::Budget)?;
        if base
            .checked_add(row_bytes)
            .and_then(|v| v.checked_add(image_bytes))
            .is_none_or(|v| v > max_owned_bytes)
        {
            return Err(EnvironmentError::Budget);
        }
        let mut row = Vec::new();
        row.try_reserve_exact(row_bytes)
            .map_err(|_| EnvironmentError::Budget)?;
        row.resize(row_bytes, 0u8);
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(count)
            .map_err(|_| EnvironmentError::Budget)?;
        let actual = base
            .checked_add(row.capacity())
            .and_then(|v| {
                v.checked_add(
                    pixels
                        .capacity()
                        .checked_mul(std::mem::size_of::<[f32; 3]>())?,
                )
            })
            .ok_or(EnvironmentError::Budget)?;
        if actual > max_owned_bytes {
            return Err(EnvironmentError::Budget);
        }
        for _ in 0..height {
            let header = take(bytes, &mut cursor, 4)?;
            if header[0] != 2
                || header[1] != 2
                || usize::from(u16::from_be_bytes([header[2], header[3]])) != width
            {
                return Err(EnvironmentError::Unsupported);
            }
            for channel in 0..4 {
                let mut x = 0;
                while x < width {
                    let code = take(bytes, &mut cursor, 1)?[0];
                    if code == 0 {
                        return Err(EnvironmentError::Encoding);
                    }
                    let repeat = code > 128;
                    let count = usize::from(if repeat { code - 128 } else { code });
                    if x.checked_add(count).is_none_or(|end| end > width) {
                        return Err(EnvironmentError::Encoding);
                    }
                    if repeat {
                        let value = take(bytes, &mut cursor, 1)?[0];
                        row[channel * width + x..channel * width + x + count].fill(value);
                    } else {
                        row[channel * width + x..channel * width + x + count]
                            .copy_from_slice(take(bytes, &mut cursor, count)?);
                    }
                    x += count;
                }
            }
            for x in 0..width {
                let exponent = row[3 * width + x];
                let scale = if exponent == 0 {
                    0.0
                } else {
                    2.0_f64.powi(i32::from(exponent) - 136)
                };
                let rgb = [row[x], row[width + x], row[2 * width + x]]
                    .map(|v| (f64::from(v) * scale) as f32);
                if rgb.iter().any(|v| !v.is_finite() || *v > MAX_VALUE) {
                    return Err(EnvironmentError::Radiance);
                }
                pixels.push(rgb);
            }
        }
        // Reject extra payload rather than accepting ambiguous files/polyglots.
        if cursor != bytes.len() {
            return Err(EnvironmentError::Encoding);
        }
        Ok(Self {
            width,
            height,
            pixels,
            decode_peak_bytes: actual,
        })
    }

    /// Deterministic first-order spherical-harmonic diffuse irradiance approximation.
    /// Radiance cells are integrated with their exact solid angle; pixel directions
    /// use cell centers. The result is normalized by pi (Lambert factor included).
    pub fn diffuse_probe(&self) -> DiffuseProbe3d {
        let mut mean = [0.0_f64; 3];
        let mut moment = [[0.0_f64; 3]; 3];
        let step_phi = 2.0 * PI / self.width as f64;
        for y in 0..self.height {
            let theta0 = PI * y as f64 / self.height as f64;
            let theta1 = PI * (y + 1) as f64 / self.height as f64;
            let theta = (theta0 + theta1) * 0.5;
            let weight = step_phi * (theta0.cos() - theta1.cos()) / (4.0 * PI);
            for x in 0..self.width {
                let phi = ((x as f64 + 0.5) / self.width as f64 - 0.5) * 2.0 * PI;
                let direction = [
                    theta.sin() * phi.cos(),
                    theta.cos(),
                    theta.sin() * phi.sin(),
                ];
                let rgb = self.pixels[y * self.width + x];
                for c in 0..3 {
                    let energy = f64::from(rgb[c]) * weight;
                    mean[c] += energy;
                    for axis in 0..3 {
                        moment[axis][c] += 2.0 * energy * direction[axis];
                    }
                }
            }
        }
        DiffuseProbe3d {
            mean: mean.map(|v| v as f32),
            moment: moment.map(|axis| axis.map(|v| v as f32)),
        }
    }

    /// Bilinear sample in world orientation: +X is longitude centre, +Y north.
    /// This returns raw radiance, not diffuse irradiance or specular IBL.
    pub fn sample_direction(&self, direction: [f64; 3]) -> Result<[f32; 3], EnvironmentError> {
        if !direction.iter().all(|v| v.is_finite()) {
            return Err(EnvironmentError::Direction);
        }
        let max = direction.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
        if max == 0.0 {
            return Err(EnvironmentError::Direction);
        }
        let scaled = direction.map(|v| v / max);
        let length = (scaled[0] * scaled[0] + scaled[1] * scaled[1] + scaled[2] * scaled[2]).sqrt();
        let n = scaled.map(|v| v / length);
        let u = (n[2].atan2(n[0]) / (2.0 * PI) + 0.5).rem_euclid(1.0);
        let v = n[1].clamp(-1.0, 1.0).acos() / PI;
        let x = u * self.width as f64 - 0.5;
        let y = (v * self.height as f64 - 0.5).clamp(0.0, (self.height - 1) as f64);
        let xf = x.floor();
        let x0 = (xf as isize).rem_euclid(self.width as isize) as usize;
        let x1 = (x0 + 1) % self.width;
        let y0 = y.floor() as usize;
        let y1 = (y0 + 1).min(self.height - 1);
        let tx = (x - xf) as f32;
        let ty = (y - y0 as f64) as f32;
        Ok(std::array::from_fn(|c| {
            let top = self.pixels[y0 * self.width + x0][c] * (1.0 - tx)
                + self.pixels[y0 * self.width + x1][c] * tx;
            let bottom = self.pixels[y1 * self.width + x0][c] * (1.0 - tx)
                + self.pixels[y1 * self.width + x1][c] * tx;
            top * (1.0 - ty) + bottom * ty
        }))
    }
}

fn take<'a>(
    bytes: &'a [u8],
    cursor: &mut usize,
    count: usize,
) -> Result<&'a [u8], EnvironmentError> {
    let end = cursor
        .checked_add(count)
        .ok_or(EnvironmentError::Truncated)?;
    let part = bytes.get(*cursor..end).ok_or(EnvironmentError::Truncated)?;
    *cursor = end;
    Ok(part)
}
fn line<'a>(bytes: &'a [u8], cursor: &mut usize) -> Result<&'a [u8], EnvironmentError> {
    // Every line, including the size and its newline, shares one total header budget.
    let remaining = bytes
        .get(*cursor..bytes.len().min(MAX_HEADER))
        .ok_or(EnvironmentError::Header)?;
    let length = remaining
        .iter()
        .position(|b| *b == b'\n')
        .ok_or(EnvironmentError::Header)?;
    let content = take(bytes, cursor, length + 1)?;
    let content = &content[..length];
    Ok(content.strip_suffix(b"\r").unwrap_or(content))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn image() -> Vec<u8> {
        let mut out = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 4 +X 8\n".to_vec();
        for y in 0..4u8 {
            out.extend_from_slice(&[2, 2, 0, 8]);
            // Each texel is exactly [x/8,y/4,1.5] linear, including the HDR range.
            out.extend_from_slice(&[8, 0, 16, 32, 48, 64, 80, 96, 112]);
            out.extend_from_slice(&[136, y * 32]);
            out.extend_from_slice(&[136, 192]);
            out.extend_from_slice(&[136, 129]);
        }
        out
    }
    #[test]
    fn latlong_interpolation_and_horizontal_seam_match_closed_form() {
        let env = LinearLatLong::from_rgbe(&image(), 8192).unwrap();
        assert_eq!(env.size(), [8, 4]);
        let p = env.sample_direction([1.0, 0.0, 0.0]).unwrap();
        assert_eq!(p, [0.4375, 0.375, 1.5]);
        let seam = env.sample_direction([-1.0, 0.0, 0.0]).unwrap();
        assert_eq!(seam, [0.4375, 0.375, 1.5]);
        assert!(env.sample_direction([0.0; 3]).is_err());
    }
    #[test]
    fn uniform_radiance_has_direction_independent_diffuse_probe() {
        let mut bytes = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 4 +X 8\n".to_vec();
        for _ in 0..4 {
            bytes.extend_from_slice(&[2, 2, 0, 8]);
            for channel in [128, 128, 128, 129] {
                bytes.extend_from_slice(&[136, channel]);
            }
        }
        let probe = LinearLatLong::from_rgbe(&bytes, 8192)
            .unwrap()
            .diffuse_probe();
        for normal in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]] {
            assert!(
                probe
                    .evaluate(normal)
                    .iter()
                    .all(|v| (*v - 1.0).abs() < 1e-6)
            );
        }
    }

    #[test]
    fn dimensions_newline_must_fit_inside_the_total_header_budget() {
        let source = image();
        let (_, _, header_len) = LinearLatLong::header(&source).unwrap();
        let insert_at = b"#?RADIANCE\n".len();
        let mut padded = source[..insert_at].to_vec();
        padded.push(b'#');
        padded.resize(insert_at + MAX_HEADER - header_len - 1, b' ');
        padded.push(b'\n');
        padded.extend_from_slice(&source[insert_at..]);
        assert_eq!(LinearLatLong::header(&padded).unwrap(), (8, 4, MAX_HEADER));
        padded.insert(insert_at + 1, b' ');
        assert_eq!(
            LinearLatLong::preparation_work(&padded),
            Err(EnvironmentError::Header)
        );
        assert_eq!(
            LinearLatLong::from_rgbe(&padded, 8192).unwrap_err(),
            EnvironmentError::Header
        );
    }

    #[test]
    fn malformed_data_and_insufficient_budget_are_rejected() {
        let bytes = image();
        for length in 0..bytes.len() {
            assert!(LinearLatLong::from_rgbe(&bytes[..length], 8192).is_err());
        }
        assert_eq!(
            LinearLatLong::from_rgbe(&bytes, 1).unwrap_err(),
            EnvironmentError::Budget
        );
        let mut invalid = bytes.clone();
        invalid.extend_from_slice(b"extra");
        assert_eq!(
            LinearLatLong::from_rgbe(&invalid, 8192).unwrap_err(),
            EnvironmentError::Encoding
        );
        let extra = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\nEXPOSURE=2\n\n-Y 4 +X 8\n";
        assert_eq!(
            LinearLatLong::from_rgbe(extra, 8192).unwrap_err(),
            EnvironmentError::Unsupported
        );
    }

    #[test]
    fn studio_environment_presets_roundtrip_into_diffuse_and_specular_probes() {
        for name in ["studio", "warm_studio", "cool_studio", "sunset"] {
            let preset = StudioEnvironmentPreset::parse(name).expect("known preset");
            assert_eq!(preset.as_str(), name);
            let bytes = studio_environment_hdr(preset, 128).expect("encode studio HDR");
            let again = studio_environment_hdr(preset, 128).expect("deterministic encode");
            assert_eq!(bytes, again);
            let latlong = LinearLatLong::from_rgbe(&bytes, 16 * 1024 * 1024).expect("decode HDR");
            assert_eq!(latlong.size(), [128, 64]);
            let diffuse = latlong.diffuse_probe();
            let top = diffuse.evaluate([0.0, 1.0, 0.0]);
            let bottom = diffuse.evaluate([0.0, -1.0, 0.0]);
            // Overhead softboxes and sky always illuminate +Y brighter than the floor bounce.
            assert!(
                top[0] + top[1] + top[2] > bottom[0] + bottom[1] + bottom[2],
                "{name}: expected brighter top ({top:?}) than bottom ({bottom:?})"
            );
            let spec = latlong
                .specular_radiance(16 * 1024 * 1024)
                .expect("prefilter specular radiance");
            assert_eq!(spec.texels().len(), SpecularRadiance3d::TEXEL_COUNT);
            assert!(
                spec.texels()
                    .iter()
                    .all(|t| t.iter().all(|c| c.is_finite() && *c >= 0.0))
            );
        }
        assert!(StudioEnvironmentPreset::parse("unknown").is_none());
    }
}
