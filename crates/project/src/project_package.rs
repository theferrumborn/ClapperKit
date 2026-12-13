//! Experimental deterministic archive of declared scene input snapshots.
//!
//! Wire format: `RVEDECL1` (8 bytes), manifest length (u64 little-endian),
//! UTF-8 JSON manifest, then scene and declared input payloads in manifest
//! order. Lengths delimit the payloads; BLAKE3 identifies each payload.
//!
//! This is not a complete authoring project package or an extraction API.
//! The caller must use a trusted output directory that is not concurrently
//! renamed or modified by a same-user process. Distinct inputs are captured
//! sequentially, not as a filesystem-wide atomic transaction.

use super::{
    Project, ProjectError,
    staging::{OwnedStage, StageKind, SweepLimits},
};
use rve_scene::ResourceLimits;
use serde::Serialize;
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::Path,
};

#[path = "project_package_verify.rs"]
mod verify;
pub use verify::{DeclaredPackageReport, verify_declared_inputs};

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "project_package_restore.rs"]
mod restore;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use restore::{
    PreparedDeclaredRestore, prepare_restore_declared_inputs, restore_declared_inputs,
    restore_declared_inputs_with_scene,
};

#[path = "project_package_captured.rs"]
mod captured;
pub use captured::{
    CapturedPackageOptions, PreparedDeclaredPackage, prepare_captured_declared_inputs,
};

const MAGIC: &[u8; 8] = b"RVEDECL1";
const MAGIC_V2: &[u8; 8] = b"RVEDECL2";
const MAGIC_V3: &[u8; 8] = b"RVEDECL3";
const V2_SCOPE: &str = "declared-scene-font-visual-audio-and-explicit-extras";
const V3_SCOPE: &str = "declared-inputs-extras-and-managed-recipe-sources";
const MAX_EXTRA_FILES: usize = 128;
const MAX_MANIFEST: usize = 4 * 1024 * 1024;

struct ManifestBuffer(Vec<u8>);
impl Write for ManifestBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_MANIFEST.saturating_sub(self.0.len()) {
            return Err(io::Error::other("package manifest exceeds byte limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Serialize)]
struct Entry {
    role: &'static str,
    id: String,
    path: String,
    bytes: u64,
    blake3: String,
}

#[derive(Serialize)]
struct Manifest {
    format_version: u32,
    scope: &'static str,
    scene_bytes: u64,
    scene_blake3: String,
    inputs: Vec<Entry>,
}

fn validate_identical_paths(entries: &[Entry]) -> Result<(), ProjectError> {
    let mut seen = std::collections::BTreeMap::new();
    for entry in entries {
        // A future restore must not have to choose between different bytes for one path.
        let identity = (entry.bytes, entry.blake3.as_str());
        if let Some(previous) = seen.insert(entry.path.as_str(), identity)
            && previous != identity
        {
            return Err(ProjectError::Invalid(
                "declared inputs have conflicting snapshots for the same path".into(),
            ));
        }
    }
    Ok(())
}

fn validate_declared_source_path(
    root: &Path,
    path: &str,
    expected_bytes: u64,
    expected_hash: &str,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), ProjectError> {
    let relative = Path::new(path);
    // Reserved storage is never a public declared input, even via an in-root link.
    if crate::contains_internal_component(relative) {
        return Err(ProjectError::Invalid(
            "declared package input uses reserved storage".into(),
        ));
    }
    let resolved = rve_graphics::resolve_project_asset(root, relative)
        .map_err(|error| ProjectError::Invalid(error.to_string()))?;
    if crate::contains_internal_component(&resolved) {
        return Err(ProjectError::Invalid(
            "declared package input resolves into reserved storage".into(),
        ));
    }
    let resolved_relative = resolved
        .strip_prefix(root)
        .map_err(|_| ProjectError::Invalid("declared package input escapes project root".into()))?;
    // Reopen the resolved public path from a pinned root without following new
    // links; compare its actual stream with the bytes Project already captured.
    let mut file = open_extra_without_symlinks(root, resolved_relative)?;
    let mut buffer = [0u8; 65_536];
    let mut length = 0u64;
    let mut hash = blake3::Hasher::new();
    loop {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let count = match std::io::Read::read(&mut file, &mut buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if count == 0 {
            break;
        }
        length = length
            .checked_add(count as u64)
            .ok_or_else(|| ProjectError::Invalid("declared input length overflow".into()))?;
        if length > expected_bytes {
            return Err(ProjectError::Invalid(
                "declared input changed during capture".into(),
            ));
        }
        hash.update(&buffer[..count]);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Reject an extra hardlink added while reading the public descriptor.
        if file.metadata()?.nlink() != 1 {
            return Err(ProjectError::Invalid(
                "declared input has multiple hardlinks".into(),
            ));
        }
    }
    if length != expected_bytes || hash.finalize().to_hex().as_str() != expected_hash {
        return Err(ProjectError::Invalid(
            "declared input changed during capture".into(),
        ));
    }
    Ok(())
}

fn verify_recipe_source(
    scene: &rve_scene::Scene,
    hash: &str,
    bytes: &[u8],
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), ProjectError> {
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    if bytes.len() > crate::style::MAX_SOURCE_BYTES || blake3::hash(bytes).to_hex().as_str() != hash
    {
        return Err(ProjectError::Invalid(
            "invalid managed recipe source identity".into(),
        ));
    }
    let source: crate::style::RecipeSourceEnvelope = serde_json::from_slice(bytes)?;
    if scene
        .authoring
        .as_ref()
        .is_some_and(|receipt| receipt.storage_hash == hash)
    {
        // A compiler call itself is not interruptible; check on either side.
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        crate::style::verify_managed_scene(scene, &source, hash)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
    }
    for receipt in scene
        .authoring_instances
        .iter()
        .filter(|receipt| receipt.storage_hash == hash)
    {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        crate::style::verify_managed_instance(scene, &receipt.instance_id, &source, hash)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
    }
    Ok(())
}

#[cfg(unix)]
fn open_extra_without_symlinks(root: &Path, path: &Path) -> Result<fs::File, ProjectError> {
    use nix::{
        fcntl::{OFlag, open, openat},
        sys::stat::Mode,
    };
    use std::path::Component;
    // Traversal needs directory search permission, not directory listing permission.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let access = OFlag::O_PATH;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "visionos"
    ))]
    let access = OFlag::O_SEARCH;
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "visionos"
    )))]
    let access = OFlag::O_RDONLY;
    let flags = access | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let mut dir = fs::File::from(
        open(root, flags, Mode::empty())
            .map_err(|error| io::Error::from_raw_os_error(error as i32))?,
    );
    let mut components = path.components().peekable();
    loop {
        let Some(Component::Normal(name)) = components.next() else {
            return Err(ProjectError::Invalid("invalid package extra path".into()));
        };
        let last = components.peek().is_none();
        let access = if last {
            OFlag::O_RDONLY
                | OFlag::O_NOFOLLOW
                | OFlag::O_CLOEXEC
                | OFlag::O_NONBLOCK
                | OFlag::O_NOCTTY
        } else {
            flags
        };
        let next = fs::File::from(
            openat(&dir, name, access, Mode::empty())
                .map_err(|error| io::Error::from_raw_os_error(error as i32))?,
        );
        if last {
            use std::os::unix::fs::MetadataExt;
            let metadata = next.metadata()?;
            if !metadata.is_file() {
                return Err(ProjectError::Invalid(
                    "package extra must be a regular file".into(),
                ));
            }
            // An unreserved name may be a hardlink to a private engine file.
            if metadata.nlink() != 1 {
                return Err(ProjectError::Invalid(
                    "package extra has multiple hardlinks".into(),
                ));
            }
            return Ok(next);
        }
        dir = next;
    }
}

#[cfg(not(unix))]
fn open_extra_without_symlinks(
    project_root: &Path,
    relative: &Path,
) -> Result<fs::File, ProjectError> {
    use std::path::Component;
    let canonical_root = fs::canonicalize(project_root)?;
    let mut current = canonical_root.clone();
    let mut components = relative.components().peekable();
    if components.peek().is_none() {
        return Err(ProjectError::Invalid("empty package extra path".into()));
    }
    while let Some(component) = components.next() {
        let Component::Normal(part) = component else {
            return Err(ProjectError::Invalid(
                "package extra path must be relative without parent traversal".into(),
            ));
        };
        current.push(part);
        let meta = fs::symlink_metadata(&current)?;
        if meta.file_type().is_symlink() {
            return Err(ProjectError::Invalid(
                "package extra path must not traverse symlinks".into(),
            ));
        }
        if components.peek().is_none() {
            if !meta.is_file() {
                return Err(ProjectError::Invalid(
                    "package extra must be a regular file".into(),
                ));
            }
            let canonical_file = fs::canonicalize(&current)?;
            if !canonical_file.starts_with(&canonical_root) {
                return Err(ProjectError::Invalid(
                    "package extra escapes project root".into(),
                ));
            }
            return Ok(fs::File::open(canonical_file)?);
        }
        if !meta.is_dir() {
            return Err(ProjectError::Invalid(
                "package extra parent must be a directory".into(),
            ));
        }
    }
    Err(ProjectError::Invalid("empty package extra path".into()))
}

/// Capture and publish one declared-input archive, without replacing a destination.
///
/// The total `archive_byte_budget` includes header, manifest and all payloads.
/// It does not include captured-input staging, working memory, filesystem
/// allocation overhead, or any other package created concurrently. Project
/// opening and individual blocking I/O calls cannot be interrupted by the
/// callback; cancellation is checked between later copy operations.
/// The output parent must already exist and must be trusted against concurrent
/// path changes. This does not snapshot linked extras, licensing, installed
/// trusted code or managed authoring sources; managed scenes are rejected.
/// If an error occurs before publication, the owned staging guard cleans up on
/// a best-effort basis and no destination is published. After publication the
/// directory is not fsynced, so crash durability is not guaranteed.
pub fn capture_declared_inputs(
    scene_path: &Path,
    output: &Path,
    limits: &ResourceLimits,
    archive_byte_budget: u64,
    mut cancelled: impl FnMut() -> bool,
) -> Result<u64, ProjectError> {
    capture_with_optional_extras(
        scene_path,
        output,
        limits,
        archive_byte_budget,
        None,
        None,
        &mut cancelled,
    )
}

/// Capture declared inputs and explicitly selected project-relative extra files.
///
/// Version 2 retains at most `max_extra_bytes` of extra payloads in memory,
/// plus vector overhead; it does not infer licenses or other dependencies.
/// Each opened input is read once; concurrent in-place writes are not atomic.
pub fn capture_declared_inputs_with_extras(
    scene_path: &Path,
    output: &Path,
    limits: &ResourceLimits,
    archive_byte_budget: u64,
    extras: &[String],
    max_extra_bytes: u64,
    mut cancelled: impl FnMut() -> bool,
) -> Result<u64, ProjectError> {
    capture_with_optional_extras(
        scene_path,
        output,
        limits,
        archive_byte_budget,
        Some((extras, max_extra_bytes)),
        None,
        &mut cancelled,
    )
}

/// Capture verified managed recipe sources alongside declared inputs and explicit extras.
///
/// This opt-in v3 format retains source bytes up to `max_managed_bytes`, in
/// addition to other working memory. Unselected extras are not discovered.
#[allow(clippy::too_many_arguments)]
pub fn capture_managed_inputs(
    scene_path: &Path,
    output: &Path,
    limits: &ResourceLimits,
    archive_byte_budget: u64,
    extras: &[String],
    max_extra_bytes: u64,
    max_managed_bytes: u64,
    mut cancelled: impl FnMut() -> bool,
) -> Result<u64, ProjectError> {
    capture_with_optional_extras(
        scene_path,
        output,
        limits,
        archive_byte_budget,
        Some((extras, max_extra_bytes)),
        Some(max_managed_bytes),
        &mut cancelled,
    )
}

fn capture_with_optional_extras(
    scene_path: &Path,
    output: &Path,
    limits: &ResourceLimits,
    archive_byte_budget: u64,
    extra_spec: Option<(&[String], u64)>,
    managed_budget: Option<u64>,
    mut cancelled: impl FnMut() -> bool,
) -> Result<u64, ProjectError> {
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    // Public archive outputs must not enter the engine's reserved storage.
    if crate::contains_internal_component(output) {
        return Err(ProjectError::Invalid(
            "package destination uses reserved storage".into(),
        ));
    }
    let output_name = output
        .file_name()
        .ok_or_else(|| ProjectError::Invalid("package output requires a file name".into()))?;
    // OwnedStage reserves this coordination filename in the destination parent.
    if output_name == ".rve-staging.lock" {
        return Err(ProjectError::Invalid("reserved package output name".into()));
    }
    let output_parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = fs::canonicalize(output_parent)?;
    if crate::contains_internal_component(&parent) {
        return Err(ProjectError::Invalid(
            "package parent resolves to reserved storage".into(),
        ));
    }
    let destination = parent.join(output_name);
    // Exclusive hard-link publication below also rejects racing destinations.
    match fs::symlink_metadata(&destination) {
        Ok(_) => {
            return Err(ProjectError::Invalid(
                "package destination already exists".into(),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let (project, scene_bytes) =
        Project::open_with_scene_snapshot(scene_path, limits, archive_byte_budget)?;
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    if managed_budget.is_none()
        && (project.scene.authoring.is_some() || !project.scene.authoring_instances.is_empty())
    {
        return Err(ProjectError::Invalid(
            "managed authoring sources are not included in declared-input archives".into(),
        ));
    }
    for font in &project.scene.fonts {
        let bytes = project
            .render_inputs
            .font_bytes
            .get(&font.id)
            .ok_or_else(|| ProjectError::Invalid("missing captured font".into()))?;
        validate_declared_source_path(
            &project.root,
            &font.path,
            bytes.len() as u64,
            blake3::hash(bytes).to_hex().as_ref(),
            &mut cancelled,
        )?;
    }
    for asset in &project.scene.assets {
        let bytes = project
            .render_inputs
            .asset_bytes
            .get(&asset.id)
            .ok_or_else(|| ProjectError::Invalid("missing captured visual asset".into()))?;
        validate_declared_source_path(
            &project.root,
            &asset.path,
            bytes.len() as u64,
            blake3::hash(bytes).to_hex().as_ref(),
            &mut cancelled,
        )?;
    }
    if let Some(audio) = &project.scene.audio {
        let hashes = project
            .audio_inputs
            .hashes()
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>();
        for asset in &audio.assets {
            let bytes = project
                .audio_inputs
                .snapshot_bytes(&asset.id)
                .ok_or_else(|| ProjectError::Invalid("missing captured audio asset".into()))?;
            let digest = hashes
                .get(&asset.id)
                .ok_or_else(|| ProjectError::Invalid("missing captured audio hash".into()))?;
            validate_declared_source_path(
                &project.root,
                &asset.path,
                bytes,
                digest,
                &mut cancelled,
            )?;
        }
    }
    let mut recipe_bytes = std::collections::BTreeMap::new();
    if let Some(max_bytes) = managed_budget {
        let mut hashes = std::collections::BTreeSet::new();
        if let Some(receipt) = &project.scene.authoring {
            hashes.insert(receipt.storage_hash.clone());
        }
        hashes.extend(
            project
                .scene
                .authoring_instances
                .iter()
                .map(|receipt| receipt.storage_hash.clone()),
        );
        if !hashes.is_empty() {
            let store = crate::style::RecipeSourceStore::open_existing(&project.root)?.ok_or_else(
                || ProjectError::Invalid("managed recipe source store is missing".into()),
            )?;
            let mut total = 0u64;
            for hash in hashes {
                if cancelled() {
                    return Err(ProjectError::Cancelled);
                }
                // The source store accepts an Fn callback; use interior mutability for the caller's FnMut.
                let check = std::cell::RefCell::new(&mut cancelled);
                let remaining = max_bytes
                    .saturating_sub(total)
                    .min(archive_byte_budget.saturating_sub(total));
                let bytes = store
                    .load_bounded_cancellable(&hash, remaining, || (check.borrow_mut())())?
                    .ok_or_else(|| {
                        ProjectError::Invalid("managed recipe source is missing".into())
                    })?;
                total = total
                    .checked_add(bytes.len() as u64)
                    .ok_or_else(|| ProjectError::Invalid("managed source size overflow".into()))?;
                if total > max_bytes || total > archive_byte_budget {
                    return Err(ProjectError::Invalid(
                        "managed sources exceed byte budget".into(),
                    ));
                }
                verify_recipe_source(&project.scene, &hash, &bytes, &mut cancelled)?;
                recipe_bytes.insert(hash, bytes);
            }
        }
    }
    let mut entries = Vec::new();
    for (hash, bytes) in &recipe_bytes {
        entries.push(Entry {
            role: "recipe",
            id: hash.clone(),
            path: format!(".rve/recipes/{hash}.json"),
            bytes: bytes.len() as u64,
            blake3: hash.clone(),
        });
    }
    for font in &project.scene.fonts {
        let bytes = project
            .render_inputs
            .font_bytes
            .get(&font.id)
            .ok_or_else(|| ProjectError::Invalid("missing captured font".into()))?;
        entries.push(Entry {
            role: "font",
            id: font.id.clone(),
            path: font.path.clone(),
            bytes: bytes.len() as u64,
            blake3: blake3::hash(bytes).to_hex().to_string(),
        });
    }
    for asset in &project.scene.assets {
        let bytes = project
            .render_inputs
            .asset_bytes
            .get(&asset.id)
            .ok_or_else(|| ProjectError::Invalid("missing captured visual asset".into()))?;
        entries.push(Entry {
            role: "visual",
            id: asset.id.clone(),
            path: asset.path.clone(),
            bytes: bytes.len() as u64,
            blake3: blake3::hash(bytes).to_hex().to_string(),
        });
    }
    if let Some(audio) = &project.scene.audio {
        let hashes = project
            .audio_inputs
            .hashes()
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>();
        for asset in &audio.assets {
            let bytes = project
                .audio_inputs
                .snapshot_bytes(&asset.id)
                .ok_or_else(|| ProjectError::Invalid("missing captured audio asset".into()))?;
            let digest = hashes
                .get(&asset.id)
                .ok_or_else(|| ProjectError::Invalid("missing captured audio hash".into()))?;
            entries.push(Entry {
                role: "audio",
                id: asset.id.clone(),
                path: asset.path.clone(),
                bytes,
                blake3: digest.clone(),
            });
        }
    }
    let mut extra_bytes = std::collections::BTreeMap::new();
    if let Some((paths, max_bytes)) = extra_spec {
        if paths.len() > MAX_EXTRA_FILES {
            return Err(ProjectError::Invalid("too many package extras".into()));
        }
        let mut total = 0u64;
        for path in paths {
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            if !rve_scene::safe_relative_path(path)
                || crate::contains_internal_component(Path::new(path))
                || path.eq_ignore_ascii_case("scene.json")
                || extra_bytes.contains_key(path)
                || entries.iter().any(|entry| entry.path == *path)
            {
                return Err(ProjectError::Invalid(
                    "invalid, reserved or duplicate package extra path".into(),
                ));
            }
            // Open every component relative to a pinned root, without following links.
            let mut file = open_extra_without_symlinks(&project.root, Path::new(path))?;
            let remaining = max_bytes.saturating_sub(total).min(archive_byte_budget);
            let initial_len = file.metadata()?.len();
            if initial_len > remaining {
                return Err(ProjectError::Invalid(
                    "package extra exceeds byte budget".into(),
                ));
            }
            let mut data = Vec::new();
            let mut buffer = [0u8; 65_536];
            loop {
                if cancelled() {
                    return Err(ProjectError::Cancelled);
                }
                let count = file.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                let next = (data.len() as u64)
                    .checked_add(count as u64)
                    .ok_or_else(|| ProjectError::Invalid("package extra size overflow".into()))?;
                if next > remaining {
                    return Err(ProjectError::Invalid(
                        "package extra exceeds byte budget".into(),
                    ));
                }
                data.try_reserve(count)
                    .map_err(|_| ProjectError::Invalid("package extra allocation failed".into()))?;
                data.extend_from_slice(&buffer[..count]);
            }
            // This detects size changes but cannot prove an atomic file version.
            if data.len() as u64 != initial_len || file.metadata()?.len() != initial_len {
                return Err(ProjectError::Invalid(
                    "package extra changed size during capture".into(),
                ));
            }
            total = total
                .checked_add(data.len() as u64)
                .ok_or_else(|| ProjectError::Invalid("package extras size overflow".into()))?;
            entries.push(Entry {
                role: "extra",
                id: path.clone(),
                path: path.clone(),
                bytes: data.len() as u64,
                blake3: blake3::hash(&data).to_hex().to_string(),
            });
            extra_bytes.insert(path.clone(), data);
        }
    }
    // This check handles identical strings only, not case or filesystem aliases.
    validate_identical_paths(&entries)?;
    // Stable role and ID ordering does not depend on source declaration order.
    entries.sort_by(|a, b| (a.role, &a.id).cmp(&(b.role, &b.id)));
    let manifest = Manifest {
        format_version: if managed_budget.is_some() {
            3
        } else if extra_spec.is_some() {
            2
        } else {
            1
        },
        scope: if managed_budget.is_some() {
            V3_SCOPE
        } else if extra_spec.is_some() {
            V2_SCOPE
        } else {
            "declared-scene-font-visual-audio-only"
        },
        scene_bytes: scene_bytes.len() as u64,
        scene_blake3: blake3::hash(&scene_bytes).to_hex().to_string(),
        inputs: entries,
    };
    let mut manifest_bytes = ManifestBuffer(Vec::new());
    serde_json::to_writer(&mut manifest_bytes, &manifest)?;
    let manifest_bytes = manifest_bytes.0;
    let mut total = 16u64
        .checked_add(manifest_bytes.len() as u64)
        .and_then(|v| v.checked_add(manifest.scene_bytes))
        .ok_or_else(|| ProjectError::Invalid("package size overflow".into()))?;
    for entry in &manifest.inputs {
        total = total
            .checked_add(entry.bytes)
            .ok_or_else(|| ProjectError::Invalid("package size overflow".into()))?;
    }
    if total > archive_byte_budget {
        return Err(ProjectError::Invalid("package exceeds byte budget".into()));
    }
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    let stage = OwnedStage::new(&parent, StageKind::Bundle, &SweepLimits::default())
        .map_err(|e| ProjectError::Invalid(e.to_string()))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(stage.payload())?;
    file.write_all(if managed_budget.is_some() {
        MAGIC_V3
    } else if extra_spec.is_some() {
        MAGIC_V2
    } else {
        MAGIC
    })?;
    file.write_all(&(manifest_bytes.len() as u64).to_le_bytes())?;
    file.write_all(&manifest_bytes)?;
    file.write_all(&scene_bytes)?;
    for entry in &manifest.inputs {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        match entry.role {
            "font" | "visual" | "extra" | "recipe" => {
                let bytes: &[u8] = match entry.role {
                    "font" => &project.render_inputs.font_bytes[&entry.id],
                    "visual" => &project.render_inputs.asset_bytes[&entry.id],
                    "extra" => &extra_bytes[&entry.id],
                    "recipe" => &recipe_bytes[&entry.id],
                    _ => unreachable!(),
                };
                for chunk in bytes.chunks(65_536) {
                    if cancelled() {
                        return Err(ProjectError::Cancelled);
                    }
                    file.write_all(chunk)?;
                }
            }
            "audio" => {
                project.audio_inputs.copy_snapshot_cancellable(
                    &entry.id,
                    &mut file,
                    entry.bytes,
                    &mut cancelled,
                )?;
            }
            _ => unreachable!(),
        }
    }
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    file.sync_all()?;
    drop(file);
    // Observe cancellation again after the potentially blocking sync, before publication.
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    // Only an absent destination may be linked; existing files, inputs and aliases survive.
    fs::hard_link(stage.payload(), &destination)?;
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_source_checks_cancellation_before_and_after_verification() {
        use crate::style::{RecipeBuild, RecipeSourceEnvelope, compile_managed_scene};
        let source = RecipeSourceEnvelope::compiler1(RecipeBuild {
            definition: serde_json::from_slice(include_bytes!(
                "../../../presets/recipes/held-ink-v1.json"
            ))
            .unwrap(),
            request: serde_json::from_slice(include_bytes!(
                "../../../examples/held-ink-recipes/harbor.request.json"
            ))
            .unwrap(),
            timing: None,
            liquid_timing: None,
            liquid_timing_v2: None,
            boil: None,
        });
        let bytes = serde_json::to_vec(&source).unwrap();
        let hash = blake3::hash(&bytes).to_hex().to_string();
        let scene = compile_managed_scene(&source, &hash).unwrap();
        let mut host = scene.clone();
        host.authoring = None;
        host.layers.clear();
        host.compositions.clear();
        host.schema_version = 22;
        let instance = crate::style::attach_managed_instance(&host, &source, &hash).unwrap();
        // The third check follows the indivisible compiler/ownership call in both paths.
        for candidate in [&scene, &instance] {
            for stop_at in [1, 2, 3] {
                let mut calls = 0;
                let result = verify_recipe_source(candidate, &hash, &bytes, &mut || {
                    calls += 1;
                    calls == stop_at
                });
                assert!(matches!(result, Err(ProjectError::Cancelled)));
                assert_eq!(calls, stop_at);
            }
            let mut calls = 0;
            verify_recipe_source(candidate, &hash, &bytes, &mut || {
                calls += 1;
                false
            })
            .unwrap();
            assert_eq!(calls, 3);
        }
    }

    #[test]
    fn same_declared_path_requires_same_snapshot_identity() {
        let entry = |id: &str, bytes, hash: &str| Entry {
            role: "audio",
            id: id.into(),
            path: "sound.wav".into(),
            bytes,
            blake3: hash.into(),
        };
        assert!(validate_identical_paths(&[entry("a", 1, "hash"), entry("b", 1, "hash")]).is_ok());
        assert!(validate_identical_paths(&[entry("a", 1, "hash"), entry("b", 2, "hash")]).is_err());
        assert!(
            validate_identical_paths(&[entry("a", 1, "hash"), entry("b", 1, "other")]).is_err()
        );
    }
}
