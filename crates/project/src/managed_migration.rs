//! Source-aware preparation for an existing captured managed document.
//!
//! Only recipe envelopes are read. Captured font/media/audio bytes are reused,
//! and callers retain responsibility for undo or atomic scene publication.

use crate::{
    Project, ProjectError,
    style::{self, RecipeSourceEnvelope, RecipeSourceStore},
};

/// Raw source bytes per pass, independently of typed heap storage or store size.
/// Preparation reads once and revalidates once: at most 32 MiB across both passes.
pub const MAX_MIGRATION_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_MIGRATION_SOURCES: usize = 64;

fn check_cancel(cancelled: &impl Fn() -> bool) -> Result<(), ProjectError> {
    if cancelled() {
        Err(ProjectError::Cancelled)
    } else {
        Ok(())
    }
}

fn source_hashes(project: &Project) -> Result<Vec<String>, ProjectError> {
    // Reject the explicit RAM preview before opening a path or recipe namespace.
    if project.is_in_memory() {
        return Err(ProjectError::Invalid(
            "memory-only projects cannot read managed sources".into(),
        ));
    }
    if !project.root.is_absolute() {
        return Err(ProjectError::Invalid(
            "managed migration requires an absolute project root".into(),
        ));
    }
    project
        .scene
        .validate()
        .map_err(|errors| ProjectError::Invalid(format!("scene validation failed: {errors:?}")))?;
    match (
        project.scene.authoring.as_ref(),
        project.scene.authoring_instances.is_empty(),
    ) {
        (Some(receipt), true) => Ok(vec![receipt.storage_hash.clone()]),
        (None, false) if project.scene.authoring_instances.len() <= MAX_MIGRATION_SOURCES => {
            Ok(project
                .scene
                .authoring_instances
                .iter()
                .map(|receipt| receipt.storage_hash.clone())
                .collect())
        }
        _ => Err(ProjectError::Invalid(
            "migration needs one whole-scene owner or bounded instance owners".into(),
        )),
    }
}

/// Load the exact source envelopes used by CLI and GUI Scene28 migrations.
pub fn load_sources_v28(
    project: &Project,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<(RecipeSourceEnvelope, String)>, ProjectError> {
    check_cancel(&cancelled)?;
    let hashes = source_hashes(project)?;
    check_cancel(&cancelled)?;
    let store = RecipeSourceStore::open_existing(&project.root)?
        .ok_or_else(|| ProjectError::Invalid("recipe source store not found".into()))?;
    let mut sources = Vec::with_capacity(hashes.len());
    let mut remaining = MAX_MIGRATION_SOURCE_BYTES;
    for hash in hashes {
        check_cancel(&cancelled)?;
        // The bounded reader can probe one extra byte, which belongs to this aggregate budget too.
        let limit = remaining
            .checked_sub(1)
            .filter(|limit| *limit > 0)
            .ok_or_else(|| {
                ProjectError::Invalid("managed migration source budget exceeded".into())
            })?
            .min(style::MAX_SOURCE_BYTES as u64);
        let bytes = store
            .load_bounded_cancellable(&hash, limit, &cancelled)?
            .ok_or_else(|| ProjectError::Invalid("managed recipe source not found".into()))?;
        remaining = remaining
            .checked_sub(bytes.len() as u64 + 1)
            .ok_or_else(|| {
                ProjectError::Invalid("managed migration source budget exceeded".into())
            })?;
        check_cancel(&cancelled)?;
        // Storage validates the exact content hash; the pure migration rechecks the typed canonical source.
        let source: RecipeSourceEnvelope = serde_json::from_slice(&bytes)?;
        sources.push((source, hash));
    }
    Ok(sources)
}

/// Prepare an undoable migration using the caller's current draft and immutable input capture.
pub fn prepare_project_v28(
    project: &Project,
    cancelled: impl Fn() -> bool,
) -> Result<Project, ProjectError> {
    prepare_project(project, cancelled, false)
}

/// Prepare an undoable source-verified migration to the current scene version.
pub fn prepare_project_current(
    project: &Project,
    cancelled: impl Fn() -> bool,
) -> Result<Project, ProjectError> {
    prepare_project(project, cancelled, true)
}

fn prepare_project(
    project: &Project,
    cancelled: impl Fn() -> bool,
    current: bool,
) -> Result<Project, ProjectError> {
    check_cancel(&cancelled)?;
    let target = if current {
        rve_scene::SCHEMA_VERSION
    } else {
        28
    };
    if project.scene.schema_version >= target {
        return Err(ProjectError::Invalid(format!(
            "managed scene is already version {target} or newer"
        )));
    }
    let sources = load_sources_v28(project, &cancelled)?;
    check_cancel(&cancelled)?;
    let candidate = if project.scene.authoring.is_some() {
        let (source, hash) = sources
            .first()
            .ok_or_else(|| ProjectError::Invalid("whole-scene recipe source missing".into()))?;
        if current {
            style::migrate_managed_scene_to_current(&project.scene, source, hash)
        } else {
            style::migrate_managed_scene_to_scene28(&project.scene, source, hash)
        }
        .map_err(|error| ProjectError::Invalid(error.to_string()))?
    } else {
        if current {
            style::migrate_managed_instances_to_current(&project.scene, &sources)
        } else {
            style::migrate_managed_instances_to_scene28(&project.scene, &sources)
        }
        .map_err(|error| ProjectError::Invalid(error.to_string()))?
    };
    check_cancel(&cancelled)?;
    // Scene18 font-scope migration adds aliases backed by the same captured byte Arcs.
    // Admission may do bounded font/vector work; cancellation is cooperative around that work.
    let prepared = project.snapshot_with_font_aliases(candidate)?;
    check_cancel(&cancelled)?;
    // Do not return a newly owned draft if a source disappeared or changed during preparation.
    let store = RecipeSourceStore::open_existing(&project.root)?
        .ok_or_else(|| ProjectError::Invalid("recipe source store disappeared".into()))?;
    let mut remaining = MAX_MIGRATION_SOURCE_BYTES;
    for (_, hash) in &sources {
        check_cancel(&cancelled)?;
        let limit = remaining
            .checked_sub(1)
            .filter(|limit| *limit > 0)
            .ok_or_else(|| {
                ProjectError::Invalid("managed migration source budget exceeded".into())
            })?
            .min(style::MAX_SOURCE_BYTES as u64);
        let bytes = store
            .load_bounded_cancellable(hash, limit, &cancelled)?
            .ok_or_else(|| ProjectError::Invalid("managed recipe source disappeared".into()))?;
        remaining = remaining
            .checked_sub(bytes.len() as u64 + 1)
            .ok_or_else(|| {
                ProjectError::Invalid("managed migration source budget exceeded".into())
            })?;
    }
    check_cancel(&cancelled)?;
    Ok(prepared)
}
