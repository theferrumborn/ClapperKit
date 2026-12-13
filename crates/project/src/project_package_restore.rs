//! Limited, staged restore for trusted local output parents on macOS and Linux.

use super::{
    DeclaredPackageReport,
    verify::{PackageSink, verify_to_sink},
};
use crate::{
    ProjectError,
    captured_io::FileIdentity,
    copied_media::private_stage_parent,
    staging::{OwnedStage, SweepLimits},
};
use rve_scene::ResourceLimits;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

struct RestoreSink {
    root: PathBuf,
    root_identity: FileIdentity,
    scene_spool: Option<PathBuf>,
    files: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
    names: BTreeMap<String, String>,
    directory_inodes: BTreeMap<(u64, u64), String>,
    inputs: BTreeSet<String>,
    output: Option<File>,
    committed: bool,
    components: usize,
    path_bytes: usize,
}

// Conservative work/storage ceilings, not a limit on all process allocations.
const MAX_COMPONENTS: usize = 16_384;
const MAX_PATH_BYTES: usize = 8 * 1024 * 1024;

fn charge_path(
    components: &mut usize,
    bytes: &mut usize,
    relative: usize,
    absolute: usize,
) -> Result<(), ProjectError> {
    let next_components = components
        .checked_add(1)
        .ok_or_else(|| ProjectError::Invalid("restore path budget overflow".into()))?;
    // Charge both name maps, the inode map and input identity, plus the retained path.
    let next_bytes = bytes
        .checked_add(relative.saturating_mul(4))
        .and_then(|n| n.checked_add(absolute))
        .ok_or_else(|| ProjectError::Invalid("restore path budget overflow".into()))?;
    if next_components > MAX_COMPONENTS || next_bytes > MAX_PATH_BYTES {
        return Err(ProjectError::Invalid(
            "restore path work budget exceeded".into(),
        ));
    }
    *components = next_components;
    *bytes = next_bytes;
    Ok(())
}

impl RestoreSink {
    fn new(root: PathBuf) -> Result<Self, ProjectError> {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        let root_identity = FileIdentity::from_path(&root)?;
        Ok(Self {
            root,
            root_identity,
            scene_spool: None,
            files: Vec::new(),
            dirs: Vec::new(),
            names: BTreeMap::new(),
            directory_inodes: BTreeMap::new(),
            inputs: BTreeSet::new(),
            output: None,
            committed: false,
            components: 0,
            path_bytes: 0,
        })
    }

    fn close_output(&mut self) -> Result<(), ProjectError> {
        if let Some(output) = self.output.take() {
            output.sync_all()?;
        }
        Ok(())
    }

    fn begin(&mut self, path: &str) -> Result<(), ProjectError> {
        self.close_output()?;
        if path.is_empty() || path.len() > 4096 {
            return Err(ProjectError::Invalid("unsupported restore path".into()));
        }
        let parts: Vec<&str> = path.split('/').collect();
        let mut current = self.root.clone();
        let mut relative = String::new();
        for (index, part) in parts.iter().enumerate() {
            // Match scene path syntax while rejecting control and cross-platform separators.
            if part.is_empty()
                || *part == "."
                || *part == ".."
                || part.len() > 255
                || !part
                    .chars()
                    .all(|c| !c.is_control() && !matches!(c, '\\' | ':'))
                || part.to_ascii_lowercase().starts_with(".rve")
            {
                return Err(ProjectError::Invalid(
                    "restore path is outside the supported profile".into(),
                ));
            }
            if !relative.is_empty() {
                relative.push('/');
            }
            relative.push_str(part);
            current.push(part);
            charge_path(
                &mut self.components,
                &mut self.path_bytes,
                relative.len(),
                current.as_os_str().len(),
            )?;
            let folded = relative.to_ascii_lowercase();
            if let Some(previous) = self.names.insert(folded, relative.clone())
                && previous != relative
            {
                return Err(ProjectError::Invalid("restore path case collision".into()));
            }
            if index + 1 != parts.len() {
                if !current.exists() {
                    use std::os::unix::fs::DirBuilderExt;
                    fs::DirBuilder::new().mode(0o700).create(&current)?;
                    self.dirs.push(current.clone());
                }
                // Detect case/normalization aliases using the actual target filesystem.
                use std::os::unix::fs::MetadataExt;
                let metadata = fs::metadata(&current)?;
                if !metadata.is_dir() {
                    return Err(ProjectError::Invalid(
                        "restore parent is not a directory".into(),
                    ));
                }
                let identity = (metadata.dev(), metadata.ino());
                if let Some(previous) = self.directory_inodes.insert(identity, relative.clone())
                    && previous != relative
                {
                    return Err(ProjectError::Invalid(
                        "restore directory alias collision".into(),
                    ));
                }
            }
        }
        if !self.inputs.insert(path.to_owned()) {
            // Exact duplicates have already had their manifest identity checked by the verifier.
            return Ok(());
        }
        use std::os::unix::fs::OpenOptionsExt;
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&current)?;
        self.files.push(current);
        self.output = Some(file);
        Ok(())
    }

    /// Place the scene only after input paths are known on the target filesystem.
    fn finish_scene(&mut self) -> Result<String, ProjectError> {
        self.close_output()?;
        let spool = self
            .scene_spool
            .as_ref()
            .ok_or_else(|| ProjectError::Invalid("restored scene payload is missing".into()))?;
        let file_index = self
            .files
            .iter()
            .position(|path| path == spool)
            .ok_or_else(|| {
                ProjectError::Invalid("restored scene staging ownership is missing".into())
            })?;
        // One more candidate than all known path components always bounds this search.
        for index in 0..=self.names.len() {
            let name = if index == 0 {
                "scene.json".to_owned()
            } else {
                format!("scene-restored-{index}.json")
            };
            if self.names.contains_key(&name.to_ascii_lowercase()) {
                continue;
            }
            let target = self.root.join(&name);
            match fs::symlink_metadata(&target) {
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            // Match the existing path-work ceiling before retaining a new scene path.
            charge_path(
                &mut self.components,
                &mut self.path_bytes,
                name.len(),
                target.as_os_str().len(),
            )?;
            match rustix::fs::renameat_with(
                rustix::fs::CWD,
                spool,
                rustix::fs::CWD,
                &target,
                rustix::fs::RenameFlags::NOREPLACE,
            ) {
                Ok(()) => {
                    // Update cleanup ownership before any later fallible publication step.
                    self.files[file_index] = target;
                    self.scene_spool = None;
                    return Ok(name);
                }
                Err(error) if error == rustix::io::Errno::EXIST => continue,
                Err(error) => {
                    return Err(ProjectError::Invalid(format!(
                        "exclusive restored scene placement failed: {error}"
                    )));
                }
            }
        }
        Err(ProjectError::Invalid(
            "cannot reserve a restored scene filename".into(),
        ))
    }
}

impl PackageSink for RestoreSink {
    fn scene(&mut self, bytes: &[u8]) -> Result<(), ProjectError> {
        use std::os::unix::fs::OpenOptionsExt;
        // Input paths cannot enter the reserved .rve prefix; keep the exact scene bytes there temporarily.
        let spool = self.root.join(".rve-restore-scene.partial");
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&spool)?;
        self.files.push(spool.clone());
        self.scene_spool = Some(spool);
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    }
    fn start_input(&mut self, path: &str) -> Result<(), ProjectError> {
        self.begin(path)
    }
    fn input_bytes(&mut self, bytes: &[u8]) -> Result<(), ProjectError> {
        if let Some(output) = &mut self.output {
            output.write_all(bytes)?;
        }
        Ok(())
    }
    fn managed_source(&mut self, hash: &str, bytes: &[u8]) -> Result<(), ProjectError> {
        self.close_output()?;
        // The verifier admits only receipt-matched lowercase hash names for this internal namespace.
        let internal = self.root.join(".rve");
        let recipes = internal.join("recipes");
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        if !internal.exists() {
            fs::DirBuilder::new().mode(0o700).create(&internal)?;
            self.dirs.push(internal);
        }
        if !recipes.exists() {
            fs::DirBuilder::new().mode(0o700).create(&recipes)?;
            self.dirs.push(recipes.clone());
        }
        let path = recipes.join(format!("{hash}.json"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        self.files.push(path);
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    }
}

impl Drop for RestoreSink {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        // A moved or replaced payload must never redirect cleanup to another directory.
        if !self.root_identity.matches_path(&self.root).unwrap_or(false) {
            return;
        }
        drop(self.output.take());
        // Remove only paths created by this sink; unexpected entries prevent directory removal.
        for file in self.files.iter().rev() {
            let _ = fs::remove_file(file);
        }
        for dir in self.dirs.iter().rev() {
            let _ = fs::remove_dir(dir);
        }
        let _ = fs::remove_dir(&self.root);
    }
}

/// A verified restore held in a private owned stage until the caller publishes it.
///
/// Dropping this value attempts to remove paths created in the private stage. If a
/// namespace identity changed or cleanup is busy, private artifacts are retained.
/// The staging namespace must be trusted against concurrent same-user changes.
pub struct PreparedDeclaredRestore {
    // Drop the sink before the stage, so its owned payload directory is removed first.
    sink: RestoreSink,
    stage: OwnedStage,
    parent: PathBuf,
    parent_identity: FileIdentity,
    destination: PathBuf,
    report: DeclaredPackageReport,
    scene_file: String,
}

impl PreparedDeclaredRestore {
    /// Actual scene filename relative to the eventual restored directory.
    pub fn scene_file(&self) -> &str {
        &self.scene_file
    }

    /// Publish the complete restored directory exclusively.
    ///
    /// Recheck the active document and cancellation before calling this method.
    /// As with the one-shot restore, trust the private stage against concurrent
    /// same-user file changes. No fallible work follows a successful rename.
    pub fn publish(mut self) -> Result<(DeclaredPackageReport, String), ProjectError> {
        if self.parent.canonicalize()? != self.parent
            || !self.parent_identity.matches_path(&self.parent)?
            || !self.stage.is_still_owned()
            || !self.sink.root_identity.matches_path(&self.sink.root)?
        {
            return Err(ProjectError::Invalid(
                "restore staging or output parent identity changed".into(),
            ));
        }
        // RenameFlags::NOREPLACE maps to renameatx_np(RENAME_EXCL) or renameat2.
        rustix::fs::renameat_with(
            rustix::fs::CWD,
            self.stage.payload(),
            rustix::fs::CWD,
            &self.destination,
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .map_err(|error| {
            ProjectError::Invalid(format!("exclusive restore publication failed: {error}"))
        })?;
        self.sink.committed = true;
        Ok((self.report, self.scene_file))
    }
}

/// Restore a verified declared package to a new directory on macOS or Linux.
///
/// This experimental profile accepts Unicode and safe relative path components.
/// It rejects ASCII case aliases and actual aliases on the target filesystem;
/// alias behavior on a different filesystem is not guaranteed. It does not restore
/// extras or licenses not included in the package. The output parent and staging area
/// must be trusted against concurrent same-user changes. Failures can leave a
/// private stage after process loss; directory fsync and crash durability are
/// not provided. Verification and extraction consume the same archive stream.
/// The legacy return type requires `scene.json`; use
/// `restore_declared_inputs_with_scene` when an input can occupy that name.
pub fn restore_declared_inputs(
    archive: &Path,
    destination: &Path,
    limits: &ResourceLimits,
    archive_byte_budget: u64,
    cancelled: impl FnMut() -> bool,
) -> Result<DeclaredPackageReport, ProjectError> {
    // The legacy return type cannot report another filename, so retain its scene.json contract.
    restore_declared_inputs_impl(
        archive,
        destination,
        limits,
        archive_byte_budget,
        cancelled,
        false,
    )
    .map(|(report, _)| report)
}

/// Restore a package and return the actual scene filename inside the new directory.
///
/// `scene.json` remains the default; a deterministic `scene-restored-N.json`
/// name is selected if a declared input or the target filesystem conflicts.
pub fn restore_declared_inputs_with_scene(
    archive: &Path,
    destination: &Path,
    limits: &ResourceLimits,
    archive_byte_budget: u64,
    cancelled: impl FnMut() -> bool,
) -> Result<(DeclaredPackageReport, String), ProjectError> {
    prepare_restore_declared_inputs(archive, destination, limits, archive_byte_budget, cancelled)?
        .publish()
}

/// Verify and extract into a private stage without publishing the destination.
///
/// Cancellation is checked while reading and immediately before returning the
/// proposal, but cannot interrupt a blocking filesystem operation. Callers must
/// check cancellation and document ownership again before calling `publish`.
pub fn prepare_restore_declared_inputs(
    archive: &Path,
    destination: &Path,
    limits: &ResourceLimits,
    archive_byte_budget: u64,
    cancelled: impl FnMut() -> bool,
) -> Result<PreparedDeclaredRestore, ProjectError> {
    prepare_restore_declared_inputs_impl(
        archive,
        destination,
        limits,
        archive_byte_budget,
        cancelled,
        true,
    )
}

fn restore_declared_inputs_impl(
    archive: &Path,
    destination: &Path,
    limits: &ResourceLimits,
    archive_byte_budget: u64,
    cancelled: impl FnMut() -> bool,
    allow_alternate_scene: bool,
) -> Result<(DeclaredPackageReport, String), ProjectError> {
    prepare_restore_declared_inputs_impl(
        archive,
        destination,
        limits,
        archive_byte_budget,
        cancelled,
        allow_alternate_scene,
    )?
    .publish()
}

fn prepare_restore_declared_inputs_impl(
    archive: &Path,
    destination: &Path,
    limits: &ResourceLimits,
    archive_byte_budget: u64,
    mut cancelled: impl FnMut() -> bool,
    allow_alternate_scene: bool,
) -> Result<PreparedDeclaredRestore, ProjectError> {
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    // Public output must not overlap reserved engine storage, including aliased parents.
    if crate::contains_internal_component(destination) {
        return Err(ProjectError::Invalid(
            "restore destination uses reserved storage".into(),
        ));
    }
    let name = destination
        .file_name()
        .ok_or_else(|| ProjectError::Invalid("restore destination needs a name".into()))?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    if crate::contains_internal_component(&parent) {
        return Err(ProjectError::Invalid(
            "restore parent resolves to reserved storage".into(),
        ));
    }
    let parent_identity = FileIdentity::from_path(&parent)?;
    let final_path = parent.join(name);
    // An exclusive rename below, not this preliminary check, protects the destination.
    match fs::symlink_metadata(&final_path) {
        Ok(_) => {
            return Err(ProjectError::Invalid(
                "restore destination already exists".into(),
            ));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    // A separate namespace preserves unrelated stages and avoids scanning the output parent.
    let (stage_parent, stage_parent_identity) = private_stage_parent(
        &parent,
        &parent_identity,
        ".rve-captured-restore-stages",
        b"RVE_CAPTURED_RESTORE_NAMESPACE_V1\n",
    )?;
    let stage = OwnedStage::new_captured_restore(
        &stage_parent,
        &stage_parent_identity,
        &SweepLimits::default(),
    )
    .map_err(|e| ProjectError::Invalid(e.to_string()))?;
    let mut sink = RestoreSink::new(stage.payload().to_path_buf())?;
    let report = verify_to_sink(
        archive,
        limits,
        archive_byte_budget,
        &mut cancelled,
        &mut sink,
    )?;
    sink.close_output()?;
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    let scene_file = sink.finish_scene()?;
    if !allow_alternate_scene && scene_file != "scene.json" {
        return Err(ProjectError::Invalid(
            "asset path conflicts with restored scene; use restore_declared_inputs_with_scene"
                .into(),
        ));
    }
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    Ok(PreparedDeclaredRestore {
        sink,
        stage,
        parent,
        parent_identity,
        destination: final_path,
        report,
        scene_file,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cumulative_path_work_is_bounded_before_prefix_insertion() {
        let mut components = MAX_COMPONENTS - 1;
        let mut bytes = 0;
        assert!(charge_path(&mut components, &mut bytes, 1, 1).is_ok());
        assert!(charge_path(&mut components, &mut bytes, 1, 1).is_err());
        let mut components = 0;
        let mut bytes = MAX_PATH_BYTES - 5;
        assert!(charge_path(&mut components, &mut bytes, 1, 1).is_ok());
        assert!(charge_path(&mut components, &mut bytes, 1, 1).is_err());
        assert!(charge_path(&mut components, &mut bytes, usize::MAX, 1).is_err());
    }
}
