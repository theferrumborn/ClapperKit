//! Ordered, independently captured scene clips with bounded pairwise transitions.
use crate::transition_ease::TransitionEase;
use crate::transition_timeline::{MixSpec, mix_clip, neutral_scene, parse_shader};
use rve_audio::Pcm16Quantization;
use rve_media::{FrameSource, FrameSourceStats, MediaError, PcmAudio};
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

// These bounds cover captured inputs, not opaque graphics-driver allocations.
const MAX_CLIPS: usize = 64;
const MAX_RESIDENT_INPUT_BYTES: u64 = 512 * 1024 * 1024;
const MAX_AUDIO_SNAPSHOT_BYTES: u64 = 16 * 1024 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    scenes: Vec<ClipSpec>,
    #[serde(default)]
    audio_scene: Option<String>,
    #[serde(default)]
    analysis_source: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipSpec {
    scene: String,
    start_frame: u64,
    duration_frames: u64,
    #[serde(default)]
    transition: Option<TransitionSpec>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TransitionSpec {
    frames: u64,
    #[serde(default)]
    shader: Option<String>,
    #[serde(default)]
    ease: Option<String>,
    #[serde(default)]
    accent: Option<String>,
}

#[derive(Clone, Copy)]
struct Incoming {
    frames: u64,
    shader: TransitionKind,
    ease: TransitionEase,
    colors: rve_render::TransitionColors,
}

struct Clip {
    project: Project,
    source_start: u64,
    start: u64,
    end: u64,
    incoming: Option<Incoming>,
    renderer: Option<Renderer>,
}

struct AnalysisSource {
    configured: PathBuf,
    canonical: PathBuf,
    file: File,
}

pub struct MultiTimeline {
    manifest: PathBuf,
    clips: Vec<Clip>,
    audio_project: Option<Project>,
    analysis_source: Option<AnalysisSource>,
    backend: Backend,
    total: u64,
    fixed_input_bytes: u64,
    stats: FrameSourceStats,
}

impl MultiTimeline {
    /// Check only the source intervals used by this timeline.
    pub fn preflight_text(&self) -> Result<(), Box<dyn Error>> {
        if self.backend == Backend::Gpu {
            for clip in &self.clips {
                // The clip clock maps linearly to its half-open source interval.
                let source_end = clip.source_start + (clip.end - clip.start);
                rve_render::preflight_text_paint_range(
                    &clip.project.scene,
                    &clip.project.render_inputs,
                    self.backend,
                    clip.source_start..source_end,
                )?;
            }
        }
        Ok(())
    }

    pub fn open(path: &Path, backend: Backend) -> Result<Self, Box<dyn Error>> {
        let mut bytes = Vec::new();
        File::open(path)?.take(1_048_577).read_to_end(&mut bytes)?;
        if bytes.len() > 1_048_576 {
            return Err("transition timeline exceeds 1 MiB".into());
        }
        let document: Document = serde_json::from_slice(&bytes)?;
        if !matches!(document.version, 3 | 4) {
            return Err("unsupported multi-scene timeline version".into());
        }
        if document.scenes.is_empty() || document.scenes.len() > MAX_CLIPS {
            return Err("multi-scene timeline requires 1..=64 scenes".into());
        }
        let root = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let analysis_source = if let Some(name) = &document.analysis_source {
            if !rve_scene::safe_relative_path(name) {
                return Err("analysis source path must be safe and relative".into());
            }
            let root = std::fs::canonicalize(root)?;
            // Pin the source through the same descriptor-anchored opener as scene assets.
            let file = rve_graphics::open_project_asset(&root, Path::new(name))?;
            if !file.metadata()?.is_file() {
                return Err("analysis source must be a file inside the project".into());
            }
            let canonical = std::fs::canonicalize(root.join(name))?;
            if !canonical.starts_with(&root) {
                return Err("analysis source must be a file inside the project".into());
            }
            Some(AnalysisSource {
                configured: root.join(name),
                canonical,
                file,
            })
        } else {
            None
        };
        let mut clips: Vec<Clip> = Vec::with_capacity(document.scenes.len());
        let mut resident = 0_u64;
        let mut provider_resident = 0_u64;
        let mut audio_bytes = 0_u64;
        // Version 3 projects keep their original flash default; v4 follows HyperFrames.
        let default_shader = if document.version == 4 {
            "crossfade"
        } else {
            "flash-through-white"
        };
        for spec in document.scenes {
            if !rve_scene::safe_relative_path(&spec.scene) || spec.duration_frames == 0 {
                return Err("scene paths must be safe and clip durations positive".into());
            }
            let incoming = match spec.transition {
                None => None,
                Some(t) => {
                    if clips.is_empty() {
                        return Err("first scene cannot have an incoming transition".into());
                    }
                    if t.frames == 0 {
                        return Err(
                            "transition frames must be positive; omit transition for a cut".into(),
                        );
                    }
                    Some(Incoming {
                        frames: t.frames,
                        shader: parse_shader(t.shader.as_deref().unwrap_or(default_shader))?,
                        ease: TransitionEase::parse(t.ease.as_deref().unwrap_or("power2.inOut"))?,
                        colors: t
                            .accent
                            .as_deref()
                            .map(rve_render::TransitionColors::from_hex)
                            .transpose()?
                            .unwrap_or_default(),
                    })
                }
            };
            // Tighten each capture's I/O limits before opening the next project, not only afterward.
            let remaining = MAX_RESIDENT_INPUT_BYTES.saturating_sub(resident);
            let audio_remaining = MAX_AUDIO_SNAPSHOT_BYTES.saturating_sub(audio_bytes);
            let mut limits = rve_scene::ResourceLimits::default();
            limits.max_scene_bytes = limits.max_scene_bytes.min(remaining);
            limits.max_font_bytes = limits.max_font_bytes.min(remaining);
            limits.max_asset_bytes = limits.max_asset_bytes.min(remaining);
            limits.max_total_asset_bytes = limits.max_total_asset_bytes.min(remaining);
            limits.max_audio_asset_bytes = limits.max_audio_asset_bytes.min(audio_remaining);
            limits.max_total_audio_asset_bytes =
                limits.max_total_audio_asset_bytes.min(audio_remaining);
            let project = Project::open_with_limits_and_kernels(
                &root.join(&spec.scene),
                &limits,
                rve_render::kernels::TrustedKernelRegistry::builtin(),
            )?;
            if spec
                .start_frame
                .checked_add(spec.duration_frames)
                .is_none_or(|end| end > project.scene.duration_frames)
            {
                return Err("clip frame range exceeds source scene".into());
            }
            if let Some(first) = clips.first() {
                if first.project.scene.width != project.scene.width
                    || first.project.scene.height != project.scene.height
                    || first.project.scene.fps != project.scene.fps
                {
                    return Err(
                        "transition scenes must have identical dimensions and frame rates".into(),
                    );
                }
                if let Some(a) = clips
                    .iter()
                    .find_map(|clip| clip.project.scene.audio.as_ref())
                    && let Some(b) = project.scene.audio.as_ref()
                    && (a.sample_rate != b.sample_rate || a.channels != b.channels)
                {
                    return Err(
                        "transition audio requires matching sample rates and channels".into(),
                    );
                }
            }
            // Include captured fonts, assets, clip providers, audio metadata and scene JSON in the aggregate bound.
            let inputs = &project.render_inputs;
            let add = inputs
                .font_bytes
                .values()
                .chain(inputs.asset_bytes.values())
                .try_fold(0_u64, |n, value| n.checked_add(value.len() as u64))
                .ok_or("input budget overflow")?;
            let providers = inputs
                .clip_providers
                .values()
                .try_fold(0_u64, |n, provider| {
                    n.checked_add(provider.resident_bytes())
                })
                .ok_or("input budget overflow")?;
            let envelope = inputs
                .audio_envelope
                .as_ref()
                .map_or(0, |provider| provider.resident_bytes());
            provider_resident = provider_resident
                .checked_add(providers)
                .and_then(|n| n.checked_add(envelope))
                .ok_or("input budget overflow")?;
            resident = resident
                .checked_add(add)
                .and_then(|n| n.checked_add(providers))
                .and_then(|n| n.checked_add(envelope))
                .and_then(|n| n.checked_add(project.audio_inputs.resident_bytes()))
                .and_then(|n| n.checked_add(serde_json::to_vec(&project.scene).ok()?.len() as u64))
                .ok_or("input budget overflow")?;
            audio_bytes = audio_bytes
                .checked_add(project.audio_inputs.disk_bytes())
                .ok_or("audio snapshot budget overflow")?;
            if resident > MAX_RESIDENT_INPUT_BYTES || audio_bytes > MAX_AUDIO_SNAPSHOT_BYTES {
                return Err("multi-scene captured input budget exceeded".into());
            }
            let overlap = incoming.map_or(0, |t| t.frames);
            let start = if let Some(previous) = clips.last() {
                if overlap > previous.end - previous.start || overlap > spec.duration_frames {
                    return Err("transition frames must fit both adjacent clips".into());
                }
                previous.end - overlap
            } else {
                0
            };
            if clips.len() >= 2 && start < clips[clips.len() - 2].end {
                return Err("three-scene overlaps are not supported".into());
            }
            let end = start
                .checked_add(spec.duration_frames)
                .ok_or("timeline duration overflow")?;
            clips.push(Clip {
                project,
                source_start: spec.start_frame,
                start,
                end,
                incoming,
                renderer: None,
            });
        }
        let total = clips.last().ok_or("no scenes")?.end;
        let audio_project = if let Some(name) = document.audio_scene {
            if !rve_scene::safe_relative_path(&name) {
                return Err("audio scene path must be safe and relative".into());
            }
            // Charge the global project against the same aggregate limits as visual scenes.
            let remaining = MAX_RESIDENT_INPUT_BYTES.saturating_sub(resident);
            let audio_remaining = MAX_AUDIO_SNAPSHOT_BYTES.saturating_sub(audio_bytes);
            let mut limits = rve_scene::ResourceLimits::default();
            limits.max_scene_bytes = limits.max_scene_bytes.min(remaining);
            limits.max_font_bytes = limits.max_font_bytes.min(remaining);
            limits.max_asset_bytes = limits.max_asset_bytes.min(remaining);
            limits.max_total_asset_bytes = limits.max_total_asset_bytes.min(remaining);
            limits.max_audio_asset_bytes = limits.max_audio_asset_bytes.min(audio_remaining);
            limits.max_total_audio_asset_bytes =
                limits.max_total_audio_asset_bytes.min(audio_remaining);
            let project = Project::open_with_limits_and_kernels(
                &root.join(name),
                &limits,
                rve_render::kernels::TrustedKernelRegistry::builtin(),
            )?;
            let scene = &project.scene;
            if scene.audio.is_none()
                || scene.duration_frames != total
                || scene.fps != clips[0].project.scene.fps
            {
                return Err("global audio scene needs audio and the timeline's exact duration and frame rate".into());
            }
            if let Some(other) = clips.iter().find_map(|c| c.project.scene.audio.as_ref()) {
                let global = scene.audio.as_ref().ok_or("missing global audio")?;
                if global.sample_rate != other.sample_rate || global.channels != other.channels {
                    return Err(
                        "transition audio requires matching sample rates and channels".into(),
                    );
                }
            }
            let inputs = &project.render_inputs;
            let captured = inputs
                .font_bytes
                .values()
                .chain(inputs.asset_bytes.values())
                .try_fold(0_u64, |n, bytes| n.checked_add(bytes.len() as u64))
                .and_then(|n| n.checked_add(project.audio_inputs.resident_bytes()))
                .and_then(|n| n.checked_add(serde_json::to_vec(scene).ok()?.len() as u64))
                .ok_or("input budget overflow")?;
            let providers = inputs
                .clip_providers
                .values()
                .try_fold(
                    inputs
                        .audio_envelope
                        .as_ref()
                        .map_or(0, |p| p.resident_bytes()),
                    |n, p| n.checked_add(p.resident_bytes()),
                )
                .ok_or("input budget overflow")?;
            provider_resident = provider_resident
                .checked_add(providers)
                .ok_or("input budget overflow")?;
            resident = resident
                .checked_add(captured)
                .and_then(|n| n.checked_add(providers))
                .ok_or("input budget overflow")?;
            audio_bytes = audio_bytes
                .checked_add(project.audio_inputs.disk_bytes())
                .ok_or("audio snapshot budget overflow")?;
            if resident > MAX_RESIDENT_INPUT_BYTES || audio_bytes > MAX_AUDIO_SNAPSHOT_BYTES {
                return Err("multi-scene captured input budget exceeded".into());
            }
            Some(project)
        } else {
            None
        };
        Ok(Self {
            manifest: std::fs::canonicalize(path)?,
            clips,
            audio_project,
            analysis_source,
            backend,
            total,
            fixed_input_bytes: resident
                .checked_sub(provider_resident)
                .ok_or("input budget underflow")?,
            stats: FrameSourceStats::default(),
        })
    }

    fn check_input_budget(&self) -> Result<(), MediaError> {
        // Clip and audio-envelope providers can change residency after initial admission.
        let live = self
            .clips
            .iter()
            .try_fold(self.fixed_input_bytes, |total, clip| {
                let inputs = &clip.project.render_inputs;
                let total = total.checked_add(
                    inputs
                        .audio_envelope
                        .as_ref()
                        .map_or(0, |p| p.resident_bytes()),
                )?;
                inputs
                    .clip_providers
                    .values()
                    .try_fold(total, |n, provider| {
                        n.checked_add(provider.resident_bytes())
                    })
            })
            .and_then(|total| {
                let Some(project) = &self.audio_project else {
                    return Some(total);
                };
                let inputs = &project.render_inputs;
                let total = total.checked_add(
                    inputs
                        .audio_envelope
                        .as_ref()
                        .map_or(0, |p| p.resident_bytes()),
                )?;
                inputs
                    .clip_providers
                    .values()
                    .try_fold(total, |n, p| n.checked_add(p.resident_bytes()))
            })
            .ok_or(MediaError::Overflow)?;
        if live > MAX_RESIDENT_INPUT_BYTES {
            return Err(MediaError::Configuration(
                "multi-scene captured input budget exceeded".into(),
            ));
        }
        Ok(())
    }

    pub fn output_scene(&self) -> rve_scene::Scene {
        neutral_scene(&self.clips[0].project.scene, self.total)
    }

    pub fn transitions(&self) -> Vec<serde_json::Value> {
        self.clips
            .iter()
            .enumerate()
            .skip(1)
            .map(|(i, clip)| match clip.incoming {
                Some(t) => serde_json::json!({"from":i-1,"to":i,"start_frame":clip.start,
                "frames":t.frames,"shader":t.shader.name()}),
                None => {
                    serde_json::json!({"from":i-1,"to":i,"start_frame":clip.start,"type":"cut"})
                }
            })
            .collect()
    }

    pub fn check_output(&self, output: &Path) -> Result<(), Box<dyn Error>> {
        for clip in &self.clips {
            clip.project.check_output(output)?;
        }
        if let Some(project) = &self.audio_project {
            project.check_output(output)?;
        }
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
        if let Some(source) = &self.analysis_source {
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let destination = std::fs::canonicalize(parent)?
                .join(output.file_name().ok_or("output needs a filename")?);
            let mut same = resolved == source.configured
                || destination == source.configured
                || resolved == source.canonical;
            #[cfg(unix)]
            if resolved.exists() {
                use std::os::unix::fs::MetadataExt;
                let left = std::fs::metadata(&resolved)?;
                let right = source.file.metadata()?;
                same |= left.dev() == right.dev() && left.ino() == right.ino();
            }
            if same {
                return Err("output cannot overwrite the analysis audio".into());
            }
        }
        Ok(())
    }

    pub fn mixed_audio(&self, cancel: &AtomicBool) -> Result<Option<PcmAudio>, Box<dyn Error>> {
        if cancel.load(Ordering::Acquire) {
            return Err("transition audio cancelled".into());
        }
        let Some(format) = self
            .audio_project
            .as_ref()
            .and_then(|p| p.scene.audio.as_ref())
            .or_else(|| {
                self.clips
                    .iter()
                    .find_map(|c| c.project.scene.audio.as_ref())
            })
        else {
            return Ok(None);
        };
        let rate = format.sample_rate;
        let channels = usize::from(format.channels);
        let fps = self.clips[0].project.scene.fps;
        let count = usize::try_from(fps.frame_ticks_floor(self.total, rate)?)?
            .checked_mul(channels)
            .ok_or("audio sample count overflow")?;
        if count
            .checked_mul(6)
            .is_none_or(|bytes| bytes > 256 * 1024 * 1024)
        {
            return Err("transition PCM working set exceeds 256 MiB".into());
        }
        let mut mix = Vec::new();
        mix.try_reserve_exact(count)?;
        mix.resize(count, 0.0_f32);
        if let Some(project) = &self.audio_project {
            // Global music is mixed once on the master clock, independent of visual overlap.
            let spec = MixSpec {
                rate,
                channels,
                fade_in: None,
                fade_out: None,
            };
            mix_clip(project, 0, 0, self.total, &spec, &mut mix, cancel)?;
        }
        for (i, clip) in self.clips.iter().enumerate() {
            let fade_in = if clip.incoming.is_some() {
                Some((
                    fps.frame_ticks_floor(clip.start, rate)?,
                    fps.frame_ticks_floor(self.clips[i - 1].end, rate)?,
                ))
            } else {
                None
            };
            let fade_out = if self
                .clips
                .get(i + 1)
                .is_some_and(|next| next.incoming.is_some())
            {
                Some((
                    fps.frame_ticks_floor(self.clips[i + 1].start, rate)?,
                    fps.frame_ticks_floor(clip.end, rate)?,
                ))
            } else {
                None
            };
            let valid = |range: Option<(u64, u64)>| range.filter(|(a, b)| a < b);
            let spec = MixSpec {
                rate,
                channels,
                fade_in: valid(fade_in),
                fade_out: valid(fade_out),
            };
            mix_clip(
                &clip.project,
                clip.source_start,
                clip.start,
                clip.end,
                &spec,
                &mut mix,
                cancel,
            )?;
        }
        let mut samples = Vec::new();
        samples.try_reserve_exact(count)?;
        for (i, sample) in mix.into_iter().enumerate() {
            if i % 4096 == 0 && cancel.load(Ordering::Acquire) {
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
        Ok(Some(PcmAudio {
            sample_rate: rate,
            channels: format.channels,
            samples,
        }))
    }
}

impl FrameSource for MultiTimeline {
    fn frame(&mut self, _scene: &rve_scene::Scene, index: u64) -> Result<Frame, MediaError> {
        if index >= self.total {
            return Err(MediaError::Configuration(
                "frame outside transition timeline".into(),
            ));
        }
        self.check_input_budget()?;
        self.stats.frames_requested = self
            .stats
            .frames_requested
            .checked_add(1)
            .ok_or(MediaError::Overflow)?;
        let current = self
            .clips
            .partition_point(|clip| clip.start <= index)
            .checked_sub(1)
            .ok_or(MediaError::Overflow)?;
        let previous = (current > 0 && index < self.clips[current.saturating_sub(1)].end)
            .then_some(current.saturating_sub(1));
        // Release old devices before opening the next scene; no more than two renderers coexist.
        for (i, clip) in self.clips.iter_mut().enumerate() {
            if i != current && Some(i) != previous {
                clip.renderer = None;
            }
        }
        for i in previous.into_iter().chain(std::iter::once(current)) {
            let clip = &mut self.clips[i];
            if clip.renderer.is_none() {
                clip.renderer = Some(
                    Renderer::new_with_inputs(
                        &clip.project.scene,
                        clip.project.render_inputs.clone(),
                        self.backend,
                    )
                    .map_err(|e| MediaError::Render(e.to_string()))?,
                );
            }
        }
        let output = if let Some(previous) = previous {
            let (left, right) = self.clips.split_at_mut(current);
            let a = &mut left[previous];
            let b = &mut right[0];
            let from = draw(a, index, &mut self.stats)?;
            let to = draw(b, index, &mut self.stats)?;
            let transition = b
                .incoming
                .ok_or_else(|| MediaError::Configuration("missing overlap transition".into()))?;
            let progress = transition
                .ease
                .evaluate((index - b.start) as f64 / transition.frames as f64)
                as f32;
            let renderer = b
                .renderer
                .as_mut()
                .ok_or_else(|| MediaError::Render("missing renderer".into()))?;
            let output = renderer
                .transition_with_colors(&from, &to, progress, transition.shader, transition.colors)
                .map_err(|e| MediaError::Render(e.to_string()))?;
            if renderer.backend() == Backend::Gpu {
                self.stats.gpu_readbacks = self
                    .stats
                    .gpu_readbacks
                    .checked_add(1)
                    .ok_or(MediaError::Overflow)?;
            }
            output
        } else {
            draw(&mut self.clips[current], index, &mut self.stats)?
        };
        self.check_input_budget()?;
        Ok(output)
    }
    fn source_stats(&self) -> FrameSourceStats {
        self.stats
    }
}

fn draw(clip: &mut Clip, index: u64, stats: &mut FrameSourceStats) -> Result<Frame, MediaError> {
    let source_frame = clip
        .source_start
        .checked_add(index - clip.start)
        .ok_or(MediaError::Overflow)?;
    let renderer = clip
        .renderer
        .as_mut()
        .ok_or_else(|| MediaError::Render("missing renderer".into()))?;
    let frame = renderer
        .render(&clip.project.scene, source_frame)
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
    fn multi_scene_clocks_transitions_cuts_and_random_access() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "multi-scenes-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        fs::create_dir_all(&root).unwrap();
        for (name, color) in [
            ("a", [0.8, 0.0, 0.0, 1.0]),
            ("b", [0.0, 0.6, 0.0, 1.0]),
            ("c", [0.0, 0.0, 0.8, 1.0]),
            ("d", [0.4, 0.2, 0.0, 1.0]),
        ] {
            let scene = json!({"schema_version":9,"name":name,"width":16,"height":16,
                "fps":{"numerator":30,"denominator":1},"duration_frames":10,"background":color,"fonts":[],
                "layers":[{"id":"dot","content":{"type":"rect","width":3,"height":3},"color":[1,1,1,1],
                "animations":[{"property":"x","keyframes":[{"frame":0,"value":0},{"frame":9,"value":9}]}]}]});
            fs::write(
                root.join(format!("{name}.json")),
                serde_json::to_vec(&scene).unwrap(),
            )
            .unwrap();
        }
        let mut doc = json!({"version":3,"scenes":[
            {"scene":"a.json","start_frame":1,"duration_frames":6},
            {"scene":"b.json","start_frame":2,"duration_frames":5,
                "transition":{"frames":2,"shader":"flash-through-white","ease":"none"}},
            {"scene":"c.json","start_frame":1,"duration_frames":5,
                "transition":{"frames":2,"shader":"chromatic-split","ease":"none"}},
            {"scene":"d.json","start_frame":3,"duration_frames":3}]});
        let path = root.join("timeline.json");
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let mut timeline = MultiTimeline::open(&path, Backend::Cpu).unwrap();
        let output = timeline.output_scene();
        assert_eq!(output.duration_frames, 15);
        assert_eq!(timeline.transitions().len(), 3);
        assert_eq!(timeline.transitions()[2]["type"], "cut");
        let render = |name: &str, frame: u64| {
            let p = Project::open(&root.join(format!("{name}.json"))).unwrap();
            Renderer::new_with_inputs(&p.scene, p.render_inputs.clone(), Backend::Cpu)
                .unwrap()
                .render(&p.scene, frame)
                .unwrap()
        };
        for index in (0..15).chain([14, 1, 7, 3, 8]) {
            let actual = timeline.frame(&output, index).unwrap();
            let expected = match index {
                0..=3 => render("a", index + 1),
                4..=5 => rve_render::flash_through_white_reference(
                    &render("a", index + 1),
                    &render("b", index - 4 + 2),
                    (index - 4) as f32 / 2.0,
                )
                .unwrap(),
                6 => render("b", index - 4 + 2),
                7..=8 => rve_render::chromatic_split_reference(
                    &render("b", index - 4 + 2),
                    &render("c", index - 7 + 1),
                    (index - 7) as f32 / 2.0,
                )
                .unwrap(),
                9..=11 => render("c", index - 7 + 1),
                _ => render("d", index - 12 + 3),
            };
            assert!(actual == expected, "frame {index}");
            assert!(
                timeline
                    .clips
                    .iter()
                    .filter(|clip| clip.renderer.is_some())
                    .count()
                    <= 2
            );
        }
        assert!(timeline.check_output(&path).is_err());
        assert!(timeline.check_output(&root.join("d.json")).is_err());
        assert!(timeline.frame(&output, 15).is_err());
        struct VaryingProvider(std::sync::atomic::AtomicU64);
        impl rve_render::ClipFrameProvider for VaryingProvider {
            fn identity(&self) -> blake3::Hash {
                blake3::hash(b"varying-budget")
            }
            fn resident_bytes(&self) -> u64 {
                self.0.load(Ordering::Relaxed)
            }
            fn frame_at(
                &self,
                _: i64,
                _: std::num::NonZeroU32,
            ) -> Result<Option<rve_render::ClipFrameSnapshot>, String> {
                Ok(None)
            }
        }
        let provider = std::sync::Arc::new(VaryingProvider(std::sync::atomic::AtomicU64::new(0)));
        timeline.clips[0]
            .project
            .render_inputs
            .clip_providers
            .insert("budget-probe".into(), provider.clone());
        assert!(timeline.check_input_budget().is_ok());
        provider
            .0
            .store(MAX_RESIDENT_INPUT_BYTES, Ordering::Relaxed);
        assert!(timeline.frame(&output, 0).is_err());
        timeline.clips[0]
            .project
            .render_inputs
            .clip_providers
            .remove("budget-probe");
        #[cfg(feature = "gpu")]
        if std::env::var_os("RVE_VERIFY_TRANSITION_GPU").is_some() {
            let mut gpu = MultiTimeline::open(&path, Backend::Gpu).unwrap();
            let gpu_output = gpu.output_scene();
            for index in [4, 5, 7, 8, 12] {
                let expected = timeline.frame(&output, index).unwrap();
                let actual = gpu.frame(&gpu_output, index).unwrap();
                assert!(
                    actual
                        .rgba
                        .iter()
                        .zip(&expected.rgba)
                        .all(|(a, b)| a.abs_diff(*b) <= 2),
                    "GPU frame {index}"
                );
                assert!(
                    gpu.clips
                        .iter()
                        .filter(|clip| clip.renderer.is_some())
                        .count()
                        <= 2
                );
            }
        }
        doc["scenes"][2]["transition"]["frames"] = json!(4);
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let error = MultiTimeline::open(&path, Backend::Cpu)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("three-scene overlaps"), "{error}");
        let oversized = json!({"version":3,"scenes":vec![json!({"scene":"a.json","start_frame":0,"duration_frames":1}); 65]});
        fs::write(&path, serde_json::to_vec(&oversized).unwrap()).unwrap();
        assert!(
            MultiTimeline::open(&path, Backend::Cpu)
                .err()
                .unwrap()
                .to_string()
                .contains("1..=64")
        );
        let invalid_first = json!({"version":3,"scenes":[{"scene":"a.json","start_frame":0,
            "duration_frames":2,"transition":{"frames":1}}]});
        fs::write(&path, serde_json::to_vec(&invalid_first).unwrap()).unwrap();
        assert!(
            MultiTimeline::open(&path, Backend::Cpu)
                .err()
                .unwrap()
                .to_string()
                .contains("first scene")
        );
    }
}
