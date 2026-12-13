//! Optional provenance sidecar for editable HTML and Canvas imports.
//!
//! The sidecar records observations, not immutable assets. A scene and its
//! sidecar are two independent publications and later reads may observe edits.

use serde::{Deserialize, Serialize};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

const MAX_SIDECAR_BYTES: u64 = 64 * 1024;
const MAX_SOURCE_BYTES: u64 = 1024 * 1024;
const MAX_SCENE_BYTES: u64 = 64 * 1024 * 1024;

/// Identify the exact source or scene snapshot used by an import worker.
pub fn hash_bytes(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ImportKind {
    Canvas,
    Hyperframes {
        fps_numerator: u32,
        fps_denominator: u32,
        font: Option<ImportFont>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportFont {
    pub path: String,
    pub family: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportSourceRecord {
    pub version: u32,
    pub source_path: String,
    pub source_blake3: String,
    pub scene_blake3: String,
    pub import: ImportKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileState {
    Matching,
    Changed,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Inspection {
    MissingSidecar,
    Present {
        record: ImportSourceRecord,
        scene: FileState,
        source: FileState,
    },
}

fn scene_root_and_name(scene_path: &Path) -> Result<(PathBuf, String), String> {
    let parent = scene_path
        .parent()
        .filter(|value| !value.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let root = parent
        .canonicalize()
        .map_err(|error| format!("scene directory: {error}"))?;
    if !root.is_dir() {
        return Err("scene parent is not a directory".into());
    }
    let name = scene_path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or("scene filename must be UTF-8")?;
    if !rve_scene::safe_relative_path(name) {
        return Err("unsafe scene filename".into());
    }
    Ok((root, name.to_owned()))
}

fn sidecar_name(scene_name: &str) -> Result<String, String> {
    let result = format!("{scene_name}.rve-source.json");
    if !rve_scene::safe_relative_path(&result) {
        return Err("sidecar filename exceeds path limits".into());
    }
    Ok(result)
}

fn validate_record(record: &ImportSourceRecord) -> Result<(), String> {
    if record.version != 1 {
        return Err("unsupported import source version".into());
    }
    if !rve_scene::safe_relative_path(&record.source_path)
        || record.source_path.trim() != record.source_path
        || record
            .source_path
            .chars()
            .any(|c| c.is_control() || matches!(c, '?' | '#' | '%'))
    {
        return Err("source path must be a plain project-relative path".into());
    }
    for value in [&record.source_blake3, &record.scene_blake3] {
        if value.len() != 64
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err("import source hash must be lowercase BLAKE3 hex".into());
        }
    }
    if let ImportKind::Hyperframes {
        fps_numerator,
        fps_denominator,
        font,
    } = &record.import
    {
        if *fps_numerator == 0 || *fps_denominator == 0 {
            return Err("import frame rate must be positive".into());
        }
        if let Some(font) = font
            && (!rve_scene::safe_relative_path(&font.path)
                || font.path.trim() != font.path
                || font
                    .path
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '?' | '#' | '%'))
                || font.family.is_empty()
                || font.family.len() > 256
                || font.family.trim() != font.family
                || font.family.chars().any(char::is_control))
        {
            return Err("invalid import font mapping".into());
        }
    }
    Ok(())
}

fn read_asset(root: &Path, path: &str, limit: u64) -> Result<Option<Vec<u8>>, String> {
    match rve_graphics::read_project_asset(root, Path::new(path), limit) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(rve_graphics::AssetError::Io(error)) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot read project file {path}: {error}")),
    }
}

fn state(root: &Path, path: &str, limit: u64, expected: &str) -> Result<FileState, String> {
    Ok(match read_asset(root, path, limit)? {
        None => FileState::Missing,
        Some(bytes) if blake3::hash(&bytes).to_hex().as_str() == expected => FileState::Matching,
        Some(_) => FileState::Changed,
    })
}

/// Read the current recorded source without requiring its historical content hash.
/// Callers still verify the scene/record identity and bind a new import to these bytes.
pub fn read_recorded_source(
    scene_path: &Path,
    record: &ImportSourceRecord,
) -> Result<Vec<u8>, String> {
    let (root, scene_name) = scene_root_and_name(scene_path)?;
    let sidecar = sidecar_name(&scene_name)?;
    validate_record(record)?;
    if record.source_path == scene_name || record.source_path == sidecar {
        return Err("source must differ from scene and sidecar".into());
    }
    // Reuse the anchored, bounded reader rather than reopening a checked path by name.
    read_asset(&root, &record.source_path, MAX_SOURCE_BYTES)?
        .ok_or_else(|| "source does not exist".into())
}

/// Publish a sidecar only if current files match the caller's import snapshots.
///
/// The source must be inside the scene directory. This does not make the scene
/// and sidecar atomic together and does not pin later source-file contents.
pub fn write_new_checked(
    scene_path: &Path,
    source_path: &str,
    import: ImportKind,
    expected_scene_blake3: &str,
    expected_source_blake3: &str,
) -> Result<PathBuf, String> {
    let (root, scene_name) = scene_root_and_name(scene_path)?;
    let sidecar = sidecar_name(&scene_name)?;
    let record = ImportSourceRecord {
        version: 1,
        source_path: source_path.to_owned(),
        source_blake3: expected_source_blake3.to_owned(),
        scene_blake3: expected_scene_blake3.to_owned(),
        import,
    };
    validate_record(&record)?;
    if source_path == scene_name || source_path == sidecar {
        return Err("source must differ from scene and sidecar".into());
    }
    let scene = read_asset(&root, &scene_name, MAX_SCENE_BYTES)?.ok_or("scene does not exist")?;
    let source =
        read_asset(&root, source_path, MAX_SOURCE_BYTES)?.ok_or("source does not exist")?;
    // Refuse to attribute outputs to source bytes other than the import snapshot.
    if blake3::hash(&scene).to_hex().as_str() != expected_scene_blake3
        || blake3::hash(&source).to_hex().as_str() != expected_source_blake3
    {
        return Err("scene or source changed since import snapshot".into());
    }
    let encoded = serde_json::to_vec_pretty(&record).map_err(|error| error.to_string())?;
    if encoded.len() as u64 > MAX_SIDECAR_BYTES {
        return Err("sidecar exceeds size limit".into());
    }
    let output = root.join(sidecar);
    // A separate exclusive publication never overwrites another source record.
    crate::atomic_write_new(&output, &encoded).map_err(|error| error.to_string())?;
    Ok(output)
}

/// Read the sidecar and compare both files against its recorded hashes.
pub fn inspect(scene_path: &Path) -> Result<Inspection, String> {
    let (root, scene_name) = scene_root_and_name(scene_path)?;
    let sidecar = sidecar_name(&scene_name)?;
    let Some(bytes) = read_asset(&root, &sidecar, MAX_SIDECAR_BYTES)? else {
        return Ok(Inspection::MissingSidecar);
    };
    let record: ImportSourceRecord = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid import source record: {error}"))?;
    validate_record(&record)?;
    if record.source_path == scene_name || record.source_path == sidecar {
        return Err("source must differ from scene and sidecar".into());
    }
    let scene = state(&root, &scene_name, MAX_SCENE_BYTES, &record.scene_blake3)?;
    let source = state(
        &root,
        &record.source_path,
        MAX_SOURCE_BYTES,
        &record.source_blake3,
    )?;
    Ok(Inspection::Present {
        record,
        scene,
        source,
    })
}
