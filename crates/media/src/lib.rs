// Encode and mux locally with checked rational timestamps and bounded packet storage.
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use muxide::api::AudioCodec;
use muxide::codec::av1::{ObuIter, extract_av1_config, obu_type};
use muxide::fragmented::{FragmentAudioConfig, FragmentConfig, FragmentedMuxer};
use rav1e::prelude::*;
use rve_core::FrameRate;
use rve_render::{Frame, RenderDiagnostics, Renderer};
use rve_scene::Scene;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Portable conversion of explicitly described decoded clip samples.
pub mod clip_color;
/// Incremental frame cursor over the same bounded decoder for long-form hosts.
#[cfg(feature = "clip-decode")]
pub mod clip_cursor;
/// Bounded AV1-in-MP4 decode for the optional video-clip import path.
#[cfg(feature = "clip-decode")]
pub mod clip_decode;
/// Bounded bridge from admitted decoded frames to renderer snapshots.
pub mod clip_frame_adapter;
/// Shot-boundary and palette measurement of a reference clip.
#[cfg(feature = "clip-decode")]
pub mod clip_measure;
/// Exact presentation-time selection for future decoded clip inputs.
pub mod clip_timeline;
mod parallel_encode;
mod pipeline;
pub use pipeline::{
    export_mp4_with_source_and_pcm_pipelined_tuned, export_mp4_with_source_pipelined,
    export_mp4_with_source_pipelined_tuned,
};

// This is a working-set budget, independent of total movie duration.
const MAX_FRAGMENT_BYTES: usize = 64 * 1024 * 1024;
const MAX_FRAGMENT_SAMPLES: usize = 4096;
// rav1e starts its automatic flush when frame_count reaches this value, before
// accepting another counted frame. Drain and recreate contexts before that edge.
const MAX_ENCODER_CONTEXT_FRAMES: u64 = i32::MAX as u64 - 1;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

// Test-only sink delay is set only by an isolated child process, never production.
#[cfg(test)]
static TEST_FRAGMENT_DELAY_MS: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static TEST_FRAGMENT_WRITES: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static TEST_FRAGMENT_WAIT_FOR_RELEASE: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
static TEST_FRAGMENT_RELEASE: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub speed: u8,
    pub quantizer: usize,
    pub threads: usize,
    pub fragment_frames: usize,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            speed: 10,
            quantizer: 100,
            threads: 2,
            fragment_frames: 30,
        }
    }
}

/// Bounded raw PCM S16LE samples for a single-file video+audio export.
#[derive(Debug, Clone)]
pub struct PcmAudio {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<i16>,
}

impl PcmAudio {
    fn validate(&self) -> Result<(), MediaError> {
        if self.sample_rate == 0
            || self.sample_rate > 192_000
            || self.channels == 0
            || self.channels > 8
        {
            return Err(MediaError::Configuration(
                "PCM audio needs 1..=8 channels and 1..=192000 Hz".into(),
            ));
        }
        if !self
            .samples
            .len()
            .is_multiple_of(usize::from(self.channels))
        {
            return Err(MediaError::Configuration(
                "PCM sample count must be a multiple of channels".into(),
            ));
        }
        Ok(())
    }
    fn frame_count(&self) -> u64 {
        self.samples.len() as u64 / u64::from(self.channels)
    }
}

/// Optional encoder choices kept separate from the established `ExportOptions` literal API.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExportTuning {
    requested_tiles: usize,
    frame_range: Option<(u64, u64)>,
    render_workers: usize,
    encode_workers: usize,
}

impl ExportTuning {
    /// Request a tested rav1e tile target; zero keeps the historical codec default.
    /// A target can alter encoded pixels and size and does not attest the actual tile layout.
    pub fn with_tile_target(self, requested_tiles: usize) -> Result<Self, MediaError> {
        let tuning = Self {
            requested_tiles,
            ..self
        };
        tuning.validate()?;
        Ok(tuning)
    }

    pub fn requested_tiles(self) -> usize {
        self.requested_tiles
    }

    /// Request parallel CPU frame-rendering workers (0 or 1 keeps single-threaded rendering; 2..=32).
    pub fn with_render_workers(self, render_workers: usize) -> Result<Self, MediaError> {
        let tuning = Self {
            render_workers,
            ..self
        };
        tuning.validate()?;
        Ok(tuning)
    }

    pub fn requested_render_workers(self) -> usize {
        self.render_workers
    }

    pub fn render_workers(self) -> usize {
        self.render_workers.max(1)
    }

    /// Request parallel closed-GOP rav1e encoder contexts (0 or 1 keeps one context; 2..=16).
    pub fn with_encode_workers(self, encode_workers: usize) -> Result<Self, MediaError> {
        let tuning = Self {
            encode_workers,
            ..self
        };
        tuning.validate()?;
        Ok(tuning)
    }

    pub fn requested_encode_workers(self) -> usize {
        self.encode_workers
    }

    pub fn encode_workers(self) -> usize {
        self.encode_workers.max(1)
    }

    /// Select a half-open interval on the original scene clock.
    pub fn with_frame_range(self, start: u64, end_exclusive: u64) -> Result<Self, MediaError> {
        if start >= end_exclusive {
            return Err(MediaError::Configuration(
                "frame range must be nonempty".into(),
            ));
        }
        Ok(Self {
            frame_range: Some((start, end_exclusive)),
            ..self
        })
    }

    pub fn requested_frame_range(self) -> Option<std::ops::Range<u64>> {
        self.frame_range.map(|(start, end)| start..end)
    }

    /// Resolve and admit the requested interval before creating output files.
    pub fn frame_range(self, total: u64) -> Result<std::ops::Range<u64>, MediaError> {
        let range = self.requested_frame_range().unwrap_or(0..total);
        if range.start >= range.end || range.end > total {
            return Err(MediaError::Configuration(
                "frame range must be nonempty and within the scene".into(),
            ));
        }
        Ok(range)
    }

    fn validate(self) -> Result<(), MediaError> {
        if !matches!(self.requested_tiles, 0 | 2 | 4 | 8) {
            return Err(MediaError::Configuration(
                "tile target must be 0 (codec default), 2, 4 or 8".into(),
            ));
        }
        if self.render_workers > 32 {
            return Err(MediaError::Configuration(
                "render workers must be between 0 and 32".into(),
            ));
        }
        if self.encode_workers > 16 {
            return Err(MediaError::Configuration(
                "encode workers must be between 0 and 16".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ExportProgress {
    pub frames_encoded: u64,
    pub total_frames: u64,
    pub source: FrameSourceStats,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct FrameSourceStats {
    pub frames_requested: u64,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub identity: Option<[u8; 32]>,
    #[serde(default)]
    pub rendered_output_frames: u64,
    #[serde(default)]
    pub temporal_samples_rendered: u64,
    #[serde(default)]
    pub gpu_readbacks: u64,
    #[serde(default)]
    pub max_temporal_buffer_bytes: u64,
    #[serde(default)]
    pub max_prepared_metadata_bytes: u64,
    #[serde(default)]
    pub renderer_peak_admitted_gpu_bytes: u64,
}

impl FrameSourceStats {
    pub fn record_preparation(&mut self, bytes: u64) {
        // Cache hits still perform and retain a real, validated exposure preparation.
        self.max_prepared_metadata_bytes = self.max_prepared_metadata_bytes.max(bytes);
    }

    pub fn record_render(&mut self, diagnostics: RenderDiagnostics) -> Result<(), MediaError> {
        self.rendered_output_frames = self
            .rendered_output_frames
            .checked_add(1)
            .ok_or(MediaError::Overflow)?;
        self.temporal_samples_rendered = self
            .temporal_samples_rendered
            .checked_add(diagnostics.completed_root_draws)
            .ok_or(MediaError::Overflow)?;
        self.gpu_readbacks = self
            .gpu_readbacks
            .checked_add(diagnostics.gpu_readbacks)
            .ok_or(MediaError::Overflow)?;
        self.max_temporal_buffer_bytes = self
            .max_temporal_buffer_bytes
            .max(diagnostics.temporal_buffer_bytes);
        self.record_preparation(diagnostics.prepared_metadata_bytes);
        // This is the renderer's conservative admitted lifetime, not opaque driver/VRAM usage.
        self.renderer_peak_admitted_gpu_bytes = self
            .renderer_peak_admitted_gpu_bytes
            .max(diagnostics.renderer_peak_admitted_gpu_bytes);
        Ok(())
    }
}

// Source implementations may load verified lossless frames, but encoded segments are never reused.
pub trait FrameSource {
    fn frame(&mut self, scene: &Scene, index: u64) -> Result<Frame, MediaError>;
    fn source_stats(&self) -> FrameSourceStats {
        FrameSourceStats::default()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportStats {
    pub frames_submitted: u64,
    pub frames_encoded: u64,
    pub bytes_written: u64,
    pub elapsed_seconds: f64,
    pub fragments_written: u64,
    pub max_fragment_payload_bytes: usize,
    pub max_buffered_fragment_samples: usize,
    pub max_in_flight_frames: u64,
    pub source: FrameSourceStats,
    // With a custom source this interval includes cache lookup/read/write, not just rasterization.
    pub render_seconds: f64,
    pub pixel_conversion_seconds: f64,
    pub encoder_seconds: f64,
    pub mux_seconds: f64,
}

#[derive(Default)]
struct StageTimings {
    // Disjoint caller-side wall intervals include waiting inside each synchronous call.
    render: Duration,
    pixel_conversion: Duration,
    encoder: Duration,
    mux: Duration,
}

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("invalid export configuration: {0}")]
    Configuration(String),
    #[error("scene validation failed: {0}")]
    Scene(String),
    #[error("frame rendering failed: {0}")]
    Render(String),
    #[error("AV1 encoding failed: {0}")]
    Encoder(String),
    #[error("MP4 muxing failed: {0}")]
    Container(String),
    #[error("export counter or timestamp overflow")]
    Overflow,
    #[error("render cancelled")]
    Cancelled,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

// A same-directory staging file is removed on every unsuccessful exit.
struct StagedOutput {
    path: PathBuf,
    file: File,
}

impl StagedOutput {
    fn new(output: &Path) -> Result<Self, MediaError> {
        if output.try_exists()? {
            return Err(MediaError::Configuration("output already exists".into()));
        }
        let name = output
            .file_name()
            .ok_or_else(|| MediaError::Configuration("output needs a filename".into()))?;
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        for _ in 0..32 {
            let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let mut temporary = std::ffi::OsString::from(".");
            temporary.push(name);
            temporary.push(format!(".rve-{}-{sequence}.partial", std::process::id()));
            let path = parent.join(temporary);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok(Self { path, file }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Err(MediaError::Configuration(
            "could not allocate a unique output staging file".into(),
        ))
    }

    fn publish(&self, output: &Path, cancel: &AtomicBool) -> Result<(), MediaError> {
        self.file.sync_all()?;
        check_cancel(cancel)?;
        // Hard-link publication is atomic and refuses an existing destination, including races.
        fs::hard_link(&self.path, output)?;
        Ok(())
    }
}

// The encoder can hand off a complete temporary file without exposing a final output.
struct PendingExport {
    staged: StagedOutput,
    stats: ExportStats,
    started: Instant,
}

impl PendingExport {
    fn publish(self, output: &Path, cancel: &AtomicBool) -> Result<ExportStats, MediaError> {
        let Self {
            staged,
            mut stats,
            started,
        } = self;
        let mux_started = Instant::now();
        staged.publish(output, cancel)?;
        drop(staged);
        stats.mux_seconds += mux_started.elapsed().as_secs_f64();
        stats.elapsed_seconds = started.elapsed().as_secs_f64();
        Ok(stats)
    }
}

impl Drop for StagedOutput {
    fn drop(&mut self) {
        // The final hard link, when published, survives removal of this staging name.
        let _ = fs::remove_file(&self.path);
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), MediaError> {
    if cancel.load(Ordering::Acquire) {
        Err(MediaError::Cancelled)
    } else {
        Ok(())
    }
}

fn validate_export_frames(
    scene: &Scene,
    options: &ExportOptions,
    frame_count: u64,
) -> Result<FrameRate, MediaError> {
    scene.validate().map_err(|errors| {
        MediaError::Scene(serde_json::to_string(&errors).unwrap_or_else(|_| "invalid scene".into()))
    })?;
    let fps = FrameRate::new(scene.fps.numerator, scene.fps.denominator)
        .map_err(|error| MediaError::Configuration(error.to_string()))?;
    if scene.duration_frames == 0 {
        return Err(MediaError::Configuration(
            "export requires at least one input frame".into(),
        ));
    }
    if scene.width < 16
        || scene.height < 16
        || scene.width > 65535
        || scene.height > 65535
        || !scene.width.is_multiple_of(2)
        || !scene.height.is_multiple_of(2)
    {
        return Err(MediaError::Configuration(
            "AV1 4:2:0 export requires even dimensions in 16..=65535".into(),
        ));
    }
    if options.speed > 10
        || options.quantizer > 255
        || options.threads == 0
        || options.threads > 64
        || options.fragment_frames == 0
    {
        return Err(MediaError::Configuration(
            "speed must be 0..=10, quantizer 0..=255, threads 1..=64 and fragment_frames positive"
                .into(),
        ));
    }
    // Validate the entire movie's tick range before creating any output file.
    frame_count
        .checked_mul(u64::from(fps.denominator))
        .ok_or(MediaError::Overflow)?;
    Ok(fps)
}

#[cfg(test)]
fn validate_export(scene: &Scene, options: &ExportOptions) -> Result<FrameRate, MediaError> {
    validate_export_frames(scene, options, scene.duration_frames)
}

// Output audio starts at sample zero, independently of the source scene's frame offset.
fn pcm_samples_for_frames(
    frames: u64,
    fps: FrameRate,
    sample_rate: u32,
) -> Result<u64, MediaError> {
    let samples = u128::from(frames)
        .checked_mul(u128::from(fps.denominator))
        .and_then(|ticks| ticks.checked_mul(u128::from(sample_rate)))
        .ok_or(MediaError::Overflow)?
        .checked_div(u128::from(fps.numerator))
        .ok_or(MediaError::Overflow)?;
    u64::try_from(samples).map_err(|_| MediaError::Overflow)
}

fn validate_pcm(
    pcm: &PcmAudio,
    frames: u64,
    fps: FrameRate,
    exact: bool,
) -> Result<(), MediaError> {
    pcm.validate()?;
    let expected = pcm_samples_for_frames(frames, fps, pcm.sample_rate)?;
    if pcm.frame_count() < expected || (exact && pcm.frame_count() != expected) {
        return Err(MediaError::Configuration(
            "PCM audio must cover the selected video timeline".into(),
        ));
    }
    Ok(())
}

pub fn export_mp4(
    scene: &Scene,
    renderer: &mut Renderer,
    output: &Path,
    options: &ExportOptions,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<ExportStats, MediaError> {
    export_mp4_tuned(
        scene,
        renderer,
        output,
        options,
        &ExportTuning::default(),
        cancel,
        progress,
    )
}

/// Direct renderer export with explicit optional encoder tuning.
#[allow(clippy::too_many_arguments)]
pub fn export_mp4_tuned(
    scene: &Scene,
    renderer: &mut Renderer,
    output: &Path,
    options: &ExportOptions,
    tuning: &ExportTuning,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<ExportStats, MediaError> {
    struct RenderSource<'a> {
        renderer: &'a mut Renderer,
        stats: FrameSourceStats,
    }
    impl FrameSource for RenderSource<'_> {
        fn frame(&mut self, scene: &Scene, index: u64) -> Result<Frame, MediaError> {
            let frame = self
                .renderer
                .render(scene, index)
                .map_err(|error| MediaError::Render(error.to_string()))?;
            self.stats.frames_requested = self
                .stats
                .frames_requested
                .checked_add(1)
                .ok_or(MediaError::Overflow)?;
            if let Some(diagnostics) = self.renderer.last_render_diagnostics() {
                self.stats.record_render(diagnostics)?;
            }
            Ok(frame)
        }
        fn source_stats(&self) -> FrameSourceStats {
            self.stats
        }
    }
    export_mp4_with_source_tuned(
        scene,
        &mut RenderSource {
            renderer,
            stats: FrameSourceStats::default(),
        },
        output,
        options,
        tuning,
        cancel,
        progress,
    )
}

pub fn export_mp4_with_source<S: FrameSource + ?Sized>(
    scene: &Scene,
    source: &mut S,
    output: &Path,
    options: &ExportOptions,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<ExportStats, MediaError> {
    export_mp4_with_source_internal(scene, source, output, options, cancel, progress)?
        .publish(output, cancel)
}

/// Serial source export with a raw PCM S16LE audio track in the same fragmented
/// MP4. Audio is queued progressively against the video clock.
#[allow(clippy::too_many_arguments)]
pub fn export_mp4_with_source_and_pcm<S: FrameSource + ?Sized>(
    scene: &Scene,
    source: &mut S,
    pcm: &PcmAudio,
    output: &Path,
    options: &ExportOptions,
    tuning: &ExportTuning,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<ExportStats, MediaError> {
    export_mp4_with_source_context_limit_tuned(
        scene,
        source,
        output,
        options,
        tuning,
        Some(pcm),
        cancel,
        progress,
        MAX_ENCODER_CONTEXT_FRAMES,
    )?
    .publish(output, cancel)
}

/// Serial source export; the legacy entry point retains codec-default tuning.
#[allow(clippy::too_many_arguments)]
pub fn export_mp4_with_source_tuned<S: FrameSource + ?Sized>(
    scene: &Scene,
    source: &mut S,
    output: &Path,
    options: &ExportOptions,
    tuning: &ExportTuning,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<ExportStats, MediaError> {
    export_mp4_with_source_context_limit_tuned(
        scene,
        source,
        output,
        options,
        tuning,
        None,
        cancel,
        progress,
        MAX_ENCODER_CONTEXT_FRAMES,
    )?
    .publish(output, cancel)
}

fn export_mp4_with_source_internal<S: FrameSource + ?Sized>(
    scene: &Scene,
    source: &mut S,
    output: &Path,
    options: &ExportOptions,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<PendingExport, MediaError> {
    export_mp4_with_source_context_limit(
        scene,
        source,
        output,
        options,
        cancel,
        progress,
        MAX_ENCODER_CONTEXT_FRAMES,
    )
}

#[allow(clippy::too_many_arguments)]
fn export_mp4_with_source_context_limit<S: FrameSource + ?Sized>(
    scene: &Scene,
    source: &mut S,
    output: &Path,
    options: &ExportOptions,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
    context_frame_limit: u64,
) -> Result<PendingExport, MediaError> {
    export_mp4_with_source_context_limit_tuned(
        scene,
        source,
        output,
        options,
        &ExportTuning::default(),
        None,
        cancel,
        progress,
        context_frame_limit,
    )
}

// Process policy is set by the host before starting any export workers.
static AV1_DISABLED: AtomicBool = AtomicBool::new(false);

/// Permanently disable new AV1 encoding for this process, leaving decoding intact.
pub fn disable_av1_encoding() {
    AV1_DISABLED.store(true, Ordering::Release);
}

#[allow(clippy::too_many_arguments)]
fn export_mp4_with_source_context_limit_tuned<S: FrameSource + ?Sized>(
    scene: &Scene,
    source: &mut S,
    output: &Path,
    options: &ExportOptions,
    tuning: &ExportTuning,
    pcm: Option<&PcmAudio>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(ExportProgress),
    context_frame_limit: u64,
) -> Result<PendingExport, MediaError> {
    // Enforce the host policy before serial and parallel encoders can create files.
    if AV1_DISABLED.load(Ordering::Acquire) {
        return Err(MediaError::Configuration(
            "AV1 encoding disabled; use rve render --video-codec h264-hw".into(),
        ));
    }
    // Admission precedes staging and frame acquisition in both export paths.
    tuning.validate()?;
    let range = tuning.frame_range(scene.duration_frames)?;
    let frame_count = range.end - range.start;
    if !(1..=MAX_ENCODER_CONTEXT_FRAMES).contains(&context_frame_limit) {
        return Err(MediaError::Configuration(
            "invalid encoder context frame limit".into(),
        ));
    }
    let gop_frames = u64::try_from(options.fragment_frames.clamp(1, MAX_FRAGMENT_SAMPLES))
        .map_err(|_| MediaError::Overflow)?;
    if tuning.encode_workers() > 1
        && frame_count > gop_frames
        && context_frame_limit == MAX_ENCODER_CONTEXT_FRAMES
    {
        return parallel_encode::export_mp4_parallel_gop(
            scene,
            source,
            output,
            options,
            tuning,
            pcm,
            cancel,
            progress,
            tuning.encode_workers(),
        );
    }
    let started = Instant::now();
    let fps = validate_export_frames(scene, options, frame_count)?;
    if let Some(pcm) = pcm {
        validate_pcm(
            pcm,
            frame_count,
            fps,
            tuning.requested_frame_range().is_some(),
        )?;
    }
    check_cancel(cancel)?;
    let mut timings = StageTimings::default();
    let mux_started = Instant::now();
    let mut staged = StagedOutput::new(output)?;
    timings.mux += mux_started.elapsed();
    let encoder_started = Instant::now();
    // Serial and parallel GOP contexts must signal the same clock and color space.
    let config = parallel_encode::build_rav1e_config(scene, fps, options, tuning);
    let mut encoder: Context<u8> = config
        .new_context()
        .map_err(|error| MediaError::Encoder(error.to_string()))?;
    timings.encoder += encoder_started.elapsed();
    let conversion_started = Instant::now();
    let converter = ColorConverter::new();
    timings.pixel_conversion += conversion_started.elapsed();
    let mut submitted = 0_u64;
    let mut encoded = 0_u64;
    let mut eof_sent = false;
    let mut context_base = 0_u64;
    let mut sequence_header: Option<Vec<u8>> = None;
    let mut muxer: Option<FragmentedMuxer> = None;
    let mut fragments = 0_u64;
    let mut buffered_frames = 0_usize;
    let mut buffered_bytes = 0_usize;
    let mut peak_fragment_bytes = 0_usize;
    let mut peak_fragment_samples = 0_usize;
    let mut peak_in_flight = 0_u64;
    let mut audio_written = 0_u64;
    progress(ExportProgress {
        frames_encoded: 0,
        total_frames: frame_count,
        source: source.source_stats(),
    });

    loop {
        check_cancel(cancel)?;
        let encoder_started = Instant::now();
        let packet = encoder.receive_packet();
        timings.encoder += encoder_started.elapsed();
        match packet {
            Ok(packet) => {
                let mux_started = Instant::now();
                // Low-latency encoding must preserve the exact scene frame order.
                if packet.input_frameno.checked_add(context_base) != Some(encoded)
                    || encoded >= frame_count
                    || encoded >= submitted
                {
                    return Err(MediaError::Encoder(
                        "unexpected presentation/decode packet order".into(),
                    ));
                }
                if packet.data.is_empty() || packet.data.len() > MAX_FRAGMENT_BYTES {
                    return Err(MediaError::Container(
                        "encoded packets must be nonempty and fit the 64 MiB payload budget".into(),
                    ));
                }
                if encoded == context_base {
                    let sequence = ObuIter::new(&packet.data)
                        .find(|(info, _)| info.obu_type == obu_type::SEQUENCE_HEADER)
                        .map(|(_, bytes)| bytes.to_vec())
                        .ok_or_else(|| {
                            MediaError::Container(
                                "first keyframe has no AV1 sequence header".into(),
                            )
                        })?;
                    if extract_av1_config(&sequence).is_none()
                        || packet.frame_type != FrameType::KEY
                    {
                        return Err(MediaError::Container(
                            "first packet has invalid AV1 configuration or is not a keyframe"
                                .into(),
                        ));
                    }
                    if let Some(previous) = &sequence_header {
                        if previous != &sequence {
                            return Err(MediaError::Container(
                                "AV1 configuration changed between encoder contexts".into(),
                            ));
                        }
                    } else {
                        sequence_header = Some(sequence.clone());
                    }
                    if muxer.is_none() {
                        let mut fragment_config =
                            FragmentConfig::new(scene.width, scene.height, fps.numerator);
                        fragment_config.av1_sequence_header = Some(sequence);
                        let mut writer = if let Some(pcm) = pcm {
                            FragmentedMuxer::new_with_audio(
                                fragment_config,
                                FragmentAudioConfig {
                                    codec: AudioCodec::PcmS16Le,
                                    sample_rate: pcm.sample_rate,
                                    channels: pcm.channels,
                                },
                            )
                            .map_err(|error| MediaError::Container(error.to_string()))?
                        } else {
                            FragmentedMuxer::new(fragment_config)
                                .map_err(|error| MediaError::Container(error.to_string()))?
                        };
                        writer.set_cfr_sample_duration(
                            NonZeroU32::new(fps.denominator).ok_or(MediaError::Overflow)?,
                        );
                        staged.file.write_all(&writer.init_segment())?;
                        muxer = Some(writer);
                    }
                }
                let writer = muxer
                    .as_mut()
                    .ok_or_else(|| MediaError::Container("missing fragment writer".into()))?;
                if buffered_bytes
                    .checked_add(packet.data.len())
                    .ok_or(MediaError::Overflow)?
                    > MAX_FRAGMENT_BYTES
                {
                    flush_fragment(writer, &mut staged.file, &mut fragments)?;
                    buffered_bytes = 0;
                    buffered_frames = 0;
                }
                let ticks = encoded
                    .checked_mul(u64::from(fps.denominator))
                    .ok_or(MediaError::Overflow)?;
                writer
                    .write_video(
                        ticks,
                        ticks,
                        &packet.data,
                        packet.frame_type == FrameType::KEY,
                    )
                    .map_err(|error| MediaError::Container(error.to_string()))?;
                if let Some(pcm) = pcm {
                    let next_frame = encoded.checked_add(1).ok_or(MediaError::Overflow)?;
                    let target = pcm_samples_for_frames(next_frame, fps, pcm.sample_rate)?;
                    write_pcm_until(writer, pcm, target, &mut audio_written)?;
                }
                buffered_frames = buffered_frames.checked_add(1).ok_or(MediaError::Overflow)?;
                buffered_bytes = buffered_bytes
                    .checked_add(packet.data.len())
                    .ok_or(MediaError::Overflow)?;
                peak_fragment_bytes = peak_fragment_bytes.max(buffered_bytes);
                peak_fragment_samples = peak_fragment_samples.max(buffered_frames);
                encoded = encoded.checked_add(1).ok_or(MediaError::Overflow)?;
                if buffered_frames >= options.fragment_frames.min(MAX_FRAGMENT_SAMPLES) {
                    flush_fragment(writer, &mut staged.file, &mut fragments)?;
                    buffered_bytes = 0;
                    buffered_frames = 0;
                }
                timings.mux += mux_started.elapsed();
                progress(ExportProgress {
                    frames_encoded: encoded,
                    total_frames: frame_count,
                    source: source.source_stats(),
                });
            }
            Err(EncoderStatus::NeedMoreData)
                if submitted < frame_count && submitted - context_base < context_frame_limit =>
            {
                let render_started = Instant::now();
                let source_frame = range
                    .start
                    .checked_add(submitted)
                    .ok_or(MediaError::Overflow)?;
                let rendered = source.frame(scene, source_frame)?;
                if rendered.width != scene.width
                    || rendered.height != scene.height
                    || u64::from(scene.width)
                        .checked_mul(u64::from(scene.height))
                        .and_then(|pixels| pixels.checked_mul(4))
                        != Some(rendered.rgba.len() as u64)
                {
                    return Err(MediaError::Render(
                        "frame source returned incompatible dimensions or payload length".into(),
                    ));
                }
                timings.render += render_started.elapsed();
                check_cancel(cancel)?;
                let conversion_started = Instant::now();
                let mut frame = encoder.new_frame();
                // Convert directly into encoder-owned planes instead of allocating and copying YUV.
                converter.convert_encoder(&rendered, &mut frame, cancel)?;
                timings.pixel_conversion += conversion_started.elapsed();
                let encoder_started = Instant::now();
                encoder
                    .send_frame(frame)
                    .map_err(|error| MediaError::Encoder(error.to_string()))?;
                timings.encoder += encoder_started.elapsed();
                submitted = submitted.checked_add(1).ok_or(MediaError::Overflow)?;
                peak_in_flight =
                    peak_in_flight.max(submitted.checked_sub(encoded).ok_or(MediaError::Overflow)?);
            }
            Err(EncoderStatus::NeedMoreData) if !eof_sent => {
                let encoder_started = Instant::now();
                encoder
                    .send_frame(None)
                    .map_err(|error| MediaError::Encoder(error.to_string()))?;
                timings.encoder += encoder_started.elapsed();
                eof_sent = true;
            }
            Err(EncoderStatus::Encoded) => {}
            Err(EncoderStatus::LimitReached) => {
                if encoded != submitted {
                    return Err(MediaError::Encoder(
                        "encoder context ended before all its frames were emitted".into(),
                    ));
                }
                if submitted == frame_count {
                    break;
                }
                // Close the old context's fragment before a fresh independently
                // decodable keyframe, while preserving the movie's global clock.
                let mux_started = Instant::now();
                if buffered_frames != 0 {
                    flush_fragment(
                        muxer.as_mut().ok_or_else(|| {
                            MediaError::Container("missing fragment writer".into())
                        })?,
                        &mut staged.file,
                        &mut fragments,
                    )?;
                    buffered_frames = 0;
                    buffered_bytes = 0;
                }
                timings.mux += mux_started.elapsed();
                let encoder_started = Instant::now();
                // Release the drained encoder before allocating its replacement;
                // rollover must not retain two encoder working sets at once.
                drop(encoder);
                encoder = config
                    .new_context()
                    .map_err(|error| MediaError::Encoder(error.to_string()))?;
                timings.encoder += encoder_started.elapsed();
                context_base = submitted;
                eof_sent = false;
            }
            Err(error) => {
                return Err(MediaError::Encoder(format!(
                    "unexpected encoder state: {error}"
                )));
            }
        }
    }
    if encoded != frame_count || submitted != frame_count {
        return Err(MediaError::Encoder(format!(
            "incomplete export: submitted {submitted}, encoded {encoded}, expected {}",
            frame_count
        )));
    }
    let mux_started = Instant::now();
    if let (Some(pcm), Some(writer)) = (pcm, muxer.as_mut()) {
        let target = pcm_samples_for_frames(frame_count, fps, pcm.sample_rate)?;
        write_pcm_until(writer, pcm, target, &mut audio_written)?;
    }
    if buffered_frames > 0 {
        flush_fragment(
            muxer
                .as_mut()
                .ok_or_else(|| MediaError::Container("missing fragment writer".into()))?,
            &mut staged.file,
            &mut fragments,
        )?;
    }
    let bytes_written = staged.file.metadata()?.len();
    timings.mux += mux_started.elapsed();
    let stats = ExportStats {
        frames_submitted: submitted,
        frames_encoded: encoded,
        bytes_written,
        elapsed_seconds: started.elapsed().as_secs_f64(),
        fragments_written: fragments,
        max_fragment_payload_bytes: peak_fragment_bytes,
        max_buffered_fragment_samples: peak_fragment_samples,
        max_in_flight_frames: peak_in_flight,
        source: source.source_stats(),
        render_seconds: timings.render.as_secs_f64(),
        pixel_conversion_seconds: timings.pixel_conversion.as_secs_f64(),
        encoder_seconds: timings.encoder.as_secs_f64(),
        mux_seconds: timings.mux.as_secs_f64(),
    };
    Ok(PendingExport {
        staged,
        stats,
        started,
    })
}

fn write_pcm_until(
    muxer: &mut FragmentedMuxer,
    pcm: &PcmAudio,
    target_frames: u64,
    written: &mut u64,
) -> Result<(), MediaError> {
    let target = target_frames.min(pcm.frame_count());
    let channels = usize::from(pcm.channels);
    while *written < target {
        let frames = (target - *written).min(1024);
        let start = usize::try_from(*written)
            .ok()
            .and_then(|value| value.checked_mul(channels))
            .ok_or(MediaError::Overflow)?;
        let end = usize::try_from(*written + frames)
            .ok()
            .and_then(|value| value.checked_mul(channels))
            .ok_or(MediaError::Overflow)?;
        let mut bytes = Vec::with_capacity((end - start) * 2);
        for sample in &pcm.samples[start..end] {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        muxer
            .write_audio(*written, *written, &bytes)
            .map_err(|error| MediaError::Container(error.to_string()))?;
        *written += frames;
    }
    Ok(())
}

fn flush_fragment(
    muxer: &mut FragmentedMuxer,
    file: &mut File,
    fragments: &mut u64,
) -> Result<(), MediaError> {
    // Upstream increments a u32 sequence after emission, so stop before it can wrap.
    if *fragments >= u64::from(u32::MAX) - 1 {
        return Err(MediaError::Container(
            "fragment sequence number exhausted".into(),
        ));
    }
    let bytes = muxer
        .flush_segment()
        .ok_or_else(|| MediaError::Container("attempted to flush an empty fragment".into()))?;
    #[cfg(test)]
    {
        // Delay the real mux write boundary to exercise downstream backpressure.
        let delay = TEST_FRAGMENT_DELAY_MS.load(Ordering::Acquire);
        if delay != 0 {
            TEST_FRAGMENT_WRITES.fetch_add(1, Ordering::Release);
            if TEST_FRAGMENT_WAIT_FOR_RELEASE.load(Ordering::Acquire) {
                // The owned test child releases this gate after setting cancel.
                let deadline = Instant::now() + Duration::from_secs(15);
                while !TEST_FRAGMENT_RELEASE.load(Ordering::Acquire) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            std::thread::sleep(Duration::from_millis(delay));
        }
    }
    file.write_all(&bytes)?;
    *fragments = fragments.checked_add(1).ok_or(MediaError::Overflow)?;
    Ok(())
}

mod color;
use color::ColorConverter;
pub use color::rgba_frame_to_bt709_yuv420;

#[cfg(test)]
mod tests;
