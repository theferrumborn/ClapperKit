//! Shared silent-video/separate-WAV export; a last-published manifest identifies completion.

use crate::{AgentError, ErrorCode};
use rve_audio::{AudioFormat, AudioLimits, AudioSource, Pcm16Quantization, WavStats};
use rve_media::{ExportOptions, ExportProgress, ExportStats, ExportTuning};
use rve_project::Project;
use rve_project::staging::{OwnedStage, StageKind, StagingError, SweepLimits};
use rve_render::Backend;
use serde::Serialize;
use serde_json::json;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

// Keep the original mixer clock while exposing only the selected samples to writers.
struct AudioSelection<S> {
    source: S,
    start: u64,
    length: u64,
    source_position: u64,
    position: u64,
}

impl<S: AudioSource> AudioSelection<S> {
    fn new(source: S, start: u64, length: u64) -> Self {
        Self {
            source,
            start,
            length,
            source_position: 0,
            position: 0,
        }
    }
}

impl<S: AudioSource> AudioSource for AudioSelection<S> {
    fn format(&self) -> AudioFormat {
        self.source.format()
    }

    fn read_block(
        &mut self,
        max_frames: usize,
    ) -> Result<Option<rve_audio::PcmBlock>, rve_audio::AudioError> {
        self.read_block_cancellable(max_frames, &mut || false)
    }

    fn read_block_cancellable(
        &mut self,
        max_frames: usize,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Option<rve_audio::PcmBlock>, rve_audio::AudioError> {
        use rve_audio::AudioError;
        if max_frames == 0 {
            return Err(AudioError::Limit(
                "audio selection block size must be positive".into(),
            ));
        }
        if cancelled() {
            return Err(AudioError::Cancelled);
        }
        if self.position == self.length {
            return Ok(None);
        }
        // Pulling the prefix preserves stateful resamplers and looping track phases.
        while self.source_position < self.start {
            let count = (self.start - self.source_position).min(max_frames as u64) as usize;
            let block = self
                .source
                .read_block_cancellable(count, cancelled)?
                .ok_or_else(|| AudioError::Invalid("audio ended before selected range".into()))?;
            if block.start_sample != self.source_position
                || block.format != self.format()
                || block.frames() == 0
                || block.frames() > count
            {
                return Err(AudioError::Invalid(
                    "invalid audio block while seeking range".into(),
                ));
            }
            self.source_position = self
                .source_position
                .checked_add(block.frames() as u64)
                .ok_or(AudioError::Overflow)?;
        }
        let count = (self.length - self.position).min(max_frames as u64) as usize;
        let mut block = self
            .source
            .read_block_cancellable(count, cancelled)?
            .ok_or_else(|| AudioError::Invalid("audio ended within selected range".into()))?;
        if block.start_sample != self.source_position
            || block.format != self.format()
            || block.frames() == 0
            || block.frames() > count
        {
            return Err(AudioError::Invalid(
                "invalid audio block in selected range".into(),
            ));
        }
        let frames = block.frames() as u64;
        self.source_position = self
            .source_position
            .checked_add(frames)
            .ok_or(AudioError::Overflow)?;
        block.start_sample = self.position;
        self.position = self
            .position
            .checked_add(frames)
            .ok_or(AudioError::Overflow)?;
        Ok(Some(block))
    }
}

// Compute source start and output length independently to retain the output clock's floor rule.
fn selected_audio_clock(
    project: &Project,
    range: &std::ops::Range<u64>,
    audio: &rve_scene::AudioTimeline,
) -> Result<(u64, u64), AgentError> {
    let sample = |frames| {
        audio
            .total_samples(project.scene.fps, frames)
            .map_err(|error| AgentError::new(ErrorCode::InvalidScene, error))
    };
    Ok((sample(range.start)?, sample(range.end - range.start)?))
}

fn selected_word_cues(
    cues: &[rve_scene::AudioWordCue],
    start: u64,
    length: u64,
) -> Result<Vec<rve_scene::AudioWordCue>, AgentError> {
    let end = start
        .checked_add(length)
        .ok_or_else(|| AgentError::new(ErrorCode::Capacity, "selected audio clock overflow"))?;
    Ok(cues
        .iter()
        .filter_map(|cue| {
            let first = cue.start_sample.max(start);
            let last = cue.end_sample.min(end);
            (first < last).then(|| rve_scene::AudioWordCue {
                text: cue.text.clone(),
                start_sample: first - start,
                end_sample: last - start,
            })
        })
        .collect())
}

enum ExportVideoSource<'a> {
    Cached(Box<crate::export_cache::CachedFrameSource<'a>>),
    Parallel(crate::parallel_render::ParallelCpuFrameSource),
}

impl ExportVideoSource<'_> {
    fn gpu_adapter_info(&self) -> Option<&str> {
        match self {
            Self::Cached(source) => source.gpu_adapter_info(),
            Self::Parallel(source) => source.gpu_adapter_info(),
        }
    }

    fn flush_cache(&mut self) -> Result<(), rve_media::MediaError> {
        match self {
            Self::Cached(source) => source.flush_cache(),
            Self::Parallel(_) => Ok(()),
        }
    }
}

impl rve_media::FrameSource for ExportVideoSource<'_> {
    fn frame(
        &mut self,
        scene: &rve_scene::Scene,
        index: u64,
    ) -> Result<rve_render::Frame, rve_media::MediaError> {
        match self {
            Self::Cached(source) => source.frame(scene, index),
            Self::Parallel(source) => source.frame(scene, index),
        }
    }

    fn source_stats(&self) -> rve_media::FrameSourceStats {
        match self {
            Self::Cached(source) => source.source_stats(),
            Self::Parallel(source) => source.source_stats(),
        }
    }
}

#[cfg(test)]
static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct BundleAudioPaths {
    pub wav: PathBuf,
    pub manifest: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct BundleStats {
    pub video: ExportStats,
    pub audio: Option<WavStats>,
    pub backend: String,
    pub gpu_adapter: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SingleFilePcmStats {
    pub video: ExportStats,
    pub audio_samples: u64,
    pub sample_rate: u32,
    pub channels: u16,
    pub backend: String,
    pub gpu_adapter: Option<String>,
}

struct StagedFile {
    _stage: OwnedStage,
    payload: PathBuf,
    output: PathBuf,
}

impl StagedFile {
    fn new(project: &Project, output: &Path) -> Result<Self, AgentError> {
        project.check_output(output)?;
        if output.symlink_metadata().is_ok() {
            return Err(AgentError::new(
                ErrorCode::Conflict,
                "bundle output already exists",
            ));
        }
        let parent = output
            .parent()
            .filter(|value| !value.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()?;
        let name = output.file_name().ok_or_else(|| {
            AgentError::new(ErrorCode::UnsafePath, "bundle output requires filename")
        })?;
        let output = parent.join(name);
        let stage = OwnedStage::new(&parent, StageKind::Bundle, &SweepLimits::default()).map_err(
            |error| {
                AgentError::new(
                    match error {
                        StagingError::Busy => ErrorCode::Busy,
                        StagingError::Budget(_) => ErrorCode::Capacity,
                        _ => ErrorCode::Io,
                    },
                    error,
                )
            },
        )?;
        Ok(Self {
            payload: stage.payload().to_path_buf(),
            _stage: stage,
            output,
        })
    }
    fn publish(&mut self) -> Result<(), AgentError> {
        fs::hard_link(&self.payload, &self.output)?;
        Ok(())
    }
}

// OwnedStage cleans authenticated private files only; published hard links are never rollback targets.

fn check_cancel(cancel: &AtomicBool) -> Result<(), AgentError> {
    if cancel.load(Ordering::Acquire) {
        Err(AgentError::new(
            ErrorCode::Cancelled,
            "bundle export cancelled",
        ))
    } else {
        Ok(())
    }
}

fn digest(path: &Path, cancel: &AtomicBool) -> Result<String, AgentError> {
    check_cancel(cancel)?;
    digest_reader(fs::File::open(path)?, cancel)
}

fn digest_reader(mut input: impl Read, cancel: &AtomicBool) -> Result<String, AgentError> {
    let mut buffer = [0u8; 65_536];
    let mut hash = blake3::Hasher::new();
    loop {
        // Bound cooperative cancellation to the next read, without changing digest bytes.
        check_cancel(cancel)?;
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(hash.finalize().to_hex().to_string())
}

pub fn export_bundle(
    project: &Project,
    video: &Path,
    audio: Option<&BundleAudioPaths>,
    backend: Backend,
    options: &ExportOptions,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<BundleStats, AgentError> {
    export_bundle_with_cache(
        project, video, audio, backend, options, true, cancel, progress,
    )
}

/// Export a complete bundle with explicit frame-cache policy; publication remains unchanged.
#[allow(clippy::too_many_arguments)]
pub fn export_bundle_with_cache(
    project: &Project,
    video: &Path,
    audio: Option<&BundleAudioPaths>,
    backend: Backend,
    options: &ExportOptions,
    use_frame_cache: bool,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<BundleStats, AgentError> {
    export_bundle_with_cache_and_pipeline(
        project,
        video,
        audio,
        backend,
        options,
        use_frame_cache,
        false,
        cancel,
        progress,
    )
}

/// Select bounded video/encoder overlap without changing bundle publication or cache policy.
#[allow(clippy::too_many_arguments)]
pub fn export_bundle_with_cache_and_pipeline(
    project: &Project,
    video: &Path,
    audio: Option<&BundleAudioPaths>,
    backend: Backend,
    options: &ExportOptions,
    use_frame_cache: bool,
    pipeline: bool,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<BundleStats, AgentError> {
    // Existing callers retain immediate frame-cache publication.
    export_bundle_with_cache_pipeline_and_batch(
        project,
        video,
        audio,
        backend,
        options,
        use_frame_cache,
        pipeline,
        1,
        cancel,
        progress,
    )
}

/// Opt into bounded frame-cache batching; the final batch is flushed before publication.
#[allow(clippy::too_many_arguments)]
pub fn export_bundle_with_cache_pipeline_and_batch(
    project: &Project,
    video: &Path,
    audio: Option<&BundleAudioPaths>,
    backend: Backend,
    options: &ExportOptions,
    use_frame_cache: bool,
    pipeline: bool,
    cache_batch_size: usize,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<BundleStats, AgentError> {
    // Existing exports retain their ordinary cache eviction policy.
    export_bundle_with_recovery_hint(
        project,
        video,
        audio,
        backend,
        options,
        use_frame_cache,
        pipeline,
        cache_batch_size,
        false,
        false,
        cancel,
        progress,
    )
}

/// Local CLI export can select RF64 for known long audio; legacy adapter exports stay RIFF-only.
#[allow(clippy::too_many_arguments)]
pub fn export_bundle_cli_with_cache_pipeline_and_batch(
    project: &Project,
    video: &Path,
    audio: Option<&BundleAudioPaths>,
    backend: Backend,
    options: &ExportOptions,
    use_frame_cache: bool,
    pipeline: bool,
    cache_batch_size: usize,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<BundleStats, AgentError> {
    export_bundle_cli_with_pcm_quantization(
        project,
        video,
        audio,
        backend,
        options,
        use_frame_cache,
        pipeline,
        cache_batch_size,
        rve_audio::Pcm16Quantization::Legacy,
        cancel,
        progress,
    )
}

/// Local synchronous CLI export can opt into exact PCM16 code preservation.
#[allow(clippy::too_many_arguments)]
pub fn export_bundle_cli_with_pcm_quantization(
    project: &Project,
    video: &Path,
    audio: Option<&BundleAudioPaths>,
    backend: Backend,
    options: &ExportOptions,
    use_frame_cache: bool,
    pipeline: bool,
    cache_batch_size: usize,
    quantization: rve_audio::Pcm16Quantization,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<BundleStats, AgentError> {
    export_bundle_cli_with_encoder_tuning(
        project,
        video,
        audio,
        backend,
        options,
        &ExportTuning::default(),
        use_frame_cache,
        pipeline,
        cache_batch_size,
        quantization,
        cancel,
        progress,
    )
}

/// Local synchronous CLI export with optional encoder tuning; legacy jobs retain defaults.
#[allow(clippy::too_many_arguments)]
pub fn export_bundle_cli_with_encoder_tuning(
    project: &Project,
    video: &Path,
    audio: Option<&BundleAudioPaths>,
    backend: Backend,
    options: &ExportOptions,
    tuning: &ExportTuning,
    use_frame_cache: bool,
    pipeline: bool,
    cache_batch_size: usize,
    quantization: rve_audio::Pcm16Quantization,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<BundleStats, AgentError> {
    if quantization != rve_audio::Pcm16Quantization::Legacy && audio.is_none() {
        return Err(AgentError::new(
            ErrorCode::InvalidRequest,
            "PCM16 quantization requires an audio output",
        ));
    }
    export_bundle_with_quantization(
        project,
        video,
        audio,
        backend,
        options,
        tuning,
        use_frame_cache,
        pipeline,
        cache_batch_size,
        false,
        true,
        quantization,
        cancel,
        progress,
    )
}

// The optional recovery policy affects cache eviction only, never media identity.
#[allow(clippy::too_many_arguments)]
pub(crate) fn export_bundle_with_recovery_hint(
    project: &Project,
    video: &Path,
    audio: Option<&BundleAudioPaths>,
    backend: Backend,
    options: &ExportOptions,
    use_frame_cache: bool,
    pipeline: bool,
    cache_batch_size: usize,
    preserve_recovery_cache: bool,
    allow_rf64: bool,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<BundleStats, AgentError> {
    export_bundle_with_recovery_tuning(
        project,
        video,
        audio,
        backend,
        options,
        &ExportTuning::default(),
        use_frame_cache,
        pipeline,
        cache_batch_size,
        preserve_recovery_cache,
        allow_rf64,
        cancel,
        progress,
    )
}

// The local job registry carries encoder tuning outside the frozen dispatch request.
#[allow(clippy::too_many_arguments)]
pub(crate) fn export_bundle_with_recovery_tuning(
    project: &Project,
    video: &Path,
    audio: Option<&BundleAudioPaths>,
    backend: Backend,
    options: &ExportOptions,
    tuning: &ExportTuning,
    use_frame_cache: bool,
    pipeline: bool,
    cache_batch_size: usize,
    preserve_recovery_cache: bool,
    allow_rf64: bool,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<BundleStats, AgentError> {
    export_bundle_with_quantization(
        project,
        video,
        audio,
        backend,
        options,
        tuning,
        use_frame_cache,
        pipeline,
        cache_batch_size,
        preserve_recovery_cache,
        allow_rf64,
        rve_audio::Pcm16Quantization::Legacy,
        cancel,
        progress,
    )
}

#[allow(clippy::too_many_arguments)]
fn export_bundle_with_quantization(
    project: &Project,
    video: &Path,
    audio: Option<&BundleAudioPaths>,
    backend: Backend,
    options: &ExportOptions,
    tuning: &ExportTuning,
    use_frame_cache: bool,
    pipeline: bool,
    cache_batch_size: usize,
    preserve_recovery_cache: bool,
    allow_rf64: bool,
    quantization: rve_audio::Pcm16Quantization,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<BundleStats, AgentError> {
    if !(1..=32).contains(&cache_batch_size) || (!use_frame_cache && cache_batch_size != 1) {
        return Err(AgentError::new(
            ErrorCode::InvalidRequest,
            "cache batching requires a frame cache and a batch size between 1 and 32",
        ));
    }
    if preserve_recovery_cache && !use_frame_cache {
        return Err(AgentError::new(
            ErrorCode::InvalidRequest,
            "recovery cache preservation requires a frame cache",
        ));
    }
    if project.scene.audio.is_some() != audio.is_some() {
        return Err(AgentError::new(
            ErrorCode::InvalidRequest,
            "audio scenes require both a separate WAV output and a sync manifest; silent scenes accept neither",
        ));
    }
    // Reject an invalid source interval before staging any bundle members.
    let range = tuning
        .frame_range(project.scene.duration_frames)
        .map_err(|error| AgentError::new(ErrorCode::InvalidRequest, error))?;
    let clock = project
        .scene
        .audio
        .as_ref()
        .map(|audio| selected_audio_clock(project, &range, audio))
        .transpose()?;
    check_cancel(cancel)?;
    let mut source = if let Some((start, length)) = clock {
        let timeline = project
            .audio_inputs
            .timeline_source_cancellable(&project.scene, || {
                cancel.load(std::sync::atomic::Ordering::Acquire)
            })?;
        Some(AudioSelection::new(timeline, start, length))
    } else {
        None
    };
    let expected_samples = clock.map(|(_, length)| length);
    if let (Some(audio), Some(samples)) = (&project.scene.audio, expected_samples) {
        let format = AudioFormat {
            sample_rate: audio.sample_rate,
            channels: audio.channels,
        };
        // Only the local CLI path opts into RF64; the frozen adapter keeps the RIFF bound.
        let size = if allow_rf64 {
            rve_audio::pcm16_wave_data_bytes(format, samples, &AudioLimits::default())
        } else {
            rve_audio::pcm16_wav_data_bytes(format, samples, &AudioLimits::default())
        };
        size.map_err(|error| AgentError::new(ErrorCode::Capacity, error))?;
    }
    let mut movie = StagedFile::new(project, video)?;
    let mut wav = audio
        .map(|audio| StagedFile::new(project, &audio.wav))
        .transpose()?;
    let mut manifest = audio
        .map(|audio| StagedFile::new(project, &audio.manifest))
        .transpose()?;
    let mut outputs = vec![movie.output.clone()];
    if let Some(wav) = &wav {
        outputs.push(wav.output.clone());
    }
    if let Some(manifest) = &manifest {
        outputs.push(manifest.output.clone());
    }
    outputs.sort();
    if outputs.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(AgentError::new(
            ErrorCode::Conflict,
            "bundle output filenames must be distinct",
        ));
    }
    let mut video_source = if preserve_recovery_cache {
        ExportVideoSource::Cached(Box::new(
            crate::export_cache::CachedFrameSource::with_recovery_preservation_batch(
                project,
                backend,
                crate::export_cache::EXPORT_CACHE_BYTES,
                cache_batch_size,
            )?,
        ))
    } else if backend == Backend::Cpu && tuning.render_workers() > 1 {
        let range = tuning
            .frame_range(project.scene.duration_frames)
            .map_err(|error| AgentError::new(ErrorCode::InvalidRequest, error))?;
        ExportVideoSource::Parallel(crate::parallel_render::ParallelCpuFrameSource::new(
            project,
            range,
            tuning.render_workers(),
            cancel,
        )?)
    } else if use_frame_cache {
        ExportVideoSource::Cached(Box::new(
            crate::export_cache::CachedFrameSource::with_batch(
                project,
                backend,
                crate::export_cache::EXPORT_CACHE_BYTES,
                cache_batch_size,
            )?,
        ))
    } else {
        ExportVideoSource::Cached(Box::new(crate::export_cache::CachedFrameSource::uncached(
            project, backend,
        )?))
    };
    let gpu_adapter = video_source.gpu_adapter_info().map(str::to_owned);
    // Both paths reuse the same staged bundle and cancellable audio publication.
    let video = if pipeline {
        rve_media::export_mp4_with_source_pipelined_tuned(
            &project.scene,
            &mut video_source,
            &movie.payload,
            options,
            tuning,
            cancel,
            progress,
        )
    } else {
        rve_media::export_mp4_with_source_tuned(
            &project.scene,
            &mut video_source,
            &movie.payload,
            options,
            tuning,
            cancel,
            progress,
        )
    }
    .map_err(|error| {
        AgentError::new(
            if matches!(error, rve_media::MediaError::Cancelled) {
                ErrorCode::Cancelled
            } else {
                ErrorCode::Render
            },
            error,
        )
    })?;
    // A final progress callback may have requested cancellation after encoding completed.
    check_cancel(cancel)?;
    // Fail before publishing any bundle output if the final cache batch cannot be written.
    video_source
        .flush_cache()
        .map_err(|error| AgentError::new(ErrorCode::Render, error))?;
    let audio_stats = match (&mut source, &wav) {
        (Some(source), Some(wav)) => Some(
            (if allow_rf64 {
                rve_audio::export_wav_exact_with_quantization(
                    &wav.payload,
                    source,
                    expected_samples.ok_or_else(|| {
                        AgentError::new(
                            ErrorCode::InvalidScene,
                            "missing expected audio sample count",
                        )
                    })?,
                    4096,
                    cancel,
                    &AudioLimits::default(),
                    quantization,
                )
            } else {
                rve_audio::export_wav(&wav.payload, source, 4096, cancel, &AudioLimits::default())
            })
            .map_err(|error| {
                AgentError::new(
                    if matches!(error, rve_audio::AudioError::Cancelled) {
                        ErrorCode::Cancelled
                    } else {
                        ErrorCode::Render
                    },
                    error,
                )
            })?,
        ),
        _ => None,
    };
    if audio_stats
        .as_ref()
        .is_some_and(|stats| Some(stats.sample_frames) != expected_samples)
    {
        return Err(AgentError::new(
            ErrorCode::Render,
            "WAV output did not match the exact floor scene sample count",
        ));
    }
    if let (Some(manifest), Some(wav), Some(audio)) = (&manifest, &wav, &project.scene.audio) {
        let mut value = json!({"format":"rve-sync-v1","content_hash":project.content_hash,"video":{"path":movie.output,"blake3":digest(&movie.payload, cancel)?,"fps":project.scene.fps,"frames":range.end - range.start,"pts_origin":{"value":0,"timescale":project.scene.fps.numerator}},
            "audio":{"path":wav.output,"blake3":digest(&wav.payload, cancel)?,"sample_rate":audio.sample_rate,"channels":audio.channels,"sample_frames":expected_samples,"sample_origin":0,"boundary_rounding":"floor","terminal_error_less_than_one_sample":true},
            "word_cues":audio.word_cues,"audio_input_hashes":project.audio_asset_hashes,"settings":{"speed":options.speed,"quantizer":options.quantizer,"threads":options.threads,"fragment_frames":options.fragment_frames},
            "publication":"manifest-last; separate files are not an atomic filesystem transaction","failed_commit_policy":"already published finalized files remain; an absent manifest identifies an incomplete bundle"});
        if tuning.requested_frame_range().is_some() {
            let (start, length) = clock.ok_or_else(|| {
                AgentError::new(ErrorCode::InvalidScene, "missing selected audio clock")
            })?;
            // Cue intervals use the root audio clock and are clipped to the delivered samples.
            let cues = selected_word_cues(&audio.word_cues, start, length)?;
            value["word_cues"] = json!(cues);
            value["video"]["source_frame_range"] =
                json!({"start":range.start,"end_exclusive":range.end});
            value["audio"]["source_start_sample"] = json!(start);
        }
        // Keep historical manifests byte-stable unless the new mapping was requested.
        if quantization == rve_audio::Pcm16Quantization::ExactCodes {
            value["audio"]["pcm16_quantization"] = json!("exact-codes-v1");
        }
        if tuning.requested_tiles() != 0 {
            // Report the requested target without claiming the encoder chose that exact tile layout.
            value["settings"]["requested_tiles"] = json!(tuning.requested_tiles());
        }
        rve_project::atomic_write_new(&manifest.payload, &serde_json::to_vec_pretty(&value)?)?;
    }
    check_cancel(cancel)?;
    // Commit is intentionally short and indivisible to cooperative cancellation; the manifest is last.
    movie.publish()?;
    if let Some(wav) = &mut wav {
        wav.publish()?;
    }
    if let Some(manifest) = &mut manifest {
        manifest.publish()?;
    }
    Ok(BundleStats {
        video,
        audio: audio_stats,
        backend: match backend {
            Backend::Cpu => "cpu-linear-v1",
            Backend::Cinema => rve_render::scene3d::cinema::cache_tag(),
            Backend::Gpu => "vello-linear-v1",
        }
        .into(),
        gpu_adapter,
    })
}

/// Render one file with AV1 video and the scene's mixed PCM S16LE audio.
/// No separate WAV or sync manifest is published in this mode.
#[allow(clippy::too_many_arguments)]
pub fn export_single_file_pcm(
    project: &Project,
    output: &Path,
    backend: Backend,
    options: &ExportOptions,
    tuning: &ExportTuning,
    pipeline: bool,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<SingleFilePcmStats, AgentError> {
    let audio = project.scene.audio.as_ref().ok_or_else(|| {
        AgentError::new(
            ErrorCode::InvalidRequest,
            "single-file PCM requires a scene with root audio",
        )
    })?;
    let range = tuning
        .frame_range(project.scene.duration_frames)
        .map_err(|error| AgentError::new(ErrorCode::InvalidRequest, error))?;
    let (start, expected) = selected_audio_clock(project, &range, audio)?;
    let format = AudioFormat {
        sample_rate: audio.sample_rate,
        channels: audio.channels,
    };
    let timeline = project
        .audio_inputs
        .timeline_source_cancellable(&project.scene, || cancel.load(Ordering::Acquire))?;
    let mut timeline = AudioSelection::new(timeline, start, expected);
    let mut samples = Vec::with_capacity(
        usize::try_from(expected)
            .ok()
            .and_then(|value| value.checked_mul(usize::from(format.channels)))
            .ok_or_else(|| AgentError::new(ErrorCode::Capacity, "PCM sample capacity overflow"))?,
    );
    let mut frames = 0_u64;
    while let Some(block) = timeline
        .read_block_cancellable(4096, &mut || cancel.load(Ordering::Acquire))
        .map_err(|error| {
            AgentError::new(
                if matches!(error, rve_audio::AudioError::Cancelled) {
                    ErrorCode::Cancelled
                } else {
                    ErrorCode::Render
                },
                error,
            )
        })?
    {
        if block.format != format || block.start_sample != frames {
            return Err(AgentError::new(
                ErrorCode::InvalidScene,
                "audio timeline block is not contiguous or has a different format",
            ));
        }
        frames = frames
            .checked_add(block.frames() as u64)
            .ok_or_else(|| AgentError::new(ErrorCode::Capacity, "PCM frame overflow"))?;
        for sample in block.samples {
            samples.push(rve_audio::quantize_pcm16_sample(
                sample,
                Pcm16Quantization::Legacy,
            ));
        }
    }
    if frames != expected {
        return Err(AgentError::new(
            ErrorCode::Render,
            "mixed audio did not reach the exact expected sample count",
        ));
    }
    let pcm = rve_media::PcmAudio {
        sample_rate: format.sample_rate,
        channels: format.channels,
        samples,
    };
    let mut source = if backend == Backend::Cpu && tuning.render_workers() > 1 {
        let range = tuning
            .frame_range(project.scene.duration_frames)
            .map_err(|error| AgentError::new(ErrorCode::InvalidRequest, error))?;
        ExportVideoSource::Parallel(crate::parallel_render::ParallelCpuFrameSource::new(
            project,
            range,
            tuning.render_workers(),
            cancel,
        )?)
    } else {
        ExportVideoSource::Cached(Box::new(crate::export_cache::CachedFrameSource::uncached(
            project, backend,
        )?))
    };
    let gpu_adapter = source.gpu_adapter_info().map(str::to_owned);
    let mut movie = StagedFile::new(project, output)?;
    let stats = if pipeline {
        rve_media::export_mp4_with_source_and_pcm_pipelined_tuned(
            &project.scene,
            &mut source,
            &pcm,
            &movie.payload,
            options,
            tuning,
            cancel,
            progress,
        )
    } else {
        rve_media::export_mp4_with_source_and_pcm(
            &project.scene,
            &mut source,
            &pcm,
            &movie.payload,
            options,
            tuning,
            cancel,
            progress,
        )
    }
    .map_err(|error| {
        AgentError::new(
            if matches!(error, rve_media::MediaError::Cancelled) {
                ErrorCode::Cancelled
            } else {
                ErrorCode::Render
            },
            error,
        )
    })?;
    check_cancel(cancel)?;
    movie.publish()?;
    Ok(SingleFilePcmStats {
        video: stats,
        audio_samples: expected,
        sample_rate: format.sample_rate,
        channels: format.channels,
        backend: match backend {
            Backend::Cpu => "cpu-linear-v1",
            Backend::Cinema => rve_render::scene3d::cinema::cache_tag(),
            Backend::Gpu => "vello-linear-v1",
        }
        .into(),
        gpu_adapter,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_audio::{PcmBlock, WavSink};
    use std::io::Cursor;

    #[test]
    fn fractional_range_matches_original_mixed_timeline_and_clips_cues() {
        let (root, original, paths) = fixture();
        drop(original);
        let path = root.join("scene.json");
        let mut input: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        input["fps"] = json!({"numerator":30000,"denominator":1001});
        input["audio"]["tracks"][0]["fade_in_samples"] = json!(150);
        input["audio"]["tracks"][0]["fade_out_samples"] = json!(120);
        input["audio"]["word_cues"] = json!([
            {"text":"before","start_sample":0,"end_sample":30},
            {"text":"cross","start_sample":30,"end_sample":70},
            {"text":"inside","start_sample":70,"end_sample":100},
            {"text":"end","start_sample":100,"end_sample":140}
        ]);
        fs::write(&path, serde_json::to_vec(&input).unwrap()).unwrap();
        let project = Project::open(&path).unwrap();
        let audio = project.scene.audio.as_ref().unwrap();
        let range = 1..4;
        let (start, length) = selected_audio_clock(&project, &range, audio).unwrap();
        assert_eq!((start, length), (33, 100));
        let cues = selected_word_cues(&audio.word_cues, start, length).unwrap();
        assert_eq!(
            serde_json::to_value(cues).unwrap(),
            json!([
                {"text":"cross","start_sample":0,"end_sample":37},
                {"text":"inside","start_sample":37,"end_sample":67},
                {"text":"end","start_sample":67,"end_sample":100}
            ])
        );
        let mut baseline = project
            .audio_inputs
            .timeline_source_cancellable(&project.scene, || false)
            .unwrap();
        let mut expected = Vec::new();
        while let Some(block) = baseline.read_block(17).unwrap() {
            expected.extend(block.samples);
        }
        let selected = project
            .audio_inputs
            .timeline_source_cancellable(&project.scene, || false)
            .unwrap();
        let mut selected = AudioSelection::new(selected, start, length);
        let mut actual = Vec::new();
        while let Some(block) = selected.read_block(13).unwrap() {
            assert_eq!(block.start_sample as usize, actual.len());
            actual.extend(block.samples);
        }
        assert_eq!(actual, expected[start as usize..(start + length) as usize]);
        let tuning = ExportTuning::default()
            .with_frame_range(range.start, range.end)
            .unwrap();
        let stats = export_bundle_cli_with_encoder_tuning(
            &project,
            &root.join("selection.mp4"),
            Some(&paths),
            Backend::Cpu,
            &ExportOptions::default(),
            &tuning,
            false,
            false,
            1,
            Pcm16Quantization::Legacy,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        assert_eq!(stats.video.frames_encoded, 3);
        assert_eq!(stats.audio.unwrap().sample_frames, 100);
        let output = fs::read(&paths.wav).unwrap();
        let expected_pcm: Vec<u8> = actual
            .iter()
            .flat_map(|sample| {
                rve_audio::quantize_pcm16_sample(*sample, Pcm16Quantization::Legacy).to_le_bytes()
            })
            .collect();
        // Compare the actual WAV payload to the quantized selected mixer samples.
        assert_eq!(&output[output.len() - expected_pcm.len()..], expected_pcm);
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&paths.manifest).unwrap()).unwrap();
        assert_eq!(manifest["video"]["frames"], 3);
        assert_eq!(
            manifest["video"]["source_frame_range"],
            json!({"start":1,"end_exclusive":4})
        );
        assert_eq!(manifest["audio"]["source_start_sample"], 33);
        assert_eq!(
            manifest["word_cues"],
            json!([
                {"text":"cross","start_sample":0,"end_sample":37},
                {"text":"inside","start_sample":37,"end_sample":67},
                {"text":"end","start_sample":67,"end_sample":100}
            ])
        );
    }

    #[test]
    fn bundle_digest_preserves_hash_and_stops_between_reads() {
        let bytes = vec![42u8; 150_000];
        let cancel = AtomicBool::new(false);
        assert_eq!(
            digest_reader(Cursor::new(&bytes), &cancel).unwrap(),
            blake3::hash(&bytes).to_hex().to_string()
        );

        struct CancelAfterRead<'a> {
            cancel: &'a AtomicBool,
            reads: usize,
        }
        impl Read for CancelAfterRead<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                self.reads += 1;
                buffer[0] = 42;
                self.cancel.store(true, Ordering::Release);
                Ok(1)
            }
        }
        // A reader that never reaches EOF proves cancellation ends the scan.
        let mut reader = CancelAfterRead {
            cancel: &cancel,
            reads: 0,
        };
        let result = digest_reader(&mut reader, &cancel);
        assert!(matches!(
            result,
            Err(AgentError {
                code: ErrorCode::Cancelled,
                ..
            })
        ));
        assert_eq!(reader.reads, 1);
    }

    fn fixture() -> (PathBuf, Project, BundleAudioPaths) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "bundle-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&root).unwrap();
        let format = AudioFormat {
            sample_rate: 1000,
            channels: 1,
        };
        let limits = AudioLimits::default();
        let mut bytes = Cursor::new(Vec::new());
        let mut sink = WavSink::new(&mut bytes, format, &limits).unwrap();
        sink.write_block(&PcmBlock::new(0, format, vec![0.25; 1000], &limits).unwrap())
            .unwrap();
        sink.finalize().unwrap();
        fs::write(root.join("source.wav"), bytes.into_inner()).unwrap();
        let value = json!({"schema_version":3,"name":"bundle","width":32,"height":32,"fps":{"numerator":10,"denominator":1},"duration_frames":10,
            "background":[0.2,0.1,0,1],"fonts":[],"layers":[],"audio":{"sample_rate":1000,"channels":1,"assets":[{"id":"tone","path":"source.wav"}],
            "tracks":[{"id":"tone","asset":"tone","start_frame":0,"end_frame":10,"channel_map":[[1]]}]}});
        let scene = root.join("scene.json");
        fs::write(&scene, serde_json::to_vec(&value).unwrap()).unwrap();
        let project = Project::open(&scene).unwrap();
        let paths = BundleAudioPaths {
            wav: root.join("output.wav"),
            manifest: root.join("sync.json"),
        };
        (root, project, paths)
    }

    fn no_staging(root: &Path) {
        assert!(
            !fs::read_dir(root)
                .unwrap()
                .map(Result::unwrap)
                .any(|entry| entry.file_name().to_string_lossy().ends_with(".partial"))
        );
    }

    #[test]
    fn uncached_audio_bundle_retains_video_wav_and_manifest_semantics() {
        let (root, project, paths) = fixture();
        let direct_video = root.join("direct.mp4");
        let direct = export_bundle_with_cache(
            &project,
            &direct_video,
            Some(&paths),
            Backend::Cpu,
            &ExportOptions::default(),
            false,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        assert_eq!(direct.video.frames_encoded, 10);
        assert_eq!(direct.audio.as_ref().unwrap().sample_frames, 1000);
        assert!(!root.join(".rve/cache").exists());
        let pipelined_paths = BundleAudioPaths {
            wav: root.join("pipelined.wav"),
            manifest: root.join("pipelined.json"),
        };
        let pipelined_video = root.join("pipelined.mp4");
        let pipelined = export_bundle_with_cache_and_pipeline(
            &project,
            &pipelined_video,
            Some(&pipelined_paths),
            Backend::Cpu,
            &ExportOptions::default(),
            false,
            true,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        assert_eq!(pipelined.video.frames_encoded, 10);
        assert_eq!(pipelined.audio.as_ref().unwrap().sample_frames, 1000);
        // Separate audio remains byte-identical while the video source overlaps encoding.
        assert_eq!(
            fs::read(&direct_video).unwrap(),
            fs::read(&pipelined_video).unwrap()
        );
        assert_eq!(
            fs::read(&paths.wav).unwrap(),
            fs::read(&pipelined_paths.wav).unwrap()
        );
        assert!(pipelined_paths.manifest.is_file());
        assert!(!root.join(".rve/cache").exists());
        let cli_paths = BundleAudioPaths {
            wav: root.join("cli.wav"),
            manifest: root.join("cli.json"),
        };
        let cli_video = root.join("cli.mp4");
        export_bundle_cli_with_cache_pipeline_and_batch(
            &project,
            &cli_video,
            Some(&cli_paths),
            Backend::Cpu,
            &ExportOptions::default(),
            false,
            false,
            1,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        // The CLI's known-length selector keeps short video and WAV payloads byte-identical.
        assert_eq!(
            fs::read(&direct_video).unwrap(),
            fs::read(cli_video).unwrap()
        );
        assert_eq!(
            fs::read(&paths.wav).unwrap(),
            fs::read(&cli_paths.wav).unwrap()
        );
        assert!(cli_paths.manifest.is_file());
        let cached_paths = BundleAudioPaths {
            wav: root.join("cached.wav"),
            manifest: root.join("cached.json"),
        };
        let cached_video = root.join("cached.mp4");
        export_bundle(
            &project,
            &cached_video,
            Some(&cached_paths),
            Backend::Cpu,
            &ExportOptions::default(),
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        assert_eq!(
            fs::read(direct_video).unwrap(),
            fs::read(cached_video).unwrap()
        );
        assert_eq!(
            fs::read(paths.wav).unwrap(),
            fs::read(cached_paths.wav).unwrap()
        );
        assert!(paths.manifest.is_file() && cached_paths.manifest.is_file());
        no_staging(&root);
        drop(project);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cancellation_removes_all_owned_outputs_and_staging() {
        let (root, project, paths) = fixture();
        let output = root.join("movie.mp4");
        let cancel = AtomicBool::new(false);
        let result = export_bundle(
            &project,
            &output,
            Some(&paths),
            Backend::Cpu,
            &ExportOptions::default(),
            &cancel,
            |_| cancel.store(true, Ordering::Release),
        );
        assert!(matches!(result.unwrap_err().code, ErrorCode::Cancelled));
        assert!(!output.exists() && !paths.wav.exists() && !paths.manifest.exists());
        no_staging(&root);
        let pipeline_cancel = AtomicBool::new(false);
        let result = export_bundle_with_cache_and_pipeline(
            &project,
            &output,
            Some(&paths),
            Backend::Cpu,
            &ExportOptions::default(),
            false,
            true,
            &pipeline_cancel,
            |event| {
                if event.frames_encoded == 3 {
                    pipeline_cancel.store(true, Ordering::Release);
                }
            },
        );
        // Midstream cancellation must leave no published bundle member or staging file.
        assert!(matches!(result.unwrap_err().code, ErrorCode::Cancelled));
        assert!(!output.exists() && !paths.wav.exists() && !paths.manifest.exists());
        no_staging(&root);
        drop(project);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn racing_wav_preserved_and_incomplete_commit_never_unlinks_finalized_paths() {
        let (root, project, paths) = fixture();
        let output = root.join("movie.mp4");
        let mut raced = false;
        let result = export_bundle(
            &project,
            &output,
            Some(&paths),
            Backend::Cpu,
            &ExportOptions::default(),
            &AtomicBool::new(false),
            |_| {
                if !raced {
                    fs::write(&paths.wav, b"racing user file").unwrap();
                    raced = true;
                }
            },
        );
        assert!(result.is_err());
        assert_eq!(fs::read(&paths.wav).unwrap(), b"racing user file");
        assert!(output.exists() && !paths.manifest.exists());
        no_staging(&root);
        drop(project);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn audio_above_riff_limit_reaches_encoding_and_cancels_without_publication() {
        let (root, mut project, paths) = fixture();
        // This timeline needs more than 4 GiB of mono PCM16 while remaining below the AV1 frame limit.
        project.scene.duration_frames = 21_474_837;
        let output = root.join("long.mp4");
        let cancel = AtomicBool::new(false);
        let mut progress_seen = false;
        let result = export_bundle_cli_with_cache_pipeline_and_batch(
            &project,
            &output,
            Some(&paths),
            Backend::Cpu,
            &ExportOptions::default(),
            true,
            false,
            1,
            &cancel,
            |_| {
                progress_seen = true;
                cancel.store(true, Ordering::Release);
            },
        );
        assert!(progress_seen, "RF64-sized audio must pass bundle preflight");
        assert!(matches!(result.unwrap_err().code, ErrorCode::Cancelled));
        assert!(!output.exists() && !paths.wav.exists() && !paths.manifest.exists());
        no_staging(&root);
        drop(project);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rf64_u64_limit_is_checked_before_video_work_or_publication() {
        let (root, mut project, paths) = fixture();
        // At 100 samples per frame, the sample count fits u64 but PCM16 bytes do not.
        project.scene.duration_frames = u64::MAX / 150;
        let output = root.join("movie.mp4");
        let result = export_bundle_cli_with_cache_pipeline_and_batch(
            &project,
            &output,
            Some(&paths),
            Backend::Cpu,
            &ExportOptions::default(),
            true,
            false,
            1,
            &AtomicBool::new(false),
            |_| panic!("encoder must not start"),
        );
        assert!(matches!(result.unwrap_err().code, ErrorCode::Capacity));
        assert!(!output.exists() && !paths.wav.exists() && !paths.manifest.exists());
        no_staging(&root);
        drop(project);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_bundle_retains_riff_limit_before_encoding() {
        let (root, mut project, paths) = fixture();
        project.scene.duration_frames = 1_000_000_000;
        let output = root.join("legacy.mp4");
        let result = export_bundle(
            &project,
            &output,
            Some(&paths),
            Backend::Cpu,
            &ExportOptions::default(),
            &AtomicBool::new(false),
            |_| panic!("legacy RIFF preflight"),
        );
        assert!(matches!(result.unwrap_err().code, ErrorCode::Capacity));
        assert!(!output.exists() && !paths.wav.exists() && !paths.manifest.exists());
        no_staging(&root);
        fs::remove_dir_all(root).unwrap();
    }
}
