//! Reference-clip measurement: shot boundaries and a coarse palette from decoded AV1 frames.
//!
//! Palette colors use admitted BT.709 full/limited YUV converted to sRGB.
//! Cut scores remain source-coded luma histogram distances, not perceptual differences.
use std::path::Path;

use serde::Serialize;

use crate::clip_color::{
    ChromaPolicy, bt709_sample_to_srgb, centered_chroma_sample, validate_color,
};
use crate::clip_decode::{ClipDecodeError, ClipDecodeLimits, DecodedClipFrame, decode_av1_mp4};

const LUMA_BINS: usize = 64;
// ponytail: fixed 16-level RGB grid; swap for median-cut if palettes look banded.
const COLOR_BINS: usize = 16 * 16 * 16;
const MAX_CUTS: usize = 10_000;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ShotCut {
    /// Index of the first frame of the new shot.
    pub frame: u64,
    pub pts: Option<i64>,
    /// Half the L1 distance between consecutive luma histograms, in [0,1].
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PaletteColor {
    pub rgb: [u8; 3],
    /// Share of sampled pixels in this colour cell.
    pub share: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ClipMeasurement {
    pub width: u32,
    pub height: u32,
    pub frames: u64,
    pub time_base_num: i64,
    pub time_base_den: i64,
    pub cut_threshold: f64,
    pub cuts: Vec<ShotCut>,
    pub palette: Vec<PaletteColor>,
}

/// One sample as 8 bits; 10-bit planes are little-endian u16.
fn sample(plane: &[u8], index: usize, bit_depth: u8) -> u8 {
    if bit_depth > 8 {
        let value = u16::from_le_bytes([plane[index * 2], plane[index * 2 + 1]]);
        (value >> (bit_depth - 8)).min(255) as u8
    } else {
        plane[index]
    }
}

#[derive(Default)]
struct Accumulator {
    previous: Option<[f64; LUMA_BINS]>,
    colors: Vec<u64>,
    sampled: u64,
    cuts: Vec<ShotCut>,
}

impl Accumulator {
    fn add(&mut self, frame: &DecodedClipFrame, threshold: f64) -> Result<(), ClipDecodeError> {
        // Match scene-clip admission: unknown/HDR metadata must not be invented.
        validate_color(frame.color, ChromaPolicy::AssumeCenteredWhenUnspecified)
            .map_err(|error| ClipDecodeError::Unsupported(format!("clip measurement: {error}")))?;
        if !matches!(frame.bit_depth, 8 | 10) {
            return Err(ClipDecodeError::Unsupported(
                "clip measurement requires 8-bit or 10-bit YUV420".into(),
            ));
        }
        let (width, height) = (frame.width as usize, frame.height as usize);
        let bytes = if frame.bit_depth > 8 { 2 } else { 1 };
        let expected = [
            (frame.width, frame.height),
            (frame.width.div_ceil(2), frame.height.div_ceil(2)),
            (frame.width.div_ceil(2), frame.height.div_ceil(2)),
        ];
        if frame.planes.len() != 3
            || frame.plane_dimensions.as_slice() != expected
            || width == 0
            || height == 0
        {
            return Err(ClipDecodeError::Unsupported(
                "clip measurement requires complete YUV420 planes".into(),
            ));
        }
        for (plane, &(w, h)) in frame.planes.iter().zip(&expected) {
            let len = (w as usize)
                .checked_mul(h as usize)
                .and_then(|v| v.checked_mul(bytes))
                .ok_or(ClipDecodeError::Limit("clip plane size overflow"))?;
            if plane.len() < len {
                return Err(ClipDecodeError::Unsupported(
                    "clip measurement plane truncated".into(),
                ));
            }
        }
        let luma = &frame.planes[0];
        // A sparse grid is enough for histograms and keeps 4K frames cheap.
        let step = (width.max(height) / 256).max(1);
        let mut histogram = [0.0; LUMA_BINS];
        let mut count = 0.0;
        let (cw, ch) = (
            frame.plane_dimensions[1].0 as usize,
            frame.plane_dimensions[1].1 as usize,
        );
        if self.colors.is_empty() {
            self.colors = vec![0; COLOR_BINS];
        }
        for y in (0..height).step_by(step) {
            for x in (0..width).step_by(step) {
                let luma_value = sample(luma, y * width + x, frame.bit_depth);
                histogram[usize::from(luma_value) * LUMA_BINS / 256] += 1.0;
                count += 1.0;
                let cb = centered_chroma_sample(cw, ch, x, y, |cx, cy| {
                    sample(&frame.planes[1], cy * cw + cx, frame.bit_depth)
                });
                let cr = centered_chroma_sample(cw, ch, x, y, |cx, cy| {
                    sample(&frame.planes[2], cy * cw + cx, frame.bit_depth)
                });
                let rgb = bt709_sample_to_srgb(f64::from(luma_value), cb, cr, frame.color.range);
                let (r, g, b) = (
                    usize::from(rgb[0] >> 4),
                    usize::from(rgb[1] >> 4),
                    usize::from(rgb[2] >> 4),
                );
                self.colors[(r << 8) | (g << 4) | b] += 1;
                self.sampled += 1;
            }
        }
        for bin in &mut histogram {
            *bin /= count;
        }
        if let Some(previous) = &self.previous {
            let score = previous
                .iter()
                .zip(&histogram)
                .map(|(a, b)| (a - b).abs())
                .sum::<f64>()
                / 2.0;
            if score > threshold && self.cuts.len() < MAX_CUTS {
                self.cuts.push(ShotCut {
                    frame: frame.index,
                    pts: frame.pts,
                    score,
                });
            }
        }
        self.previous = Some(histogram);
        Ok(())
    }

    fn palette(&self, colors: usize) -> Vec<PaletteColor> {
        let mut cells: Vec<(usize, u64)> = self
            .colors
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, count)| *count > 0)
            .collect();
        cells.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        cells
            .into_iter()
            .take(colors)
            .map(|(cell, count)| PaletteColor {
                // Report each cell by its centre.
                rgb: [
                    ((cell >> 8) as u8) * 16 + 8,
                    ((cell >> 4 & 15) as u8) * 16 + 8,
                    ((cell & 15) as u8) * 16 + 8,
                ],
                share: count as f64 / self.sampled as f64,
            })
            .collect()
    }
}

/// Decode every frame once and report histogram cuts above `cut_threshold` plus the
/// `palette_colors` most common colour cells.
pub fn measure_av1_mp4(
    path: &Path,
    limits: &ClipDecodeLimits,
    cut_threshold: f64,
    palette_colors: usize,
) -> Result<ClipMeasurement, ClipDecodeError> {
    if !(cut_threshold > 0.0 && cut_threshold <= 1.0) {
        return Err(ClipDecodeError::Limit("cut threshold must be in (0,1]"));
    }
    let mut accumulator = Accumulator::default();
    let info = decode_av1_mp4(path, limits, |frame| accumulator.add(frame, cut_threshold))?;
    Ok(ClipMeasurement {
        width: info.width,
        height: info.height,
        frames: info.frames,
        time_base_num: info.time_base_num,
        time_base_den: info.time_base_den,
        cut_threshold,
        palette: accumulator.palette(palette_colors.min(64)),
        cuts: accumulator.cuts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip_color::{ChromaSiting, Matrix, Primaries, Range, Transfer};

    #[test]
    fn reads_signalled_range_and_transfer_from_real_av1_files() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/measure-clip");
        // Independent AV1 decode gave YCbCr [130,128,128], [126,128,129], [56,128,128].
        // Inverting BT.709 and encoding to sRGB places them in these 16-code cells.
        for (fixture, rgb) in [
            ("full.mp4", [136; 3]),
            ("limited.mp4", [136; 3]),
            ("full-shadow.mp4", [72; 3]),
            ("limited-10bit.mp4", [136; 3]),
        ] {
            let measured =
                measure_av1_mp4(&dir.join(fixture), &ClipDecodeLimits::default(), 0.35, 1).unwrap();
            assert_eq!(
                (measured.width, measured.height, measured.frames),
                (64, 64, 1)
            );
            assert_eq!(
                measured.palette,
                [PaletteColor { rgb, share: 1.0 }],
                "{fixture}"
            );
            assert!(measured.cuts.is_empty());
        }
    }

    #[test]
    fn chroma_gradients_preserve_palette_counts_and_pq_is_rejected() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/measure-clip");
        let limits = ClipDecodeLimits::default();
        // The independent decoder and centred-chroma calculation agree on these top two cells.
        for (fixture, first_count) in [("limited-gradient.mp4", 188), ("full-gradient.mp4", 186)] {
            let measured = measure_av1_mp4(&dir.join(fixture), &limits, 0.35, 2).unwrap();
            assert_eq!(
                measured.palette,
                [
                    PaletteColor {
                        rgb: [104, 216, 248],
                        share: f64::from(first_count) / 4096.0
                    },
                    PaletteColor {
                        rgb: [72, 184, 248],
                        share: 155.0 / 4096.0
                    },
                ],
                "{fixture}"
            );
        }
        let error = measure_av1_mp4(&dir.join("pq-gradient.mp4"), &limits, 0.35, 2).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("unsupported or unspecified color metadata"),
            "{error}"
        );
    }

    #[test]
    fn bt709_color_metadata_never_falls_back_on_hdr_or_unspecified() {
        let mut color = crate::clip_color::ColorDescription {
            primaries: Primaries::Bt709,
            transfer: Transfer::Bt709,
            matrix: Matrix::Bt709,
            range: Range::Limited,
            chroma_siting: ChromaSiting::Unspecified,
        };
        assert!(validate_color(color, ChromaPolicy::AssumeCenteredWhenUnspecified).is_ok());
        color.range = Range::Full;
        assert!(validate_color(color, ChromaPolicy::AssumeCenteredWhenUnspecified).is_ok());
        color.range = Range::Unspecified;
        assert!(validate_color(color, ChromaPolicy::AssumeCenteredWhenUnspecified).is_err());
        color.range = Range::Full;
        color.transfer = Transfer::Other(16);
        assert!(validate_color(color, ChromaPolicy::AssumeCenteredWhenUnspecified).is_err());
        color.transfer = Transfer::Bt709;
        color.chroma_siting = ChromaSiting::Other;
        assert!(validate_color(color, ChromaPolicy::AssumeCenteredWhenUnspecified).is_err());
    }
    #[test]
    fn full_and_limited_neutral_midtones_share_srgb_palette_cell_for_both_depths() {
        let full = bt709_sample_to_srgb(128.0, 128.0, 128.0, Range::Full);
        let limited = bt709_sample_to_srgb(126.0, 128.0, 128.0, Range::Limited);
        assert_eq!(full, limited);
        assert!((full[0] as i16 - 140).abs() <= 2);
        let ten_bit = [0u16, 512, 1023].map(u16::to_le_bytes).concat();
        assert_eq!(sample(&ten_bit, 1, 10), 128);
        assert_eq!(sample(&ten_bit, 2, 10), 255);
    }
}
