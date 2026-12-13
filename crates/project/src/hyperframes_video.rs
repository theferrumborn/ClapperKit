//! Bounded metadata admission for HyperFrames video assets.
//!
//! This is not a complete decode or a guarantee that later frames will decode.
//! Metadata and the first decoded frame must satisfy the current clip provider's
//! admission rules; the caller still validates the eventual source frame range.

use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HyperframesVideoMetadata {
    /// Display dimensions, after the supported container orientation.
    pub width: u32,
    pub height: u32,
    pub fps_numerator: u32,
    pub fps_denominator: u32,
    /// Container sample count; this is not a full decoded-frame count.
    pub sample_count: u64,
    /// Binds this report to the bytes that were actually read.
    pub source_blake3: String,
}

/// Inspect one project-relative AV1/MP4 source without publishing a scene.
///
/// The input is snapshotted with the project's bounded asset reader. The first
/// decoded frame is checked against clip colour support, but later frames and
/// rendering are not validated here.
#[cfg(feature = "clip-decode")]
pub fn probe(root: &Path, relative: &str) -> Result<HyperframesVideoMetadata, String> {
    use rve_media::clip_color::{ChromaSiting, Matrix, Primaries, Range, Transfer};
    use rve_media::clip_cursor::ClipFrameCursor;
    use rve_media::clip_decode::ClipDecodeLimits;
    use std::sync::Arc;

    if !rve_scene::safe_relative_path(relative)
        || relative.trim() != relative
        || relative
            .chars()
            .any(|c| c.is_control() || matches!(c, '?' | '#' | '%'))
    {
        return Err("video source requires a plain project-relative path".into());
    }
    let limits = ClipDecodeLimits {
        max_frames: 100_000,
        ..ClipDecodeLimits::default()
    };
    let bytes = rve_graphics::read_project_asset(root, Path::new(relative), limits.max_input_bytes)
        .map_err(|error| format!("video asset read failed: {error}"))?;
    if bytes.is_empty() {
        return Err("video asset is empty".into());
    }
    let source_blake3 = blake3::hash(&bytes).to_hex().to_string();
    let mut cursor = ClipFrameCursor::new(Arc::from(bytes), &limits)
        .map_err(|error| format!("video metadata admission failed: {error}"))?;
    let metadata = cursor.metadata();
    if metadata.audio_stream_count != 0 || metadata.non_video_stream_count != 0 {
        return Err(
            "embedded audio or additional streams are unsupported by the clip provider".into(),
        );
    }
    if metadata.time_base_num != 1 || metadata.time_base_den <= 0 {
        return Err("video requires a positive 1/ticks time base".into());
    }
    if metadata.edit_list_entries != 0 || metadata.start_time.unwrap_or(0) != 0 {
        return Err("video edit lists and nonzero start timestamps are unsupported".into());
    }
    if !metadata.sample_durations_uniform {
        return Err("video sample durations are not uniformly constant".into());
    }
    let sample_duration = metadata
        .sample_duration
        .filter(|value| *value > 0)
        .ok_or("video has no positive uniform sample duration")?;
    let sample_count = metadata
        .sample_count
        .filter(|count| *count > 0)
        .ok_or("video has no declared samples")?;
    // Derive exact CFR from container ticks, then cross-check a declared frame rate.
    let mut numerator = u64::try_from(metadata.time_base_den).map_err(|_| "invalid time base")?;
    let mut denominator = u64::try_from(sample_duration).map_err(|_| "invalid sample duration")?;
    let (mut a, mut b) = (numerator, denominator);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    numerator /= a;
    denominator /= a;
    if let (Some(rate_num), Some(rate_den)) = (metadata.frame_rate_num, metadata.frame_rate_den) {
        if rate_num <= 0
            || rate_den <= 0
            || i128::from(rate_num) * i128::from(denominator)
                != i128::from(rate_den) * i128::from(numerator)
        {
            return Err("declared video frame rate conflicts with sample durations".into());
        }
    } else if metadata.frame_rate_num.is_some() || metadata.frame_rate_den.is_some() {
        return Err("video stream frame rate is incomplete".into());
    }
    let fps_numerator =
        u32::try_from(numerator).map_err(|_| "video frame-rate numerator exceeds scene limits")?;
    let fps_denominator = u32::try_from(denominator)
        .map_err(|_| "video frame-rate denominator exceeds scene limits")?;
    // Match the provider's eight axis-aligned orientation matrices, rejecting transforms it cannot render.
    let swap = match metadata.track_matrix {
        None
        | Some([0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000])
        | Some([-0x0001_0000, 0, 0, 0, -0x0001_0000, 0, 0, 0, 0x4000_0000])
        | Some([-0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000])
        | Some([0x0001_0000, 0, 0, 0, -0x0001_0000, 0, 0, 0, 0x4000_0000]) => false,
        Some([0, -0x0001_0000, 0, 0x0001_0000, 0, 0, 0, 0, 0x4000_0000])
        | Some([0, 0x0001_0000, 0, -0x0001_0000, 0, 0, 0, 0, 0x4000_0000])
        | Some([0, 0x0001_0000, 0, 0x0001_0000, 0, 0, 0, 0, 0x4000_0000])
        | Some([0, -0x0001_0000, 0, -0x0001_0000, 0, 0, 0, 0, 0x4000_0000]) => true,
        _ => return Err("video orientation matrix is not supported by the clip provider".into()),
    };
    let first = cursor
        .probe_first_frame(&mut || false)
        .map_err(|error| format!("video first-frame admission failed: {error}"))?
        .ok_or("video produced no decoded frame")?;
    let color = first.color;
    if !matches!(color.primaries, Primaries::Bt709)
        || !matches!(color.transfer, Transfer::Bt709)
        || !matches!(color.matrix, Matrix::Bt709)
        || !matches!(color.range, Range::Limited | Range::Full)
        || !matches!(
            color.chroma_siting,
            ChromaSiting::Unspecified | ChromaSiting::Centered
        )
    {
        return Err("video colour description is unsupported by the clip provider".into());
    }
    let (width, height) = if swap {
        (metadata.height, metadata.width)
    } else {
        (metadata.width, metadata.height)
    };
    Ok(HyperframesVideoMetadata {
        width,
        height,
        fps_numerator,
        fps_denominator,
        sample_count,
        source_blake3,
    })
}

/// Without the optional decoder, never imply that video metadata was inspected.
#[cfg(not(feature = "clip-decode"))]
pub fn probe(_root: &Path, _relative: &str) -> Result<HyperframesVideoMetadata, String> {
    Err("video probing requires the clip-decode feature".into())
}
