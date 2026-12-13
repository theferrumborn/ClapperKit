//! Incremental, bounded AV1-in-MP4 frame cursor.
//!
//! The eager `decode_av1_mp4*` entry points remain for small bounded probes and
//! tests. This cursor lets a host decode one frame at a time and rewind by
//! reopening the retained byte snapshot, so a project provider can serve long
//! clips without retaining every decoded picture.

use std::io::Cursor;
use std::sync::Arc;

use oxideav_core::{
    CodecParameters, Decoder, Demuxer, Error as OxideavError, Frame, MediaType, PixelFormat,
    ReadSeek, RuntimeContext,
};
use oxideav_mp4::demux::{
    DemuxLimits, IlocBudget, Mp4Demuxer, SamplePtsGrid, open_typed_with_csgp_work_budget,
};
use rve_render::ClipFrameMemoryBudget;

use crate::clip_color::{ChromaSiting, ColorDescription, Matrix, Primaries, Range, Transfer};
use crate::clip_decode::{
    ClipDecodeError, ClipDecodeLimits, ClipFrameMemoryReserver, DecodedClipFrame,
    admit_visible_frame, color_description_from_signal, copy_visible_planes, direct_frame_reserver,
    make_budgeted_decoder, map_decoder_error, reserve_frame_payload,
};

/// Stable stream facts available before decoding the first picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipStreamMetadata {
    pub width: u32,
    pub height: u32,
    pub time_base_num: i64,
    pub time_base_den: i64,
    pub duration: Option<i64>,
    pub frame_rate_num: Option<i64>,
    pub frame_rate_den: Option<i64>,
    /// `tkhd` transform matrix `{a,b,u,c,d,v,x,y,w}` when a track header exists.
    pub track_matrix: Option<[i32; 9]>,
    /// First presentation timestamp declared by the container, when known.
    pub start_time: Option<i64>,
    /// Number of edit-list entries for the selected stream.
    pub edit_list_entries: u64,
    /// Number of container samples for the selected AV1 stream.
    pub sample_count: Option<u64>,
    /// Uniform sample duration in time-base ticks, when every sample agrees.
    pub sample_duration: Option<i64>,
    /// False when the decoder-visible samples do not all share one duration.
    pub sample_durations_uniform: bool,
    /// Container audio streams beside the selected AV1 video stream.
    pub audio_stream_count: u64,
    /// Every other stream beside the selected AV1 video stream.
    pub non_video_stream_count: u64,
    /// Source sample bit depth (8 or 10); 10-bit planes are little-endian u16.
    pub bit_depth: u8,
}

/// One incremental decoder over an immutable MP4 byte snapshot.
pub struct ClipFrameCursor {
    bytes: Arc<[u8]>,
    limits: ClipDecodeLimits,
    frame_budget: ClipFrameMemoryBudget,
    reference_budget: ClipFrameMemoryBudget,
    frame_reserve: ClipFrameMemoryReserver,
    demux: Mp4Demuxer,
    decoder: Option<Box<dyn Decoder>>,
    params: CodecParameters,
    stream_index: u32,
    metadata: ClipStreamMetadata,
    color: Option<ColorDescription>,
    packets: u64,
    frames: u64,
    total_packet_bytes: u64,
    eof: bool,
    flushed: bool,
}

impl ClipFrameCursor {
    /// Open the first exactly-one-AV1-YUV420P stream and prepare its decoder.
    pub fn new(bytes: Arc<[u8]>, limits: &ClipDecodeLimits) -> Result<Self, ClipDecodeError> {
        Self::new_with_memory_budgets(
            bytes,
            limits,
            ClipFrameMemoryBudget::new(limits.max_total_frame_bytes),
            ClipFrameMemoryBudget::new(limits.max_reference_frame_bytes),
        )
    }

    /// Open with caller-shared pools; rewind and seek retain those same pools.
    pub fn new_with_memory_budgets(
        bytes: Arc<[u8]>,
        limits: &ClipDecodeLimits,
        frame_budget: ClipFrameMemoryBudget,
        reference_budget: ClipFrameMemoryBudget,
    ) -> Result<Self, ClipDecodeError> {
        let reserve = direct_frame_reserver(frame_budget.clone());
        Self::new_with_memory_budgets_and_reserver(
            bytes,
            limits,
            frame_budget,
            reference_budget,
            reserve,
        )
    }

    /// A trusted caller may reclaim its shared caches before retrying reservation.
    /// The callback must reserve from `frame_budget` and return that lease.
    pub fn new_with_memory_budgets_and_reserver(
        bytes: Arc<[u8]>,
        limits: &ClipDecodeLimits,
        frame_budget: ClipFrameMemoryBudget,
        reference_budget: ClipFrameMemoryBudget,
        frame_reserve: ClipFrameMemoryReserver,
    ) -> Result<Self, ClipDecodeError> {
        validate_limits(limits)?;
        if frame_budget.limit_bytes() > limits.max_total_frame_bytes
            || reference_budget.limit_bytes() > limits.max_reference_frame_bytes
        {
            return Err(ClipDecodeError::Limit(
                "shared clip pool exceeds its configured limit",
            ));
        }
        if bytes.len() as u64 > limits.max_input_bytes {
            return Err(ClipDecodeError::Limit(
                "input snapshot exceeds max_input_bytes",
            ));
        }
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
        let input: Box<dyn ReadSeek> = Box::new(Cursor::new(bytes.clone()));
        let demux = open_typed_with_csgp_work_budget(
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
        let stream = &video_streams[0];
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
        admit_visible_frame(width, height, bit_depth, limits.max_frame_bytes)?;
        // Count any streams the clip policy does not currently decode.
        let audio_stream_count = demux
            .streams()
            .iter()
            .filter(|candidate| candidate.params.media_type == MediaType::Audio)
            .count() as u64;
        let non_video_stream_count = demux.streams().len().saturating_sub(1) as u64;
        // Container sample metadata supports pre-decode range/frame-rate checks.
        let start_time = stream.start_time;
        let track_matrix = demux.track_header(stream.index).map(|header| header.matrix);
        let edit_list_entries = demux.edit_list(stream.index).len() as u64;
        // Summary avoids duplicating and sorting the full sample index.
        let (sample_count, sample_duration, sample_durations_uniform) =
            demux.sample_duration_summary(stream.index);
        let sample_count = Some(
            u64::try_from(sample_count)
                .map_err(|_| ClipDecodeError::Limit("clip sample count overflow"))?,
        );
        let decoder = make_budgeted_decoder(&stream.params, limits, &reference_budget)?;
        let frame_rate_num = stream.params.frame_rate.map(|rate| rate.num);
        let frame_rate_den = stream.params.frame_rate.map(|rate| rate.den);
        Ok(Self {
            bytes,
            limits: *limits,
            frame_budget,
            reference_budget,
            frame_reserve,
            demux,
            decoder: Some(decoder),
            params: stream.params.clone(),
            stream_index: stream.index,
            color: None,
            metadata: ClipStreamMetadata {
                width,
                height,
                bit_depth,
                time_base_num: stream.time_base.num(),
                time_base_den: stream.time_base.den(),
                duration: stream.duration,
                frame_rate_num,
                frame_rate_den,
                track_matrix,
                start_time,
                edit_list_entries,
                sample_count,
                sample_duration,
                sample_durations_uniform,
                audio_stream_count,
                non_video_stream_count,
            },
            packets: 0,
            frames: 0,
            total_packet_bytes: 0,
            eof: false,
            flushed: false,
        })
    }

    pub fn metadata(&self) -> ClipStreamMetadata {
        self.metadata
    }

    /// Inspect packet PTS order without allocating or changing the demux cursor.
    pub fn packet_pts_are_nondecreasing(
        &self,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<bool, ClipDecodeError> {
        self.demux
            .sample_pts_are_nondecreasing(self.stream_index, cancelled)
            .ok_or(ClipDecodeError::Cancelled)
    }

    /// Check the container PTS grid without reading packets or decoding frames.
    ///
    /// Decode order can differ from presentation order. A valid container grid
    /// alone does not guarantee that later decoded frames carry those timestamps.
    pub fn validate_uniform_presentation_grid(
        &self,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<bool, ClipDecodeError> {
        if !self.metadata.sample_durations_uniform {
            return Err(ClipDecodeError::Unsupported(
                "clip sample durations are not uniform".into(),
            ));
        }
        let count = self
            .metadata
            .sample_count
            .filter(|count| *count > 0)
            .ok_or_else(|| ClipDecodeError::Unsupported("clip has no declared samples".into()))?;
        if count > self.limits.max_packets {
            return Err(ClipDecodeError::Limit(
                "clip sample count exceeds max_packets",
            ));
        }
        let count = usize::try_from(count)
            .map_err(|_| ClipDecodeError::Limit("clip sample count exceeds address space"))?;
        let duration = self
            .metadata
            .sample_duration
            .filter(|duration| *duration > 0)
            .ok_or_else(|| {
                ClipDecodeError::Unsupported("clip has no uniform sample duration".into())
            })?;
        match self
            .demux
            .sample_pts_are_uniform_grid(self.stream_index, count, duration, cancelled)
            .map_err(|error| ClipDecodeError::Container(error.to_string()))?
        {
            Some(SamplePtsGrid::Ordered) => Ok(true),
            Some(SamplePtsGrid::Reordered) => Ok(false),
            Some(SamplePtsGrid::Invalid) => Err(ClipDecodeError::Unsupported(
                "clip packet presentation timestamps do not form a uniform zero-based grid".into(),
            )),
            None => Err(ClipDecodeError::Cancelled),
        }
    }

    pub fn packets_read(&self) -> u64 {
        self.packets
    }

    pub fn frames_read(&self) -> u64 {
        self.frames
    }

    /// Rewind by reopening the retained immutable byte snapshot.
    pub fn rewind(&mut self) -> Result<(), ClipDecodeError> {
        *self = Self::new_with_memory_budgets_and_reserver(
            self.bytes.clone(),
            &self.limits,
            self.frame_budget.clone(),
            self.reference_budget.clone(),
            self.frame_reserve.clone(),
        )?;
        Ok(())
    }

    /// Reopen the input while keeping the existing packet, frame and byte work charges.
    pub fn rewind_preserving_work(&mut self) -> Result<(), ClipDecodeError> {
        let packets = self.packets;
        let frames = self.frames;
        let total_packet_bytes = self.total_packet_bytes;
        self.rewind()?;
        self.packets = packets;
        self.frames = frames;
        self.total_packet_bytes = total_packet_bytes;
        Ok(())
    }

    /// Decode the first picture, then rewind to the initial state.
    ///
    /// Hosts use this to validate stream-level metadata (for example the
    /// decoded colour description) before publishing a long-lived provider.
    /// A failed rewind leaves the decoder released; callers must rewind again
    /// or discard the cursor before continuing with it.
    pub fn probe_first_frame(
        &mut self,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Option<DecodedClipFrame>, ClipDecodeError> {
        let frame = self.next_frame(cancelled)?;
        // The returned YUV copy owns its lease; release old reference planes before decoder recreation.
        self.release_decoder();
        self.rewind()?;
        Ok(frame)
    }

    /// Seek to the nearest keyframe at or before a native time-base timestamp.
    ///
    /// The decoder is recreated and the cursor continues from that keyframe;
    /// cumulative packet/frame counters are retained for bounded-work checks.
    /// Returns the actual keyframe timestamp.
    pub fn seek_to_pts(&mut self, pts: i64) -> Result<i64, ClipDecodeError> {
        // Decoder construction can fail on budget pressure; leave the demux cursor
        // untouched in that case, rather than pairing old decoder state with a new seek.
        let decoder = make_budgeted_decoder(&self.params, &self.limits, &self.reference_budget)?;
        let actual = self
            .demux
            .seek_to(self.stream_index, pts)
            .map_err(|error| ClipDecodeError::Container(error.to_string()))?;
        self.decoder = Some(decoder);
        self.eof = false;
        self.flushed = false;
        Ok(actual)
    }

    /// Release retained decoder resources without resetting demux work counters.
    /// The next decode requires a successful seek, which recreates the decoder.
    pub fn release_decoder(&mut self) {
        self.decoder = None;
    }

    /// Return the next shown picture, enforcing every packet/frame budget.
    pub fn next_frame(
        &mut self,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Option<DecodedClipFrame>, ClipDecodeError> {
        loop {
            if cancelled() {
                return Err(ClipDecodeError::Cancelled);
            }
            if let Some(frame) = self.pull_frame()? {
                self.frames = self
                    .frames
                    .checked_add(1)
                    .ok_or(ClipDecodeError::Limit("clip frame count overflow"))?;
                if self.frames > self.limits.max_frames {
                    return Err(ClipDecodeError::Limit(
                        "clip frame count exceeds max_frames",
                    ));
                }
                return Ok(Some(frame));
            }
            if self.flushed {
                return Ok(None);
            }
            if self.eof {
                self.decoder
                    .as_mut()
                    .ok_or(ClipDecodeError::Limit(
                        "clip decoder was released; seek before decoding",
                    ))?
                    .flush()
                    .map_err(map_decoder_error)?;
                self.flushed = true;
                continue;
            }
            // Reserve before the demuxer advances or allocates the packet payload.
            let _packet_lease = self
                .demux
                .next_packet_size()
                .map(|size| {
                    reserve_frame_payload(&self.frame_reserve, &self.frame_budget, u64::from(size))
                })
                .transpose()?;
            match self.demux.next_packet() {
                Ok(packet) if packet.stream_index == self.stream_index => {
                    self.packets = self
                        .packets
                        .checked_add(1)
                        .ok_or(ClipDecodeError::Limit("clip packet count overflow"))?;
                    if self.packets > self.limits.max_packets {
                        return Err(ClipDecodeError::Limit(
                            "clip packet count exceeds max_packets",
                        ));
                    }
                    let packet_bytes = packet.data.len() as u64;
                    if packet_bytes > self.limits.max_packet_bytes {
                        return Err(ClipDecodeError::Limit(
                            "clip packet exceeds max_packet_bytes",
                        ));
                    }
                    self.total_packet_bytes = self
                        .total_packet_bytes
                        .checked_add(packet_bytes)
                        .ok_or(ClipDecodeError::Limit("clip packet byte count overflow"))?;
                    if self.total_packet_bytes > self.limits.max_total_packet_bytes {
                        return Err(ClipDecodeError::Limit(
                            "clip packet bytes exceed max_total_packet_bytes",
                        ));
                    }
                    self.decoder
                        .as_mut()
                        .ok_or(ClipDecodeError::Limit(
                            "clip decoder was released; seek before decoding",
                        ))?
                        .send_packet(&packet)
                        .map_err(map_decoder_error)?;
                }
                Ok(_) => {}
                Err(OxideavError::Eof) => {
                    self.eof = true;
                }
                Err(error) => {
                    return Err(ClipDecodeError::Container(error.to_string()));
                }
            }
        }
    }

    fn pull_frame(&mut self) -> Result<Option<DecodedClipFrame>, ClipDecodeError> {
        let decoder = self.decoder.as_mut().ok_or(ClipDecodeError::Limit(
            "clip decoder was released; seek before decoding",
        ))?;
        match decoder.receive_frame() {
            Ok(Frame::Video(frame)) => {
                if let Some(params) = decoder.output_params() {
                    let description = color_description_from_signal(params.color_signal);
                    if self.color.is_some_and(|previous| previous != description) {
                        return Err(ClipDecodeError::Unsupported(
                            "clip output colour description changes mid-stream".into(),
                        ));
                    }
                    self.color = Some(description);
                    if params.width != Some(self.metadata.width) {
                        return Err(ClipDecodeError::Unsupported(
                            "clip output width changes mid-stream".into(),
                        ));
                    }
                    if params.height != Some(self.metadata.height) {
                        return Err(ClipDecodeError::Unsupported(
                            "clip output height changes mid-stream".into(),
                        ));
                    }
                    let expected_pixel_format = if self.metadata.bit_depth == 10 {
                        PixelFormat::Yuv420P10Le
                    } else {
                        PixelFormat::Yuv420P
                    };
                    if params.pixel_format != Some(expected_pixel_format) {
                        return Err(ClipDecodeError::Unsupported(
                            "clip output pixel format changes mid-stream".into(),
                        ));
                    }
                }
                let width = self.metadata.width;
                let height = self.metadata.height;
                let (planes, plane_dimensions) = copy_visible_planes(
                    &frame,
                    width,
                    height,
                    self.metadata.bit_depth,
                    self.limits.max_frame_bytes,
                    &self.frame_reserve,
                    &self.frame_budget,
                )?;
                Ok(Some(DecodedClipFrame {
                    index: self.frames,
                    pts: frame.pts,
                    color: self.color.unwrap_or(ColorDescription {
                        primaries: Primaries::Unspecified,
                        transfer: Transfer::Unspecified,
                        matrix: Matrix::Unspecified,
                        range: Range::Unspecified,
                        chroma_siting: ChromaSiting::Unspecified,
                    }),
                    time_base_num: self.metadata.time_base_num,
                    time_base_den: self.metadata.time_base_den,
                    width,
                    height,
                    planes,
                    plane_dimensions,
                    bit_depth: self.metadata.bit_depth,
                }))
            }
            Ok(_) => Err(ClipDecodeError::Unsupported(
                "clip decoder produced a non-video frame".into(),
            )),
            Err(OxideavError::NeedMore | OxideavError::Eof) => Ok(None),
            Err(error) => Err(map_decoder_error(error)),
        }
    }
}

fn validate_limits(limits: &ClipDecodeLimits) -> Result<(), ClipDecodeError> {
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
    Ok(())
}
