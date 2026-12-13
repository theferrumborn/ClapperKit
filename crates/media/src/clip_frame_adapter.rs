//! Connect an admitted presentation index to caller-supplied decoded YUV frames.
//!
//! This is not a decoder, file importer, scene feature, cache, or renderer
//! integration. Sources must already resolve edit lists, discard preroll and
//! provide one displayable frame for each presentation-index entry.

use crate::clip_color::{ChromaPolicy, ClipColorError, ColorLimits, Yuv420, yuv420_to_srgb_rgba};
use crate::clip_timeline::{
    ClipSelection, ClipTimeMap, ClipTimelineError, PresentationFrame, PresentationIndex,
};
use rve_core::FrameSample;
use rve_render::ClipFrameSnapshot;
use std::{num::NonZeroU32, sync::Arc};
use thiserror::Error;

/// Decoder-owned frame data borrowed until the next call to its source.
pub struct DecodedYuvFrame<'a> {
    pub pts: i64,
    pub duration: u64,
    pub timescale: u32,
    pub pixels: Yuv420<'a>,
}

/// Limits communicated to a source before it decodes a selected frame.
///
/// Input/output limits are checked again by conversion. Decoder working
/// memory, pre-existing source allocations, and allocations made inside an
/// implementation cannot be enforced by this interface and require separate
/// admission. Converting the output Vec into Arc may temporarily retain two
/// RGBA-sized allocations; this is not a total-process memory budget.
#[derive(Clone, Copy, Debug)]
pub struct DecodeBudget {
    pub color: ColorLimits,
    pub max_snapshot_bytes: u64,
}

/// A caller-owned source mapping presentation index entries to decoded planes.
///
/// Calls are sequential through `&mut self`. The source must use the requested
/// limit while decoding; this adapter cannot independently enforce its internal
/// allocations. An error or mismatch fails the operation without publishing a
/// partial frame. The adapter does not cache or retry decoder calls.
pub trait DecodedFrameSource {
    fn decode_frame(
        &mut self,
        index: usize,
        budget: DecodeBudget,
    ) -> Result<DecodedYuvFrame<'_>, String>;
}

#[derive(Debug, Error)]
pub enum FrameAdapterError {
    #[error(transparent)]
    Timeline(#[from] ClipTimelineError),
    #[error(transparent)]
    Color(#[from] ClipColorError),
    #[error("decoded frame metadata does not match the admitted presentation entry")]
    MetadataMismatch,
    #[error("decoded source failed: {0}")]
    Source(String),
    #[error("decoded frame snapshot rejected: {0}")]
    Snapshot(&'static str),
}

/// An interval is retained separately: snapshot identity alone does not bind duration.
#[derive(Debug)]
pub enum ResolvedClipFrame {
    OutsideScene,
    AfterTrim,
    Gap,
    Frame {
        interval: PresentationFrame,
        snapshot: ClipFrameSnapshot,
    },
}

/// Resolve a scene sample to one immutable renderer-format frame, or an explicit gap.
///
/// The expected dimensions are the host's already-admitted source contract;
/// changing dimensions requires a new admission. `index` and `map` must share
/// a timescale. No decoding is attempted for outside-window or gap results.
pub fn resolve_clip_frame(
    map: &ClipTimeMap,
    index: &PresentationIndex,
    sample: FrameSample,
    source: &mut impl DecodedFrameSource,
    dimensions: [u32; 2],
    policy: ChromaPolicy,
    budget: DecodeBudget,
) -> Result<ResolvedClipFrame, FrameAdapterError> {
    let (position, pts) = match map.select(sample, index)? {
        ClipSelection::OutsideScene => return Ok(ResolvedClipFrame::OutsideScene),
        ClipSelection::AfterTrim => return Ok(ResolvedClipFrame::AfterTrim),
        ClipSelection::Gap => return Ok(ResolvedClipFrame::Gap),
        ClipSelection::Frame { index, pts } => (index, pts),
    };
    let interval = index.frames()[position];
    let timebase = index.source_timescale();
    // Reject inadmissible RGBA dimensions before asking a decoder to allocate.
    let pixels = u64::from(dimensions[0]) * u64::from(dimensions[1]);
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or(FrameAdapterError::Color(ClipColorError::Overflow))?;
    if dimensions.contains(&0) {
        return Err(FrameAdapterError::Color(ClipColorError::EmptyImage));
    }
    // Even tightly packed YUV420 planes need this many bytes; reject impossible
    // input budgets before a source can allocate a decoded picture.
    let chroma_width = u64::from(dimensions[0]).div_ceil(2);
    let chroma_height = u64::from(dimensions[1]).div_ceil(2);
    let minimum_input = chroma_width
        .checked_mul(chroma_height)
        .and_then(|n| n.checked_mul(2))
        .and_then(|n| n.checked_add(pixels))
        .ok_or(FrameAdapterError::Color(ClipColorError::Overflow))?;
    if pixels > budget.color.max_pixels
        || output_bytes > budget.color.max_output_bytes
        || output_bytes > budget.max_snapshot_bytes
        || minimum_input > budget.color.max_input_span_bytes
    {
        return Err(FrameAdapterError::Color(ClipColorError::Limit));
    }
    // Share the renderer's hard bounds so invalid requests never reach a decoder.
    ClipFrameSnapshot::validate_storage(dimensions[0], dimensions[1], budget.max_snapshot_bytes)
        .map_err(FrameAdapterError::Snapshot)?;
    let decoded = source
        .decode_frame(position, budget)
        .map_err(FrameAdapterError::Source)?;
    if decoded.pts != pts
        || decoded.pts != interval.pts
        || decoded.duration != interval.duration
        || decoded.timescale != timebase
        || [decoded.pixels.width, decoded.pixels.height] != dimensions
    {
        return Err(FrameAdapterError::MetadataMismatch);
    }
    let rgba = yuv420_to_srgb_rgba(&decoded.pixels, policy, budget.color)?;
    // PresentationIndex rejects zero timebases before a frame can be selected.
    let timescale = NonZeroU32::new(timebase).ok_or(FrameAdapterError::MetadataMismatch)?;
    let snapshot = ClipFrameSnapshot::new(
        dimensions[0],
        dimensions[1],
        pts,
        timescale,
        Arc::from(rgba),
        budget.max_snapshot_bytes,
    )
    .map_err(FrameAdapterError::Snapshot)?;
    Ok(ResolvedClipFrame::Frame { interval, snapshot })
}
