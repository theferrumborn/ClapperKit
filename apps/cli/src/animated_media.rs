//! CLI authoring for local animated assets and ordered PNG sequences.
use clap::Subcommand;
use rve_scene::{FrameRate, ResourceLimits};
use serde_json::{Value, json};
use std::{
    error::Error,
    fs,
    path::{Component, Path, PathBuf},
};

const MAX_FRAMES: usize = 4096;

#[derive(Subcommand)]
pub(super) enum MediaCommand {
    /// Pack ordered PNG files into one reproducible native animation asset.
    /// Effect: writes a new output.
    PackPngSequence {
        /// Source rate as an integer or rational, such as 30 or 30000/1001.
        #[arg(long, value_parser = parse_fps)]
        fps: FrameRate,
        /// PNG inputs in the order supplied; repeat this option for each frame.
        #[arg(long, required = true, num_args = 1)]
        frame: Vec<PathBuf>,
        /// New .rvepng asset path; an existing file is never replaced.
        #[arg(long)]
        output: PathBuf,
    },
    /// Create a new editable scene referencing an animation within its project directory.
    /// Effect: writes a new output.
    Scene {
        /// Existing .gif, .rvepng or .lottie.json animation inside the output scene's directory tree.
        asset: PathBuf,
        /// New scene file. The parent directory becomes the asset root.
        #[arg(long)]
        output: PathBuf,
    },
}

pub(super) fn parse_fps(value: &str) -> Result<FrameRate, String> {
    let (numerator, denominator) = value.split_once('/').unwrap_or((value, "1"));
    let numerator = numerator
        .parse::<u32>()
        .map_err(|_| "FPS numerator must be a positive integer")?;
    let denominator = denominator
        .parse::<u32>()
        .map_err(|_| "FPS denominator must be a positive integer")?;
    FrameRate::new(numerator, denominator).map_err(|error| error.to_string())
}

fn extension_is(path: &Path, expected: &str) -> bool {
    path.extension()
        .and_then(|part| part.to_str())
        .is_some_and(|part| part.eq_ignore_ascii_case(expected))
}

fn pack(fps: FrameRate, paths: &[PathBuf], output: &Path) -> Result<Value, Box<dyn Error>> {
    if paths.is_empty() || paths.len() > MAX_FRAMES {
        return Err("provide between 1 and 4096 PNG frames".into());
    }
    if !extension_is(output, "rvepng") {
        return Err("PNG sequence output must use the .rvepng extension".into());
    }
    let limits = ResourceLimits::default();
    // Reserve headers before reading so the resulting asset fits normal project admission.
    let header = 20u64
        .checked_add(4u64 * paths.len() as u64)
        .ok_or("sequence header overflow")?;
    let mut remaining = limits
        .max_asset_bytes
        .checked_sub(header)
        .ok_or("sequence header exceeds asset limit")?;
    let mut frames = Vec::new();
    frames.try_reserve_exact(paths.len())?;
    for path in paths {
        let data = super::read_bounded_file(path, remaining)?;
        remaining = remaining
            .checked_sub(data.len() as u64)
            .ok_or("PNG sequence exceeds asset limit")?;
        frames.push(data);
    }
    let frame_refs: Vec<&[u8]> = frames.iter().map(Vec::as_slice).collect();
    let archive = rve_project::png_sequence::pack_png_sequence(
        fps,
        &frame_refs,
        limits.max_clip_frame_bytes,
    )?;
    if archive.len() as u64 > limits.max_asset_bytes {
        return Err("PNG sequence exceeds the default project asset limit".into());
    }
    // The ordinary provider admits the packaged result before it becomes visible on disk.
    let info = rve_project::animated_media_info(
        output.to_str().ok_or("output path must be UTF-8")?,
        &archive,
        &limits,
    )?;
    super::ensure_parent(output)?;
    rve_project::atomic_write_new(output, &archive)?;
    Ok(
        json!({"output": fs::canonicalize(output)?, "frames": info.frames,
        "width": info.width, "height": info.height, "fps": info.fps, "bytes": archive.len()}),
    )
}

fn scene(asset: &Path, output: &Path) -> Result<Value, Box<dyn Error>> {
    if rve_project::contains_internal_component(asset)
        || rve_project::contains_internal_component(output)
    {
        return Err("public paths cannot use reserved engine storage".into());
    }
    // A rooted scene uses only a normal relative path, checked against the canonical parent.
    let root = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let root = fs::canonicalize(root)?;
    if rve_project::contains_internal_component(&root) {
        return Err("scene root cannot resolve into reserved engine storage".into());
    }
    let source = fs::canonicalize(asset)?;
    if rve_project::contains_internal_component(&source) {
        return Err("asset cannot resolve into reserved engine storage".into());
    }
    let relative = source
        .strip_prefix(&root)
        .map_err(|_| "animation must be inside the scene output directory")?;
    // Store portable slash-separated paths even when the host uses another separator.
    let relative_text = relative
        .components()
        .map(|part| match part {
            Component::Normal(name) => name.to_str().ok_or("asset path must be UTF-8"),
            _ => Err("asset path must be project-relative"),
        })
        .collect::<Result<Vec<_>, _>>()?
        .join("/");
    let resolved = rve_graphics::resolve_project_asset(&root, Path::new(&relative_text))?;
    let limits = ResourceLimits::default();
    let bytes = super::read_bounded_file(&resolved, limits.max_asset_bytes)?;
    let info = rve_project::animated_media_info(&relative_text, &bytes, &limits)?;
    // AV1 output requires even dimensions; leave the source at its actual size.
    let width = info
        .width
        .checked_add(info.width % 2)
        .ok_or("canvas width overflow")?
        .max(16);
    let height = info
        .height
        .checked_add(info.height % 2)
        .ok_or("canvas height overflow")?
        .max(16);
    let document = json!({
        "schema_version": rve_scene::SCHEMA_VERSION,
        "name": "Animated media",
        "width": width, "height": height,
        "fps": info.fps, "duration_frames": info.frames,
        "background": [0.0, 0.0, 0.0, 0.0],
        "fonts": [],
        "assets": [{"id": "animation", "kind": "clip", "path": relative_text}],
        "layers": [{
            "id": "animation", "color": [1.0, 1.0, 1.0, 1.0],
            "content": {"type": "video_clip", "asset": "animation",
                "width": info.width, "height": info.height, "source_fps": info.fps,
                "source_start_frame": 0, "source_frames": info.frames}
        }]
    });
    let bytes = serde_json::to_vec_pretty(&document)?;
    let parsed = rve_scene::parse_scene_bytes(&bytes)?;
    parsed
        .validate_with_limits(&limits)
        .map_err(|errors| format!("invalid generated scene: {errors:?}"))?;
    rve_project::validate_inputs(&parsed, &root)?;
    super::ensure_parent(output)?;
    rve_project::atomic_write_new(output, &bytes)?;
    Ok(
        json!({"output": fs::canonicalize(output)?, "asset": relative_text,
        "frames": info.frames, "fps": info.fps, "canvas_width": width, "canvas_height": height,
        "source_width": info.width, "source_height": info.height}),
    )
}

pub(super) fn run(command: MediaCommand) -> Result<Value, Box<dyn Error>> {
    match command {
        MediaCommand::PackPngSequence { fps, frame, output } => pack(fps, &frame, &output),
        MediaCommand::Scene { asset, output } => scene(&asset, &output),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQUENCE: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn fps_parser_accepts_positive_integer_and_rational_rates() {
        assert_eq!(
            parse_fps("30").unwrap(),
            FrameRate {
                numerator: 30,
                denominator: 1
            }
        );
        assert_eq!(
            parse_fps("30000/1001").unwrap(),
            FrameRate {
                numerator: 30000,
                denominator: 1001
            }
        );
        for input in ["0", "30/0", "bad", "1/2/3", "-1"] {
            assert!(parse_fps(input).is_err(), "{input}");
        }
    }

    #[test]
    fn odd_png_sequence_creates_a_project_that_preserves_source_dimensions() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "animated-cli-{}-{}",
                std::process::id(),
                TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir(&root).unwrap();
        let source = root.join("source.png");
        rve_render::Frame {
            width: 17,
            height: 19,
            rgba: [80, 160, 220, 255].repeat(17 * 19),
        }
        .save_png_new(&source)
        .unwrap();
        let packed = root.join("sequence.rvepng");
        let output = root.join("scene.json");
        pack(parse_fps("30000/1001").unwrap(), &[source], &packed).unwrap();
        let original_archive = fs::read(&packed).unwrap();
        assert!(scene(&packed, &packed).is_err());
        assert_eq!(fs::read(&packed).unwrap(), original_archive);
        scene(&packed, &output).unwrap();
        let original_scene = fs::read(&output).unwrap();
        assert!(scene(&packed, &output).is_err());
        assert_eq!(fs::read(&output).unwrap(), original_scene);
        let project = rve_project::Project::open(&output).unwrap();
        assert_eq!((project.scene.width, project.scene.height), (18, 20));
        assert_eq!(project.scene.duration_frames, 1);
        assert!(matches!(
            &project.scene.layers[0].content,
            rve_scene::Content::VideoClip { width, height, source_frames: 1, .. }
                if *width == 17.0 && *height == 19.0
        ));
        // The test owns this freshly created directory and all of its files.
        fs::remove_dir_all(root).unwrap();
    }
}
