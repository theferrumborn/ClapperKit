//! Two independently rendered projects as a bounded AV1 frame source.
use rve_audio::{AudioSource, Pcm16Quantization};
use rve_media::{FrameSource, FrameSourceStats, MediaError};
use rve_project::Project;
use rve_render::{Backend, Frame, Renderer, TransitionKind};
use serde::Deserialize;
use std::{
    error::Error,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Clip {
    scene: String,
    start_frame: u64,
    duration_frames: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    from: Clip,
    to: Clip,
    transition_frames: u64,
    #[serde(default)]
    ease: Option<String>,
    #[serde(default)]
    shader: Option<String>,
    #[serde(default)]
    accent: Option<String>,
}

pub struct Timeline {
    manifest: PathBuf,
    from: Project,
    to: Project,
    from_start: u64,
    to_start: u64,
    overlap_start: u64,
    overlap_frames: u64,
    ease: crate::transition_ease::TransitionEase,
    shader: TransitionKind,
    colors: rve_render::TransitionColors,
    total: u64,
    first: Renderer,
    second: Renderer,
    stats: FrameSourceStats,
}

impl Timeline {
    pub fn open(path: &Path, backend: Backend) -> Result<Self, Box<dyn Error>> {
        // Bound manifest parsing before opening any external assets.
        let mut bytes = Vec::new();
        File::open(path)?.take(1_048_577).read_to_end(&mut bytes)?;
        if bytes.len() > 1_048_576 {
            return Err("transition timeline exceeds 1 MiB".into());
        }
        let document: Document = serde_json::from_slice(&bytes)?;
        if !matches!(document.version, 1 | 2) {
            return Err("unsupported transition timeline version".into());
        }
        // Version 1 stays byte-compatible; version 2 adopts the HyperFrames default.
        let ease =
            crate::transition_ease::TransitionEase::parse(document.ease.as_deref().unwrap_or(
                if document.version == 1 {
                    "none"
                } else {
                    "power2.inOut"
                },
            ))?;
        let shader = parse_shader(document.shader.as_deref().unwrap_or("flash-through-white"))?;
        let colors = document
            .accent
            .as_deref()
            .map(rve_render::TransitionColors::from_hex)
            .transpose()?
            .unwrap_or_default();
        let root = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        // Source paths are relative so the editable timeline moves with its projects.
        for clip in [&document.from, &document.to] {
            if !rve_scene::safe_relative_path(&clip.scene) {
                return Err("scene paths must be safe relative paths".into());
            }
            if clip.duration_frames == 0 {
                return Err("clip duration must be positive".into());
            }
        }
        let from = Project::open(&root.join(&document.from.scene))?;
        let to = Project::open(&root.join(&document.to.scene))?;
        if let (Some(a), Some(b)) = (&from.scene.audio, &to.scene.audio)
            && (a.sample_rate != b.sample_rate || a.channels != b.channels)
        {
            return Err("transition audio requires matching sample rates and channels".into());
        }
        if from.scene.width != to.scene.width
            || from.scene.height != to.scene.height
            || from.scene.fps != to.scene.fps
        {
            return Err("transition scenes must have identical dimensions and frame rates".into());
        }
        for (clip, project) in [(&document.from, &from), (&document.to, &to)] {
            if clip
                .start_frame
                .checked_add(clip.duration_frames)
                .is_none_or(|end| end > project.scene.duration_frames)
            {
                return Err("clip frame range exceeds source scene".into());
            }
        }
        let overlap_frames = document.transition_frames;
        if overlap_frames == 0
            || overlap_frames > document.from.duration_frames
            || overlap_frames > document.to.duration_frames
        {
            return Err("transition frames must fit both clips and be positive".into());
        }
        let overlap_start = document.from.duration_frames - overlap_frames;
        let total = overlap_start
            .checked_add(document.to.duration_frames)
            .ok_or("timeline duration overflow")?;
        let first = Renderer::new_with_inputs(&from.scene, from.render_inputs.clone(), backend)?;
        let second = Renderer::new_with_inputs(&to.scene, to.render_inputs.clone(), backend)?;
        Ok(Self {
            manifest: std::fs::canonicalize(path)?,
            from,
            to,
            from_start: document.from.start_frame,
            to_start: document.to.start_frame,
            overlap_start,
            overlap_frames,
            ease,
            shader,
            colors,
            total,
            first,
            second,
            stats: FrameSourceStats::default(),
        })
    }

    /// Check the source frames used by an export before creating its destination.
    pub fn preflight_text(&self, backend: Backend) -> Result<(), Box<dyn Error>> {
        if backend == Backend::Gpu {
            // The outgoing and incoming clips retain their independent source clocks.
            let from_end = self.from_start + self.overlap_start + self.overlap_frames;
            let to_end = self.to_start + (self.total - self.overlap_start);
            for (project, frames) in [
                (&self.from, self.from_start..from_end),
                (&self.to, self.to_start..to_end),
            ] {
                rve_render::preflight_text_paint_range(
                    &project.scene,
                    &project.render_inputs,
                    backend,
                    frames,
                )?;
            }
        }
        Ok(())
    }

    pub fn shader_name(&self) -> &'static str {
        self.shader.name()
    }

    pub fn output_scene(&self) -> rve_scene::Scene {
        neutral_scene(&self.from.scene, self.total)
    }

    pub fn check_output(&self, output: &Path) -> Result<(), Box<dyn Error>> {
        self.from.check_output(output)?;
        self.to.check_output(output)?;
        let resolved = if output.exists() {
            std::fs::canonicalize(output)?
        } else {
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            std::fs::canonicalize(parent)?
                .join(output.file_name().ok_or("output needs a filename")?)
        };
        if resolved == self.manifest {
            return Err("output cannot overwrite the timeline".into());
        }
        Ok(())
    }

    pub fn mixed_audio(
        &self,
        cancel: &AtomicBool,
    ) -> Result<Option<rve_media::PcmAudio>, Box<dyn Error>> {
        if cancel.load(Ordering::Acquire) {
            return Err("transition audio cancelled".into());
        }
        let Some(format) = self
            .from
            .scene
            .audio
            .as_ref()
            .or(self.to.scene.audio.as_ref())
        else {
            return Ok(None);
        };
        let rate = format.sample_rate;
        let channels = usize::from(format.channels);
        let fps = self.from.scene.fps;
        let frames = fps.frame_ticks_floor(self.total, rate)?;
        let values = usize::try_from(frames)?
            .checked_mul(channels)
            .ok_or("audio sample count overflow")?;
        // Both buffers coexist during quantization; cap the combined working set.
        if values
            .checked_mul(6)
            .is_none_or(|bytes| bytes > 256 * 1024 * 1024)
        {
            return Err("transition PCM working set exceeds 256 MiB".into());
        }
        let mut mix = Vec::new();
        mix.try_reserve_exact(values)?;
        mix.resize(values, 0.0_f32);
        let overlap_start = fps.frame_ticks_floor(self.overlap_start, rate)?;
        let overlap_end = fps.frame_ticks_floor(self.overlap_start + self.overlap_frames, rate)?;
        let outgoing = MixSpec {
            rate,
            channels,
            fade_in: None,
            fade_out: (overlap_start < overlap_end).then_some((overlap_start, overlap_end)),
        };
        let incoming = MixSpec {
            rate,
            channels,
            fade_in: (overlap_start < overlap_end).then_some((overlap_start, overlap_end)),
            fade_out: None,
        };
        mix_clip(
            &self.from,
            self.from_start,
            0,
            self.overlap_start + self.overlap_frames,
            &outgoing,
            &mut mix,
            cancel,
        )?;
        mix_clip(
            &self.to,
            self.to_start,
            self.overlap_start,
            self.total,
            &incoming,
            &mut mix,
            cancel,
        )?;
        let mut samples = Vec::new();
        samples.try_reserve_exact(values)?;
        for (index, sample) in mix.into_iter().enumerate() {
            if index % 4096 == 0 && cancel.load(Ordering::Acquire) {
                return Err("transition audio cancelled".into());
            }
            if !sample.is_finite() {
                return Err("transition audio mix contains nonfinite samples".into());
            }
            samples.push(rve_audio::quantize_pcm16_sample(
                sample,
                Pcm16Quantization::Legacy,
            ));
        }
        Ok(Some(rve_media::PcmAudio {
            sample_rate: rate,
            channels: format.channels,
            samples,
        }))
    }
}

pub(super) fn neutral_scene(source: &rve_scene::Scene, total: u64) -> rve_scene::Scene {
    // The exporter validates only the output clock; actual visual and audio inputs stay captured separately.
    let mut scene = source.clone();
    scene.duration_frames = total;
    scene.audio = None;
    scene.layers.clear();
    scene.compositions.clear();
    scene.assets.clear();
    scene.fonts.clear();
    scene.font_scope = None;
    scene.camera = None;
    scene.rig = None;
    scene.output = None;
    scene.authoring = None;
    scene.authoring_instances.clear();
    scene
}

pub(super) fn parse_shader(name: &str) -> Result<TransitionKind, String> {
    match name {
        "flash-through-white" => Ok(TransitionKind::FlashThroughWhite),
        "chromatic-split" => Ok(TransitionKind::ChromaticSplit),
        "whip-pan" => Ok(TransitionKind::WhipPan),
        "cinematic-zoom" => Ok(TransitionKind::CinematicZoom),
        "gravitational-lens" => Ok(TransitionKind::GravitationalLens),
        "sdf-iris" => Ok(TransitionKind::SdfIris),
        "ripple-waves" => Ok(TransitionKind::RippleWaves),
        "light-leak" => Ok(TransitionKind::LightLeak),
        "crossfade" => Ok(TransitionKind::Crossfade),
        "ridged-burn" => Ok(TransitionKind::RidgedBurn),
        "swirl-vortex" => Ok(TransitionKind::SwirlVortex),
        _ => Err(format!("unsupported transition shader `{name}`")),
    }
}

pub(super) struct MixSpec {
    pub rate: u32,
    pub channels: usize,
    pub fade_in: Option<(u64, u64)>,
    pub fade_out: Option<(u64, u64)>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn mix_clip(
    project: &Project,
    source_frame: u64,
    global_start: u64,
    global_end: u64,
    spec: &MixSpec,
    mix: &mut [f32],
    cancel: &AtomicBool,
) -> Result<(), Box<dyn Error>> {
    if project.scene.audio.is_none() {
        return Ok(());
    }
    let fps = project.scene.fps;
    let dst_start = fps.frame_ticks_floor(global_start, spec.rate)?;
    let dst_end = fps.frame_ticks_floor(global_end, spec.rate)?;
    let src_start = fps.frame_ticks_floor(source_frame, spec.rate)?;
    let source_end_frame = source_frame
        .checked_add(global_end - global_start)
        .ok_or("audio clip frame overflow")?;
    let src_end = fps.frame_ticks_floor(source_end_frame, spec.rate)?;
    // Independently rounded source/destination windows can differ by one sample.
    let count = (dst_end - dst_start).min(src_end - src_start);
    if count == 0 {
        return Ok(());
    }
    let wanted_end = src_start
        .checked_add(count)
        .ok_or("audio clip sample overflow")?;
    let mut source = project
        .audio_inputs
        .timeline_source_cancellable(&project.scene, || cancel.load(Ordering::Acquire))?;
    let mut cursor = 0_u64;
    while cursor < wanted_end {
        let block = source
            .read_block_cancellable(4096, &mut || cancel.load(Ordering::Acquire))?
            .ok_or("source audio ended before the selected clip")?;
        if block.start_sample != cursor
            || block.format.sample_rate != spec.rate
            || usize::from(block.format.channels) != spec.channels
            || block.frames() == 0
        {
            return Err("source audio blocks are non-contiguous or changed format".into());
        }
        let end = cursor
            .checked_add(block.frames() as u64)
            .ok_or("audio cursor overflow")?;
        let first = cursor.max(src_start);
        let last = end.min(wanted_end);
        for sample in first..last {
            let destination = dst_start
                .checked_add(sample - src_start)
                .ok_or("audio destination overflow")?;
            // Independent entrance and exit gains compose when one scene borders two transitions.
            let fade_in = spec.fade_in.map_or(1.0, |(start, end)| {
                destination.saturating_sub(start).min(end - start) as f64 / (end - start) as f64
            });
            let fade_out = spec.fade_out.map_or(1.0, |(start, end)| {
                if destination < start {
                    1.0
                } else if destination >= end {
                    0.0
                } else {
                    1.0 - (destination - start) as f64 / (end - start) as f64
                }
            });
            let gain = fade_in * fade_out;
            let input_index = usize::try_from(sample - cursor)?
                .checked_mul(spec.channels)
                .ok_or("audio index overflow")?;
            let output_index = usize::try_from(destination)?
                .checked_mul(spec.channels)
                .ok_or("audio index overflow")?;
            for channel in 0..spec.channels {
                mix[output_index + channel] +=
                    (f64::from(block.samples[input_index + channel]) * gain) as f32;
            }
        }
        cursor = end;
    }
    Ok(())
}

impl FrameSource for Timeline {
    fn frame(&mut self, _scene: &rve_scene::Scene, index: u64) -> Result<Frame, MediaError> {
        if index >= self.total {
            return Err(MediaError::Configuration(
                "frame outside transition timeline".into(),
            ));
        }
        self.stats.frames_requested = self
            .stats
            .frames_requested
            .checked_add(1)
            .ok_or(MediaError::Overflow)?;
        let overlap_end = self.overlap_start + self.overlap_frames;
        if index < self.overlap_start {
            return draw(
                &mut self.first,
                &self.from.scene,
                self.from_start + index,
                &mut self.stats,
            );
        }
        let to_frame = self.to_start + index - self.overlap_start;
        if index >= overlap_end {
            return draw(&mut self.second, &self.to.scene, to_frame, &mut self.stats);
        }
        // Both scene clocks advance during the overlap, with a half-open duration.
        let a = draw(
            &mut self.first,
            &self.from.scene,
            self.from_start + index,
            &mut self.stats,
        )?;
        let b = draw(&mut self.second, &self.to.scene, to_frame, &mut self.stats)?;
        let linear = (index - self.overlap_start) as f64 / self.overlap_frames as f64;
        let progress = self.ease.evaluate(linear) as f32;
        let output = self
            .second
            .transition_with_colors(&a, &b, progress, self.shader, self.colors)
            .map_err(|e| MediaError::Render(e.to_string()))?;
        if self.second.backend() == Backend::Gpu {
            // The shader transition performs one additional readback beyond its two source draws.
            self.stats.gpu_readbacks = self
                .stats
                .gpu_readbacks
                .checked_add(1)
                .ok_or(MediaError::Overflow)?;
        }
        Ok(output)
    }
    fn source_stats(&self) -> FrameSourceStats {
        self.stats
    }
}

fn draw(
    renderer: &mut Renderer,
    scene: &rve_scene::Scene,
    index: u64,
    stats: &mut FrameSourceStats,
) -> Result<Frame, MediaError> {
    let frame = renderer
        .render(scene, index)
        .map_err(|e| MediaError::Render(e.to_string()))?;
    if let Some(diagnostics) = renderer.last_render_diagnostics() {
        stats.record_render(diagnostics)?;
    }
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn timeline_uses_both_clocks_and_rejects_invalid_inputs() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "transition-timeline-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        fs::create_dir_all(&root).unwrap();
        let scene = |color| {
            json!({"schema_version":9,"name":"timeline","width":16,"height":16,
            "fps":{"numerator":30,"denominator":1},"duration_frames":8,"background":color,"fonts":[],
            "layers":[{"id":"moving","content":{"type":"rect","width":3,"height":3},"color":[1,1,1,1],
                "animations":[{"property":"x","keyframes":[{"frame":0,"value":0},{"frame":7,"value":7}]}]}]})
        };
        fs::write(
            root.join("a.json"),
            serde_json::to_vec(&scene([0.7, 0.1, 0.1, 1.0])).unwrap(),
        )
        .unwrap();
        fs::write(
            root.join("b.json"),
            serde_json::to_vec(&scene([0.1, 0.1, 0.8, 1.0])).unwrap(),
        )
        .unwrap();
        let path = root.join("timeline.json");
        let mut doc = json!({"version":1,"from":{"scene":"a.json","start_frame":1,"duration_frames":6},
            "to":{"scene":"b.json","start_frame":2,"duration_frames":6},"transition_frames":4});
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let mut timeline = Timeline::open(&path, Backend::Cpu).unwrap();
        assert!(
            timeline
                .mixed_audio(&AtomicBool::new(false))
                .unwrap()
                .is_none()
        );
        assert!(timeline.mixed_audio(&AtomicBool::new(true)).is_err());
        let output = timeline.output_scene();
        assert_eq!(output.duration_frames, 8);
        for index in 0..8 {
            let actual = timeline.frame(&output, index).unwrap();
            let expected = if index < 2 {
                timeline
                    .first
                    .render(&timeline.from.scene, 1 + index)
                    .unwrap()
            } else if index >= 6 {
                timeline.second.render(&timeline.to.scene, index).unwrap()
            } else {
                let a = timeline
                    .first
                    .render(&timeline.from.scene, 1 + index)
                    .unwrap();
                let b = timeline.second.render(&timeline.to.scene, index).unwrap();
                rve_render::flash_through_white_reference(&a, &b, (index - 2) as f32 / 4.0).unwrap()
            };
            assert!(actual == expected, "timeline frame {index}");
        }
        let legacy_frame = timeline.frame(&output, 3).unwrap();
        doc["version"] = json!(2);
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let mut eased = Timeline::open(&path, Backend::Cpu).unwrap();
        let eased_output = eased.output_scene();
        let a = eased.first.render(&eased.from.scene, 4).unwrap();
        let b = eased.second.render(&eased.to.scene, 3).unwrap();
        // At a quarter of the overlap, power2.inOut maps 0.25 to 0.0625.
        let expected = rve_render::flash_through_white_reference(&a, &b, 0.0625).unwrap();
        let eased_frame = eased.frame(&eased_output, 3).unwrap();
        assert!(eased_frame == expected);
        assert!(eased_frame != legacy_frame);
        #[cfg(feature = "gpu")]
        if std::env::var_os("RVE_VERIFY_TRANSITION_GPU").is_some() {
            let mut gpu = Timeline::open(&path, Backend::Gpu).unwrap();
            let result = gpu.frame(&gpu.output_scene(), 3).unwrap();
            assert!(
                result
                    .rgba
                    .iter()
                    .zip(&eased_frame.rgba)
                    .all(|(a, b)| a.abs_diff(*b) <= 2)
            );
        }
        // An explicit linear override works even in the new format.
        doc["ease"] = json!("none");
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let mut override_timeline = Timeline::open(&path, Backend::Cpu).unwrap();
        let override_output = override_timeline.output_scene();
        assert!(override_timeline.frame(&override_output, 3).unwrap() == legacy_frame);
        doc["ease"] = json!("unsupported-ease");
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        assert!(Timeline::open(&path, Backend::Cpu).is_err());
        doc.as_object_mut().unwrap().remove("ease");
        doc["shader"] = json!("unknown-shader");
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        assert!(
            Timeline::open(&path, Backend::Cpu)
                .err()
                .unwrap()
                .to_string()
                .contains("unsupported transition shader")
        );
        doc.as_object_mut().unwrap().remove("shader");
        doc["version"] = json!(1);
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        assert!(timeline.frame(&output, 8).is_err());
        assert!(timeline.check_output(&path).is_err());
        assert!(timeline.check_output(&root.join("b.json")).is_err());
        doc["transition_frames"] = json!(7);
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        assert!(Timeline::open(&path, Backend::Cpu).is_err());
        doc["transition_frames"] = json!(4);
        doc["to"]["start_frame"] = json!(3);
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        assert!(Timeline::open(&path, Backend::Cpu).is_err());
        doc["to"]["start_frame"] = json!(2);
        let mut different_rate = scene([0.1, 0.1, 0.8, 1.0]);
        different_rate["fps"]["numerator"] = json!(25);
        fs::write(
            root.join("b.json"),
            serde_json::to_vec(&different_rate).unwrap(),
        )
        .unwrap();
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let error = Timeline::open(&path, Backend::Cpu)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("frame rates"), "{error}");
    }
}
