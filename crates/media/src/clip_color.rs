//! Bounded BT.709 full/limited-range YUV420 to opaque straight-alpha sRGB pixels.
//!
//! This is a CPU reference for already decoded planes, not a decoder, asset
//! importer, scene integration, color-management system, or GPU implementation.

use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primaries {
    Bt709,
    Unspecified,
    Other(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    Bt709,
    Unspecified,
    Other(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Matrix {
    Bt709,
    Unspecified,
    Other(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    Limited,
    Full,
    Unspecified,
}

/// Position of each chroma sample relative to its 2×2 luma cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChromaSiting {
    Centered,
    Unspecified,
    Other,
}

/// An explicit caller choice; this does not alter or infer source metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChromaPolicy {
    RequireCentered,
    AssumeCenteredWhenUnspecified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorDescription {
    pub primaries: Primaries,
    pub transfer: Transfer,
    pub matrix: Matrix,
    pub range: Range,
    pub chroma_siting: ChromaSiting,
}

#[derive(Clone, Copy, Debug)]
pub struct Plane<'a> {
    pub data: &'a [u8],
    pub stride: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct Yuv420<'a> {
    pub width: u32,
    pub height: u32,
    pub y: Plane<'a>,
    pub u: Plane<'a>,
    pub v: Plane<'a>,
    pub color: ColorDescription,
}

#[derive(Clone, Copy, Debug)]
pub struct ColorLimits {
    pub max_pixels: u64,
    pub max_output_bytes: u64,
    /// Maximum aggregate addressable spans of the three borrowed input planes.
    pub max_input_span_bytes: u64,
}

#[derive(Debug, PartialEq, Eq, Error)]
pub enum ClipColorError {
    #[error("unsupported or unspecified color metadata")]
    UnsupportedColor,
    #[error("unsupported or unspecified chroma siting")]
    UnsupportedChromaSiting,
    #[error("image dimensions must be nonzero")]
    EmptyImage,
    #[error("image exceeds the selected output limits")]
    Limit,
    #[error("plane stride or data length is invalid")]
    InvalidPlane,
    #[error("image arithmetic overflow")]
    Overflow,
    #[error("failed to allocate output pixels")]
    Allocation,
}

fn check_plane(plane: Plane<'_>, width: usize, height: usize) -> Result<u64, ClipColorError> {
    if plane.stride < width {
        return Err(ClipColorError::InvalidPlane);
    }
    let needed = (height - 1)
        .checked_mul(plane.stride)
        .and_then(|n| n.checked_add(width))
        .ok_or(ClipColorError::Overflow)?;
    if plane.data.len() < needed {
        return Err(ClipColorError::InvalidPlane);
    }
    u64::try_from(needed).map_err(|_| ClipColorError::Overflow)
}

// Centered 4:2:0 has one sample at the center of each 2×2 luma cell.
// Bilinear reconstruction clamps the sample grid at image boundaries.
// Shared centered 4:2:0 reconstruction; the reader can use 8-bit or downshifted 10-bit samples.
pub(crate) fn centered_chroma_sample<F: Fn(usize, usize) -> u8>(
    width: usize,
    height: usize,
    x: usize,
    y: usize,
    sample: F,
) -> f64 {
    let cx = x / 2;
    let cy = y / 2;
    let (x0, x1, wx0, wx1) = if x.is_multiple_of(2) {
        (cx.saturating_sub(1), cx, 1u32, 3u32)
    } else {
        (cx, (cx + 1).min(width - 1), 3u32, 1u32)
    };
    let (y0, y1, wy0, wy1) = if y.is_multiple_of(2) {
        (cy.saturating_sub(1), cy, 1u32, 3u32)
    } else {
        (cy, (cy + 1).min(height - 1), 3u32, 1u32)
    };
    let (a, b, c, d) = (
        u32::from(sample(x0, y0)),
        u32::from(sample(x1, y0)),
        u32::from(sample(x0, y1)),
        u32::from(sample(x1, y1)),
    );
    f64::from(a * wx0 * wy0 + b * wx1 * wy0 + c * wx0 * wy1 + d * wx1 * wy1) / 16.0
}
fn centered_chroma(plane: Plane<'_>, width: usize, height: usize, x: usize, y: usize) -> f64 {
    centered_chroma_sample(width, height, x, y, |x, y| plane.data[y * plane.stride + x])
}

// Both preview rendering and clip analysis use exactly this range/matrix/transfer path.
pub(crate) fn bt709_sample_to_srgb(y: f64, cb: f64, cr: f64, range: Range) -> [u8; 3] {
    let (luma, cb, cr) = if range == Range::Full {
        (y / 255.0, (cb - 128.0) / 255.0, (cr - 128.0) / 255.0)
    } else {
        (
            (y - 16.0) / 219.0,
            (cb - 128.0) / 224.0,
            (cr - 128.0) / 224.0,
        )
    };
    let red = luma + 1.5748 * cr;
    let blue = luma + 1.8556 * cb;
    let green = (luma - 0.2126 * red - 0.0722 * blue) / 0.7152;
    [
        rec709_to_srgb(red),
        rec709_to_srgb(green),
        rec709_to_srgb(blue),
    ]
}

fn rec709_to_srgb(value: f64) -> u8 {
    // Clamp nonlinear RGB after matrix reconstruction, retaining legal headroom
    // and footroom until this explicit gamut/display-boundary decision.
    let encoded = value.clamp(0.0, 1.0);
    let linear = if encoded < 0.081 {
        encoded / 4.5
    } else {
        libm::pow((encoded + 0.099) / 1.099, 1.0 / 0.45)
    };
    let srgb = if linear <= 0.0031308 {
        12.92 * linear
    } else {
        1.055 * libm::pow(linear, 1.0 / 2.4) - 0.055
    };
    libm::floor(srgb.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

// Use one metadata policy for decoded pixels and sparse palette measurements.
pub(crate) fn validate_color(
    color: ColorDescription,
    policy: ChromaPolicy,
) -> Result<(), ClipColorError> {
    if color.primaries != Primaries::Bt709
        || color.transfer != Transfer::Bt709
        || color.matrix != Matrix::Bt709
        || !matches!(color.range, Range::Limited | Range::Full)
    {
        return Err(ClipColorError::UnsupportedColor);
    }
    match (color.chroma_siting, policy) {
        (ChromaSiting::Centered, _) => {}
        (ChromaSiting::Unspecified, ChromaPolicy::AssumeCenteredWhenUnspecified) => {}
        _ => return Err(ClipColorError::UnsupportedChromaSiting),
    }
    Ok(())
}

/// Convert visible samples to row-major, tightly packed sRGB RGBA8.
///
/// Output alpha is 255: this source format does not carry alpha. Out-of-range
/// Y/C codes are retained through matrix reconstruction, then reconstructed
/// nonlinear RGB is clamped to the display gamut. Chroma is reconstructed
/// bilinearly from centered samples, with edge clamping. An unspecified chroma
/// location is accepted only under the explicit caller assumption.
pub fn yuv420_to_srgb_rgba(
    frame: &Yuv420<'_>,
    policy: ChromaPolicy,
    limits: ColorLimits,
) -> Result<Vec<u8>, ClipColorError> {
    validate_color(frame.color, policy)?;
    if frame.width == 0 || frame.height == 0 {
        return Err(ClipColorError::EmptyImage);
    }
    let pixels = u64::from(frame.width)
        .checked_mul(u64::from(frame.height))
        .ok_or(ClipColorError::Overflow)?;
    let bytes = pixels.checked_mul(4).ok_or(ClipColorError::Overflow)?;
    if pixels > limits.max_pixels || bytes > limits.max_output_bytes {
        return Err(ClipColorError::Limit);
    }
    let width = usize::try_from(frame.width).map_err(|_| ClipColorError::Overflow)?;
    let height = usize::try_from(frame.height).map_err(|_| ClipColorError::Overflow)?;
    let chroma_width = width.div_ceil(2);
    let chroma_height = height.div_ceil(2);
    let y_span = check_plane(frame.y, width, height)?;
    let u_span = check_plane(frame.u, chroma_width, chroma_height)?;
    let v_span = check_plane(frame.v, chroma_width, chroma_height)?;
    let input_span = y_span
        .checked_add(u_span)
        .and_then(|n| n.checked_add(v_span))
        .ok_or(ClipColorError::Overflow)?;
    if input_span > limits.max_input_span_bytes {
        return Err(ClipColorError::Limit);
    }
    let bytes = usize::try_from(bytes).map_err(|_| ClipColorError::Overflow)?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(bytes)
        .map_err(|_| ClipColorError::Allocation)?;
    for y in 0..height {
        for x in 0..width {
            let luma_code = f64::from(frame.y.data[y * frame.y.stride + x]);
            let cb_code = centered_chroma(frame.u, chroma_width, chroma_height, x, y);
            let cr_code = centered_chroma(frame.v, chroma_width, chroma_height, x, y);
            let rgb = bt709_sample_to_srgb(luma_code, cb_code, cr_code, frame.color.range);
            output.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(luma: u8, chroma: u8, range: Range) -> Vec<u8> {
        let y = [luma; 4];
        let u = [chroma];
        let v = [chroma];
        let frame = Yuv420 {
            width: 2,
            height: 2,
            y: Plane {
                data: &y,
                stride: 2,
            },
            u: Plane {
                data: &u,
                stride: 1,
            },
            v: Plane {
                data: &v,
                stride: 1,
            },
            color: ColorDescription {
                primaries: Primaries::Bt709,
                transfer: Transfer::Bt709,
                matrix: Matrix::Bt709,
                range,
                chroma_siting: ChromaSiting::Centered,
            },
        };
        yuv420_to_srgb_rgba(
            &frame,
            ChromaPolicy::RequireCentered,
            ColorLimits {
                max_pixels: 4,
                max_output_bytes: 16,
                max_input_span_bytes: 6,
            },
        )
        .unwrap()
    }

    #[test]
    fn full_range_black_and_white_map_to_the_rgb_endpoints() {
        assert_eq!(convert(0, 128, Range::Full), [0, 0, 0, 255].repeat(4));
        assert_eq!(
            convert(255, 128, Range::Full),
            [255, 255, 255, 255].repeat(4)
        );
        assert_eq!(convert(16, 128, Range::Limited), [0, 0, 0, 255].repeat(4));
        assert_eq!(
            convert(235, 128, Range::Limited),
            [255, 255, 255, 255].repeat(4)
        );
    }
}
