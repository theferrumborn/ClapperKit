//! Bounded AV1-in-MP4 decoding for the optional video-clip import path.
//!
//! This adapter decodes one 8-bit YUV420P AV1 video stream from a fragmented
//! or plain MP4 byte snapshot through the pinned, vendored OxideAV forks. It
//! exposes caller-owned working and metadata budgets and copies only the
//! visible samples of each picture into a streaming callback; no decoded
//! picture is retained by the adapter.
//!
//! The budgets are conservative admission caps, not a total process heap,
//! hostile-input-safety or execution-time proof. The demuxer and decoder
//! implementations remain experimental forks; see `vendor/oxideav-*/FORK_NOTES.md`
//! and `fixtures/clip-*` for their measured limits.

use std::fs::File;
use std::io::{Cursor, Read};
use std::ops::Deref;
use std::path::Path;
use std::sync::Arc;

use oxideav_av1::decoder::{ReferenceFrameMemoryBudget, ReferenceFrameMemoryLease};
use oxideav_av1::registry::{DecoderLimits, make_decoder_bounded_with_reference_budget};
use oxideav_core::{
    CodecParameters, ColorRange, ColorSignal, Decoder, Demuxer, Error as OxideavError, Frame,
    PixelFormat, ReadSeek, RuntimeContext, VideoFrame,
};
use oxideav_mp4::demux::{DemuxLimits, IlocBudget, open_typed_with_csgp_work_budget};
use rve_render::{ClipFrameMemoryBudget, ClipFrameMemoryLease};
use thiserror::Error;

use crate::clip_color::{ChromaSiting, ColorDescription, Matrix, Primaries, Range, Transfer};

/// Map an H.273 colour signal to the media colour contract.
pub(crate) fn color_description_from_signal(signal: ColorSignal) -> ColorDescription {
    let primaries = match signal.primaries.code_point() {
        1 => Primaries::Bt709,
        2 => Primaries::Unspecified,
        code => Primaries::Other(u16::from(code)),
    };
    let transfer = match signal.transfer.code_point() {
        1 => Transfer::Bt709,
        2 => Transfer::Unspecified,
        code => Transfer::Other(u16::from(code)),
    };
    let matrix = match signal.matrix.code_point() {
        1 => Matrix::Bt709,
        2 => Matrix::Unspecified,
        code => Matrix::Other(u16::from(code)),
    };
    let range = match signal.range {
        ColorRange::Limited => Range::Limited,
        ColorRange::Full => Range::Full,
        ColorRange::Unspecified => Range::Unspecified,
        _ => Range::Unspecified,
    };
    ColorDescription {
        primaries,
        transfer,
        matrix,
        range,
        // AV1's color config does not carry chroma sample position here.
        chroma_siting: ChromaSiting::Unspecified,
    }
}

/// Caller-owned admission and working budgets for one clip decode.
///
/// All fields are defensive caps. They do not establish a total heap bound,
/// codec correctness for arbitrary streams or safe behaviour on hostile input.
#[derive(Debug, Clone, Copy)]
pub struct ClipDecodeLimits {
    pub max_input_bytes: u64,
    pub max_streams: usize,
    pub max_width: u32,
    pub max_height: u32,
    pub max_luma_samples: u32,
    pub max_packets: u64,
    pub max_frames: u64,
    pub max_packet_bytes: u64,
    pub max_total_packet_bytes: u64,
    pub max_frame_bytes: u64,
    /// Logical bytes shared by visible decoded frames and packet payloads.
    pub max_total_frame_bytes: u64,
    /// Logical bytes for retained AV1 reference-picture planes.
    pub max_reference_frame_bytes: u64,
    pub max_top_level_metadata_bytes: u64,
    pub max_top_level_boxes: u64,
    pub max_iloc_items: u64,
    pub max_iloc_extents: u64,
    pub max_iloc_bytes: u64,
    pub max_csgp_storage_bytes: u64,
    pub max_csgp_work: u64,
    pub threads: usize,
    pub max_frame_headers_per_temporal_unit: usize,
    pub max_tiles_per_frame: usize,
    pub max_obus_per_temporal_unit: usize,
}

impl Default for ClipDecodeLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: 256 * 1024 * 1024,
            max_streams: 8,
            max_width: 4096,
            max_height: 2304,
            max_luma_samples: 4096 * 2304,
            max_packets: 2_000_000,
            max_frames: 500_000,
            max_packet_bytes: 64 * 1024 * 1024,
            max_total_packet_bytes: 4 * 1024 * 1024 * 1024,
            max_frame_bytes: 64 * 1024 * 1024,
            max_total_frame_bytes: 128 * 1024 * 1024,
            max_reference_frame_bytes: 256 * 1024 * 1024,
            max_top_level_metadata_bytes: 64 * 1024 * 1024,
            max_top_level_boxes: 65_536,
            max_iloc_items: 1_000_000,
            max_iloc_extents: 4_000_000,
            max_iloc_bytes: 256 * 1024 * 1024,
            max_csgp_storage_bytes: 64 * 1024 * 1024,
            max_csgp_work: 4 * 1024 * 1024 * 1024,
            threads: 1,
            max_frame_headers_per_temporal_unit: 1024,
            max_tiles_per_frame: 4096,
            max_obus_per_temporal_unit: 65_536,
        }
    }
}

/// One decoded picture with visible plane samples copied out.
#[derive(Debug, Clone)]
pub struct DecodedClipFrame {
    pub index: u64,
    pub pts: Option<i64>,
    /// Source stream colour description, before any renderer colour policy.
    pub color: ColorDescription,
    /// Source stream time-base numerator; usually one.
    pub time_base_num: i64,
    /// Source stream time-base denominator, i.e. ticks per second when the numerator is one.
    pub time_base_den: i64,
    pub width: u32,
    pub height: u32,
    /// Visible bytes per plane (Y, U, V), row padding removed.
    pub planes: DecodedClipPlanes,
    /// Source sample bit depth (8 or 10); 10-bit planes are little-endian u16.
    pub bit_depth: u8,
    /// Visible dimensions per plane.
    pub plane_dimensions: Vec<(u32, u32)>,
}

/// Immutable shared visible planes. Cloning the frame shares its reservation.
#[derive(Clone, Debug)]
pub struct DecodedClipPlanes(Arc<DecodedClipPlaneStorage>);

#[derive(Debug)]
struct DecodedClipPlaneStorage {
    planes: Vec<Vec<u8>>,
    // Rust drops fields in declaration order, so the bytes precede their lease.
    _lease: ClipFrameMemoryLease,
}

impl Deref for DecodedClipPlanes {
    type Target = [Vec<u8>];

    fn deref(&self) -> &Self::Target {
        &self.0.planes
    }
}

impl<'a> IntoIterator for &'a DecodedClipPlanes {
    type Item = &'a Vec<u8>;
    type IntoIter = std::slice::Iter<'a, Vec<u8>>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.planes.iter()
    }
}

/// A reservation hook may reclaim native cache entries before retrying a shared pool.
pub type ClipFrameMemoryReserver =
    Arc<dyn Fn(u64) -> Result<ClipFrameMemoryLease, &'static str> + Send + Sync>;

pub(crate) fn direct_frame_reserver(budget: ClipFrameMemoryBudget) -> ClipFrameMemoryReserver {
    Arc::new(move |bytes| budget.try_reserve(bytes))
}

/// Validate a caller's lease before allocating bytes from the expected pool.
pub fn reserve_frame_payload(
    reserve: &ClipFrameMemoryReserver,
    budget: &ClipFrameMemoryBudget,
    bytes: u64,
) -> Result<ClipFrameMemoryLease, ClipDecodeError> {
    let lease = reserve(bytes).map_err(ClipDecodeError::Limit)?;
    if !lease.belongs_to(budget) || lease.bytes() < bytes {
        return Err(ClipDecodeError::Limit(
            "clip frame reservation has the wrong pool or size",
        ));
    }
    Ok(lease)
}

#[derive(Debug)]
struct Av1ReferenceBudget(ClipFrameMemoryBudget);

impl ReferenceFrameMemoryBudget for Av1ReferenceBudget {
    fn try_reserve(&self, bytes: u64) -> Result<ReferenceFrameMemoryLease, &'static str> {
        self.0
            .try_reserve(bytes)
            .map(|lease| Box::new(lease) as ReferenceFrameMemoryLease)
    }
}

pub(crate) fn make_budgeted_decoder(
    params: &CodecParameters,
    limits: &ClipDecodeLimits,
    reference_budget: &ClipFrameMemoryBudget,
) -> Result<Box<dyn Decoder>, ClipDecodeError> {
    // Install the shared gate before extradata can allocate reference planes.
    make_decoder_bounded_with_reference_budget(
        params,
        DecoderLimits {
            max_luma_samples: limits.max_luma_samples,
            threads: limits.threads,
            max_frame_headers_per_temporal_unit: limits.max_frame_headers_per_temporal_unit,
            max_tiles_per_frame: limits.max_tiles_per_frame,
            max_obus_per_temporal_unit: limits.max_obus_per_temporal_unit,
        },
        Arc::new(Av1ReferenceBudget(reference_budget.clone())),
    )
    .map_err(map_decoder_error)
}

/// Stream-level facts returned after a successful bounded decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipStreamInfo {
    pub width: u32,
    pub height: u32,
    pub time_base_num: i64,
    pub time_base_den: i64,
    pub packets: u64,
    pub frames: u64,
}

/// Bounded clip decode failures.
#[derive(Debug, Error)]
pub enum ClipDecodeError {
    #[error("clip input I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("clip admission limit exceeded: {0}")]
    Limit(&'static str),
    #[error("clip container is not supported: {0}")]
    Unsupported(String),
    #[error("clip container decode failed: {0}")]
    Container(String),
    #[error("clip video decode failed: {0}")]
    Decode(String),
    #[error("clip AV1 reference frame memory budget exceeded")]
    ReferenceMemoryBudget,
    #[error("clip frame sink rejected a frame: {0}")]
    Sink(String),
    #[error("clip decode was cancelled")]
    Cancelled,
}

// Preserve the codec's typed pressure signal across every decoder entry point.
pub(crate) fn map_decoder_error(error: OxideavError) -> ClipDecodeError {
    match error {
        OxideavError::ReferenceFrameMemoryExhausted => ClipDecodeError::ReferenceMemoryBudget,
        other => ClipDecodeError::Decode(other.to_string()),
    }
}

// Chroma dimensions round up independently, so width * height * 3 / 2
// undercounts odd-sized 4:2:0 pictures. Admit the complete visible copy
// before creating any of its plane buffers; decoder-owned memory is separate.
pub(crate) fn admit_visible_frame(
    width: u32,
    height: u32,
    bit_depth: u8,
    max_frame_bytes: u64,
) -> Result<u64, ClipDecodeError> {
    let luma = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or(ClipDecodeError::Limit("clip frame byte budget overflow"))?;
    let chroma = u64::from(width)
        .div_ceil(2)
        .checked_mul(u64::from(height).div_ceil(2))
        .and_then(|samples| samples.checked_mul(2))
        .ok_or(ClipDecodeError::Limit("clip frame byte budget overflow"))?;
    let bytes = luma
        .checked_add(chroma)
        .and_then(|samples| samples.checked_mul(u64::from(bit_depth).div_ceil(8)))
        .ok_or(ClipDecodeError::Limit("clip frame byte budget overflow"))?;
    if bytes > max_frame_bytes {
        return Err(ClipDecodeError::Limit(
            "clip decoded frame exceeds max_frame_bytes",
        ));
    }
    usize::try_from(bytes)
        .map_err(|_| ClipDecodeError::Limit("clip frame size exceeds address space"))?;
    Ok(bytes)
}

pub(crate) fn copy_visible_planes(
    frame: &VideoFrame,
    width: u32,
    height: u32,
    bit_depth: u8,
    max_frame_bytes: u64,
    reserve: &ClipFrameMemoryReserver,
    budget: &ClipFrameMemoryBudget,
) -> Result<(DecodedClipPlanes, Vec<(u32, u32)>), ClipDecodeError> {
    let visible_bytes = admit_visible_frame(width, height, bit_depth, max_frame_bytes)?;
    let dimensions = [
        (width, height),
        (width.div_ceil(2), height.div_ceil(2)),
        (width.div_ceil(2), height.div_ceil(2)),
    ];
    let source = frame.image_planes();
    if source.len() != dimensions.len() {
        return Err(ClipDecodeError::Unsupported(
            "clip frame must have exactly three image planes".into(),
        ));
    }
    let bytes_per_sample = usize::from(bit_depth).div_ceil(8);
    // Reject invalid strides before making any destination-plane allocation.
    for (plane, (w, h)) in source.iter().zip(dimensions) {
        let row = usize::try_from(w)
            .ok()
            .and_then(|value| value.checked_mul(bytes_per_sample))
            .ok_or(ClipDecodeError::Limit("clip plane size overflow"))?;
        let rows =
            usize::try_from(h).map_err(|_| ClipDecodeError::Limit("clip plane size overflow"))?;
        if plane.stride < row {
            return Err(ClipDecodeError::Container(
                "clip plane stride is smaller than its visible width".into(),
            ));
        }
        let needed = plane
            .stride
            .checked_mul(rows)
            .ok_or(ClipDecodeError::Limit("clip plane length overflow"))?;
        if plane.data.len() < needed {
            return Err(ClipDecodeError::Container(
                "clip plane data is shorter than stride × rows".into(),
            ));
        }
    }
    let lease = reserve_frame_payload(reserve, budget, visible_bytes)?;
    // Store the lease beside its owned planes before any fallible allocation.
    let mut storage = DecodedClipPlaneStorage {
        planes: Vec::new(),
        _lease: lease,
    };
    storage
        .planes
        .try_reserve_exact(dimensions.len())
        .map_err(|_| ClipDecodeError::Limit("clip plane metadata allocation failed"))?;
    let mut capacity = 0_u64;
    for (plane, (w, h)) in source.iter().zip(dimensions) {
        let row = usize::try_from(w)
            .ok()
            .and_then(|value| value.checked_mul(bytes_per_sample))
            .ok_or(ClipDecodeError::Limit("clip plane size overflow"))?;
        let rows =
            usize::try_from(h).map_err(|_| ClipDecodeError::Limit("clip plane size overflow"))?;
        let length = row
            .checked_mul(rows)
            .ok_or(ClipDecodeError::Limit("clip plane size overflow"))?;
        let mut visible = Vec::new();
        visible
            .try_reserve_exact(length)
            .map_err(|_| ClipDecodeError::Limit("clip visible plane allocation failed"))?;
        capacity = capacity
            .checked_add(
                u64::try_from(visible.capacity())
                    .map_err(|_| ClipDecodeError::Limit("clip visible plane capacity overflow"))?,
            )
            .ok_or(ClipDecodeError::Limit(
                "clip visible plane capacity overflow",
            ))?;
        if capacity > storage._lease.bytes() {
            return Err(ClipDecodeError::Limit(
                "clip visible plane capacity exceeds its reservation",
            ));
        }
        for index in 0..rows {
            let start = index * plane.stride;
            visible.extend_from_slice(&plane.data[start..start + row]);
        }
        storage.planes.push(visible);
    }
    Ok((DecodedClipPlanes(Arc::new(storage)), dimensions.to_vec()))
}

/// Decode the first AV1 8-bit YUV420P stream from an MP4 file into `sink`.
pub fn decode_av1_mp4<F>(
    path: &Path,
    limits: &ClipDecodeLimits,
    sink: F,
) -> Result<ClipStreamInfo, ClipDecodeError>
where
    F: FnMut(&DecodedClipFrame) -> Result<(), ClipDecodeError>,
{
    decode_av1_mp4_cancellable(path, limits, || false, sink)
}

/// Decode an owned MP4 byte snapshot; `bytes` is consumed into a bounded cursor.
pub fn decode_av1_mp4_bytes<F>(
    bytes: Vec<u8>,
    limits: &ClipDecodeLimits,
    sink: F,
) -> Result<ClipStreamInfo, ClipDecodeError>
where
    F: FnMut(&DecodedClipFrame) -> Result<(), ClipDecodeError>,
{
    decode_av1_mp4_bytes_cancellable(bytes, limits, || false, sink)
}

/// Decode with a cooperative cancellation check between packets and frames.
pub fn decode_av1_mp4_cancellable<F, C>(
    path: &Path,
    limits: &ClipDecodeLimits,
    cancelled: C,
    sink: F,
) -> Result<ClipStreamInfo, ClipDecodeError>
where
    F: FnMut(&DecodedClipFrame) -> Result<(), ClipDecodeError>,
    C: FnMut() -> bool,
{
    let mut file = File::open(path)?;
    let metadata = file.metadata()?;
    if metadata.len() > limits.max_input_bytes {
        return Err(ClipDecodeError::Limit("input file exceeds max_input_bytes"));
    }
    // The file may change between metadata and reads; the actual admitted
    // snapshot length below remains authoritative for this decode.
    let initial = usize::try_from(metadata.len())
        .map_err(|_| ClipDecodeError::Limit("input file exceeds address space"))?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(initial)
        .map_err(|_| ClipDecodeError::Limit("input file allocation failed"))?;
    // A concurrently growing file cannot extend the logical snapshot beyond the cap.
    (&mut file)
        .take(limits.max_input_bytes)
        .read_to_end(&mut bytes)?;
    let mut extra = [0_u8; 1];
    if file.read(&mut extra)? != 0 {
        return Err(ClipDecodeError::Limit("input file exceeds max_input_bytes"));
    }
    decode_av1_mp4_bytes_cancellable(bytes, limits, cancelled, sink)
}

/// Decode an owned MP4 byte snapshot with cancellation.
pub fn decode_av1_mp4_bytes_cancellable<F, C>(
    bytes: Vec<u8>,
    limits: &ClipDecodeLimits,
    mut cancelled: C,
    mut sink: F,
) -> Result<ClipStreamInfo, ClipDecodeError>
where
    F: FnMut(&DecodedClipFrame) -> Result<(), ClipDecodeError>,
    C: FnMut() -> bool,
{
    if bytes.len() as u64 > limits.max_input_bytes {
        return Err(ClipDecodeError::Limit(
            "input snapshot exceeds max_input_bytes",
        ));
    }
    if limits.max_luma_samples == 0
        || limits.max_width == 0
        || limits.max_height == 0
        || limits.max_streams == 0
        || limits.max_packets == 0
        || limits.max_frames == 0
        || limits.max_packet_bytes == 0
        || limits.max_total_packet_bytes == 0
        || limits.max_frame_bytes == 0
        || limits.max_total_frame_bytes == 0
        || limits.max_reference_frame_bytes == 0
        || limits.threads == 0
        || limits.max_frame_headers_per_temporal_unit == 0
        || limits.max_tiles_per_frame == 0
        || limits.max_obus_per_temporal_unit == 0
    {
        return Err(ClipDecodeError::Limit("clip limits must be positive"));
    }

    let frame_budget = ClipFrameMemoryBudget::new(limits.max_total_frame_bytes);
    let frame_reserve = direct_frame_reserver(frame_budget.clone());
    let reference_budget = ClipFrameMemoryBudget::new(limits.max_reference_frame_bytes);
    let context = RuntimeContext::new();
    let mut iloc_budget = IlocBudget {
        remaining_items: limits.max_iloc_items,
        remaining_extents: limits.max_iloc_extents,
        remaining_bytes: limits.max_iloc_bytes,
    };
    let mut csgp_storage = limits.max_csgp_storage_bytes;
    let mut csgp_work = limits.max_csgp_work;
    let demux_limits = DemuxLimits {
        max_input_bytes: bytes.len() as u64,
        max_top_level_metadata_bytes: limits.max_top_level_metadata_bytes,
        max_top_level_boxes: limits.max_top_level_boxes,
        max_samples: limits.max_packets,
        max_packet_bytes: limits.max_packet_bytes,
    };
    let input: Box<dyn ReadSeek> = Box::new(Cursor::new(bytes));
    let mut demux = open_typed_with_csgp_work_budget(
        input,
        &context.codecs,
        demux_limits,
        &mut iloc_budget,
        &mut csgp_storage,
        &mut csgp_work,
    )
    .map_err(|error| ClipDecodeError::Container(error.to_string()))?;

    if demux.streams().len() > limits.max_streams {
        return Err(ClipDecodeError::Limit(
            "container stream count exceeds max_streams",
        ));
    }
    let video_streams: Vec<_> = demux
        .streams()
        .iter()
        .filter(|stream| stream.params.codec_id.as_str() == "av1")
        .cloned()
        .collect();
    if video_streams.len() != 1 {
        return Err(ClipDecodeError::Unsupported(
            "clip must contain exactly one AV1 video stream".into(),
        ));
    }
    let stream = video_streams[0].clone();
    let bit_depth = match stream.params.pixel_format {
        Some(PixelFormat::Yuv420P) => 8,
        Some(PixelFormat::Yuv420P10Le) => 10,
        _ => {
            return Err(ClipDecodeError::Unsupported(
                "clip must be 8-bit or 10-bit YUV420P AV1".into(),
            ));
        }
    };
    let width = stream
        .params
        .width
        .ok_or_else(|| ClipDecodeError::Unsupported("clip stream has no width".into()))?;
    let height = stream
        .params
        .height
        .ok_or_else(|| ClipDecodeError::Container("clip stream has no height".into()))?;
    if width == 0 || height == 0 {
        return Err(ClipDecodeError::Unsupported(
            "clip stream dimensions must be positive".into(),
        ));
    }
    if width > limits.max_width || height > limits.max_height {
        return Err(ClipDecodeError::Limit(
            "clip dimensions exceed max_width/max_height",
        ));
    }
    let luma_samples = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or(ClipDecodeError::Limit("clip dimensions overflow"))?;
    if luma_samples > u64::from(limits.max_luma_samples) {
        return Err(ClipDecodeError::Limit(
            "clip picture area exceeds max_luma_samples",
        ));
    }
    let time_base_num = stream.time_base.num();
    let time_base_den = stream.time_base.den();
    admit_visible_frame(width, height, bit_depth, limits.max_frame_bytes)?;

    let mut decoder = make_budgeted_decoder(&stream.params, limits, &reference_budget)?;

    let mut packets = 0_u64;
    let mut frames = 0_u64;
    let mut total_packet_bytes = 0_u64;
    let mut color = None;
    let mut output_width = width;
    let mut output_height = height;

    loop {
        if cancelled() {
            return Err(ClipDecodeError::Cancelled);
        }
        // The demuxer reports this exact sample without advancing its cursor.
        // The lease outlives the match arm's packet even on early return.
        let packet_lease = demux
            .next_packet_size()
            .map(|size| reserve_frame_payload(&frame_reserve, &frame_budget, u64::from(size)))
            .transpose()?;
        match demux.next_packet() {
            Ok(packet) if packet.stream_index == stream.index => {
                packets += 1;
                if packets > limits.max_packets {
                    return Err(ClipDecodeError::Limit(
                        "clip packet count exceeds max_packets",
                    ));
                }
                let packet_bytes = packet.data.len() as u64;
                if packet_bytes > limits.max_packet_bytes {
                    return Err(ClipDecodeError::Limit(
                        "clip packet exceeds max_packet_bytes",
                    ));
                }
                total_packet_bytes = total_packet_bytes
                    .checked_add(packet_bytes)
                    .ok_or(ClipDecodeError::Limit("clip packet byte count overflow"))?;
                if total_packet_bytes > limits.max_total_packet_bytes {
                    return Err(ClipDecodeError::Limit(
                        "clip packet bytes exceed max_total_packet_bytes",
                    ));
                }
                decoder.send_packet(&packet).map_err(map_decoder_error)?;
                // Decoding owns any data it needs after send_packet returns.
                drop(packet);
                drop(packet_lease);
                drain_frames(
                    &mut *decoder,
                    limits,
                    width,
                    time_base_num,
                    time_base_den,
                    &mut frames,
                    &mut color,
                    &mut output_width,
                    &mut output_height,
                    bit_depth,
                    &frame_reserve,
                    &frame_budget,
                    &mut cancelled,
                    &mut sink,
                )?;
            }
            Ok(_) => {}
            Err(OxideavError::Eof) => break,
            Err(error) => return Err(ClipDecodeError::Container(error.to_string())),
        }
    }
    decoder.flush().map_err(map_decoder_error)?;
    drain_frames(
        &mut *decoder,
        limits,
        width,
        time_base_num,
        time_base_den,
        &mut frames,
        &mut color,
        &mut output_width,
        &mut output_height,
        bit_depth,
        &frame_reserve,
        &frame_budget,
        &mut cancelled,
        &mut sink,
    )?;
    if frames == 0 {
        return Err(ClipDecodeError::Unsupported(
            "clip produced no decodable video frames".into(),
        ));
    }
    Ok(ClipStreamInfo {
        width: output_width,
        height: output_height,
        time_base_num,
        time_base_den,
        packets,
        frames,
    })
}

#[allow(clippy::too_many_arguments)]
fn drain_frames<F, C>(
    decoder: &mut dyn Decoder,
    limits: &ClipDecodeLimits,
    expected_width: u32,
    time_base_num: i64,
    time_base_den: i64,
    frames: &mut u64,
    color: &mut Option<ColorDescription>,
    output_width: &mut u32,
    output_height: &mut u32,
    bit_depth: u8,
    frame_reserve: &ClipFrameMemoryReserver,
    frame_budget: &ClipFrameMemoryBudget,
    cancelled: &mut C,
    sink: &mut F,
) -> Result<(), ClipDecodeError>
where
    F: FnMut(&DecodedClipFrame) -> Result<(), ClipDecodeError>,
    C: FnMut() -> bool,
{
    loop {
        if cancelled() {
            return Err(ClipDecodeError::Cancelled);
        }
        match decoder.receive_frame() {
            Ok(Frame::Video(frame)) => {
                if let Some(params) = decoder.output_params() {
                    let description = color_description_from_signal(params.color_signal);
                    if color.is_some_and(|previous| previous != description) {
                        return Err(ClipDecodeError::Unsupported(
                            "clip output colour description changes mid-stream".into(),
                        ));
                    }
                    *color = Some(description);
                    if params.width != Some(expected_width) {
                        return Err(ClipDecodeError::Unsupported(
                            "clip output width changes mid-stream".into(),
                        ));
                    }
                    let height = params.height.ok_or_else(|| {
                        ClipDecodeError::Unsupported("clip frame has no height".into())
                    })?;
                    let expected_pixel_format = if bit_depth == 10 {
                        PixelFormat::Yuv420P10Le
                    } else {
                        PixelFormat::Yuv420P
                    };
                    if params.pixel_format != Some(expected_pixel_format) {
                        return Err(ClipDecodeError::Unsupported(
                            "clip output pixel format changes mid-stream".into(),
                        ));
                    }
                    *output_height = height;
                }
                let width = expected_width;
                let height = *output_height;
                // Output parameters can change independently of the original
                // container headers; re-admit their height before any copy.
                if height == 0 || height > limits.max_height {
                    return Err(ClipDecodeError::Limit("clip output height exceeds limits"));
                }
                let output_luma = u64::from(width)
                    .checked_mul(u64::from(height))
                    .ok_or(ClipDecodeError::Limit("clip output dimensions overflow"))?;
                if output_luma > u64::from(limits.max_luma_samples) {
                    return Err(ClipDecodeError::Limit(
                        "clip output area exceeds max_luma_samples",
                    ));
                }
                let (planes, plane_dimensions) = copy_visible_planes(
                    &frame,
                    width,
                    height,
                    bit_depth,
                    limits.max_frame_bytes,
                    frame_reserve,
                    frame_budget,
                )?;
                *frames = frames
                    .checked_add(1)
                    .ok_or(ClipDecodeError::Limit("clip frame count overflow"))?;
                if *frames > limits.max_frames {
                    return Err(ClipDecodeError::Limit(
                        "clip frame count exceeds max_frames",
                    ));
                }
                let decoded = DecodedClipFrame {
                    index: *frames - 1,
                    pts: frame.pts,
                    color: color.unwrap_or(ColorDescription {
                        primaries: Primaries::Unspecified,
                        transfer: Transfer::Unspecified,
                        matrix: Matrix::Unspecified,
                        range: Range::Unspecified,
                        chroma_siting: ChromaSiting::Unspecified,
                    }),
                    time_base_num,
                    time_base_den,
                    width,
                    height,
                    planes,
                    plane_dimensions,
                    bit_depth,
                };
                sink(&decoded).map_err(|error| ClipDecodeError::Sink(error.to_string()))?;
                *output_width = width;
            }
            Ok(_) => {
                return Err(ClipDecodeError::Unsupported(
                    "clip decoder produced a non-video frame".into(),
                ));
            }
            Err(OxideavError::NeedMore | OxideavError::Eof) => return Ok(()),
            Err(error) => return Err(map_decoder_error(error)),
        }
    }
}

#[cfg(test)]
mod color_metadata_tests {
    use super::*;
    use oxideav_core::{
        ColorPrimaries, ColorRange, ColorSignal, MatrixCoefficients, TransferCharacteristics,
    };

    #[test]
    fn source_signal_maps_bt709_limited_and_preserves_unsupported_code_points() {
        let supported = color_description_from_signal(ColorSignal::new(
            ColorRange::Limited,
            ColorPrimaries::BT709,
            TransferCharacteristics::BT709,
            MatrixCoefficients::BT709,
        ));
        assert_eq!(supported.primaries, Primaries::Bt709);
        assert_eq!(supported.transfer, Transfer::Bt709);
        assert_eq!(supported.matrix, Matrix::Bt709);
        assert_eq!(supported.range, Range::Limited);
        assert_eq!(supported.chroma_siting, ChromaSiting::Unspecified);

        let unsupported = color_description_from_signal(ColorSignal::new(
            ColorRange::Full,
            ColorPrimaries::BT2020,
            TransferCharacteristics::SMPTE_ST2084,
            MatrixCoefficients::BT2020_NCL,
        ));
        assert_eq!(unsupported.primaries, Primaries::Other(9));
        assert_eq!(unsupported.transfer, Transfer::Other(16));
        assert!(!matches!(unsupported.matrix, Matrix::Bt709));
        assert_eq!(unsupported.range, Range::Full);
    }
}
