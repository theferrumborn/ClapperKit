//! Preserve the exact admitted inputs of an opt-in CLI render before encoding starts.

use std::{
    error::Error,
    fs, io,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use rve_project::{
    Project,
    project_package::{CapturedPackageOptions, prepare_captured_declared_inputs},
};
use rve_scene::ResourceLimits;
use serde_json::{Value, json};

/// A new archive destination, with explicit storage and optional managed-source budgets.
pub(crate) struct SnapshotOptions {
    pub output: PathBuf,
    pub max_bytes: u64,
    pub managed_max_bytes: Option<u64>,
}

fn normalized_destination(path: &Path) -> Result<PathBuf, Box<dyn Error>> {
    path.file_name()
        .ok_or("snapshot/render output requires a filename")?;
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut resolved = PathBuf::new();
    // Resolve existing ancestors before '..', while missing directories remain purely lexical.
    for part in absolute.components() {
        match part {
            Component::Prefix(_) | Component::RootDir => resolved.push(part.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(name) => {
                resolved.push(name);
                match fs::symlink_metadata(&resolved) {
                    Ok(_) => resolved = resolved.canonicalize()?,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
    }
    Ok(resolved)
}

/// Reject conflicting file destinations before any output parent directories are created.
pub(crate) fn preflight(snapshot: &Path, render_outputs: &[&Path]) -> Result<(), Box<dyn Error>> {
    let paths = std::iter::once(snapshot).chain(render_outputs.iter().copied());
    let destinations = paths
        .map(normalized_destination)
        .collect::<Result<Vec<_>, _>>()?;
    for (index, left) in destinations.iter().enumerate() {
        let folded_left = PathBuf::from(left.to_string_lossy().to_lowercase());
        for right in &destinations[index + 1..] {
            let folded_right = PathBuf::from(right.to_string_lossy().to_lowercase());
            if left.starts_with(right)
                || right.starts_with(left)
                || folded_left.starts_with(&folded_right)
                || folded_right.starts_with(&folded_left)
            {
                return Err(
                    "snapshot and render file destinations must not coincide or contain each other"
                        .into(),
                );
            }
        }
    }
    Ok(())
}

fn destination(path: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .ok_or("snapshot/render output requires a filename")?;
    Ok(parent.canonicalize()?.join(name))
}

pub(crate) fn publish(
    project: &Project,
    options: &SnapshotOptions,
    render_outputs: &[&Path],
    limits: &ResourceLimits,
    cancel: &AtomicBool,
) -> Result<Value, Box<dyn Error>> {
    if options.max_bytes == 0 || options.managed_max_bytes == Some(0) {
        return Err("snapshot byte budgets must be positive".into());
    }
    // Check every destination before publishing; the later exporter may replace its output.
    let archive = destination(&options.output)?;
    let archive_json = archive
        .to_str()
        .ok_or("snapshot output must be valid UTF-8 for JSON")?;
    for path in render_outputs {
        let other = destination(path)?;
        if archive == other || archive_json.to_lowercase() == other.to_string_lossy().to_lowercase()
        {
            return Err("project snapshot must differ from every render output".into());
        }
    }
    // The captured archive API protects declared paths without reopening mutable public inputs.
    let cancelled = || cancel.load(Ordering::Acquire);
    let format = if options.managed_max_bytes.is_some() {
        "RVEDECL3"
    } else {
        "RVEDECL1"
    };
    let prepared = prepare_captured_declared_inputs(
        project,
        project.scene.clone(),
        &archive,
        limits,
        &CapturedPackageOptions {
            archive_byte_budget: options.max_bytes,
            extras: None,
            managed_source_budget: options.managed_max_bytes,
        },
        cancelled,
    )?;
    let scene_hash = blake3::hash(prepared.scene_bytes()).to_hex().to_string();
    // Captured bytes are archived directly rather than reopening the mutable public inputs.
    let bytes = prepared.publish_cancellable(cancelled)?;
    Ok(json!({
        "output": archive_json,
        "format": format,
        "bytes": bytes,
        "captured_project_content_hash": project.content_hash,
        "packaged_scene_blake3": scene_hash,
        "scope": "declared-scene-font-visual-audio-and-optional-managed-sources",
        "complete_project": false,
        "retained_if_export_fails": true,
    }))
}
