//! Persistent JSON-lines agent server, draft/quality scene helpers, managed recipe mutations, and bounded file I/O.

use crate::cli_args::*;
use rve_project::Project;
#[cfg(test)]
use rve_render::{Backend, Renderer};
use serde_json::{Value, json};
use std::{
    error::Error,
    fs,
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AgentLineRequest {
    #[serde(default)]
    id: Value,
    op: String,
    #[serde(default = "empty_arguments")]
    args: Value,
}

pub(crate) fn empty_arguments() -> Value {
    json!({})
}

pub(crate) fn read_agent_line(reader: &mut impl BufRead) -> io::Result<Option<(Vec<u8>, bool)>> {
    const LIMIT: usize = 8 * 1024 * 1024;
    let mut line = Vec::new();
    let mut oversized = false;
    let mut consumed_any = false;
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Ok(consumed_any.then_some((line, oversized)));
        }
        consumed_any = true;
        let newline = buffer.iter().position(|byte| *byte == b'\n');
        let count = newline.map_or(buffer.len(), |position| position + 1);
        let retain = count.min(LIMIT.saturating_sub(line.len()));
        line.extend_from_slice(&buffer[..retain]);
        oversized |= retain != count;
        reader.consume(count);
        // Drain an oversized message without retaining it, then resume at the next complete line.
        if newline.is_some() {
            return Ok(Some((line, oversized)));
        }
    }
}

pub(crate) fn serve_agent(root: &std::path::Path) -> Result<(), Box<dyn Error>> {
    let engine = rve_agent::Engine::open(root, rve_agent::AgentLimits::default())?;
    let input = io::stdin();
    let mut input = input.lock();
    let output = io::stdout();
    let mut output = output.lock();
    while let Some((line, oversized)) = read_agent_line(&mut input)? {
        if !oversized && line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let response = if oversized {
            json!({"id":null,"error":{"code":"invalid_request","message":"JSON line exceeds 8 MiB transport budget"}})
        } else {
            match serde_json::from_slice::<AgentLineRequest>(&line) {
                Ok(request) => match engine.dispatch(&request.op, request.args) {
                    Ok(result) => json!({"id":request.id,"result":result}),
                    Err(error) => json!({"id":request.id,"error":error}),
                },
                Err(error) => {
                    json!({"id":null,"error":{"code":"invalid_request","message":error.to_string().chars().take(2048).collect::<String>()}})
                }
            }
        };
        serde_json::to_writer(&mut output, &response)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    // The persistent process owns the worker; closing stdin invokes its documented shutdown policy.
    Ok(())
}

// Video and image-sequence exports select the same half-open interval on the source clock.
pub(crate) fn parse_frame_interval(value: &str) -> Result<std::ops::Range<u64>, &'static str> {
    let (start, end) = value
        .split_once("..")
        .ok_or("range must be START..END or START..=END")?;
    let start = start
        .parse::<u64>()
        .map_err(|_| "range start must be a frame index")?;
    let end = match end.strip_prefix('=') {
        Some(last) => last
            .parse::<u64>()
            .ok()
            .and_then(|last| last.checked_add(1)),
        None => end.parse::<u64>().ok(),
    }
    .ok_or("range end must be a representable frame boundary")?;
    if start >= end {
        return Err("range must be non-empty");
    }
    Ok(start..end)
}

#[cfg(test)]
mod frame_interval_tests {
    use super::*;

    #[test]
    fn frame_intervals_use_exclusive_output_boundaries() {
        assert_eq!(parse_frame_interval("12..=16").unwrap(), 12..17);
        assert_eq!(parse_frame_interval("12..17").unwrap(), 12..17);
        // A single inclusive frame is valid; an unrepresentable end cannot wrap to zero.
        assert_eq!(parse_frame_interval("0..=0").unwrap(), 0..1);
        for value in [
            "0..0",
            "4..=3",
            "2..1",
            "..",
            "4",
            "-1..2",
            "1..=18446744073709551615",
        ] {
            assert!(parse_frame_interval(value).is_err(), "{value}");
        }
    }

    #[test]
    fn profile_defaults_and_explicit_overrides_are_portable() {
        let (scale, samples, backend) = quality_settings(None, None, None, None);
        assert_eq!((scale, samples), (1.0, None));
        assert!(matches!(backend, BackendChoice::Auto));
        for (profile, expected_scale, expected_samples) in [
            (QualityProfile::Previs, 0.25, 1),
            (QualityProfile::Draft, 0.5, 2),
            (QualityProfile::Final, 1.0, 4),
        ] {
            let (scale, samples, backend) = quality_settings(Some(profile), None, None, None);
            assert_eq!((scale, samples), (expected_scale, Some(expected_samples)));
            assert!(matches!(backend, BackendChoice::Auto));
            let (scale, samples, backend) =
                quality_settings(Some(profile), Some(0.75), Some(8), Some(BackendChoice::Gpu));
            assert_eq!((scale, samples), (0.75, Some(8)));
            assert!(matches!(backend, BackendChoice::Gpu));
            let (_, _, cpu_backend) =
                quality_settings(Some(profile), None, None, Some(BackendChoice::Cpu));
            assert!(matches!(cpu_backend, BackendChoice::Cpu));
        }
        assert_eq!(
            quality_encoder_settings(None, None, None, None, None, false),
            (10, 120, 2, 0, false)
        );
        assert_eq!(
            quality_encoder_settings(Some(QualityProfile::Previs), None, None, None, None, false),
            (10, 140, 4, 4, true)
        );
        assert_eq!(
            quality_encoder_settings(Some(QualityProfile::Draft), None, None, None, None, false),
            (10, 120, 4, 8, true)
        );
        assert_eq!(
            quality_encoder_settings(Some(QualityProfile::Final), None, None, None, None, false),
            (8, 100, 8, 8, true)
        );
        assert_eq!(
            quality_encoder_settings(
                Some(QualityProfile::Draft),
                Some(6),
                Some(90),
                Some(2),
                Some(0),
                false
            ),
            (6, 90, 2, 0, true)
        );
        assert_eq!(quality_worker_settings(None, None, None), (0, 0));
        assert_eq!(
            quality_worker_settings(Some(QualityProfile::Previs), None, None),
            (4, 4)
        );
        assert_eq!(
            quality_worker_settings(Some(QualityProfile::Draft), Some(8), None),
            (8, 4)
        );
        assert_eq!(
            quality_worker_settings(Some(QualityProfile::Final), None, Some(1)),
            (4, 1)
        );
        // Exercise the exact validator registered on the render subcommand.
        assert_eq!(parse_temporal_samples("1").unwrap(), 1);
        assert_eq!(parse_temporal_samples("16").unwrap(), 16);
        for value in ["0", "17", "256", "-1", "NaN"] {
            assert!(parse_temporal_samples(value).is_err());
        }
    }

    #[test]
    fn profile_preserves_clock_and_uses_integer_sample_when_disabled() {
        let scene: rve_scene::Scene = serde_json::from_value(json!({
            "schema_version": 1, "name": "quality", "width": 1919, "height": 1079,
            "fps": {"numerator":30000,"denominator":1001}, "duration_frames": 12,
            "background": [0,0,0,1], "fonts": [], "layers": []
        }))
        .unwrap();
        let original = Project::in_memory(scene).unwrap();
        let untouched =
            quality_temporal_project(std::borrow::Cow::Borrowed(&original), None).unwrap();
        assert!(matches!(untouched, std::borrow::Cow::Borrowed(_)));
        let draft = draft_project(&original, 0.25).unwrap();
        assert_eq!((draft.scene.width, draft.scene.height), (480, 270));
        let blur = quality_temporal_project(draft, Some(4)).unwrap();
        assert_eq!(blur.scene.fps, original.scene.fps);
        assert_eq!(blur.scene.duration_frames, original.scene.duration_frames);
        assert_eq!(blur.scene.exposure_plan(5).unwrap().samples.len(), 4);
        let sharp = quality_temporal_project(blur, Some(1)).unwrap();
        let exposure = sharp.scene.exposure_plan(5).unwrap();
        assert_eq!(exposure.samples, vec![rve_scene::FrameSample::integer(5)]);
        assert!(!exposure.enabled);
        assert!(quality_temporal_project(std::borrow::Cow::Borrowed(&original), Some(17)).is_err());
    }

    #[test]
    fn draft_scene_preserves_legacy_translucent_background_and_source() {
        let scene: rve_scene::Scene = serde_json::from_value(json!({
            "schema_version": 1, "name": "alpha", "width": 64, "height": 48,
            "fps": {"numerator":30,"denominator":1}, "duration_frames": 3,
            "background": [0.25,0.5,0.75,0.5], "fonts": [], "layers": []
        }))
        .unwrap();
        let original = Project::in_memory(scene).unwrap();
        let draft = draft_project(&original, 0.5).unwrap();
        assert_eq!(original.scene.schema_version, 1);
        assert_eq!((draft.scene.width, draft.scene.height), (32, 24));
        let center = |project: &Project| {
            let mut renderer = Renderer::new_with_inputs(
                &project.scene,
                project.render_inputs.clone(),
                Backend::Cpu,
            )
            .unwrap();
            let frame = renderer.render(&project.scene, 1).unwrap();
            let offset = ((frame.height / 2 * frame.width + frame.width / 2) * 4) as usize;
            <[u8; 4]>::try_from(&frame.rgba[offset..offset + 4]).unwrap()
        };
        assert_eq!(center(&draft), center(&original));
    }
}

/// Shrink a project's scene for draft review by nesting it at `scale` on a smaller canvas.
pub(crate) fn draft_project(
    project: &Project,
    scale: f64,
) -> Result<std::borrow::Cow<'_, Project>, Box<dyn Error>> {
    if scale == 1.0 {
        return Ok(std::borrow::Cow::Borrowed(project));
    }
    if !(scale > 0.0 && scale < 1.0) {
        return Err("scale must be in (0,1]".into());
    }
    // Even dimensions keep the draft encodable as 4:2:0 if it is later rendered to video.
    let side = |value: u32| (((f64::from(value) * scale / 2.0).round() as u32) * 2).max(2);
    let scene = rve_project::recanvas::recanvas(
        &project.scene,
        side(project.scene.width),
        side(project.scene.height),
        false,
    )?;
    Ok(std::borrow::Cow::Owned(project.snapshot_with_scene(scene)?))
}

// Edit only a captured in-memory scene; audio, FPS and range clock remain untouched.
pub(crate) fn quality_temporal_project<'a>(
    project: std::borrow::Cow<'a, Project>,
    samples: Option<u8>,
) -> Result<std::borrow::Cow<'a, Project>, Box<dyn Error>> {
    let Some(samples) = samples else {
        return Ok(project);
    };
    if !(1..=16).contains(&samples) {
        return Err("temporal samples must be in 1..=16".into());
    }
    let previous = project
        .scene
        .output
        .as_ref()
        .and_then(|o| o.temporal.as_ref());
    if samples == 1 && previous.is_none() {
        return Ok(project);
    }
    let mut scene = if samples > 1 && project.scene.schema_version < 10 {
        rve_scene::migrate_to_v10(&project.scene)
            .map_err(|e| format!("temporal migration failed: {e:?}"))?
    } else {
        project.scene.clone()
    };
    let temporal = if samples == 1 {
        None
    } else {
        let (shutter, boundary) = match previous {
            Some(rve_scene::TemporalOutput::MotionBlur {
                shutter, boundary, ..
            }) => (*shutter, *boundary),
            None => (
                rve_scene::ShutterFraction {
                    numerator: 1,
                    denominator: 2,
                },
                rve_scene::TemporalBoundary::Clamp,
            ),
        };
        Some(rve_scene::TemporalOutput::MotionBlur {
            samples,
            shutter,
            boundary,
        })
    };
    // Preserve dither/pixel-canvas options while changing just the root exposure plan.
    let output = scene.output.get_or_insert(rve_scene::OutputSettings {
        dither: None,
        temporal: None,
        pixel_canvas: None,
    });
    output.temporal = temporal;
    Ok(std::borrow::Cow::Owned(project.snapshot_with_scene(scene)?))
}

pub(crate) fn ensure_parent(path: &std::path::Path) -> Result<(), rve_project::ProjectError> {
    rve_project::prepare_public_parent(path)
}

pub(crate) struct ThemeTokens(std::collections::BTreeMap<String, [f32; 4]>);

impl<'de> serde::Deserialize<'de> for ThemeTokens {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UniqueTokens;
        impl<'de> serde::de::Visitor<'de> for UniqueTokens {
            type Value = ThemeTokens;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an object of at most 64 distinct theme tokens")
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<Self::Value, M::Error> {
                let mut tokens = std::collections::BTreeMap::new();
                while let Some((name, color)) = map.next_entry::<String, [f32; 4]>()? {
                    // Reject ambiguous duplicate keys instead of silently taking the last value.
                    if tokens.contains_key(&name) {
                        return Err(serde::de::Error::custom("duplicate theme token"));
                    }
                    if tokens.len() >= 64 {
                        return Err(serde::de::Error::custom("too many theme tokens"));
                    }
                    tokens.insert(name, color);
                }
                Ok(ThemeTokens(tokens))
            }
        }
        deserializer.deserialize_map(UniqueTokens)
    }
}

pub(crate) fn source_hash(
    source: &rve_project::style::RecipeSourceEnvelope,
) -> Result<String, Box<dyn Error>> {
    struct HashWriter {
        hasher: blake3::Hasher,
        remaining: usize,
    }
    impl Write for HashWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > self.remaining {
                return Err(io::Error::other("recipe source exceeds byte limit"));
            }
            self.remaining -= bytes.len();
            self.hasher.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    // Hash the same bounded canonical bytes that the immutable store publishes.
    let mut writer = HashWriter {
        hasher: blake3::Hasher::new(),
        remaining: rve_project::style::MAX_SOURCE_BYTES,
    };
    serde_json::to_writer(&mut writer, source)?;
    Ok(writer.hasher.finalize().to_hex().to_string())
}

// The raw compiler remains stable; published standalone scenes use the current schema.
pub(crate) fn current_standalone_scene(
    scene: &rve_scene::Scene,
) -> Result<rve_scene::Scene, Box<dyn Error>> {
    rve_scene::migrate_to_v35(scene).map_err(|errors| {
        format!("cannot migrate recipe scene to current schema: {errors:?}").into()
    })
}

pub(crate) fn scene_file_bytes(scene: &rve_scene::Scene) -> Result<Vec<u8>, Box<dyn Error>> {
    struct BoundedScene {
        bytes: Vec<u8>,
        limit: usize,
    }
    impl Write for BoundedScene {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if data.len() > self.limit.saturating_sub(self.bytes.len()) {
                return Err(io::Error::other("scene exceeds serialized byte budget"));
            }
            self.bytes.extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    // Bound the actual on-disk JSON before publishing either source or scene.
    let mut writer = BoundedScene {
        bytes: Vec::new(),
        limit: usize::try_from(rve_scene::ResourceLimits::default().max_scene_bytes)?,
    };
    serde_json::to_writer_pretty(&mut writer, scene)?;
    Ok(writer.bytes)
}

pub(crate) fn prune_unused_fonts(
    scene: &std::path::Path,
    expected_hash: &str,
) -> Result<Value, Box<dyn Error>> {
    if rve_project::contains_internal_component(scene) {
        return Err("scene uses reserved engine storage".into());
    }
    let scene = fs::canonicalize(scene)?;
    if rve_project::contains_internal_component(&scene) {
        return Err("scene uses reserved engine storage".into());
    }
    let parent = scene.parent().ok_or("scene has no parent")?;
    let cancel = Arc::new(AtomicBool::new(false));
    let signal_cancel = Arc::clone(&cancel);
    ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release))?;
    let cancelled = || cancel.load(Ordering::Acquire);
    let _lease = rve_project::scene_writer::SceneWriterLease::try_acquire(parent)?
        .ok_or("another scene writer is active")?;
    let capture = || {
        Project::open_with_limits_and_kernels_cancellable(
            &scene,
            &rve_scene::ResourceLimits::default(),
            rve_render::kernels::TrustedKernelRegistry::builtin(),
            cancelled,
        )
    };
    let project = capture()?;
    if project.content_hash != expected_hash {
        return Err("project changed; inspect again and provide its current content_hash".into());
    }
    let result = rve_project::font_cleanup::prune_unused_fonts(&project.scene)?;
    drop(project);
    if cancelled() {
        return Err("operation cancelled".into());
    }
    // Validate the candidate and recheck the captured project before any publication.
    let document_bytes = if result.removed_ids.is_empty() {
        None
    } else {
        let bytes = scene_file_bytes(&result.scene)?;
        rve_project::validate_inputs_cancellable(&result.scene, parent, cancelled)?;
        Some(bytes)
    };
    let current = capture()?;
    if current.content_hash != expected_hash {
        return Err("project changed during font cleanup".into());
    }
    drop(current);
    if cancelled() {
        return Err("operation cancelled".into());
    }
    // An empty cleanup leaves the original scene bytes and formatting untouched.
    let changed = document_bytes.is_some();
    let content_hash = if let Some(bytes) = document_bytes {
        rve_project::atomic_write(&scene, &bytes)?;
        Project::open(&scene)?.content_hash
    } else {
        expected_hash.to_owned()
    };
    Ok(
        json!({"scene":scene,"operation":"prune-unused","changed":changed,
        "removed_ids":result.removed_ids,"content_hash":content_hash}),
    )
}

// Resolve the existing parent before publication, so JSON output never serializes an opaque OS path.
pub(crate) fn migration_output_identity(
    output: &Path,
) -> Result<(PathBuf, String), Box<dyn Error>> {
    let name = output
        .file_name()
        .ok_or("migration output requires a filename")?;
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = fs::canonicalize(parent)?;
    let absolute = parent.join(name);
    let output_json = absolute
        .to_str()
        .ok_or("migration output path cannot be represented as JSON")?
        .to_owned();
    Ok((parent, output_json))
}

pub(crate) fn migrate_managed(
    scene: &std::path::Path,
    output: &std::path::Path,
    expected_hash: &str,
    target_version: Option<u32>,
) -> Result<Value, Box<dyn Error>> {
    use rve_project::style::{self, RecipeSourceStore};
    if rve_project::contains_internal_component(scene)
        || rve_project::contains_internal_component(output)
    {
        return Err("scene or output uses reserved engine storage".into());
    }
    let scene = fs::canonicalize(scene)?;
    if rve_project::contains_internal_component(&scene) {
        return Err("scene uses reserved engine storage".into());
    }
    let parent = scene.parent().ok_or("scene has no parent")?;
    let cancel = Arc::new(AtomicBool::new(false));
    let signal_cancel = Arc::clone(&cancel);
    ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release))?;
    let cancelled = || cancel.load(Ordering::Acquire);
    let _lease = rve_project::scene_writer::SceneWriterLease::try_acquire(parent)?
        .ok_or("another scene writer is active")?;
    let capture = || {
        Project::open_with_limits_and_kernels_cancellable(
            &scene,
            &rve_scene::ResourceLimits::default(),
            rve_render::kernels::TrustedKernelRegistry::builtin(),
            cancelled,
        )
    };
    let project = capture()?;
    if project.content_hash != expected_hash {
        return Err("project changed; inspect again and provide its current content_hash".into());
    }
    project.check_output(output)?;
    let (output_parent, output_json) = migration_output_identity(output)?;
    if output_parent != project.root {
        return Err("migration output must remain beside the original scene assets".into());
    }
    let store = RecipeSourceStore::open_existing(parent)?.ok_or("recipe source store not found")?;
    let whole_scene = project.scene.authoring.is_some();
    let instance_count = project.scene.authoring_instances.len();
    let target_version = target_version.unwrap_or(rve_scene::SCHEMA_VERSION);
    let sources = if target_version == 28 || target_version == rve_scene::SCHEMA_VERSION {
        // Use the same aggregate source budget and hash checks as the GUI migration.
        rve_project::managed_migration::load_sources_v28(&project, cancelled)?
    } else {
        // Preserve the existing source and default-version contracts for older targets.
        let mut sources = Vec::with_capacity(instance_count.max(usize::from(whole_scene)));
        for receipt_hash in project
            .scene
            .authoring
            .iter()
            .map(|r| &r.storage_hash)
            .chain(
                project
                    .scene
                    .authoring_instances
                    .iter()
                    .map(|r| &r.storage_hash),
            )
        {
            let source = store
                .load_envelope_cancellable(receipt_hash, cancelled)?
                .ok_or("recipe source not found")?;
            sources.push((source, receipt_hash.clone()));
        }
        sources
    };
    let candidate = if whole_scene {
        let (source, hash) = sources.first().ok_or("recipe source not found")?;
        // The Compiler1 receipt remains bound to its original Scene17 output.
        match target_version {
            20 => style::migrate_managed_scene_to_scene20(&project.scene, source, hash)?,
            21 => style::migrate_managed_scene_to_scene21(&project.scene, source, hash)?,
            22 => style::migrate_managed_scene_to_scene22(&project.scene, source, hash)?,
            23 => style::migrate_managed_scene_to_scene23(&project.scene, source, hash)?,
            28 => style::migrate_managed_scene_to_scene28(&project.scene, source, hash)?,
            rve_scene::SCHEMA_VERSION => {
                style::migrate_managed_scene_to_current(&project.scene, source, hash)?
            }
            _ => {
                return Err(
                    "whole-scene managed migration supports targets 20 through 23, 28 or the current version".into(),
                );
            }
        }
    } else {
        match target_version {
            19 => style::migrate_managed_instances_to_scene19(&project.scene, &sources)?,
            21 => style::migrate_managed_instances_to_scene21(&project.scene, &sources)?,
            22 => style::migrate_managed_instances_to_scene22(&project.scene, &sources)?,
            23 => style::migrate_managed_instances_to_scene23(&project.scene, &sources)?,
            28 => style::migrate_managed_instances_to_scene28(&project.scene, &sources)?,
            rve_scene::SCHEMA_VERSION => {
                style::migrate_managed_instances_to_current(&project.scene, &sources)?
            }
            _ => {
                return Err(
                    "managed instance migration supports targets 19, 21, 22, 23, 28 or the current version".into(),
                );
            }
        }
    };
    let bytes = scene_file_bytes(&candidate)?;
    rve_project::validate_inputs_cancellable(&candidate, parent, cancelled)?;
    let candidate_inputs = rve_render::RendererInputs::load_with_limits(
        &candidate,
        parent,
        &rve_scene::ResourceLimits::default(),
    )?;
    // A descriptor may occur under several old IDs; all captured bytes must agree.
    for font in &candidate.fonts {
        let mut matching = project
            .scene
            .fonts
            .iter()
            .filter(|item| item.path == font.path && item.family == font.family);
        let old = matching
            .next()
            .ok_or("migrated font has no original descriptor")?;
        let captured = project
            .render_inputs
            .font_bytes
            .get(&old.id)
            .ok_or("original font snapshot is missing")?;
        if matching.any(|item| project.render_inputs.font_bytes.get(&item.id) != Some(captured))
            || candidate_inputs.font_bytes.get(&font.id) != Some(captured)
        {
            return Err("font bytes changed during migration".into());
        }
    }
    if candidate_inputs.asset_bytes != project.render_inputs.asset_bytes {
        return Err("asset bytes changed during migration".into());
    }
    // Re-read content-addressed source files and the original snapshot before publication.
    for (source, hash) in &sources {
        let current = store
            .load_envelope_cancellable(hash, cancelled)?
            .ok_or("recipe source disappeared")?;
        if serde_json::to_vec(&current)? != serde_json::to_vec(source)? {
            return Err("recipe source changed during migration".into());
        }
    }
    let current = capture()?;
    if current.content_hash != expected_hash {
        return Err("project changed during managed migration".into());
    }
    if cancelled() {
        return Err("operation cancelled".into());
    }
    rve_project::atomic_write_new(output, &bytes)?;
    let migrated = Project::open(output)?;
    Ok(
        json!({"output":output_json,"schema_version":migrated.scene.schema_version,
        "content_hash":migrated.content_hash,"instances":instance_count,"whole_scene":whole_scene}),
    )
}

pub(crate) fn edit_whole(command: WholeCommand) -> Result<Value, Box<dyn Error>> {
    use rve_project::style::{self, RecipeBuild, RecipeSourceEnvelope, RecipeSourceStore};
    let (scene, expected_hash, recipe, operation) = match command {
        WholeCommand::Verify {
            scene,
            expected_hash,
        } => (scene, expected_hash, None, "verify"),
        WholeCommand::Compose {
            scene,
            expected_hash,
            recipe,
        } => (scene, expected_hash, Some(recipe), "compose"),
        WholeCommand::Detach {
            scene,
            expected_hash,
        } => (scene, expected_hash, None, "detach"),
    };
    if rve_project::contains_internal_component(&scene) {
        return Err("scene uses reserved engine storage".into());
    }
    let scene = fs::canonicalize(scene)?;
    if rve_project::contains_internal_component(&scene) {
        return Err("scene uses reserved engine storage".into());
    }
    let parent = scene.parent().ok_or("scene has no parent")?;
    let cancel = Arc::new(AtomicBool::new(false));
    let signal_cancel = Arc::clone(&cancel);
    ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release))?;
    let cancelled = || cancel.load(Ordering::Acquire);
    let _lease = rve_project::scene_writer::SceneWriterLease::try_acquire(parent)?
        .ok_or("another scene writer is active")?;
    let capture = || {
        Project::open_with_limits_and_kernels_cancellable(
            &scene,
            &rve_scene::ResourceLimits::default(),
            rve_render::kernels::TrustedKernelRegistry::builtin(),
            cancelled,
        )
    };
    let project = capture()?;
    if project.content_hash != expected_hash {
        return Err("project changed; inspect again and provide its current content_hash".into());
    }
    let receipt = project
        .scene
        .authoring
        .as_ref()
        .ok_or("whole-scene receipt missing")?;
    let old_hash = receipt.storage_hash.clone();
    let mut stored_old = None;
    if operation != "detach" {
        let store = RecipeSourceStore::open_existing(parent)?.ok_or("recipe source not found")?;
        let old = store
            .load_envelope_cancellable(&old_hash, cancelled)?
            .ok_or("recipe source not found")?;
        style::verify_managed_scene(&project.scene, &old, &old_hash)?;
        stored_old = Some(old);
    }
    let mut pending = None;
    let document = match operation {
        "verify" => None,
        "detach" => Some(style::detach_managed_scene(&project.scene)?),
        "compose" => {
            let recipe: RecipeBuild = serde_json::from_slice(&read_recipe_file(
                recipe.as_ref().ok_or("recipe missing")?,
            )?)?;
            let source = RecipeSourceEnvelope::compiler1(recipe);
            let hash = source_hash(&source)?;
            let next = style::prepare_managed_recompose(
                &project.scene,
                stored_old.as_ref().ok_or("recipe source not found")?,
                &old_hash,
                &source,
                &hash,
            )?;
            pending = Some((source, hash));
            Some(next)
        }
        _ => return Err("invalid whole-scene operation".into()),
    };
    drop(project);
    let document_bytes = if let Some(document) = &document {
        let bytes = scene_file_bytes(document)?;
        rve_project::validate_inputs_cancellable(document, parent, cancelled)?;
        Some(bytes)
    } else {
        None
    };
    // Recheck both the immutable source and the captured project before publication.
    if let Some(old) = &stored_old {
        let store = RecipeSourceStore::open_existing(parent)?.ok_or("recipe source not found")?;
        let current = store
            .load_envelope_cancellable(&old_hash, cancelled)?
            .ok_or("recipe source disappeared")?;
        if serde_json::to_vec(&current)? != serde_json::to_vec(old)? {
            return Err("recipe source changed during whole-scene operation".into());
        }
    }
    let current = capture()?;
    if current.content_hash != expected_hash {
        return Err("project changed during whole-scene operation".into());
    }
    drop(current);
    let storage_hash = if let Some((source, expected)) = pending {
        // Publish the immutable source before the scene, as in instance composition.
        let actual =
            RecipeSourceStore::new(parent)?.store_envelope_cancellable(&source, cancelled)?;
        if actual != expected {
            return Err("stored recipe hash changed".into());
        }
        Some(actual)
    } else {
        None
    };
    if cancelled() {
        return Err("operation cancelled".into());
    }
    let content_hash = if let Some(bytes) = document_bytes {
        rve_project::atomic_write(&scene, &bytes)?;
        Project::open(&scene)?.content_hash
    } else {
        expected_hash
    };
    Ok(
        json!({"scene":scene,"operation":operation,"content_hash":content_hash,
        "storage_hash":storage_hash,"verified":operation == "verify"}),
    )
}

// Modern hosts can contain unrelated video or cropped assets, so verify every receipt.
pub(crate) fn verify_modern_instance_sources(
    scene: &rve_scene::Scene,
    root: &std::path::Path,
    pending: Option<(&rve_project::style::RecipeSourceEnvelope, &str)>,
    cancelled: &impl Fn() -> bool,
) -> Result<(), Box<dyn Error>> {
    if !(23..=28).contains(&scene.schema_version) || scene.authoring_instances.is_empty() {
        return Ok(());
    }
    let store = rve_project::style::RecipeSourceStore::open_existing(root)?;
    for receipt in &scene.authoring_instances {
        let source = if let Some((source, _hash)) = pending.filter(|(source, hash)| {
            *hash == receipt.storage_hash
                && source.recipe.request.instance_id == receipt.instance_id
        }) {
            source.clone()
        } else {
            store
                .as_ref()
                .ok_or("recipe source store not found")?
                .load_envelope_cancellable(&receipt.storage_hash, cancelled)?
                .ok_or("managed instance source not found")?
        };
        rve_project::style::verify_managed_instance(
            scene,
            &receipt.instance_id,
            &source,
            &receipt.storage_hash,
        )?;
    }
    Ok(())
}

pub(crate) fn edit_instance(command: InstanceCommand) -> Result<Value, Box<dyn Error>> {
    use rve_project::style::{self, RecipeBuild, RecipeSourceEnvelope, RecipeSourceStore};
    let (scene, expected_hash, instance, recipe, operation) = match command {
        InstanceCommand::Attach {
            scene,
            expected_hash,
            recipe,
        } => (scene, expected_hash, None, Some(recipe), "attach"),
        InstanceCommand::Compose {
            scene,
            expected_hash,
            instance,
            recipe,
        } => (
            scene,
            expected_hash,
            Some(instance),
            Some(recipe),
            "compose",
        ),
        InstanceCommand::Detach {
            scene,
            expected_hash,
            instance,
        } => (scene, expected_hash, Some(instance), None, "detach"),
    };
    if rve_project::contains_internal_component(&scene) {
        return Err("scene uses reserved engine storage".into());
    }
    let scene = fs::canonicalize(scene)?;
    if rve_project::contains_internal_component(&scene) {
        return Err("scene uses reserved engine storage".into());
    }
    let parent = scene.parent().ok_or("scene has no parent")?;
    let source = recipe
        .map(|path| -> Result<_, Box<dyn Error>> {
            let recipe: RecipeBuild = serde_json::from_slice(&read_recipe_file(&path)?)?;
            Ok(RecipeSourceEnvelope::compiler1(recipe))
        })
        .transpose()?;
    let cancel = Arc::new(AtomicBool::new(false));
    let signal_cancel = Arc::clone(&cancel);
    ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release))?;
    let cancelled = || cancel.load(Ordering::Acquire);
    let _lease = rve_project::scene_writer::SceneWriterLease::try_acquire(parent)?
        .ok_or("another scene writer is active")?;
    let capture = || {
        Project::open_with_limits_and_kernels_cancellable(
            &scene,
            &rve_scene::ResourceLimits::default(),
            rve_render::kernels::TrustedKernelRegistry::builtin(),
            cancelled,
        )
    };
    let project = capture()?;
    if project.content_hash != expected_hash {
        return Err("project changed; inspect again and provide its current content_hash".into());
    }
    if matches!(operation, "attach" | "compose") {
        // Other managed instances must not become silently invalid during a modern edit.
        verify_modern_instance_sources(&project.scene, parent, None, &cancelled)?;
    }
    let mut pending = None;
    let (document, selected) = match (operation, source, instance) {
        ("attach", Some(source), None) => {
            let hash = source_hash(&source)?;
            let selected = source.recipe.request.instance_id.clone();
            let next = style::attach_managed_instance(&project.scene, &source, &hash)?;
            pending = Some((source, hash));
            (next, selected)
        }
        ("compose", Some(source), Some(selected)) => {
            let record = project
                .scene
                .authoring_instances
                .iter()
                .find(|item| item.instance_id == selected)
                .ok_or("managed instance not found")?;
            let store =
                RecipeSourceStore::open_existing(parent)?.ok_or("recipe source not found")?;
            let old = store
                .load_envelope_cancellable(&record.storage_hash, cancelled)?
                .ok_or("recipe source not found")?;
            // The selected receipt and both sources must name exactly the requested instance.
            if old.recipe.request.instance_id != selected
                || source.recipe.request.instance_id != selected
            {
                return Err("recipe source does not match selected instance".into());
            }
            let hash = source_hash(&source)?;
            let next = style::recompose_managed_instance(
                &project.scene,
                &selected,
                &old,
                &record.storage_hash,
                &source,
                &hash,
            )?;
            pending = Some((source, hash));
            (next, selected)
        }
        ("detach", None, Some(selected)) => (
            style::detach_managed_instance(&project.scene, &selected)?,
            selected,
        ),
        _ => return Err("invalid instance operation".into()),
    };
    drop(project);
    if cancelled() {
        return Err("operation cancelled".into());
    }
    let document_bytes = scene_file_bytes(&document)?;
    rve_project::validate_inputs_cancellable(&document, parent, cancelled)?;
    let current = capture()?;
    if current.content_hash != expected_hash {
        return Err("project changed during instance update".into());
    }
    if matches!(operation, "attach" | "compose") {
        verify_modern_instance_sources(&current.scene, parent, None, &cancelled)?;
        verify_modern_instance_sources(
            &document,
            parent,
            pending
                .as_ref()
                .map(|(source, hash)| (source, hash.as_str())),
            &cancelled,
        )?;
    }
    drop(current);
    let storage_hash = if let Some((source, expected)) = pending {
        // Source-first publication never replaces a previous immutable source.
        let actual =
            RecipeSourceStore::new(parent)?.store_envelope_cancellable(&source, cancelled)?;
        if actual != expected {
            return Err("stored recipe hash changed".into());
        }
        Some(actual)
    } else {
        None
    };
    if cancelled() {
        return Err("operation cancelled".into());
    }
    rve_project::atomic_write(&scene, &document_bytes)?;
    let updated = Project::open(&scene)?;
    Ok(
        json!({"scene":scene,"operation":operation,"instance":selected,"content_hash":updated.content_hash,"storage_hash":storage_hash}),
    )
}

pub(crate) fn theme_instance(
    scene: &std::path::Path,
    instance: &str,
    expected_hash: &str,
    tokens: &std::path::Path,
) -> Result<Value, Box<dyn Error>> {
    use rve_project::style::{RecipeSourceStore, prepare_instance_theme};
    if rve_project::contains_internal_component(scene) {
        return Err("scene uses reserved engine storage".into());
    }
    let scene = fs::canonicalize(scene)?;
    if rve_project::contains_internal_component(&scene) {
        return Err("scene uses reserved engine storage".into());
    }
    let parent = scene.parent().ok_or("scene has no parent")?;
    let ThemeTokens(tokens) = serde_json::from_slice(&read_recipe_file(tokens)?)?;
    let cancel = Arc::new(AtomicBool::new(false));
    let signal_cancel = Arc::clone(&cancel);
    ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release))?;
    let cancelled = || cancel.load(Ordering::Acquire);
    // Hold the same project-scoped writer lease used by shared-engine edits.
    let _lease = rve_project::scene_writer::SceneWriterLease::try_acquire(parent)?
        .ok_or("another scene writer is active")?;
    let capture = || {
        Project::open_with_limits_and_kernels_cancellable(
            &scene,
            &rve_scene::ResourceLimits::default(),
            rve_render::kernels::TrustedKernelRegistry::builtin(),
            cancelled,
        )
    };
    let project = capture()?;
    if project.content_hash != expected_hash {
        return Err("project changed; inspect again and provide its current content_hash".into());
    }
    verify_modern_instance_sources(&project.scene, parent, None, &cancelled)?;
    let record = project
        .scene
        .authoring_instances
        .iter()
        .find(|record| record.instance_id == instance)
        .ok_or("managed instance not found")?;
    let old_hash = record.storage_hash.clone();
    let store = RecipeSourceStore::open_existing(parent)?.ok_or("recipe source not found")?;
    let source = store
        .load_envelope_cancellable(&old_hash, cancelled)?
        .ok_or("recipe source not found")?;
    let prepared = prepare_instance_theme(&project.scene, instance, &source, &old_hash, &tokens)?;
    let unchanged = prepared.storage_hash == old_hash
        && serde_json::to_vec(&prepared.scene)? == serde_json::to_vec(&project.scene)?;
    drop(project);
    if cancelled() {
        return Err("operation cancelled".into());
    }
    let document_bytes = if !unchanged {
        let bytes = scene_file_bytes(&prepared.scene)?;
        rve_project::validate_inputs_cancellable(&prepared.scene, parent, cancelled)?;
        Some(bytes)
    } else {
        None
    };
    let current = capture()?;
    if current.content_hash != expected_hash {
        return Err("project changed during theme update".into());
    }
    verify_modern_instance_sources(&current.scene, parent, None, &cancelled)?;
    verify_modern_instance_sources(
        &prepared.scene,
        parent,
        Some((&prepared.source, prepared.storage_hash.as_str())),
        &cancelled,
    )?;
    if unchanged {
        // A verified no-op never rewrites the source or the scene.
        return Ok(
            json!({"scene":scene,"instance":instance,"content_hash":current.content_hash,"storage_hash":old_hash,"changed":false}),
        );
    }
    drop(current);
    // New immutable sources are published first; later failure may retain an orphan.
    let stored = store.store_envelope_cancellable(&prepared.source, cancelled)?;
    if stored != prepared.storage_hash {
        return Err("stored recipe hash changed".into());
    }
    if cancelled() {
        return Err("operation cancelled".into());
    }
    rve_project::atomic_write(
        &scene,
        &document_bytes.ok_or("missing changed scene bytes")?,
    )?;
    // After publication report the authoritative persisted project; do not claim rollback.
    let updated = Project::open(&scene)?;
    Ok(
        json!({"scene":scene,"instance":instance,"content_hash":updated.content_hash,"storage_hash":stored,"changed":true}),
    )
}

pub(crate) fn read_recipe_file(path: &std::path::Path) -> Result<Vec<u8>, Box<dyn Error>> {
    read_bounded_file(path, 1024 * 1024)
}

pub(crate) fn encode_recipe_request(
    request: &rve_project::style::RecipeRequest,
) -> Result<Vec<u8>, Box<dyn Error>> {
    // Prefer readable output, but never publish a request this CLI cannot read back.
    let pretty = serde_json::to_vec_pretty(request)?;
    if pretty.len() <= rve_project::style::MAX_SOURCE_BYTES {
        return Ok(pretty);
    }
    let compact = serde_json::to_vec(request)?;
    if compact.len() > rve_project::style::MAX_SOURCE_BYTES {
        return Err("caption request exceeds source byte limit".into());
    }
    Ok(compact)
}

pub(crate) fn read_bounded_file(
    path: &std::path::Path,
    limit: u64,
) -> Result<Vec<u8>, Box<dyn Error>> {
    // Avoid FIFO blocking and controlling-terminal acquisition before the handle check.
    #[cfg(unix)]
    let flags =
        nix::fcntl::OFlag::O_RDONLY | nix::fcntl::OFlag::O_NONBLOCK | nix::fcntl::OFlag::O_CLOEXEC;
    // nix does not expose O_NOCTTY on Redox.
    #[cfg(all(unix, not(target_os = "redox")))]
    let flags = flags | nix::fcntl::OFlag::O_NOCTTY;
    #[cfg(unix)]
    let file = fs::File::from(nix::fcntl::open(
        path,
        flags,
        nix::sys::stat::Mode::empty(),
    )?);
    // Other platforms retain their existing open and handle-validation behavior.
    #[cfg(not(unix))]
    let file = fs::File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > limit {
        if limit == 1024 * 1024 {
            return Err("authoring input must be a regular file of at most 1 MiB".into());
        }
        return Err("authoring input must be a regular file within its byte limit".into());
    }
    read_opened_bounded(file, limit)
}

pub(crate) fn read_opened_bounded(file: impl Read, limit: u64) -> Result<Vec<u8>, Box<dyn Error>> {
    // A capped read catches growth after stat without first allocating the entire input.
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        if limit == 1024 * 1024 {
            return Err("authoring input grew beyond 1 MiB".into());
        }
        return Err("authoring input grew beyond its byte limit".into());
    }
    Ok(bytes)
}

#[cfg(all(test, unix))]
mod bounded_input_tests {
    use super::{read_bounded_file, read_opened_bounded};
    use std::{
        fs,
        os::unix::fs::symlink,
        path::PathBuf,
        process::Command,
        thread,
        time::{Duration, Instant},
    };

    struct OwnedFixture(PathBuf);
    impl Drop for OwnedFixture {
        fn drop(&mut self) {
            // Only remove a directory exclusively created by this test.
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn fifo_is_rejected_without_writer() {
        const CHILD: &str = "RVE_FIFO_TEST_CHILD";
        if let Some(root) = std::env::var_os(CHILD) {
            let root = PathBuf::from(root);
            let fifo = root.join("input");
            nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRUSR).unwrap();
            let alias = root.join("alias");
            symlink(&fifo, &alias).unwrap();
            // No writer exists; both paths must fail after opening the same FIFO handle.
            assert!(read_bounded_file(&fifo, 1024).is_err());
            assert!(read_bounded_file(&alias, 1024).is_err());
            return;
        }
        let root = std::env::temp_dir().join(format!("rve-cli-fifo-{}", std::process::id()));
        // Exclusive creation precedes ownership and cleanup of this fixture.
        fs::create_dir(&root).unwrap();
        let fixture = OwnedFixture(root);
        // Isolate the potentially blocking regression so the test has a firm timeout.
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "bounded_input_tests::fifo_is_rejected_without_writer",
            ])
            .env(CHILD, &fixture.0)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("opening FIFO did not return before timeout");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn regular_file_still_obeys_limit() {
        let path = std::env::temp_dir().join(format!("rve-cli-bounded-{}", std::process::id()));
        // Reserve exclusively so a stale or unrelated file cannot be overwritten.
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        std::io::Write::write_all(&mut file, b"abcd").unwrap();
        drop(file);
        // Check both the accepted boundary and rejection of an oversized file.
        assert_eq!(read_bounded_file(&path, 4).unwrap(), b"abcd");
        assert!(read_bounded_file(&path, 3).is_err());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn opened_file_growth_respects_the_actual_read_budget() {
        let root = std::env::temp_dir().join(format!("rve-cli-growth-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let fixture = OwnedFixture(root);
        let path = fixture.0.join("input");
        let mut writer = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        std::io::Write::write_all(&mut writer, b"ab").unwrap();
        drop(writer);
        let reader = fs::File::open(&path).unwrap();
        assert_eq!(reader.metadata().unwrap().len(), 2);
        let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut writer, b"cd").unwrap();
        drop(writer);
        // A real append after the metadata snapshot is accepted up to the limit.
        assert_eq!(read_opened_bounded(reader, 4).unwrap(), b"abcd");
        let reader = fs::File::open(&path).unwrap();
        assert_eq!(reader.metadata().unwrap().len(), 4);
        let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut writer, b"e").unwrap();
        drop(writer);
        assert!(
            read_opened_bounded(reader, 4)
                .unwrap_err()
                .to_string()
                .contains("input grew beyond its byte limit")
        );
    }
}
