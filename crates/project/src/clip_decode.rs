//! Optional bounded decoding of Scene24 clip assets into renderer snapshots.
//!
//! The decoder adapter and color conversion live in `rve-media`; this module
//! binds them to project capture, scene content and the renderer's
//! `ClipFrameProvider` contract. It is compiled only with the `clip-decode`
//! feature, so the default engine never links a decoder. Frames are decoded
//! incrementally by a retained cursor, not eagerly for the whole clip.

use std::collections::VecDeque;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, Weak};

use rve_media::clip_color::{
    ChromaPolicy, ChromaSiting, ColorDescription, ColorLimits, Matrix, Plane, Primaries, Range,
    Transfer, Yuv420, yuv420_to_srgb_rgba,
};
use rve_media::clip_cursor::{ClipFrameCursor, ClipStreamMetadata};
use rve_media::clip_decode::{
    ClipDecodeError, ClipDecodeLimits, ClipFrameMemoryReserver, DecodedClipFrame,
    reserve_frame_payload,
};
use rve_render::{
    ClipFrameMemoryBudget, ClipFrameMemoryLease, ClipFrameProvider, ClipFrameSnapshot,
};
use rve_scene::{AssetKind, Content, FrameRate, Layer, ResourceLimits, Scene};

use crate::ProjectError;

/// Per-picture output bound; the renderer independently caps a frame at 256 MiB.
const MAX_SNAPSHOT_BYTES: u64 = 256 * 1024 * 1024;
/// Source-codec admission bounds for this first path.
const MAX_CLIP_WIDTH: u32 = 4096;
const MAX_CLIP_HEIGHT: u32 = 2304;
const MAX_CLIP_FRAMES: u64 = 100_000;
/// Small decoded-frame cache avoids re-decoding repeated target frames.
const MAX_CACHED_FRAMES: usize = 8;

/// One authored clip source range, independent of decode order.
struct ClipContentSpec {
    asset: String,
    source_fps: FrameRate,
    source_start_frame: u64,
    source_frames: u64,
}

fn clip_content_specs(scene: &Scene) -> Vec<ClipContentSpec> {
    fn collect(layers: &[Layer], specs: &mut Vec<ClipContentSpec>) {
        for layer in layers {
            if let Content::VideoClip {
                asset,
                source_fps,
                source_start_frame,
                source_frames,
                ..
            } = &layer.content
            {
                specs.push(ClipContentSpec {
                    asset: asset.clone(),
                    source_fps: *source_fps,
                    source_start_frame: *source_start_frame,
                    source_frames: *source_frames,
                });
            }
        }
    }
    let mut specs = Vec::new();
    collect(&scene.layers, &mut specs);
    for definition in &scene.compositions {
        collect(&definition.layers, &mut specs);
    }
    specs
}

fn same_rational(left_pts: i64, left_den: i64, right_pts: i64, right_den: i64) -> bool {
    i128::from(left_pts) * i128::from(right_den) == i128::from(right_pts) * i128::from(left_den)
}

fn time_less(left_pts: i64, left_den: i64, right_pts: i64, right_den: i64) -> bool {
    i128::from(left_pts) * i128::from(right_den) < i128::from(right_pts) * i128::from(left_den)
}

struct StreamState {
    cursor: ClipFrameCursor,
    last_decoded: Option<(i64, i64)>,
    // A cached future frame can be delivered without advancing the decoder cursor.
    last_delivered: Option<(i64, i64)>,
}

// All clip providers in the project share an eviction order.
type SharedFrameCache = Arc<Mutex<VecDeque<(blake3::Hash, ClipFrameSnapshot)>>>;
type SharedStreamStates = Arc<Mutex<Vec<Weak<Mutex<StreamState>>>>>;

/// One project's native providers retain the same pools across captured snapshots.
#[derive(Clone)]
pub(crate) struct NativeClipContext {
    frame_budget: ClipFrameMemoryBudget,
    reference_budget: ClipFrameMemoryBudget,
    frame_reserve: ClipFrameMemoryReserver,
    frame_cache: SharedFrameCache,
    stream_states: SharedStreamStates,
}

impl std::fmt::Debug for NativeClipContext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NativeClipContext")
            .field("frame_budget", &self.frame_budget)
            .field("reference_budget", &self.reference_budget)
            .finish_non_exhaustive()
    }
}

/// Exact source facts needed for an authored clip; this is not a full decode.
pub(crate) struct NativeClipMetadata {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) source_fps: FrameRate,
    pub(crate) sample_count: u64,
}

impl NativeClipContext {
    pub(crate) fn new(limits: &ResourceLimits) -> Self {
        let (frame_budget, reference_budget) = crate::animated_sources::pools(
            limits.max_clip_frame_bytes,
            limits.max_clip_reference_bytes,
        );
        Self::from_pools(frame_budget, reference_budget)
    }

    pub(crate) fn from_pools(
        frame_budget: ClipFrameMemoryBudget,
        reference_budget: ClipFrameMemoryBudget,
    ) -> Self {
        let frame_cache: SharedFrameCache = Arc::new(Mutex::new(VecDeque::new()));
        let stream_states: SharedStreamStates = Arc::new(Mutex::new(Vec::new()));
        let frame_reserve: ClipFrameMemoryReserver = {
            let budget = frame_budget.clone();
            let cache = frame_cache.clone();
            Arc::new(move |bytes| reserve_frame_memory(&budget, &cache, bytes))
        };
        Self {
            frame_budget,
            reference_budget,
            frame_reserve,
            frame_cache,
            stream_states,
        }
    }

    /// A new clip and its metadata come from the same captured immutable bytes.
    pub(crate) fn admit_clip(
        &self,
        asset_id: &str,
        bytes: Arc<[u8]>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(Arc<dyn ClipFrameProvider>, NativeClipMetadata), ProjectError> {
        let (provider, metadata) = self.open_clip(asset_id, bytes, &[], true, cancelled)?;
        let metadata =
            metadata.ok_or_else(|| ProjectError::Invalid("clip metadata unavailable".into()))?;
        Ok((provider, metadata))
    }

    fn reclaim_idle_decoders(&self) -> Result<(), ProjectError> {
        // Never wait for a peer state lock or retain the registry lock during decoder destruction.
        let states = self
            .stream_states
            .lock()
            .map_err(|_| ProjectError::Invalid("clip stream registry is poisoned".into()))?
            .iter()
            .filter_map(Weak::upgrade)
            .collect::<Vec<_>>();
        for peer in states {
            if let Ok(mut state) = peer.try_lock() {
                state.cursor.release_decoder();
                state.last_decoded = None;
                state.last_delivered = None;
            };
        }
        Ok(())
    }
}

fn reserve_frame_memory(
    budget: &ClipFrameMemoryBudget,
    cache: &SharedFrameCache,
    bytes: u64,
) -> Result<ClipFrameMemoryLease, &'static str> {
    if bytes > budget.limit_bytes() {
        return Err("clip allocation exceeds the shared frame memory limit");
    }
    // Lock order is provider state -> cache; no provider state is locked here.
    let mut cache = cache.lock().map_err(|_| "clip frame cache is poisoned")?;
    loop {
        match budget.try_reserve(bytes) {
            Ok(lease) => return Ok(lease),
            Err(error) => match cache.pop_front() {
                Some(evicted) => drop(evicted),
                None => return Err(error),
            },
        }
    }
}

/// A long-form-safe provider that advances a retained cursor and rewinds on drift.
struct StreamingClipProvider {
    identity: blake3::Hash,
    /// Positive container ticks per second; validated as a 1/ticks time base.
    native_timescale: i64,
    /// Uniform sample duration in native ticks, when the container declares it.
    sample_duration: Option<i64>,
    /// Display orientation applied after YUV-to-RGBA conversion.
    orientation: ClipOrientation,
    /// Packet PTS can be reordered even when their presentation grid is uniform.
    unordered_pts: bool,
    // All native clip providers from one project share this conversion/frame pool.
    frame_budget: ClipFrameMemoryBudget,
    reference_budget: ClipFrameMemoryBudget,
    frame_reserve: ClipFrameMemoryReserver,
    frame_cache: SharedFrameCache,
    state: Arc<Mutex<StreamState>>,
    stream_states: SharedStreamStates,
}

impl StreamingClipProvider {
    fn rewind_for_search(
        &self,
        state: &mut StreamState,
        retried_pressure: &mut bool,
    ) -> Result<(), String> {
        // Drop this decoder first, so reopening does not retain its old reference planes.
        state.cursor.release_decoder();
        state.last_decoded = None;
        state.last_delivered = None;
        match state.cursor.rewind_preserving_work() {
            Ok(()) => Ok(()),
            Err(ClipDecodeError::ReferenceMemoryBudget) if !*retried_pressure => {
                *retried_pressure = true;
                self.reclaim_idle_decoders(state)?;
                state
                    .cursor
                    .rewind_preserving_work()
                    .map_err(|error| format!("clip reference-budget rewind retry failed: {error}"))
            }
            Err(error) => Err(format!("clip rewind failed: {error}")),
        }
    }

    fn reclaim_idle_decoders(&self, own: &mut StreamState) -> Result<(), String> {
        own.cursor.release_decoder();
        own.last_decoded = None;
        own.last_delivered = None;
        // Do not retain the registry lock while dropping decoders or taking peer locks.
        let states = self
            .stream_states
            .lock()
            .map_err(|_| "clip stream registry is poisoned".to_string())?
            .iter()
            .filter_map(Weak::upgrade)
            .collect::<Vec<_>>();
        for peer in states {
            if Arc::ptr_eq(&peer, &self.state) {
                continue;
            }
            // Concurrent providers must never wait for one another's state locks.
            if let Ok(mut peer) = peer.try_lock() {
                peer.cursor.release_decoder();
                peer.last_decoded = None;
                peer.last_delivered = None;
            };
        }
        Ok(())
    }

    fn store_frame(
        &self,
        snapshot: &ClipFrameSnapshot,
        protect_from: Option<(i64, i64)>,
    ) -> Result<(), String> {
        let mut cache = self
            .frame_cache
            .lock()
            .map_err(|_| "clip frame cache is poisoned".to_string())?;
        if cache.iter().any(|(id, cached)| {
            *id == self.identity
                && same_rational(
                    cached.pts(),
                    i64::from(cached.timescale().get()),
                    snapshot.pts(),
                    i64::from(snapshot.timescale().get()),
                )
        }) {
            return Ok(());
        }
        // Bound the shared queue itself, including entries from providers retained only by history.
        while cache.len() >= MAX_CACHED_FRAMES {
            // Prefetch may replace only this source's past; a required target uses global FIFO.
            let victim = match protect_from {
                None => Some(0),
                Some((pts, den)) => cache.iter().position(|(id, cached)| {
                    *id == self.identity
                        && time_less(cached.pts(), i64::from(cached.timescale().get()), pts, den)
                }),
            };
            let Some(index) = victim else { return Ok(()) };
            cache.remove(index);
        }
        cache.push_back((self.identity, snapshot.clone()));
        Ok(())
    }

    fn try_cache_future(&self, frame: &DecodedClipFrame, requested_pts: i64, requested_den: i64) {
        // Optional pressure never evicts to reserve space or fails the current request.
        let Ok(required) = conversion_reservation(frame, self.orientation) else {
            return;
        };
        let Ok(lease) = self.frame_budget.try_reserve(required) else {
            return;
        };
        if let Ok(snapshot) = frame_to_snapshot(frame, self.orientation, lease) {
            let _ = self.store_frame(&snapshot, Some((requested_pts, requested_den)));
        }
    }
}

impl ClipFrameProvider for StreamingClipProvider {
    fn identity(&self) -> blake3::Hash {
        self.identity
    }

    fn resident_bytes(&self) -> u64 {
        self.frame_cache
            .lock()
            .map(|cache| {
                cache
                    .iter()
                    .filter(|(id, _)| *id == self.identity)
                    .try_fold(0_u64, |sum, (_, frame)| {
                        sum.checked_add(frame.rgba().len() as u64)?
                            .checked_add(std::mem::size_of::<ClipFrameSnapshot>() as u64)
                    })
                    .unwrap_or(u64::MAX)
            })
            .unwrap_or(u64::MAX)
    }

    fn frame_memory_budget(&self) -> Option<ClipFrameMemoryBudget> {
        Some(self.frame_budget.clone())
    }

    fn decoder_reference_memory_budget(&self) -> Option<ClipFrameMemoryBudget> {
        Some(self.reference_budget.clone())
    }

    fn frame_at(
        &self,
        pts: i64,
        timescale: NonZeroU32,
    ) -> Result<Option<ClipFrameSnapshot>, String> {
        let requested_den = i64::from(timescale.get());
        if requested_den <= 0 {
            return Err("requested clip timescale is zero".into());
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| "clip provider state is poisoned".to_string())?;
        let cached = {
            let cache = self
                .frame_cache
                .lock()
                .map_err(|_| "clip frame cache is poisoned".to_string())?;
            cache
                .iter()
                .find(|(id, snapshot)| {
                    *id == self.identity
                        && same_rational(
                            snapshot.pts(),
                            i64::from(snapshot.timescale().get()),
                            pts,
                            requested_den,
                        )
                })
                .map(|(_, snapshot)| snapshot.clone())
        };
        if let Some(snapshot) = cached {
            if self.unordered_pts {
                // Sequential presentation can advance through a prefetched frame without seeking.
                state.last_delivered =
                    Some((snapshot.pts(), i64::from(snapshot.timescale().get())));
            }
            return Ok(Some(snapshot));
        }
        // Convert the requested rational time into an exact native timestamp.
        let scaled = i128::from(pts)
            .checked_mul(i128::from(self.native_timescale))
            .ok_or_else(|| "requested clip timestamp overflows".to_string())?;
        let divisor = i128::from(requested_den);
        if scaled % divisor != 0 {
            return Err("requested clip time is not representable in the source time base".into());
        }
        let target_native = i64::try_from(scaled / divisor)
            .map_err(|_| "requested clip timestamp is out of range".to_string())?;

        // Advance sequentially for the next expected frame; seek for backwards
        // and non-adjacent requests. Fall back to a full rewind if the container
        // cannot seek.
        let progress = if self.unordered_pts {
            state.last_delivered.or(state.last_decoded)
        } else {
            state.last_decoded
        };
        let expected_next = progress.and_then(|(last_pts, last_den)| {
            if last_den != self.native_timescale {
                return None;
            }
            self.sample_duration
                .and_then(|duration| last_pts.checked_add(duration))
        });
        let seek = match progress {
            None => true,
            Some((last_pts, last_den)) => {
                !time_less(last_pts, last_den, target_native, self.native_timescale)
                    || (expected_next.is_some_and(|next| target_native != next)
                        && !time_less(target_native, self.native_timescale, last_pts, last_den))
            }
        };
        let mut retried_reference_pressure = false;
        let mut restarted_for_reordering = false;
        if seek {
            // A failed seek must not leave a stale sequential-decode marker.
            state.last_decoded = None;
            state.last_delivered = None;
            let seek_result = state.cursor.seek_to_pts(target_native);
            if let Err(error) = seek_result {
                if matches!(&error, ClipDecodeError::ReferenceMemoryBudget) {
                    retried_reference_pressure = true;
                    self.reclaim_idle_decoders(&mut state)?;
                    if let Err(cause) = state.cursor.seek_to_pts(target_native) {
                        if self.unordered_pts
                            && !matches!(&cause, ClipDecodeError::ReferenceMemoryBudget)
                        {
                            self.rewind_for_search(&mut state, &mut retried_reference_pressure)?;
                            restarted_for_reordering = true;
                        } else {
                            return Err(format!(
                                "clip reference-budget seek retry failed: {cause}"
                            ));
                        }
                    }
                } else {
                    if self.unordered_pts {
                        self.rewind_for_search(&mut state, &mut retried_reference_pressure)?;
                        restarted_for_reordering = true;
                    } else {
                        state.cursor.rewind_preserving_work().map_err(|cause| {
                            format!("clip rewind failed after seek error {error}: {cause}")
                        })?;
                    }
                }
            }
            state.last_decoded = None;
            state.last_delivered = None;
            // Only this source's frames are invalidated by a seek.
            self.frame_cache
                .lock()
                .map_err(|_| "clip frame cache is poisoned".to_string())?
                .retain(|(id, _)| *id != self.identity);
        }
        loop {
            let frame = match state.cursor.next_frame(&mut || false) {
                Ok(frame) => frame,
                Err(error) => {
                    // A failed plane admission may have consumed decoder output.
                    // Force the next cache miss to seek rather than skip this frame.
                    state.last_decoded = None;
                    state.last_delivered = None;
                    if !retried_reference_pressure
                        && matches!(&error, ClipDecodeError::ReferenceMemoryBudget)
                    {
                        retried_reference_pressure = true;
                        self.reclaim_idle_decoders(&mut state)?;
                        // Seeking recreates only this decoder and preserves work counters.
                        if let Err(cause) = state.cursor.seek_to_pts(target_native) {
                            if self.unordered_pts
                                && !restarted_for_reordering
                                && !matches!(&cause, ClipDecodeError::ReferenceMemoryBudget)
                            {
                                self.rewind_for_search(
                                    &mut state,
                                    &mut retried_reference_pressure,
                                )?;
                                restarted_for_reordering = true;
                            } else {
                                return Err(format!(
                                    "clip reference-budget retry seek failed: {cause}"
                                ));
                            }
                        }
                        continue;
                    }
                    return Err(format!("clip decode failed: {error}"));
                }
            };
            let Some(frame) = frame else {
                if self.unordered_pts && !restarted_for_reordering {
                    // A keyframe seek or earlier discarded future frame may have passed the target.
                    restarted_for_reordering = true;
                    self.rewind_for_search(&mut state, &mut retried_reference_pressure)?;
                    continue;
                }
                state.last_decoded = None;
                state.last_delivered = None;
                return Err("requested clip source timestamp is not present".into());
            };
            let actual_pts = frame
                .pts
                .ok_or_else(|| "decoded clip frame has no presentation timestamp".to_string())?;
            let actual_den = frame.time_base_den;
            state.last_decoded = Some((actual_pts, actual_den));
            if same_rational(actual_pts, actual_den, pts, requested_den) {
                // Reserve conversion buffers before allocating them. Eviction only
                // releases bytes when no prepared frame still holds the pixels.
                let required = conversion_reservation(&frame, self.orientation)?;
                let lease =
                    reserve_frame_payload(&self.frame_reserve, &self.frame_budget, required)
                        .map_err(|error| format!("clip conversion admission failed: {error}"))?;
                let snapshot = frame_to_snapshot(&frame, self.orientation, lease)?;
                self.store_frame(&snapshot, None)?;
                state.last_delivered = Some((actual_pts, actual_den));
                return Ok(Some(snapshot));
            }
            if self.unordered_pts && time_less(pts, requested_den, actual_pts, actual_den) {
                self.try_cache_future(&frame, pts, requested_den);
            }
            if !self.unordered_pts && !time_less(actual_pts, actual_den, pts, requested_den) {
                return Err("requested clip source timestamp is not present".into());
            }
        }
    }
}

const IDENTITY_TRACK_MATRIX: [i32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClipOrientation {
    None,
    /// MP4 `[0,-1,0,1,0,0]`: display turns the stored picture counterclockwise.
    CounterClockwise90,
    Rotate180,
    /// MP4 `[0,1,0,-1,0,0]`: display turns the stored picture clockwise.
    Clockwise90,
    /// MP4 `[-1,0,0,0,1,0]`: horizontal mirror.
    MirrorHorizontal,
    /// MP4 `[1,0,0,0,-1,0]`: vertical mirror.
    MirrorVertical,
    /// MP4 `[0,1,0,1,0,0]`: transpose across the main diagonal.
    Transpose,
    /// MP4 `[0,-1,0,-1,0,0]`: transpose across the anti-diagonal.
    AntiTranspose,
}

fn classify_orientation(
    asset: &str,
    metadata: rve_media::clip_cursor::ClipStreamMetadata,
) -> Result<ClipOrientation, ProjectError> {
    let Some(matrix) = metadata.track_matrix else {
        return Ok(ClipOrientation::None);
    };
    if matrix == IDENTITY_TRACK_MATRIX {
        return Ok(ClipOrientation::None);
    }
    let orientation = match matrix {
        [0, -0x0001_0000, 0, 0x0001_0000, 0, 0, 0, 0, 0x4000_0000] => {
            ClipOrientation::CounterClockwise90
        }
        [-0x0001_0000, 0, 0, 0, -0x0001_0000, 0, 0, 0, 0x4000_0000] => ClipOrientation::Rotate180,
        [0, 0x0001_0000, 0, -0x0001_0000, 0, 0, 0, 0, 0x4000_0000] => ClipOrientation::Clockwise90,
        [-0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] => {
            ClipOrientation::MirrorHorizontal
        }
        [0x0001_0000, 0, 0, 0, -0x0001_0000, 0, 0, 0, 0x4000_0000] => {
            ClipOrientation::MirrorVertical
        }
        [0, 0x0001_0000, 0, 0x0001_0000, 0, 0, 0, 0, 0x4000_0000] => ClipOrientation::Transpose,
        [0, -0x0001_0000, 0, -0x0001_0000, 0, 0, 0, 0, 0x4000_0000] => {
            ClipOrientation::AntiTranspose
        }
        _ => {
            return Err(ProjectError::Invalid(format!(
                "clip asset {asset} has an unsupported display/orientation matrix; only pure rotations, mirror flips and diagonal transposes are supported"
            )));
        }
    };
    Ok(orientation)
}

fn apply_orientation(
    rgba: Vec<u8>,
    width: usize,
    height: usize,
    orientation: ClipOrientation,
) -> Result<(Vec<u8>, u32, u32), String> {
    let (out_width, out_height) = match orientation {
        ClipOrientation::None => return Ok((rgba, width as u32, height as u32)),
        ClipOrientation::CounterClockwise90
        | ClipOrientation::Clockwise90
        | ClipOrientation::Transpose
        | ClipOrientation::AntiTranspose => (height, width),
        ClipOrientation::Rotate180
        | ClipOrientation::MirrorHorizontal
        | ClipOrientation::MirrorVertical => (width, height),
    };
    let mut out = Vec::new();
    out.try_reserve_exact(rgba.len())
        .map_err(|_| "clip orientation allocation failed".to_string())?;
    out.resize(rgba.len(), 0);
    for out_y in 0..out_height {
        for out_x in 0..out_width {
            let (src_x, src_y) = match orientation {
                ClipOrientation::None => (out_x, out_y),
                ClipOrientation::CounterClockwise90 => (width - 1 - out_y, out_x),
                ClipOrientation::Clockwise90 => (out_y, height - 1 - out_x),
                ClipOrientation::Rotate180 => (width - 1 - out_x, height - 1 - out_y),
                ClipOrientation::MirrorHorizontal => (width - 1 - out_x, out_y),
                ClipOrientation::MirrorVertical => (out_x, height - 1 - out_y),
                ClipOrientation::Transpose => (out_y, out_x),
                ClipOrientation::AntiTranspose => (width - 1 - out_y, height - 1 - out_x),
            };
            let src = (src_y * width + src_x) * 4;
            let dst = (out_y * out_width + out_x) * 4;
            out[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
        }
    }
    Ok((out, out_width as u32, out_height as u32))
}

fn validate_source_color(asset: &str, color: ColorDescription) -> Result<(), ProjectError> {
    let supported = matches!(color.primaries, Primaries::Bt709)
        && matches!(color.transfer, Transfer::Bt709)
        && matches!(color.matrix, Matrix::Bt709)
        && matches!(color.range, Range::Limited | Range::Full)
        && matches!(
            color.chroma_siting,
            ChromaSiting::Unspecified | ChromaSiting::Centered
        );
    if supported {
        return Ok(());
    }
    Err(ProjectError::Invalid(format!(
        "clip asset {asset} source colour is not supported: {color:?}; only BT.709 limited/full-range conversion is implemented"
    )))
}

fn validate_source_ranges(
    specs: &[ClipContentSpec],
    asset: &str,
    metadata: ClipStreamMetadata,
) -> Result<(), ProjectError> {
    if metadata.audio_stream_count > 0 || metadata.non_video_stream_count > 0 {
        return Err(ProjectError::Invalid(format!(
            "clip asset {asset} contains {} audio and {} other non-video stream(s); embedded clip audio is not supported yet: provide a synchronized separate WAV through the scene audio timeline",
            metadata.audio_stream_count, metadata.non_video_stream_count
        )));
    }
    if metadata.time_base_num != 1 || metadata.time_base_den <= 0 {
        return Err(ProjectError::Invalid(format!(
            "clip asset {asset} has an unsupported container time base"
        )));
    }
    if let (Some(stream_num), Some(stream_den)) = (metadata.frame_rate_num, metadata.frame_rate_den)
    {
        if stream_num <= 0 || stream_den <= 0 {
            return Err(ProjectError::Invalid(format!(
                "clip asset {asset} has an invalid stream frame rate"
            )));
        }
        for spec in specs.iter().filter(|spec| spec.asset == asset) {
            let declared_num = i128::from(spec.source_fps.numerator);
            let declared_den = i128::from(spec.source_fps.denominator);
            if declared_num * i128::from(stream_den) != i128::from(stream_num) * declared_den {
                return Err(ProjectError::Invalid(format!(
                    "clip asset {asset} declared source_fps differs from the stream frame rate"
                )));
            }
        }
    }
    if !metadata.sample_durations_uniform {
        return Err(ProjectError::Invalid(format!(
            "clip asset {asset} is not constant-frame-rate: container sample durations differ"
        )));
    }
    if metadata.edit_list_entries > 0 {
        return Err(ProjectError::Invalid(format!(
            "clip asset {asset} carries {0} edit-list entr{1}; edit lists are not supported",
            metadata.edit_list_entries,
            if metadata.edit_list_entries == 1 {
                "y"
            } else {
                "ies"
            }
        )));
    }
    if metadata.start_time.unwrap_or(0) != 0 {
        return Err(ProjectError::Invalid(format!(
            "clip asset {asset} has a non-zero container start time; edit-list/offset media is not supported"
        )));
    }
    for spec in specs.iter().filter(|spec| spec.asset == asset) {
        let end = spec
            .source_start_frame
            .checked_add(spec.source_frames)
            .ok_or_else(|| ProjectError::Invalid("clip source range overflows".into()))?;
        if let Some(sample_count) = metadata.sample_count
            && end > sample_count
        {
            return Err(ProjectError::Invalid(format!(
                "clip asset {asset} declaration needs {end} frames but the stream has {sample_count} samples"
            )));
        }
        if let Some(sample_duration) = metadata.sample_duration {
            // Expected sample duration in time-base ticks: tb_den * fps_den / fps_num.
            let numerator =
                i128::from(metadata.time_base_den) * i128::from(spec.source_fps.denominator);
            let denominator = i128::from(spec.source_fps.numerator);
            if denominator == 0
                || numerator % denominator != 0
                || i128::from(sample_duration) != numerator / denominator
            {
                return Err(ProjectError::Invalid(format!(
                    "clip asset {asset} is not constant-frame-rate for the declared source_fps"
                )));
            }
        }
    }
    Ok(())
}

// Import needs exact source timing rather than an inferred average frame rate.
fn native_clip_metadata(
    asset: &str,
    metadata: ClipStreamMetadata,
    orientation: ClipOrientation,
) -> Result<NativeClipMetadata, ProjectError> {
    let invalid = |cause: &str| ProjectError::Invalid(format!("clip asset {asset} {cause}"));
    let duration = metadata
        .sample_duration
        .filter(|value| *value > 0)
        .ok_or_else(|| invalid("has no positive uniform sample duration"))?;
    let sample_count = metadata
        .sample_count
        .filter(|count| *count > 0)
        .ok_or_else(|| invalid("has no declared samples"))?;
    let mut numerator =
        u64::try_from(metadata.time_base_den).map_err(|_| invalid("has an invalid time base"))?;
    let mut denominator =
        u64::try_from(duration).map_err(|_| invalid("has an invalid sample duration"))?;
    let (mut a, mut b) = (numerator, denominator);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    if a == 0 {
        return Err(invalid("has an invalid frame rate"));
    }
    numerator /= a;
    denominator /= a;
    if let (Some(rate_num), Some(rate_den)) = (metadata.frame_rate_num, metadata.frame_rate_den) {
        if rate_num <= 0
            || rate_den <= 0
            || i128::from(rate_num) * i128::from(denominator)
                != i128::from(rate_den) * i128::from(numerator)
        {
            return Err(invalid(
                "declares a frame rate inconsistent with sample durations",
            ));
        }
    } else if metadata.frame_rate_num.is_some() || metadata.frame_rate_den.is_some() {
        return Err(invalid("has an incomplete stream frame rate"));
    }
    let source_fps = FrameRate::new(
        u32::try_from(numerator)
            .map_err(|_| invalid("frame-rate numerator exceeds scene limits"))?,
        u32::try_from(denominator)
            .map_err(|_| invalid("frame-rate denominator exceeds scene limits"))?,
    )
    .map_err(|error| invalid(&error.to_string()))?;
    let (width, height) = match orientation {
        ClipOrientation::CounterClockwise90
        | ClipOrientation::Clockwise90
        | ClipOrientation::Transpose
        | ClipOrientation::AntiTranspose => (metadata.height, metadata.width),
        _ => (metadata.width, metadata.height),
    };
    Ok(NativeClipMetadata {
        width,
        height,
        source_fps,
        sample_count,
    })
}

fn map_clip_admission_error(asset: &str, error: ClipDecodeError, strict: bool) -> ProjectError {
    match error {
        ClipDecodeError::ReferenceMemoryBudget if strict => {
            ProjectError::ClipReferenceMemoryBudget(asset.to_owned())
        }
        ClipDecodeError::Cancelled if strict => ProjectError::Cancelled,
        error => ProjectError::Invalid(format!("clip asset {asset} decode failed: {error}")),
    }
}

impl NativeClipContext {
    fn open_clip(
        &self,
        asset: &str,
        bytes: Arc<[u8]>,
        specs: &[ClipContentSpec],
        strict: bool,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(Arc<dyn ClipFrameProvider>, Option<NativeClipMetadata>), ProjectError> {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        if bytes.is_empty() {
            return Err(ProjectError::Invalid(format!(
                "clip asset {asset} is empty"
            )));
        }
        let source_hash = blake3::hash(&bytes);
        let decode_limits = ClipDecodeLimits {
            max_input_bytes: bytes.len() as u64,
            max_width: MAX_CLIP_WIDTH,
            max_height: MAX_CLIP_HEIGHT,
            max_luma_samples: MAX_CLIP_WIDTH * MAX_CLIP_HEIGHT,
            max_frames: MAX_CLIP_FRAMES,
            max_total_frame_bytes: self.frame_budget.limit_bytes(),
            max_reference_frame_bytes: self.reference_budget.limit_bytes(),
            ..ClipDecodeLimits::default()
        };
        let make_cursor = || {
            ClipFrameCursor::new_with_memory_budgets_and_reserver(
                bytes.clone(),
                &decode_limits,
                self.frame_budget.clone(),
                self.reference_budget.clone(),
                self.frame_reserve.clone(),
            )
        };
        let mut retried_pressure = false;
        let (cursor, metadata, orientation, imported_metadata, unordered_pts) = loop {
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            let mut cursor = match make_cursor() {
                Ok(cursor) => cursor,
                Err(ClipDecodeError::ReferenceMemoryBudget) if !retried_pressure => {
                    // Opening a saved multi-clip scene needs the same bounded recovery as incremental import.
                    self.reclaim_idle_decoders()?;
                    retried_pressure = true;
                    continue;
                }
                Err(error) => return Err(map_clip_admission_error(asset, error, strict)),
            };
            let metadata = cursor.metadata();
            let orientation = classify_orientation(asset, metadata)?;
            // New imports require an exact container PTS permutation before any decode.
            let (imported_metadata, unordered_pts) = if strict {
                validate_source_ranges(specs, asset, metadata)?;
                let imported = native_clip_metadata(asset, metadata, orientation)?;
                let ordered = cursor
                    .validate_uniform_presentation_grid(cancelled)
                    .map_err(|error| map_clip_admission_error(asset, error, true))?;
                (Some(imported), !ordered)
            } else {
                let ordered = cursor
                    .packet_pts_are_nondecreasing(cancelled)
                    .map_err(|error| map_clip_admission_error(asset, error, false))?;
                (None, !ordered)
            };
            let first = match cursor.probe_first_frame(cancelled) {
                Ok(Some(first)) => first,
                Ok(None) => {
                    return Err(ProjectError::Invalid(format!(
                        "clip asset {asset} produced no frames"
                    )));
                }
                Err(ClipDecodeError::ReferenceMemoryBudget) if !retried_pressure => {
                    // Drop the incomplete cursor before reclaiming idle peers and trying once more.
                    drop(cursor);
                    self.reclaim_idle_decoders()?;
                    retried_pressure = true;
                    continue;
                }
                Err(error) => return Err(map_clip_admission_error(asset, error, strict)),
            };
            validate_source_color(asset, first.color)?;
            if strict {
                let (Some(duration), Some(count)) =
                    (metadata.sample_duration, metadata.sample_count)
                else {
                    return Err(ProjectError::Invalid(format!(
                        "clip asset {asset} lacks a complete presentation grid"
                    )));
                };
                if duration <= 0 {
                    return Err(ProjectError::Invalid(format!(
                        "clip asset {asset} has an invalid presentation duration"
                    )));
                }
                let valid_pts = first.pts.is_some_and(|pts| {
                    pts >= 0
                        && pts % duration == 0
                        && u64::try_from(pts / duration).is_ok_and(|index| index < count)
                        && (unordered_pts || pts == 0)
                });
                if !valid_pts {
                    return Err(ProjectError::Invalid(format!(
                        "clip asset {asset} first decoded frame has a timestamp outside its presentation grid"
                    )));
                }
            }
            // The first visible YUV copy holds its own lease only until this point.
            drop(first);
            if !strict {
                validate_source_ranges(specs, asset, metadata)?;
            }
            break (
                cursor,
                metadata,
                orientation,
                imported_metadata,
                unordered_pts,
            );
        };
        let mut hash = blake3::Hasher::new();
        hash.update(b"rve-streaming-clip-provider-v1");
        hash.update(source_hash.as_bytes());
        hash.update(&metadata.width.to_le_bytes());
        hash.update(&metadata.height.to_le_bytes());
        hash.update(&[metadata.bit_depth]);
        hash.update(&metadata.time_base_num.to_le_bytes());
        hash.update(&metadata.time_base_den.to_le_bytes());
        if let Some(duration) = metadata.duration {
            hash.update(&duration.to_le_bytes());
        }
        if let (Some(num), Some(den)) = (metadata.frame_rate_num, metadata.frame_rate_den) {
            hash.update(&num.to_le_bytes());
            hash.update(&den.to_le_bytes());
        }
        // Preserve the existing source-color and orientation identity contract.
        hash.update(b"colorspace=source-metadata-v3");
        hash.update(&[match orientation {
            ClipOrientation::None => 0,
            ClipOrientation::CounterClockwise90 => 1,
            ClipOrientation::Rotate180 => 2,
            ClipOrientation::Clockwise90 => 3,
            ClipOrientation::MirrorHorizontal => 4,
            ClipOrientation::MirrorVertical => 5,
            ClipOrientation::Transpose => 6,
            ClipOrientation::AntiTranspose => 7,
        }]);
        let state = Arc::new(Mutex::new(StreamState {
            cursor,
            last_decoded: None,
            last_delivered: None,
        }));
        {
            let mut states = self
                .stream_states
                .lock()
                .map_err(|_| ProjectError::Invalid("clip stream registry is poisoned".into()))?;
            // Cancelled captures and evicted undo entries must not leave an unbounded weak registry.
            states.retain(|peer| peer.strong_count() != 0);
            states.push(Arc::downgrade(&state));
        }
        let provider = Arc::new(StreamingClipProvider {
            identity: hash.finalize(),
            native_timescale: metadata.time_base_den,
            sample_duration: metadata.sample_duration,
            orientation,
            unordered_pts,
            frame_budget: self.frame_budget.clone(),
            reference_budget: self.reference_budget.clone(),
            frame_reserve: self.frame_reserve.clone(),
            frame_cache: self.frame_cache.clone(),
            state,
            stream_states: self.stream_states.clone(),
        });
        Ok((provider, imported_metadata))
    }
}

/// Decode every declared clip asset that has captured byte content.
pub(crate) fn load_clip_providers_with_context(
    scene: &Scene,
    asset_bytes: &std::collections::BTreeMap<String, Arc<[u8]>>,
    context: &NativeClipContext,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<std::collections::BTreeMap<String, Arc<dyn ClipFrameProvider>>, ProjectError> {
    let specs = clip_content_specs(scene);
    let mut providers = std::collections::BTreeMap::new();
    for asset in &scene.assets {
        if asset.kind != AssetKind::Clip || crate::animated_sources::format(scene, asset).is_some()
        {
            continue;
        }
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let bytes = asset_bytes.get(&asset.id).ok_or_else(|| {
            ProjectError::Invalid(format!(
                "clip asset {} has no captured source bytes",
                asset.id
            ))
        })?;
        let (provider, _) =
            context.open_clip(&asset.id, bytes.clone(), &specs, false, cancelled)?;
        providers.insert(asset.id.clone(), provider);
    }
    Ok(providers)
}

/// Standalone admissions own their own pool; a live Project retains its context instead.
pub(crate) fn load_clip_providers(
    scene: &Scene,
    asset_bytes: &std::collections::BTreeMap<String, Arc<[u8]>>,
    limits: &ResourceLimits,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<std::collections::BTreeMap<String, Arc<dyn ClipFrameProvider>>, ProjectError> {
    load_clip_providers_with_context(
        scene,
        asset_bytes,
        &NativeClipContext::new(limits),
        cancelled,
    )
}

fn downsample_10bit_plane(data: &[u8], samples: usize) -> Result<Vec<u8>, String> {
    if data.len() != samples.saturating_mul(2) {
        return Err("decoded 10-bit plane length does not match its dimensions".into());
    }
    let mut out = Vec::new();
    out.try_reserve_exact(samples)
        .map_err(|_| "clip downsample allocation failed".to_string())?;
    for chunk in data.chunks_exact(2) {
        out.push(((u16::from_le_bytes([chunk[0], chunk[1]]) >> 2) & 0xff) as u8);
    }
    Ok(out)
}

// Bound conversion-owned buffers. The input YUV planes hold their own lease;
// decoder allocations outside the reference-plane hook remain separate.
fn conversion_reservation(
    frame: &DecodedClipFrame,
    orientation: ClipOrientation,
) -> Result<u64, String> {
    let rgba = ClipFrameSnapshot::validate_storage(frame.width, frame.height, MAX_SNAPSHOT_BYTES)
        .map_err(|error| format!("clip snapshot rejected: {error}"))?;
    let pixels = u64::from(frame.width)
        .checked_mul(u64::from(frame.height))
        .ok_or_else(|| "clip pixel count overflow".to_string())?;
    let chroma = u64::from(frame.width.div_ceil(2))
        .checked_mul(u64::from(frame.height.div_ceil(2)))
        .ok_or_else(|| "clip chroma count overflow".to_string())?;
    let downsample = match frame.bit_depth {
        8 => 0,
        10 => chroma
            .checked_mul(2)
            .and_then(|n| pixels.checked_add(n))
            .ok_or_else(|| "clip downsample byte count overflow".to_string())?,
        _ => {
            return Err(format!(
                "unsupported clip source bit depth {}",
                frame.bit_depth
            ));
        }
    };
    let orientation_bytes = if orientation == ClipOrientation::None {
        0
    } else {
        rgba
    };
    rgba.checked_add(downsample)
        .and_then(|n| n.checked_add(orientation_bytes))
        .ok_or_else(|| "clip conversion byte count overflow".to_string())
}

fn frame_to_snapshot(
    frame: &DecodedClipFrame,
    orientation: ClipOrientation,
    lease: ClipFrameMemoryLease,
) -> Result<ClipFrameSnapshot, String> {
    if frame.planes.len() != 3
        || frame.plane_dimensions.len() != 3
        || frame.width == 0
        || frame.height == 0
    {
        return Err("decoded clip frame lacks three valid planes".into());
    }
    let expected = [
        (frame.width, frame.height),
        (frame.width.div_ceil(2), frame.height.div_ceil(2)),
        (frame.width.div_ceil(2), frame.height.div_ceil(2)),
    ];
    if frame.plane_dimensions.as_slice() != expected {
        return Err("decoded clip plane dimensions do not match YUV420P".into());
    }
    let pts = frame
        .pts
        .ok_or_else(|| "decoded clip frame has no presentation timestamp".to_string())?;
    if frame.time_base_num != 1 || frame.time_base_den <= 0 {
        return Err("decoded clip time base is not a positive 1/ticks time base".into());
    }
    let timescale = NonZeroU32::new(
        u32::try_from(frame.time_base_den)
            .map_err(|_| "decoded clip timescale exceeds u32".to_string())?,
    )
    .ok_or_else(|| "clip timescale is zero".to_string())?;
    let pixels = u64::from(frame.width) * u64::from(frame.height);
    let input_span = pixels
        .checked_add(2 * u64::from(frame.width.div_ceil(2)) * u64::from(frame.height.div_ceil(2)))
        .ok_or_else(|| "clip input span overflow".to_string())?;
    let chroma_samples =
        usize::try_from(expected[1].0).unwrap_or(0) * usize::try_from(expected[1].1).unwrap_or(0);
    let luma_samples =
        usize::try_from(expected[0].0).unwrap_or(0) * usize::try_from(expected[0].1).unwrap_or(0);
    let owned = if frame.bit_depth == 10 {
        Some((
            downsample_10bit_plane(&frame.planes[0], luma_samples)?,
            downsample_10bit_plane(&frame.planes[1], chroma_samples)?,
            downsample_10bit_plane(&frame.planes[2], chroma_samples)?,
        ))
    } else if frame.bit_depth == 8 {
        None
    } else {
        return Err(format!(
            "unsupported clip source bit depth {}",
            frame.bit_depth
        ));
    };
    let (y, u, v) = match &owned {
        Some((y, u, v)) => (y.as_slice(), u.as_slice(), v.as_slice()),
        None => (
            frame.planes[0].as_slice(),
            frame.planes[1].as_slice(),
            frame.planes[2].as_slice(),
        ),
    };
    let yuv = Yuv420 {
        width: frame.width,
        height: frame.height,
        y: Plane {
            data: y,
            stride: frame.width as usize,
        },
        u: Plane {
            data: u,
            stride: frame.width.div_ceil(2) as usize,
        },
        v: Plane {
            data: v,
            stride: frame.width.div_ceil(2) as usize,
        },
        color: frame.color,
    };
    // Chroma sample position is not part of the extracted colour signal; the
    // media contract currently assumes centered siting when unspecified.
    let rgba = yuv420_to_srgb_rgba(
        &yuv,
        ChromaPolicy::AssumeCenteredWhenUnspecified,
        ColorLimits {
            max_pixels: pixels,
            max_output_bytes: pixels.saturating_mul(4),
            max_input_span_bytes: input_span,
        },
    )
    .map_err(|error| format!("clip color conversion failed: {error}"))?;
    let (rgba, width, height) = apply_orientation(
        rgba,
        frame.width as usize,
        frame.height as usize,
        orientation,
    )?;
    // The temporary buffers are gone before the lease is reduced to the
    // retained pixel payload, which follows every snapshot clone.
    drop(owned);
    // The snapshot constructor reduces the lease to retained vector capacity.
    ClipFrameSnapshot::from_reserved_rgba(
        width,
        height,
        pts,
        timescale,
        rgba,
        lease,
        MAX_SNAPSHOT_BYTES,
    )
    .map_err(|error| format!("clip snapshot rejected: {error}"))
}
