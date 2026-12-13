//! Copy selected media into a captured project and publish an editable sibling scene.

use rve_project::{CopiedMediaKind, CopiedMediaMetadata, Project};
use rve_render::{Backend, Renderer, kernels::TrustedKernelRegistry};
use rve_scene::{AssetKind, Content, Layer, ResourceLimits, Scene};
use serde_json::{Value, json};
use std::{
    error::Error,
    io::{self, Write},
    path::{Path, PathBuf},
};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn choose_id(
    provided: Option<String>,
    prefix: &str,
    used: impl Fn(&str) -> bool,
    existing_count: usize,
) -> Result<String, Box<dyn Error>> {
    if let Some(id) = provided {
        if !valid_id(&id) {
            return Err(invalid(
                "IDs require 1–128 ASCII letters, digits, dots, underscores or hyphens",
            )
            .into());
        }
        if used(&id) {
            return Err(invalid(format!("ID {id} is already in use")).into());
        }
        return Ok(id);
    }
    // A bounded search produces a deterministic ID without a random project change.
    (1..=existing_count.saturating_add(1))
        .map(|index| format!("{prefix}-{index}"))
        .find(|id| !used(id))
        .ok_or_else(|| invalid("could not allocate an unused media ID").into())
}

pub(super) fn output_path(project: &Project, requested: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let parent = requested
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if parent.canonicalize()? != project.root {
        return Err(
            invalid("output scene must be a new file in the current project directory").into(),
        );
    }
    let name = requested
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| invalid("output scene requires a UTF-8 filename"))?;
    if !rve_scene::safe_relative_path(name)
        || !name.to_ascii_lowercase().ends_with(".json")
        || name.to_ascii_lowercase().ends_with(".rve-source.json")
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '?' | '#' | '%'))
    {
        return Err(invalid("output requires a plain .json scene filename").into());
    }
    let output = project.root.join(name);
    match output.symlink_metadata() {
        Ok(_) => return Err(invalid("output scene already exists; choose a new filename").into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    // An unrelated existing sidecar must not become provenance for the new scene.
    let mut new_sidecar_name = name.to_owned();
    new_sidecar_name.push_str(".rve-source.json");
    match project.root.join(new_sidecar_name).symlink_metadata() {
        Ok(_) => {
            return Err(invalid(
                "output scene's source record already exists; choose a new filename",
            )
            .into());
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    // Use the original captured Project: the staged media destination does not yet exist.
    project.check_output(&output)?;
    let scene_name = project
        .scene_path
        .file_name()
        .ok_or_else(|| invalid("current scene needs a filename"))?;
    let mut sidecar_name = scene_name.to_os_string();
    sidecar_name.push(".rve-source.json");
    if output == project.root.join(&sidecar_name) {
        return Err(invalid("output is reserved for the current scene's source record").into());
    }
    let sidecar = project.root.join(&sidecar_name);
    match sidecar.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
        Ok(_) => {
            // Inspect only the bounded record: old scene and source media must not be recaptured.
            let name = sidecar_name
                .to_str()
                .ok_or_else(|| invalid("source record filename must be UTF-8"))?;
            let bytes = rve_graphics::read_project_asset(&project.root, Path::new(name), 64 * 1024)
                .map_err(|error| invalid(format!("cannot read source record: {error}")))?;
            let record: rve_project::import_source::ImportSourceRecord =
                serde_json::from_slice(&bytes)
                    .map_err(|error| invalid(format!("invalid source record: {error}")))?;
            if record.version != 1 || !rve_scene::safe_relative_path(&record.source_path) {
                return Err(
                    invalid("source record has an unsupported or unsafe source path").into(),
                );
            }
            if output == project.root.join(&record.source_path) {
                return Err(invalid("output is the recorded source path").into());
            }
            if let rve_project::import_source::ImportKind::Hyperframes {
                font: Some(font), ..
            } = record.import
            {
                if !rve_scene::safe_relative_path(&font.path) {
                    return Err(invalid("source record has an unsafe font path").into());
                }
                if output == project.root.join(font.path) {
                    return Err(invalid("output is the recorded source font path").into());
                }
            }
        }
    }
    Ok(output)
}

fn native_layer(
    id: String,
    content: Content,
    width: f64,
    height: f64,
    scene: &Scene,
    duration: u64,
) -> Layer {
    let transform = rve_scene::Transform {
        x: (f64::from(scene.width) - width) * 0.5,
        y: (f64::from(scene.height) - height) * 0.5,
        ..rve_scene::Transform::default()
    };
    // A fresh layer cannot inherit clocks, effects or authored ownership from an existing layer.
    Layer {
        id,
        content,
        color: [1.0; 4],
        transform,
        animations: Vec::new(),
        start_frame: 0,
        end_frame: Some(duration),
        gradient: None,
        mask: None,
        effects: Vec::new(),
        timeline: None,
        motion_path: None,
        depth: None,
        text_motion: None,
        text_layout: None,
        karaoke: None,
        rig_attachment: None,
        rig_playback: None,
        backdrop: None,
        geometry: None,
        sampling: None,
        audio_driver: None,
        clip_clock: None,
    }
}

pub(super) fn bounded_pretty_scene(scene: &Scene, limit: u64) -> Result<Vec<u8>, Box<dyn Error>> {
    struct Buffer {
        bytes: Vec<u8>,
        limit: u64,
    }
    impl Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let length = self
                .bytes
                .len()
                .checked_add(bytes.len())
                .ok_or_else(|| invalid("serialized scene length overflow"))?;
            if u64::try_from(length).map_or(true, |length| length > self.limit) {
                return Err(invalid(
                    "serialized scene exceeds the scene-file byte limit",
                ));
            }
            self.bytes
                .try_reserve(bytes.len())
                .map_err(|_| invalid("scene allocation failed"))?;
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    // The new raw JSON file must be readable under the same limit as its source project.
    let mut buffer = Buffer {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer_pretty(&mut buffer, scene)?;
    Ok(buffer.bytes)
}

/// Publish two independent files without replacing any existing project input.
pub(super) fn run(
    scene_path: &Path,
    input: &Path,
    output: &Path,
    asset_id: Option<String>,
    layer_id: Option<String>,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Value, Box<dyn Error>> {
    let limits = ResourceLimits::default();
    let project = Project::open_with_limits_and_kernels_cancellable(
        scene_path,
        &limits,
        TrustedKernelRegistry::builtin(),
        &mut cancelled,
    )?;
    let output = output_path(&project, output)?;
    let input = if input.is_absolute() {
        input.to_path_buf()
    } else {
        std::env::current_dir()?.join(input)
    };
    let input = input.canonicalize()?;
    let kind = match input
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png" | "svg") => CopiedMediaKind::Image,
        Some("mp4") => CopiedMediaKind::Video,
        _ => return Err(invalid("input must be a PNG, SVG or supported AV1 MP4 file").into()),
    };
    if kind == CopiedMediaKind::Video && project.scene.schema_version < 24 {
        return Err(invalid(
            "video clips require Scene24 or newer; upgrade the scene explicitly first",
        )
        .into());
    }
    let prefix = if kind == CopiedMediaKind::Video {
        "video"
    } else {
        "image"
    };
    let asset_id = choose_id(
        asset_id,
        &format!("{prefix}-asset"),
        |id| project.scene.assets.iter().any(|asset| asset.id == id),
        project.scene.assets.len(),
    )?;
    let layer_id = choose_id(
        layer_id,
        prefix,
        |id| project.scene.layers.iter().any(|layer| layer.id == id),
        project.scene.layers.len(),
    )?;
    if cancelled() {
        return Err(invalid("media import cancelled before publication").into());
    }

    let prepared = project.prepare_copied_media_asset(
        project.scene.clone(),
        &input,
        &asset_id,
        kind,
        &mut cancelled,
    )?;
    let relative = prepared.relative_path().to_owned();
    let copied_path = project.root.join(&relative);
    if output == copied_path {
        return Err(invalid("output scene cannot use the copied media destination").into());
    }
    let mut scene = prepared.candidate().scene.clone();
    let asset = scene
        .assets
        .iter()
        .find(|asset| asset.id == asset_id)
        .ok_or_else(|| invalid("captured media declaration is missing"))?;
    let (source_width, source_height, metadata) = match prepared.metadata() {
        CopiedMediaMetadata::Model => return Err(invalid("use model import for GLB files").into()),
        CopiedMediaMetadata::Image { width, height } => (*width, *height, None),
        CopiedMediaMetadata::Video(metadata) => (
            f64::from(metadata.width),
            f64::from(metadata.height),
            Some(metadata.clone()),
        ),
    };
    if !source_width.is_finite()
        || !source_height.is_finite()
        || source_width <= 0.0
        || source_height <= 0.0
    {
        return Err(invalid("captured media dimensions must be finite and positive").into());
    }
    let scale = (f64::from(scene.width) * 0.75 / source_width)
        .min(f64::from(scene.height) * 0.75 / source_height)
        .min(1.0);
    let width = source_width * scale;
    let height = source_height * scale;
    let (content, duration, media_kind) = match (asset.kind, metadata) {
        (AssetKind::Png, None) => (
            Content::Image {
                asset: asset_id.clone(),
                width,
                height,
            },
            scene.duration_frames,
            "png",
        ),
        (AssetKind::Svg, None) => (
            Content::Svg {
                asset: asset_id.clone(),
                width,
                height,
            },
            scene.duration_frames,
            "svg",
        ),
        (AssetKind::Clip, Some(metadata)) => {
            // Convert source sample duration to scene frames using exact rational arithmetic.
            let numerator = u128::from(metadata.sample_count)
                .checked_mul(u128::from(scene.fps.numerator))
                .and_then(|value| value.checked_mul(u128::from(metadata.source_fps.denominator)))
                .ok_or_else(|| invalid("video duration overflows the scene clock"))?;
            let denominator = u128::from(scene.fps.denominator)
                .checked_mul(u128::from(metadata.source_fps.numerator))
                .filter(|value| *value != 0)
                .ok_or_else(|| invalid("video frame rate is invalid"))?;
            let rounded = numerator / denominator + u128::from(numerator % denominator != 0);
            let duration = u64::try_from(rounded.min(u128::from(scene.duration_frames)))?;
            if duration == 0 || metadata.sample_count == 0 {
                return Err(invalid("video has no playable frames in this scene").into());
            }
            (
                Content::VideoClip {
                    asset: asset_id.clone(),
                    width,
                    height,
                    source_fps: metadata.source_fps,
                    source_start_frame: 0,
                    source_frames: metadata.sample_count,
                },
                duration,
                "av1_mp4",
            )
        }
        _ => return Err(invalid("captured media kind does not match its metadata").into()),
    };
    let layer = native_layer(layer_id.clone(), content, width, height, &scene, duration);
    scene.layers.push(layer);
    let prepared = prepared.with_scene(scene)?;
    let candidate = prepared.candidate();
    let media_bytes = candidate
        .render_inputs
        .asset_bytes
        .get(&asset_id)
        .ok_or_else(|| invalid("captured media bytes are missing"))?;
    let media_size = u64::try_from(media_bytes.len())?;
    let media_blake3 = blake3::hash(media_bytes).to_hex().to_string();
    let encoded = bounded_pretty_scene(&candidate.scene, limits.max_scene_bytes)?;
    let scene_blake3 = blake3::hash(&encoded).to_hex().to_string();
    let project_hash = candidate.content_hash.clone();
    // Prepare input/font bindings without producing pixels or replacing a live renderer.
    let _renderer = Renderer::new_with_inputs(
        &candidate.scene,
        candidate.render_inputs.clone(),
        Backend::Cpu,
    )?;
    if cancelled() {
        return Err(invalid("media import cancelled before publication").into());
    }
    let reused_existing = prepared.reuses_existing();
    let _published = prepared.publish()?;
    let retained = if reused_existing {
        "existing media was reused at"
    } else {
        "copied media was published at"
    };
    if cancelled() {
        return Err(invalid(format!(
            "media import cancelled; {retained} {}",
            copied_path.display()
        ))
        .into());
    }
    if let Err(error) = rve_project::atomic_write_new(&output, &encoded) {
        return Err(invalid(format!(
            "scene publication failed: {error}; {retained} {}",
            copied_path.display()
        ))
        .into());
    }
    // A null copied-media value distinguishes reuse from a newly published file.
    let newly_copied = (!reused_existing).then(|| copied_path.clone());
    Ok(json!({
        "scene":output,"media_path":relative,"media_file":copied_path,
        "copied_media":newly_copied,"reused_existing":reused_existing,
        "asset_id":asset_id,"layer_id":layer_id,"media_kind":media_kind,
        "media_bytes":media_size,"media_blake3":media_blake3,
        "scene_blake3":scene_blake3,"captured_project_hash":project_hash,
        "renderer_admission":"cpu","rendered":false,"media_is_linked":true
    }))
}
