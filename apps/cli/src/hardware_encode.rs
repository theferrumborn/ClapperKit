//! In-process export with Rust audio, packetization and native video drivers.
mod alpha;
#[cfg(target_os = "macos")]
mod apple;
mod avc;
#[cfg(all(
    feature = "vendor-h264",
    target_arch = "x86_64",
    any(target_os = "linux", target_os = "windows")
))]
mod desktop;
mod segments;
mod sound;
#[cfg(target_os = "macos")]
mod vt;
use std::error::Error;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rve_audio::{AudioSource, Pcm16Quantization, quantize_pcm16_sample};
use rve_project::{FrameCache, Project};
use rve_render::{Backend, Renderer, ValidatedScene};
use serde_json::{Value, json};

use crate::cli_args::{BackendChoice, VideoCodecChoice};

const MAX_VIDEO_DURATION_SECONDS: f64 = 300.0;

struct TempFileGuard {
    path: PathBuf,
    active: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, active: true }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = fs::remove_file(&self.path);
        }
    }
}

// Only the intersection of the two setup intervals is hidden by concurrency.
fn setup_overlap(a: (Instant, Instant), b: (Instant, Instant)) -> f64 {
    a.1.min(b.1)
        .saturating_duration_since(a.0.max(b.0))
        .as_secs_f64()
}

// Wall-clock samples on separate threads overlap. Keep them local until join.
#[derive(Default, serde::Serialize)]
pub(crate) struct WriterProfile {
    setup_seconds: f64,
    audio_encode_seconds: f64,
    #[serde(skip)]
    audio_clock: Option<(u32, u32, u32, u32)>,
    renderer_setup_seconds: f64,
    setup_overlap_seconds: f64,
    #[serde(skip)]
    native_setup: Option<(Instant, Instant)>,
    receive_seconds: f64,
    resolve_seconds: f64,
    ready_seconds: f64,
    append_seconds: f64,
    finish_seconds: f64,
    send_seconds: f64,
    readiness_polls: u64,
    repeated_surfaces: u64,
    encoded_segments: u64,
    reused_segments: u64,
    reused_encoded_frames: u64,
    max_sessions: usize,
    queue_depth: usize,
    segment_frames: u64,
    target_bitrate: Option<u64>,
    quality: Option<f64>,
}

struct Encoded {
    encoder: &'static str,
    frames: u64,
    bytes: u64,
    writer: WriterProfile,
}

pub(crate) struct HardwareExportReport {
    pub(crate) writer_profile: WriterProfile,
    pub(crate) video_codec: &'static str,
    pub(crate) hardware_encoder: &'static str,
    pub(crate) backend: &'static str,
    pub(crate) gpu_adapter: Option<String>,
    pub(crate) gpu_profile: std::collections::BTreeMap<&'static str, u64>,
    pub(crate) frames_encoded: u64,
    pub(crate) cache_hits: u64,
    pub(crate) cache_misses: u64,
    pub(crate) bytes_written: u64,
    pub(crate) elapsed_seconds: f64,
    pub(crate) render_seconds: f64,
    pub(crate) audio_summary: Option<Value>,
}

fn staged_container_ext(codec: VideoCodecChoice) -> &'static str {
    match codec {
        VideoCodecChoice::H264Hw
        | VideoCodecChoice::HevcHw
        | VideoCodecChoice::Auto
        | VideoCodecChoice::Av1 => "mp4",
        VideoCodecChoice::Prores4444 => "mov",
        VideoCodecChoice::WebmAlpha => "webm",
        VideoCodecChoice::Gif => "gif",
    }
}

fn audio_codec_label(codec: VideoCodecChoice) -> Option<&'static str> {
    match codec {
        VideoCodecChoice::H264Hw | VideoCodecChoice::HevcHw => Some("aac"),
        VideoCodecChoice::Prores4444 => Some("pcm_s16le"),
        VideoCodecChoice::WebmAlpha => Some("opus"),
        VideoCodecChoice::Gif | VideoCodecChoice::Auto | VideoCodecChoice::Av1 => None,
    }
}

fn codec_label(codec: VideoCodecChoice) -> &'static str {
    match codec {
        VideoCodecChoice::H264Hw => "h264",
        VideoCodecChoice::HevcHw => "hevc",
        VideoCodecChoice::Prores4444 => "prores4444",
        VideoCodecChoice::WebmAlpha => "webm-alpha",
        VideoCodecChoice::Gif => "gif",
        VideoCodecChoice::Auto | VideoCodecChoice::Av1 => "av1",
    }
}

// Report configured native routes. Actual session creation still checks hardware.
pub(crate) fn detect_hardware_encoder_opt(codec: VideoCodecChoice) -> Option<&'static str> {
    match codec {
        VideoCodecChoice::H264Hw if cfg!(target_os = "macos") && native_enabled() => {
            Some("h264_videotoolbox_native")
        }
        VideoCodecChoice::HevcHw if cfg!(target_os = "macos") && native_enabled() => {
            Some("hevc_videotoolbox_native")
        }
        VideoCodecChoice::H264Hw
            if cfg!(all(
                feature = "vendor-h264",
                target_arch = "x86_64",
                any(target_os = "linux", target_os = "windows")
            )) =>
        {
            Some("vendor-h264")
        }
        _ => None,
    }
}

pub(crate) fn resolve_video_codec(
    choice: VideoCodecChoice,
) -> Result<VideoCodecChoice, &'static str> {
    match choice {
        VideoCodecChoice::Auto => Ok(VideoCodecChoice::H264Hw),
        VideoCodecChoice::Av1 if !cfg!(feature = "av1-export") => {
            Err("AV1 encoding disabled; use --video-codec h264-hw")
        }
        other => Ok(other),
    }
}

pub(crate) fn native_enabled() -> bool {
    std::env::var_os("RVE_NATIVE_APPLE").as_deref() != Some(std::ffi::OsStr::new("0"))
}

fn native_writer_eligible(
    scene: &rve_scene::Scene,
    codec: VideoCodecChoice,
    has_audio: bool,
) -> bool {
    !has_audio
        && matches!(codec, VideoCodecChoice::H264Hw | VideoCodecChoice::HevcHw)
        && (scene.width | scene.height) & 1 == 0
        && native_enabled()
}

fn unique_sibling_temp(output: &Path, tag: &str, ext: &str) -> PathBuf {
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = output
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("rve-export");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    parent.join(format!(".{stem}.{tag}.{pid}.{nanos}.{ext}"))
}

fn mix_scene_audio(
    project: &Project,
    interval: &Range<u64>,
    cancel: &AtomicBool,
) -> Result<Option<rve_media::PcmAudio>, Box<dyn Error>> {
    let Some(audio) = project.scene.audio.as_ref() else {
        return Ok(None);
    };
    let fps = project.scene.fps;
    let start_sample = fps
        .frame_ticks_floor(interval.start, audio.sample_rate)
        .map_err(|err| format!("audio start sample calculation failed: {err}"))?;
    let end_sample = fps
        .frame_ticks_floor(interval.end, audio.sample_rate)
        .map_err(|err| format!("audio end sample calculation failed: {err}"))?;
    let expected_frames = end_sample.saturating_sub(start_sample);
    if expected_frames == 0 {
        return Ok(None);
    }

    let mut source = project
        .audio_inputs
        .timeline_source_cancellable(&project.scene, || cancel.load(Ordering::Acquire))?;
    let channels = usize::from(audio.channels);
    let mut pcm = Vec::with_capacity(
        usize::try_from(expected_frames)
            .unwrap_or(0)
            .saturating_mul(channels),
    );
    let mut cursor = 0_u64;
    while let Some(block) =
        source.read_block_cancellable(4096, &mut || cancel.load(Ordering::Acquire))?
    {
        let block_frames = block.frames() as u64;
        let block_end = cursor.saturating_add(block_frames);
        if block_end > start_sample && cursor < end_sample {
            let take_start = start_sample.saturating_sub(cursor) as usize;
            let take_end = (end_sample.min(block_end) - cursor) as usize;
            let slice = &block.samples[take_start * channels..take_end * channels];
            for &s in slice {
                pcm.push(quantize_pcm16_sample(s, Pcm16Quantization::Legacy));
            }
        }
        cursor = block_end;
        if cursor >= end_sample {
            break;
        }
    }
    if pcm.len() as u64 != expected_frames * channels as u64 {
        return Err("incomplete mixed audio".into());
    }
    Ok(Some(rve_media::PcmAudio {
        sample_rate: audio.sample_rate,
        channels: audio.channels,
        samples: pcm,
    }))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn export_hardware_mp4(
    project: &Project,
    output: &Path,
    interval: Range<u64>,
    backend: Backend,
    codec: VideoCodecChoice,
    quantizer: usize,
    use_frame_cache: bool,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<HardwareExportReport, Box<dyn Error>> {
    check_output(&project.scene, output, &interval)?;
    let started = Instant::now();

    let validated_scene = ValidatedScene::new(&project.scene)?;
    // AVFoundation opens on its own thread. Initialize the renderer on the
    // producer thread after spawning that worker so both can warm up together.
    // Audio and encoded-cache planning never launch a child process.
    let overlap_setup = cfg!(target_os = "macos")
        && project.scene.audio.is_none()
        && native_writer_eligible(&project.scene, codec, false);
    let initialize = || -> Result<_, Box<dyn Error>> {
        let setup = Instant::now();
        let renderer =
            Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), backend)?;
        let adapter = renderer.gpu_adapter_info().map(str::to_owned);
        let identity = use_frame_cache.then(|| {
            format!(
                "{}:{}:{}:{}:{}",
                BackendChoice::cache_tag_for(backend),
                rve_render::renderer_fingerprint(),
                std::env::consts::OS,
                std::env::consts::ARCH,
                adapter.as_deref().unwrap_or("none")
            )
        });
        Ok((renderer, adapter, identity, (setup, Instant::now())))
    };
    let direct = segments::Options::read(codec, &project.scene, project.scene.audio.is_some())?;
    let chunk = direct.map_or(0, |o| o.chunk);
    let encoded_cache = chunk != 0 && use_frame_cache;
    let mut initialized = ((!overlap_setup && direct.is_none()) || encoded_cache)
        .then(initialize)
        .transpose()?;
    let plan = if encoded_cache {
        let (renderer, _, identity, _) = initialized.as_mut().ok_or("missing segment renderer")?;
        Some(segments::plan(
            project,
            renderer,
            &validated_scene,
            identity.as_deref().ok_or("missing segment identity")?,
            &interval,
            direct.ok_or("missing driver")?.encoder,
            chunk,
            quantizer,
            cancel,
        )?)
    } else {
        None
    };
    let backend_label = match backend {
        Backend::Cinema => "cinema",
        Backend::Gpu => "gpu",
        Backend::Cpu => "cpu",
    };

    let cache = if use_frame_cache && !encoded_cache {
        Some(Arc::new(FrameCache::new(&project.root, 512 * 1024 * 1024)?))
    } else {
        None
    };
    let (cache_tx, cache_writer_handle) = if let Some(cache_arc) = &cache {
        let (ctx, crx) = mpsc::sync_channel::<(String, rve_render::Frame)>(4);
        let bg_cache = Arc::clone(cache_arc);
        let handle = thread::spawn(move || {
            for (key, frame) in crx {
                // Best-effort background cache persistence; never stall GPU export.
                let _ = bg_cache.store(&key, &frame);
            }
        });
        (Some(ctx), Some(handle))
    } else {
        (None, None)
    };
    let pcm = if audio_codec_label(codec).is_some() {
        mix_scene_audio(project, &interval, cancel)?
    } else {
        None
    };
    let mut render_seconds = 0.0_f64;

    let mut cache_hits = 0_u64;
    let mut cache_misses = 0_u64;

    #[cfg(all(feature = "gpu", target_os = "macos"))]
    let mut native_chain = false;
    // Share scene preparation, timed rendering and cache accounting across writers.
    let render_frame = |frame_idx: u64, _native: bool| -> Result<Delivery, Box<dyn Error>> {
        let (renderer, _, identity, _) = match &mut initialized {
            Some(state) => state,
            None => initialized.insert(initialize()?),
        };
        let r_start = Instant::now();
        let rgba = if let Some(cache) = &cache {
            let cache_identity = identity
                .as_deref()
                .ok_or("missing hardware frame cache identity")?;
            let prepared = renderer.prepare_frame_validated(&validated_scene, frame_idx)?;
            let key = cache.key_with_prepared(project, &prepared, cache_identity)?;
            if let Some(cached) = cache.load(&key, project.scene.width, project.scene.height)? {
                cache_hits += 1;
                Delivery::Ready(cached.rgba)
            } else {
                cache_misses += 1;
                Delivery::Submitted(
                    renderer.submit_prepared(&project.scene, &prepared)?,
                    cache_tx.clone().map(|tx| (tx, key)),
                )
            }
        } else {
            cache_misses += 1;
            let prepared = renderer.prepare_frame_validated(&validated_scene, frame_idx)?;
            #[cfg(feature = "gpu")]
            {
                // Only native desktop workers can accept the packed planes.
                let mut video = None;
                #[cfg(target_os = "macos")]
                if _native
                    && std::env::var_os("RVE_GPU_NV12").as_deref()
                        != Some(std::ffi::OsStr::new("0"))
                {
                    // Each independent session must receive a real first surface.
                    if chunk != 0 && (frame_idx - interval.start).is_multiple_of(chunk) {
                        native_chain = false;
                    }
                    video = if native_chain {
                        renderer.submit_video_continuation(&project.scene, &prepared)?
                    } else {
                        Some(renderer.submit_video_prepared(&project.scene, &prepared)?)
                    };
                    if video.is_none() {
                        render_seconds += r_start.elapsed().as_secs_f64();
                        return Ok(Delivery::Repeat);
                    }
                    native_chain = matches!(video, Some(rve_render::VideoOutput::Native(_)));
                }
                if !_native
                    && backend == Backend::Gpu
                    && matches!(codec, VideoCodecChoice::H264Hw | VideoCodecChoice::HevcHw)
                    && (project.scene.width | project.scene.height) & 1 == 0
                    && std::env::var_os("RVE_GPU_YUV420").as_deref()
                        != Some(std::ffi::OsStr::new("0"))
                {
                    video = Some(renderer.submit_yuv420_prepared(&project.scene, &prepared)?);
                }
                if let Some(video) = video {
                    let delivery = match video {
                        #[cfg(target_os = "macos")]
                        rve_render::VideoOutput::Native(pixel) => Delivery::Native(pixel),
                        rve_render::VideoOutput::Yuv420(ticket) => Delivery::Planar(ticket),
                        rve_render::VideoOutput::Rgba(ticket) => Delivery::Submitted(ticket, None),
                    };
                    render_seconds += r_start.elapsed().as_secs_f64();
                    return Ok(delivery);
                }
            }
            Delivery::Submitted(renderer.submit_prepared(&project.scene, &prepared)?, None)
        };
        render_seconds += r_start.elapsed().as_secs_f64();

        Ok(rgba)
    };

    let standard = |render_frame, progress: &mut _| {
        encode_frames(
            &project.scene,
            output,
            interval.clone(),
            codec,
            quantizer,
            pcm.as_ref(),
            cancel,
            render_frame,
            progress,
        )
    };
    let encoded = if let Some(options) = direct {
        segments::export(
            &project.scene,
            output,
            interval.clone(),
            quantizer,
            cancel,
            render_frame,
            &mut on_progress,
            options,
            plan,
            pcm.as_ref(),
        )
    } else {
        standard(render_frame, &mut on_progress)
    };

    drop(cache_tx);
    if let Some(handle) = cache_writer_handle {
        let _ = handle.join();
    }
    let Encoded {
        encoder: hw_encoder,
        frames: frames_encoded,
        bytes: bytes_written,
        mut writer,
    } = encoded?;
    // A successful nonempty export must have requested at least one frame.
    let (renderer, gpu_adapter, _, renderer_setup) =
        initialized.ok_or("missing hardware renderer")?;
    writer.renderer_setup_seconds = renderer_setup
        .1
        .duration_since(renderer_setup.0)
        .as_secs_f64();
    writer.setup_overlap_seconds = writer
        .native_setup
        .map_or(0.0, |interval| setup_overlap(renderer_setup, interval));
    let elapsed_seconds = started.elapsed().as_secs_f64();

    let summary = pcm.as_ref().map(|p| audio_report(p, &writer, codec));
    Ok(HardwareExportReport {
        writer_profile: writer,
        video_codec: codec_label(codec),
        hardware_encoder: hw_encoder,
        backend: backend_label,
        gpu_adapter,
        gpu_profile: renderer.gpu_profile_counters(),
        frames_encoded,
        cache_hits,
        cache_misses,
        bytes_written,
        elapsed_seconds,
        render_seconds,
        audio_summary: summary,
    })
}

// Common guard for scenes and edited timelines, before any audio mix.
// Keep the same quality mapping across the direct and system writers.
fn target_kbps(scene: &rve_scene::Scene, quantizer: usize) -> u64 {
    let pixels_per_sec =
        f64::from(scene.width) * f64::from(scene.height) * f64::from(scene.fps.numerator)
            / f64::from(scene.fps.denominator).max(1.0);
    let factor = ((220.0 - quantizer.min(200) as f64) / 100.0).clamp(0.45, 2.0);
    ((pixels_per_sec * 0.14 * factor) / 1000.0)
        .round()
        .clamp(1_200.0, 40_000.0) as u64
}

fn audio_report(pcm: &rve_media::PcmAudio, p: &WriterProfile, codec: VideoCodecChoice) -> Value {
    let (rate, n, delay, padding) = p.audio_clock.unwrap_or((
        pcm.sample_rate,
        (pcm.samples.len() / pcm.channels as usize) as u32,
        0,
        0,
    ));
    json!({"codec":audio_codec_label(codec),"sample_rate":rate,"channels":pcm.channels,"sample_frames":n,"priming_samples":delay,"padding_samples":padding})
}

fn check_output(
    scene: &rve_scene::Scene,
    output: &Path,
    interval: &Range<u64>,
) -> Result<(), Box<dyn Error>> {
    if output.exists() {
        return Err(format!("refusing to overwrite existing output {}", output.display()).into());
    }
    let frame_count = interval.end.saturating_sub(interval.start);
    if frame_count == 0 {
        return Err("cannot export zero frames".into());
    }
    let fps = scene.fps;
    let duration_sec =
        frame_count as f64 * f64::from(fps.denominator) / f64::from(fps.numerator).max(1.0);
    if duration_sec > MAX_VIDEO_DURATION_SECONDS + 1e-6 {
        return Err(format!(
            "video output ({duration_sec:.2}s) exceeds the {MAX_VIDEO_DURATION_SECONDS:.0}-second cap"
        )
        .into());
    }

    Ok(())
}

// Feed the transition compositor directly into the same bounded H.264 writer.
pub(crate) fn export_transition(
    source: &mut crate::transition_job::TransitionJob,
    scene: &rve_scene::Scene,
    output: &Path,
    quantizer: usize,
    cancel: &AtomicBool,
) -> Result<Value, Box<dyn Error>> {
    let interval = 0..scene.duration_frames;
    check_output(scene, output, &interval)?;
    let started = Instant::now();
    let audio = source.mixed_audio(cancel)?;
    let draw = |index, _| -> Result<Delivery, Box<dyn Error>> {
        Ok(Delivery::Ready(
            rve_media::FrameSource::frame(source, scene, index)?.rgba,
        ))
    };
    let Encoded {
        encoder,
        frames,
        bytes,
        writer,
    } = if let Some(opts) =
        segments::Options::read(VideoCodecChoice::H264Hw, scene, audio.is_some())?
    {
        segments::export(
            scene,
            output,
            interval,
            quantizer,
            cancel,
            draw,
            &mut |_, _| {},
            opts,
            None,
            audio.as_ref(),
        )?
    } else {
        encode_frames(
            scene,
            output,
            interval,
            VideoCodecChoice::H264Hw,
            quantizer,
            None,
            cancel,
            draw,
            |_, _| {},
        )?
    };
    Ok(
        json!({"writer_profile":writer,"hardware_encoder":encoder,"video_codec":"h264-hw","frames_encoded":frames,"bytes_written":bytes,"elapsed_seconds":started.elapsed().as_secs_f64(),
        "audio":audio.as_ref().map(|pcm| {let mut info=audio_report(pcm,&writer,VideoCodecChoice::H264Hw);info["samples"]=info["sample_frames"].clone();info})}),
    )
}

type CacheWrite = (mpsc::SyncSender<(String, rve_render::Frame)>, String);

// Both encoder workers consume in presentation order, including mixed cache hits.
enum Delivery {
    #[cfg(feature = "gpu")]
    Planar(rve_render::Yuv420Ticket),
    #[cfg(all(target_os = "macos", feature = "gpu"))]
    Native(rve_render::NativeFrame),
    #[cfg(all(target_os = "macos", feature = "gpu"))]
    Repeat,
    Ready(Vec<u8>),
    Submitted(rve_render::FrameTicket, Option<CacheWrite>),
}

impl Delivery {
    fn wait(self) -> Result<Vec<u8>, String> {
        match self {
            Self::Ready(bytes) => Ok(bytes),
            #[cfg(feature = "gpu")]
            Self::Planar(ticket) => {
                // Release the GPU staging slot before returning the routing error.
                drop(ticket);
                Err("planar frame sent to RGBA writer".into())
            }
            #[cfg(all(target_os = "macos", feature = "gpu"))]
            Self::Native(_) | Self::Repeat => Err("native frame sent to RGBA writer".into()),
            Self::Submitted(ticket, cache) => {
                let frame = ticket.wait().map_err(|err| err.to_string())?;
                if let Some((tx, key)) = cache {
                    let _ = tx.send((key, frame.clone()));
                }
                Ok(frame.rgba)
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_frames(
    scene: &rve_scene::Scene,
    output: &Path,
    interval: Range<u64>,
    codec: VideoCodecChoice,
    quantizer: usize,
    pcm: Option<&rve_media::PcmAudio>,
    cancel: &AtomicBool,
    render_frame: impl FnMut(u64, bool) -> Result<Delivery, Box<dyn Error>>,
    on_progress: impl FnMut(u64, u64),
) -> Result<Encoded, Box<dyn Error>> {
    if matches!(
        codec,
        VideoCodecChoice::Prores4444 | VideoCodecChoice::WebmAlpha | VideoCodecChoice::Gif
    ) {
        return alpha::export(
            scene,
            output,
            interval,
            codec,
            quantizer,
            pcm,
            cancel,
            render_frame,
            on_progress,
        );
    }
    #[cfg(not(target_os = "macos"))]
    return Err("native hardware driver unavailable".into());
    #[cfg(target_os = "macos")]
    {
        let (mut render_frame, mut on_progress) = (render_frame, on_progress);
        if !native_writer_eligible(scene, codec, pcm.is_some()) {
            return Err("native video writer unavailable for this format".into());
        }
        let mut send_seconds = 0.;
        let fps = scene.fps;
        let frame_count = interval.end - interval.start;
        let staged_out = TempFileGuard::new(unique_sibling_temp(output, "hwe-video", "mp4"));
        let bitrate_kbps = target_kbps(scene, quantizer);
        let hevc = matches!(codec, VideoCodecChoice::HevcHw);
        let settings = apple::Settings {
            width: scene.width,
            height: scene.height,
            numerator: fps.numerator,
            denominator: fps.denominator,
            bitrate: bitrate_kbps * 1000,
            hevc,
        };
        // Keep AVFoundation off the main thread. Join before the staged file
        // can be published or removed, even when rendering fails mid-stream.
        let path = staged_out.path().to_owned();
        let mut writer = thread::scope(|scope| -> Result<WriterProfile, Box<dyn Error>> {
            let (tx, rx) = mpsc::sync_channel::<Delivery>(2);
            let worker = scope.spawn(move || {
                objc2::rc::autoreleasepool(|_| {
                    apple::export(
                        &path,
                        settings,
                        frame_count,
                        cancel,
                        |_| Ok(rx.recv()?),
                        &mut |_, _| {},
                    )
                    .map_err(|err| err.to_string())
                })
            });
            for i in 0..frame_count {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                let delivery = render_frame(interval.start + i, true)?;
                let send = Instant::now();
                let sent = tx.send(delivery);
                send_seconds += send.elapsed().as_secs_f64();
                if sent.is_err() {
                    break;
                }
                on_progress(i + 1, frame_count);
            }
            drop(tx);
            Ok(worker.join().map_err(|_| "Apple writer panicked")??)
        })?;
        if cancel.load(Ordering::Acquire) {
            return Err("hardware export cancelled".into());
        }
        writer.send_seconds = send_seconds;
        let bytes = fs::metadata(staged_out.path())?.len();
        fs::hard_link(staged_out.path(), output)?;
        Ok(Encoded {
            encoder: if hevc {
                "hevc_avfoundation"
            } else {
                "h264_avfoundation"
            },
            frames: frame_count,
            bytes,
            writer,
        })
    }
}

// Vendor sessions share the renderer's BT.709 matte and transfer.
fn rgba_to_yuv420p_bt709(
    rgba: Vec<u8>,
    width: usize,
    height: usize,
    out: &mut [u8],
) -> Result<(), String> {
    let frame = rve_render::Frame {
        width: width as u32,
        height: height as u32,
        rgba,
    };
    let (y, uv) = out.split_at_mut(width * height);
    let (u, v) = uv.split_at_mut(width * height / 4);
    rve_media::rgba_frame_to_bt709_yuv420(&frame, [y, u, v], &AtomicBool::new(false))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_setup_counts_only_shared_time() {
        let t = Instant::now();
        let at = |s| t + std::time::Duration::from_secs(s);
        let renderer = (t, at(4));
        assert_eq!(setup_overlap(renderer, (at(2), at(7))), 2.0);
        assert_eq!(setup_overlap((at(1), at(2)), renderer), 1.0);
        assert_eq!(setup_overlap(renderer, (at(5), at(8))), 0.0);
    }

    #[test]
    fn alpha_and_gif_codecs_use_expected_containers_and_pixel_formats() {
        assert_eq!(staged_container_ext(VideoCodecChoice::Prores4444), "mov");
        assert_eq!(staged_container_ext(VideoCodecChoice::WebmAlpha), "webm");
        assert_eq!(staged_container_ext(VideoCodecChoice::Gif), "gif");
        assert_eq!(
            audio_codec_label(VideoCodecChoice::Prores4444),
            Some("pcm_s16le")
        );
        assert_eq!(audio_codec_label(VideoCodecChoice::WebmAlpha), Some("opus"));
        assert_eq!(audio_codec_label(VideoCodecChoice::Gif), None);

        assert_eq!(codec_label(VideoCodecChoice::WebmAlpha), "webm-alpha");
    }

    #[test]
    fn automatic_codec_never_falls_back_to_av1() {
        use VideoCodecChoice::*;
        assert_eq!(resolve_video_codec(Auto), Ok(H264Hw));
        assert_eq!(resolve_video_codec(HevcHw), Ok(HevcHw));
        assert_eq!(
            resolve_video_codec(Av1).is_ok(),
            cfg!(feature = "av1-export")
        );
    }

    #[test]
    fn rgba_to_yuv420p_bt709_matches_limited_range_neutral_and_primaries() {
        // 2x2 black -> Y=16, U=128, V=128
        let black = [0_u8, 0, 0, 255].repeat(4);
        let mut yuv = vec![0_u8; 6];
        rgba_to_yuv420p_bt709(black, 2, 2, &mut yuv).unwrap();
        assert_eq!(yuv, [16, 16, 16, 16, 128, 128]);

        // 2x2 white -> Y=235, U=128, V=128
        let white = [255_u8, 255, 255, 255].repeat(4);
        rgba_to_yuv420p_bt709(white, 2, 2, &mut yuv).unwrap();
        assert_eq!(yuv, [235, 235, 235, 235, 128, 128]);

        // 2x2 neutral gray -> U=128, V=128
        let gray = [128_u8, 128, 128, 255].repeat(4);
        rgba_to_yuv420p_bt709(gray, 2, 2, &mut yuv).unwrap();
        assert_eq!(&yuv[4..6], &[128, 128]);
        assert!(yuv[0] < 120);
        rgba_to_yuv420p_bt709([255, 255, 255, 0].repeat(4), 2, 2, &mut yuv).unwrap();
        assert_eq!(yuv, [16, 16, 16, 16, 128, 128]);
    }
}
