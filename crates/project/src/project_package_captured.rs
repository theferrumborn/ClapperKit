//! Declared-input archives prepared from an existing immutable project capture.

use super::{
    Entry, MAGIC, MAGIC_V2, MAGIC_V3, MAX_EXTRA_FILES, Manifest, ManifestBuffer, V2_SCOPE,
    V3_SCOPE, open_extra_without_symlinks, validate_identical_paths, verify_recipe_source,
};
use crate::{
    Project, ProjectError, captured_io,
    copied_media::{open_regular, private_stage_parent},
    input_declarations,
    staging::{OwnedStage, SweepLimits},
};
use rve_scene::{ResourceLimits, Scene};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

const ARCHIVE_NAMESPACE: &str = ".rve-captured-archive-stages";
const ARCHIVE_NAMESPACE_MAGIC: &[u8] = b"RVE_CAPTURED_ARCHIVE_NAMESPACE_V1\n";

/// Explicit scope and byte budgets for an existing-format declared-input archive.
#[derive(Clone, Debug)]
pub struct CapturedPackageOptions {
    pub archive_byte_budget: u64,
    /// `None` chooses v1; `Some` chooses v2 unless managed sources require v3.
    pub extras: Option<(Vec<String>, u64)>,
    /// `Some` chooses v3 and verifies every managed recipe source against its receipts.
    pub managed_source_budget: Option<u64>,
}

/// A complete private archive awaiting a caller's final draft check and exclusive publication.
pub struct PreparedDeclaredPackage {
    scene_bytes: Vec<u8>,
    output: PathBuf,
    output_parent: PathBuf,
    output_parent_identity: captured_io::FileIdentity,
    project_root: PathBuf,
    project_root_identity: captured_io::FileIdentity,
    stage: Option<OwnedStage>,
    stage_identity: Option<captured_io::FileIdentity>,
    archive_hash: blake3::Hash,
    total_bytes: u64,
}

impl PreparedDeclaredPackage {
    pub fn scene_bytes(&self) -> &[u8] {
        &self.scene_bytes
    }
    pub fn output(&self) -> &Path {
        &self.output
    }
    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// Verify the complete staged bytes, then publish without replacing an existing file.
    ///
    /// This bounded sequential read may block on filesystem I/O. The caller must
    /// recheck any live document identity immediately before invoking it. On
    /// success the directory is not fsynced, so crash durability is not implied.
    pub fn publish(self) -> Result<u64, ProjectError> {
        self.publish_cancellable(|| false)
    }

    /// Verify on the caller's worker and allow cancellation until publication.
    pub fn publish_cancellable(
        mut self,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<u64, ProjectError> {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        self.check_parents()?;
        let stage = self
            .stage
            .as_ref()
            .ok_or_else(|| invalid("archive stage is missing"))?;
        if !stage.is_still_owned() {
            return Err(invalid("archive stage ownership changed"));
        }
        let identity = self
            .stage_identity
            .as_ref()
            .ok_or_else(|| invalid("archive stage identity is missing"))?;
        let mut file = open_regular(stage.payload())?;
        let opened = captured_io::FileIdentity::from_file(&file)?;
        if !identity.matches(&opened) || file.metadata()?.len() != self.total_bytes {
            return Err(invalid("prepared archive identity or size changed"));
        }
        let mut hash = blake3::Hasher::new();
        let mut count = 0u64;
        let mut buffer = [0u8; 65_536];
        loop {
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            count = count
                .checked_add(n as u64)
                .ok_or_else(|| invalid("archive size overflow"))?;
            if count > self.total_bytes {
                return Err(invalid("prepared archive grew"));
            }
            hash.update(&buffer[..n]);
        }
        if count != self.total_bytes || hash.finalize() != self.archive_hash {
            return Err(invalid("prepared archive bytes changed"));
        }
        drop(file);
        drop(opened);
        self.check_parents()?;
        let stage = self
            .stage
            .as_ref()
            .ok_or_else(|| invalid("archive stage is missing"))?;
        if !stage.is_still_owned() {
            return Err(invalid("archive stage ownership changed"));
        }
        let identity = self
            .stage_identity
            .as_ref()
            .ok_or_else(|| invalid("archive stage identity is missing"))?;
        if !identity.matches_path(stage.payload())? {
            return Err(invalid("prepared archive path changed"));
        }
        // Once the hard link succeeds, publication wins any concurrent cancellation.
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        // The private stage and output share a filesystem; hard links never replace an existing target.
        fs::hard_link(stage.payload(), &self.output)?;
        // Release identity handles before the owned stage removes its private link on Windows.
        drop(self.stage_identity.take());
        drop(self.stage.take());
        Ok(self.total_bytes)
    }

    fn check_parents(&self) -> Result<(), ProjectError> {
        if self.output_parent.canonicalize()? != self.output_parent
            || !self
                .output_parent_identity
                .matches_path(&self.output_parent)?
            || self.project_root.canonicalize()? != self.project_root
            || !self
                .project_root_identity
                .matches_path(&self.project_root)?
        {
            return Err(invalid("project or output directory identity changed"));
        }
        Ok(())
    }
}

fn invalid(message: &str) -> ProjectError {
    ProjectError::Invalid(message.into())
}

// Scene serialization and the verifier use compact JSON; no second scene-sized allocation is required.
struct SceneBuffer(Vec<u8>);
impl Write for SceneBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .try_reserve(bytes.len())
            .map_err(|_| io::Error::other("scene allocation failed"))?;
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// Hash exactly the bytes actually written; a partially failed stage is never published.
struct HashingWriter<W> {
    inner: W,
    hash: blake3::Hasher,
    bytes: u64,
}
impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(bytes)?;
        self.bytes = self
            .bytes
            .checked_add(n as u64)
            .ok_or_else(|| io::Error::other("archive size overflow"))?;
        self.hash.update(&bytes[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

// Bound cancellation latency while hashing large, already-captured assets.
fn hashes(
    map: &BTreeMap<String, Arc<[u8]>>,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Vec<(String, String)>, ProjectError> {
    let mut result = Vec::with_capacity(map.len());
    for (id, bytes) in map {
        let mut hash = blake3::Hasher::new();
        for chunk in bytes.chunks(65_536) {
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            hash.update(chunk);
        }
        result.push((id.clone(), hash.finalize().to_hex().to_string()));
    }
    Ok(result)
}

// Missing captured files remain protected by their declared path, without reopening their bytes.
fn output_aliases(project: &Project, destination: &Path, extras: &[String]) -> bool {
    let scene_sidecar = project.scene_path.file_name().map(|name| {
        let mut value = name.to_os_string();
        value.push(".rve-source.json");
        project.root.join(value)
    });
    let mut protected = vec![project.scene_path.clone()];
    if let Some(sidecar) = scene_sidecar {
        protected.push(sidecar);
    }
    protected.extend(
        project
            .scene
            .fonts
            .iter()
            .map(|font| project.root.join(&font.path)),
    );
    protected.extend(
        project
            .scene
            .assets
            .iter()
            .map(|asset| project.root.join(&asset.path)),
    );
    if let Some(audio) = &project.scene.audio {
        protected.extend(
            audio
                .assets
                .iter()
                .map(|asset| project.root.join(&asset.path)),
        );
    }
    protected.extend(extras.iter().map(|path| project.root.join(path)));
    protected.into_iter().any(|path| {
        let candidate = path
            .parent()
            .and_then(|parent| parent.canonicalize().ok())
            .zip(path.file_name())
            .map_or(path.clone(), |(parent, name)| parent.join(name));
        candidate == destination
            || candidate.to_string_lossy().to_lowercase()
                == destination.to_string_lossy().to_lowercase()
    })
}

/// Prepare an RVEDECL1/2/3 archive from the exact captured Project and current draft.
///
/// Declared input bytes are never reopened from their original public paths.
/// Explicit extras and managed recipe sources are read separately under their
/// respective budgets and retain the existing declared-package semantics.
pub fn prepare_captured_declared_inputs(
    project: &Project,
    scene: Scene,
    output: &Path,
    limits: &ResourceLimits,
    options: &CapturedPackageOptions,
    mut cancelled: impl FnMut() -> bool,
) -> Result<PreparedDeclaredPackage, ProjectError> {
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    if project.in_memory {
        return Err(invalid("memory-only projects cannot publish archives"));
    }
    project
        .scene
        .validate_with_limits(&project.captured_limits)
        .map_err(|errors| ProjectError::Invalid(format!("scene validation failed: {errors:?}")))?;
    captured_io::write_bounded_scene(
        &project.scene,
        project.captured_scene_byte_ceiling,
        io::sink(),
    )?;
    if input_declarations(&project.scene)? != project.captured_input_declarations {
        return Err(invalid(
            "project input declarations differ from its captured inputs",
        ));
    }
    scene
        .validate_with_limits(&project.captured_limits)
        .map_err(|errors| ProjectError::Invalid(format!("scene validation failed: {errors:?}")))?;
    scene.validate_with_limits(limits).map_err(|errors| {
        ProjectError::Invalid(format!("archive scene validation failed: {errors:?}"))
    })?;
    // Bound the candidate before inspecting its declarations, and serialize it only once.
    let mut scene_bytes = SceneBuffer(Vec::new());
    captured_io::write_bounded_scene(
        &scene,
        project
            .captured_scene_byte_ceiling
            .min(limits.max_scene_bytes)
            .min(options.archive_byte_budget),
        &mut scene_bytes,
    )?;
    let scene_bytes = scene_bytes.0;
    if input_declarations(&scene)? != project.captured_input_declarations {
        return Err(invalid(
            "draft input declarations differ from its captured inputs",
        ));
    }
    project
        .render_inputs
        .validate(&scene, &project.captured_limits)
        .map_err(|error| ProjectError::Invalid(error.to_string()))?;
    let font_hashes = hashes(&project.render_inputs.font_bytes, &mut cancelled)?;
    let media_hashes = hashes(&project.render_inputs.asset_bytes, &mut cancelled)?;
    if !project.captured_providers.matches(&project.render_inputs)
        || project.render_inputs.binding_fingerprint() != project.binding_fingerprint
        || project.asset_hashes != font_hashes
        || project.media_asset_hashes != media_hashes
        || project.audio_asset_hashes != project.captured_audio_asset_hashes
        || project.audio_inputs.hashes() != project.captured_audio_asset_hashes
        || project.render_inputs.font_bytes.len() != scene.fonts.len()
    {
        return Err(invalid(
            "captured input identities changed since project admission",
        ));
    }
    if options.managed_source_budget.is_none()
        && (scene.authoring.is_some() || !scene.authoring_instances.is_empty())
    {
        return Err(invalid(
            "managed recipe sources require the v3 archive option",
        ));
    }
    let root = project.root.canonicalize()?;
    if root != project.root || !root.is_dir() {
        return Err(invalid("project root changed"));
    }
    let root_identity = captured_io::FileIdentity::from_path(&root)?;
    if crate::contains_internal_component(output) {
        return Err(invalid("archive destination uses reserved storage"));
    }
    let output_name = output
        .file_name()
        .ok_or_else(|| invalid("archive output requires a filename"))?;
    let output_parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    if crate::contains_internal_component(&output_parent) {
        return Err(invalid("archive parent uses reserved storage"));
    }
    let destination = output_parent.join(output_name);
    match fs::symlink_metadata(&destination) {
        Ok(_) => return Err(invalid("archive destination already exists")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let extra_paths = options
        .extras
        .as_ref()
        .map_or(&[][..], |(paths, _)| paths.as_slice());
    if output_aliases(project, &destination, extra_paths) {
        return Err(invalid("archive destination is a scene or input path"));
    }
    let output_parent_identity = captured_io::FileIdentity::from_path(&output_parent)?;

    let mut entries = Vec::new();
    for font in &scene.fonts {
        if crate::contains_internal_component(Path::new(&font.path)) {
            return Err(invalid("declared font uses reserved storage"));
        }
        let bytes = project
            .render_inputs
            .font_bytes
            .get(&font.id)
            .ok_or_else(|| invalid("captured font is missing"))?;
        entries.push(Entry {
            role: "font",
            id: font.id.clone(),
            path: font.path.clone(),
            bytes: bytes.len() as u64,
            blake3: font_hashes
                .iter()
                .find(|(id, _)| id == &font.id)
                .ok_or_else(|| invalid("captured font hash is missing"))?
                .1
                .clone(),
        });
    }
    for asset in &scene.assets {
        if crate::contains_internal_component(Path::new(&asset.path)) {
            return Err(invalid("declared asset uses reserved storage"));
        }
        let bytes = project
            .render_inputs
            .asset_bytes
            .get(&asset.id)
            .ok_or_else(|| invalid("captured asset is missing"))?;
        entries.push(Entry {
            role: "visual",
            id: asset.id.clone(),
            path: asset.path.clone(),
            bytes: bytes.len() as u64,
            blake3: media_hashes
                .iter()
                .find(|(id, _)| id == &asset.id)
                .ok_or_else(|| invalid("captured asset hash is missing"))?
                .1
                .clone(),
        });
    }
    if let Some(audio) = &scene.audio {
        let digests: BTreeMap<_, _> = project.audio_inputs.hashes().into_iter().collect();
        for asset in &audio.assets {
            if crate::contains_internal_component(Path::new(&asset.path)) {
                return Err(invalid("declared audio uses reserved storage"));
            }
            let bytes = project
                .audio_inputs
                .snapshot_bytes(&asset.id)
                .ok_or_else(|| invalid("captured audio is missing"))?;
            let digest = digests
                .get(&asset.id)
                .ok_or_else(|| invalid("captured audio hash is missing"))?;
            entries.push(Entry {
                role: "audio",
                id: asset.id.clone(),
                path: asset.path.clone(),
                bytes,
                blake3: digest.clone(),
            });
        }
    }
    // Reserve the archive budget for already captured inputs before reading optional data.
    let mut accounted = 16u64
        .checked_add(scene_bytes.len() as u64)
        .ok_or_else(|| invalid("package size overflow"))?;
    for entry in &entries {
        accounted = accounted
            .checked_add(entry.bytes)
            .ok_or_else(|| invalid("package size overflow"))?;
    }
    if accounted > options.archive_byte_budget {
        return Err(invalid("package exceeds byte budget"));
    }
    let mut recipes = BTreeMap::<String, Vec<u8>>::new();
    if let Some(budget) = options.managed_source_budget {
        let mut wanted = BTreeSet::new();
        if let Some(receipt) = &scene.authoring {
            wanted.insert(receipt.storage_hash.clone());
        }
        wanted.extend(
            scene
                .authoring_instances
                .iter()
                .map(|receipt| receipt.storage_hash.clone()),
        );
        if !wanted.is_empty() {
            let store = crate::style::RecipeSourceStore::open_existing(&root)?
                .ok_or_else(|| invalid("managed recipe source store is missing"))?;
            let mut used = 0u64;
            for hash in wanted {
                if cancelled() {
                    return Err(ProjectError::Cancelled);
                }
                let remaining = budget
                    .saturating_sub(used)
                    .min(options.archive_byte_budget.saturating_sub(accounted));
                let check = std::cell::RefCell::new(&mut cancelled);
                let bytes = store
                    .load_bounded_cancellable(&hash, remaining, || (check.borrow_mut())())?
                    .ok_or_else(|| invalid("managed recipe source is missing"))?;
                used = used
                    .checked_add(bytes.len() as u64)
                    .ok_or_else(|| invalid("managed source size overflow"))?;
                accounted = accounted
                    .checked_add(bytes.len() as u64)
                    .ok_or_else(|| invalid("package size overflow"))?;
                if used > budget || used > options.archive_byte_budget {
                    return Err(invalid("managed sources exceed byte budget"));
                }
                verify_recipe_source(&scene, &hash, &bytes, &mut cancelled)?;
                entries.push(Entry {
                    role: "recipe",
                    id: hash.clone(),
                    path: format!(".rve/recipes/{hash}.json"),
                    bytes: bytes.len() as u64,
                    blake3: hash.clone(),
                });
                recipes.insert(hash, bytes);
            }
        }
    }
    let mut extras = BTreeMap::<String, Vec<u8>>::new();
    if let Some((paths, budget)) = &options.extras {
        if paths.len() > MAX_EXTRA_FILES {
            return Err(invalid("too many package extras"));
        }
        let mut used = 0u64;
        for path in paths {
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            if !rve_scene::safe_relative_path(path)
                || crate::contains_internal_component(Path::new(path))
                || path.eq_ignore_ascii_case("scene.json")
                || extras.contains_key(path)
                || entries.iter().any(|entry| entry.path == *path)
            {
                return Err(invalid("invalid, reserved or duplicate package extra path"));
            }
            let mut file = open_extra_without_symlinks(&root, Path::new(path))?;
            let remaining = budget
                .saturating_sub(used)
                .min(options.archive_byte_budget.saturating_sub(accounted));
            let initial = file.metadata()?.len();
            if initial > remaining {
                return Err(invalid("package extra exceeds byte budget"));
            }
            let mut bytes = Vec::new();
            let mut buffer = [0u8; 65_536];
            loop {
                if cancelled() {
                    return Err(ProjectError::Cancelled);
                }
                let n = file.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                let next = (bytes.len() as u64)
                    .checked_add(n as u64)
                    .ok_or_else(|| invalid("extra size overflow"))?;
                if next > remaining {
                    return Err(invalid("package extra exceeds byte budget"));
                }
                bytes
                    .try_reserve(n)
                    .map_err(|_| invalid("extra allocation failed"))?;
                bytes.extend_from_slice(&buffer[..n]);
            }
            if bytes.len() as u64 != initial || file.metadata()?.len() != initial {
                return Err(invalid("package extra changed size during capture"));
            }
            used = used
                .checked_add(initial)
                .ok_or_else(|| invalid("extra size overflow"))?;
            accounted = accounted
                .checked_add(initial)
                .ok_or_else(|| invalid("package size overflow"))?;
            entries.push(Entry {
                role: "extra",
                id: path.clone(),
                path: path.clone(),
                bytes: initial,
                blake3: blake3::hash(&bytes).to_hex().to_string(),
            });
            extras.insert(path.clone(), bytes);
        }
    }
    validate_identical_paths(&entries)?;
    entries.sort_by(|a, b| (a.role, &a.id).cmp(&(b.role, &b.id)));
    let version = if options.managed_source_budget.is_some() {
        3
    } else if options.extras.is_some() {
        2
    } else {
        1
    };
    let manifest = Manifest {
        format_version: version,
        scope: match version {
            1 => "declared-scene-font-visual-audio-only",
            2 => V2_SCOPE,
            _ => V3_SCOPE,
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
        .and_then(|n| n.checked_add(manifest.scene_bytes))
        .ok_or_else(|| invalid("package size overflow"))?;
    for entry in &manifest.inputs {
        total = total
            .checked_add(entry.bytes)
            .ok_or_else(|| invalid("package size overflow"))?;
    }
    if total > options.archive_byte_budget {
        return Err(invalid("package exceeds byte budget"));
    }
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    let (stage_parent, stage_parent_identity) = private_stage_parent(
        &output_parent,
        &output_parent_identity,
        ARCHIVE_NAMESPACE,
        ARCHIVE_NAMESPACE_MAGIC,
    )?;
    let stage = OwnedStage::new_captured_archive(
        &stage_parent,
        &stage_parent_identity,
        &SweepLimits::default(),
    )
    .map_err(|error| ProjectError::Invalid(format!("archive staging failed: {error}")))?;
    let mut open = OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    let file = open.open(stage.payload())?;
    let identity = captured_io::FileIdentity::from_file(&file)?;
    let mut writer = HashingWriter {
        inner: file,
        hash: blake3::Hasher::new(),
        bytes: 0,
    };
    writer.write_all(match version {
        1 => MAGIC,
        2 => MAGIC_V2,
        _ => MAGIC_V3,
    })?;
    writer.write_all(&(manifest_bytes.len() as u64).to_le_bytes())?;
    writer.write_all(&manifest_bytes)?;
    writer.write_all(&scene_bytes)?;
    for entry in &manifest.inputs {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        match entry.role {
            "font" | "visual" | "extra" | "recipe" => {
                let bytes: &[u8] = match entry.role {
                    "font" => &project.render_inputs.font_bytes[&entry.id],
                    "visual" => &project.render_inputs.asset_bytes[&entry.id],
                    "extra" => &extras[&entry.id],
                    "recipe" => &recipes[&entry.id],
                    _ => unreachable!(),
                };
                for chunk in bytes.chunks(65_536) {
                    if cancelled() {
                        return Err(ProjectError::Cancelled);
                    }
                    writer.write_all(chunk)?;
                }
            }
            "audio" => {
                project.audio_inputs.copy_snapshot_cancellable(
                    &entry.id,
                    &mut writer,
                    entry.bytes,
                    &mut cancelled,
                )?;
            }
            _ => unreachable!(),
        }
    }
    if writer.bytes != total {
        return Err(invalid("prepared archive length differs from its manifest"));
    }
    writer.inner.sync_all()?;
    let archive_hash = writer.hash.finalize();
    drop(writer);
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    Ok(PreparedDeclaredPackage {
        scene_bytes,
        output: destination,
        output_parent,
        output_parent_identity,
        project_root: root,
        project_root_identity: root_identity,
        stage: Some(stage),
        stage_identity: Some(identity),
        archive_hash,
        total_bytes: total,
    })
}
