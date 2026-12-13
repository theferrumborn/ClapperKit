//! Scene version snapshots: verbatim scene JSON copies in a reserved sibling directory.
//!
//! `.rve-versions/` is an internal component, so agent and MCP request paths cannot address it.
use crate::{ProjectError, atomic_write_new, read_bounded_file};
use std::path::{Path, PathBuf};

// ponytail: flat directory scan with a fixed cap; add pruning when someone hits it.
const MAX_VERSIONS: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SceneVersion {
    /// Zero-padded Unix milliseconds plus a content prefix; lexical order is creation order.
    pub id: String,
    pub bytes: u64,
}

fn invalid(message: &str) -> ProjectError {
    ProjectError::Invalid(message.into())
}

fn store(scene_path: &Path) -> Result<PathBuf, ProjectError> {
    let (Some(parent), Some(name)) = (scene_path.parent(), scene_path.file_name()) else {
        return Err(invalid("scene path has no parent or file name"));
    };
    Ok(parent.join(".rve-versions").join(name))
}

fn valid_id(id: &str) -> bool {
    // Identifiers become file names; nothing that can form a path component is admitted.
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Copy the scene file's current bytes into its version store without touching the scene.
pub fn save_version(scene_path: &Path, max_scene_bytes: u64) -> Result<SceneVersion, ProjectError> {
    let bytes = read_bounded_file(scene_path, max_scene_bytes)?;
    if list_versions(scene_path)?.len() >= MAX_VERSIONS {
        return Err(invalid("scene version store is full (1000 versions)"));
    }
    let directory = store(scene_path)?;
    std::fs::create_dir_all(&directory)?;
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| invalid("system clock is before the Unix epoch"))?
        .as_millis();
    let id = format!("{millis:015}-{}", &blake3::hash(&bytes).to_hex()[..12]);
    atomic_write_new(&directory.join(format!("{id}.json")), &bytes)?;
    Ok(SceneVersion {
        id,
        bytes: bytes.len() as u64,
    })
}

/// List saved versions oldest first; a scene without a store has none.
pub fn list_versions(scene_path: &Path) -> Result<Vec<SceneVersion>, ProjectError> {
    let entries = match std::fs::read_dir(store(scene_path)?) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut versions = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
            continue;
        };
        if !valid_id(id) || !entry.file_type()?.is_file() {
            continue;
        }
        versions.push(SceneVersion {
            id: id.into(),
            bytes: entry.metadata()?.len(),
        });
    }
    versions.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(versions)
}

/// Read one saved version's bytes; the caller parses and validates before publishing them.
pub fn read_version(
    scene_path: &Path,
    id: &str,
    max_scene_bytes: u64,
) -> Result<Vec<u8>, ProjectError> {
    if !valid_id(id) {
        return Err(invalid(
            "scene version id must be 1-64 ASCII letters, digits or hyphens",
        ));
    }
    read_bounded_file(
        &store(scene_path)?.join(format!("{id}.json")),
        max_scene_bytes,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_cannot_form_paths_and_versions_round_trip() {
        assert!(!valid_id("../x") && !valid_id("") && !valid_id("a.b") && valid_id("0001-abc"));
        let root = std::env::temp_dir().join(format!("rve-versions-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let scene = root.join("scene.json");
        std::fs::write(&scene, b"{\"a\":1}").unwrap();
        assert!(list_versions(&scene).unwrap().is_empty());
        let saved = save_version(&scene, 1024).unwrap();
        assert_eq!(list_versions(&scene).unwrap(), vec![saved.clone()]);
        assert_eq!(read_version(&scene, &saved.id, 1024).unwrap(), b"{\"a\":1}");
        assert!(read_version(&scene, "../scene", 1024).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
