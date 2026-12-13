//! Verified content-addressed frame cache and storage layout.

use super::*;

pub(super) fn open_cache_writer_lock(path: &Path) -> Result<fs::File, ProjectError> {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Reject a raced symlink, FIFO wait, or controlling-terminal acquisition.
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK | nix::libc::O_NOCTTY);
    }
    let owner = options.open(path)?;
    // Check the opened object, not just the potentially replaced path.
    if !owner.metadata()?.is_file() {
        return Err(ProjectError::Invalid(
            "cache writer lock must be a regular file".into(),
        ));
    }
    Ok(owner)
}

impl FrameCache {
    pub fn new(project_root: &Path, budget: u64) -> Result<Self, ProjectError> {
        let project_root = fs::canonicalize(project_root)?;
        let canonical = cache_directory(&project_root, true)?;
        Ok(Self {
            root: canonical,
            project_root,
            budget,
        })
    }

    pub fn key(&self, project: &Project, frame: u64) -> Result<String, ProjectError> {
        let identity = format!(
            "cpu-linear-v1:{}:{}:{}:none",
            rve_render::renderer_fingerprint(),
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        self.key_with_backend(project, frame, &identity)
    }

    pub fn key_with_backend(
        &self,
        project: &Project,
        frame: u64,
        backend: &str,
    ) -> Result<String, ProjectError> {
        // Standalone callers receive the same complete admission as the production prepared path.
        let mut renderer =
            Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
                .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        let prepared = renderer
            .prepare_frame(&project.scene, frame)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        self.key_with_prepared(project, &prepared, backend)
    }

    pub fn key_with_prepared(
        &self,
        project: &Project,
        prepared: &PreparedFrame<'_>,
        backend: &str,
    ) -> Result<String, ProjectError> {
        if !prepared.matches_scene(&project.scene)
            || prepared.binding_fingerprint() != project.binding_fingerprint
        {
            return Err(ProjectError::Invalid(
                "prepared frame does not belong to the captured scene/input snapshot".into(),
            ));
        }
        // No evaluator or font shaping runs here: the renderer and key consume this same preparation.
        let visual = visual_state::for_prepared(project, prepared)?;
        let needed_assets = visual.assets;
        let needs_fonts = visual.needs_fonts;
        // Scoped fallback includes every declared font in each visible owner's ordered scope.
        let scoped = project.scene.schema_version >= 19;
        let (fonts, hashes) = if scoped {
            scoped_font_dependencies(
                &project.scene.fonts,
                &project.asset_hashes,
                &visual.font_scopes,
            )?
        } else if needs_fonts {
            (
                serde_json::to_value(&project.scene.fonts)?,
                serde_json::to_value(&project.asset_hashes)?,
            )
        } else {
            (json!([]), json!([]))
        };
        let mut assets = project
            .scene
            .assets
            .iter()
            .filter(|asset| needed_assets.contains(&asset.id))
            .collect::<Vec<_>>();
        assets.sort_by(|left, right| left.id.cmp(&right.id));
        let mut media_hashes = project
            .media_asset_hashes
            .iter()
            .filter(|(id, _)| needed_assets.contains(id))
            .collect::<Vec<_>>();
        media_hashes.sort_by(|left, right| left.0.cmp(&right.0));
        // Backend differences must never reuse another renderer's cached pixel payload.
        let clip_frames = prepared
            .sampled_clip_identities()
            .into_iter()
            .map(|(sample, key, identity)| (sample, key, identity.to_hex().to_string()))
            .collect::<Vec<_>>();
        let has_clip_frames = !clip_frames.is_empty();
        let mut state = json!({"version":CACHE_VERSION,"backend":backend,
            "kernels":project.render_inputs.kernels.fingerprint().to_hex().to_string(),
            "dither":project.scene.output.as_ref().and_then(|output|output.dither),"visual":visual.value,"fonts":fonts,"font_hashes":hashes,
            "assets":assets,"asset_hashes":media_hashes,"clip_frames":clip_frames});
        // Only clip-bearing cache keys change; global project and non-clip identities remain stable.
        if has_clip_frames {
            state["clip_key_version"] = json!(2);
        }
        let bytes = serde_json::to_vec(&state)?;
        Ok(blake3::hash(&bytes).to_hex().to_string())
    }

    pub fn load(&self, key: &str, width: u32, height: u32) -> Result<Option<Frame>, ProjectError> {
        let path = self.path(key)?;
        let (expected, total) = frame_sizes(width, height)?;
        let path_metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if !path_metadata.is_file() {
            return Err(ProjectError::Invalid(
                "cache entry is not a regular file".into(),
            ));
        }
        // Open the payload once; on Unix O_NOFOLLOW closes the final-component symlink race.
        let mut file = match open_cache_payload(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(ProjectError::Invalid(
                "cache entry is not a regular file".into(),
            ));
        }
        if metadata.len() != total || total > self.budget {
            self.discard_invalid_payload(&path, width, height, expected, total)?;
            return Ok(None);
        }
        // Keep the verified payload in its final buffer: a cache hit must not
        // temporarily retain both a header+payload buffer and a copied frame.
        let Some(frame) = read_cache_frame(&mut file, width, height, expected)? else {
            self.discard_invalid_payload(&path, width, height, expected, total)?;
            return Ok(None);
        };
        // A verified read is a recency event; failed timestamp updates must not spoil valid pixels.
        let _ = file.set_modified(std::time::SystemTime::now());
        Ok(Some(frame))
    }

    pub(super) fn discard_invalid_payload(
        &self,
        path: &Path,
        width: u32,
        height: u32,
        expected: u64,
        total: u64,
    ) -> Result<(), ProjectError> {
        // A reader may hold an old corrupt inode after a cooperative writer
        // replaced its name. Reopen and revalidate under the same writer lock
        // before removing anything; ordinary verified hits remain lock-free.
        let _owner = self.writer_lock()?;
        let mut file = match open_cache_payload(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(ProjectError::Invalid(
                "cache entry is not a regular file".into(),
            ));
        }
        if metadata.len() != total
            || total > self.budget
            || read_cache_frame(&mut file, width, height, expected)?.is_none()
        {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    pub(super) fn writer_lock(&self) -> Result<fs::File, ProjectError> {
        let lock_path = self.root.join(".write.lock");
        if fs::symlink_metadata(&lock_path)
            .is_ok_and(|metadata| !metadata.is_file() || metadata.file_type().is_symlink())
        {
            return Err(ProjectError::Invalid(
                "cache writer lock must be a regular file".into(),
            ));
        }
        let owner = open_cache_writer_lock(&lock_path)?;
        owner.lock()?;
        Ok(owner)
    }

    pub fn store(&self, key: &str, frame: &Frame) -> Result<(), ProjectError> {
        self.store_protecting(key, frame, &BTreeSet::new())?;
        Ok(())
    }

    /// Capture bounded key names for a recovery hint, without trusting cached sizes or pixels.
    pub fn recovery_keys(&self) -> Result<BTreeSet<String>, ProjectError> {
        cache_directory(&self.project_root, false)?;
        let mut keys = BTreeSet::new();
        for (index, entry) in fs::read_dir(&self.root)?.enumerate() {
            if index >= 16_416 {
                return Err(ProjectError::Invalid(
                    "cache directory scan exceeds 16416-entry work budget".into(),
                ));
            }
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "rgba") {
                let metadata = path.symlink_metadata()?;
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    return Err(ProjectError::Invalid(
                        "cache payload entries must be regular files".into(),
                    ));
                }
                if let Some(key) = path.file_stem().and_then(|name| name.to_str())
                    && key.len() == 64
                    && key.bytes().all(|byte| byte.is_ascii_hexdigit())
                    && keys.len() < 16_384
                {
                    keys.insert(key.to_owned());
                }
            }
        }
        Ok(keys)
    }

    /// Store only if the quota can be met without evicting protected recovery keys.
    /// A false result is a cache miss that the caller may safely leave uncached.
    /// Targeting a protected key is rejected, matching protected batch writes.
    pub fn store_protecting(
        &self,
        key: &str,
        frame: &Frame,
        protected: &BTreeSet<String>,
    ) -> Result<bool, ProjectError> {
        if protected.len() > 16_384
            || protected
                .iter()
                .any(|key| key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            return Err(ProjectError::Invalid(
                "recovery key hint exceeds entry limit".into(),
            ));
        }
        // Case-fold once so aliases cannot bypass hints on case-insensitive volumes.
        let protected = normalized_recovery_keys(protected);
        let path = self.path(key)?;
        // Recovery hints protect the existing payload from replacement as well as eviction.
        if recovery_key_is_protected(&protected, key) {
            return Err(ProjectError::Invalid(
                "cache store targets a protected key".into(),
            ));
        }
        let (expected, total) = frame_sizes(frame.width, frame.height)?;
        if frame.rgba.len() as u64 != expected {
            return Err(ProjectError::Invalid("invalid frame payload".into()));
        }
        if total > self.budget {
            return Ok(false);
        }
        let owner = self.writer_lock()?;
        // Reserve bytes/entry count before publication under the cooperative writer lock.
        if !self.evict_protecting(total, 1, Some(&path), &protected)? {
            return Ok(false);
        }
        let stage = self.cache_stage()?;
        publish_cache_payload(&stage, &path, frame)?;
        drop(stage);
        drop(owner);
        Ok(true)
    }

    /// Store a bounded group of frames with one locked directory reservation.
    ///
    /// Validation and quota reservation precede publication. Each payload is
    /// published atomically, but an I/O error or crash may leave a valid prefix.
    pub fn store_batch(&self, frames: &[(&str, &Frame)]) -> Result<(), ProjectError> {
        self.store_batch_inner(frames, None).map(|_| ())
    }

    /// Publish a batch only when it fits without evicting protected recovery keys.
    /// A false result leaves the batch uncached without evicting any payload.
    pub fn store_batch_protecting(
        &self,
        frames: &[(&str, &Frame)],
        protected: &BTreeSet<String>,
    ) -> Result<bool, ProjectError> {
        if protected.len() > 16_384
            || protected
                .iter()
                .any(|key| key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            return Err(ProjectError::Invalid("invalid recovery key hint".into()));
        }
        self.store_batch_inner(frames, Some(protected))
    }

    fn store_batch_inner(
        &self,
        frames: &[(&str, &Frame)],
        protected: Option<&BTreeSet<String>>,
    ) -> Result<bool, ProjectError> {
        const MAX_BATCH_ENTRIES: usize = 32;
        const MAX_BATCH_BYTES: u64 = 64 * 1024 * 1024;
        if frames.is_empty() {
            return Ok(true);
        }
        if frames.len() > MAX_BATCH_ENTRIES {
            return Err(ProjectError::Invalid(
                "cache batch exceeds entry limit".into(),
            ));
        }
        // The public protected entry point has already validated each bounded hint.
        let folded = protected.map(normalized_recovery_keys);
        let protected = folded.as_deref();
        let mut pending = std::collections::BTreeMap::new();
        let mut order = Vec::with_capacity(frames.len());
        let mut saw_uppercase = false;
        let mut reserved = 0_u64;
        for (index, &(key, frame)) in frames.iter().enumerate() {
            // A protected target cannot be replaced until its first lookup.
            if protected.is_some_and(|keys| recovery_key_is_protected(keys, key)) {
                return Err(ProjectError::Invalid(
                    "cache batch targets a protected key".into(),
                ));
            }
            let path = self.path(key)?;
            // Reject aliases before staging even where the host filesystem distinguishes them.
            let uppercase = key.bytes().any(|byte| byte.is_ascii_uppercase());
            if (uppercase || saw_uppercase)
                && frames[..index]
                    .iter()
                    .any(|(earlier, _)| earlier.eq_ignore_ascii_case(key))
            {
                return Err(ProjectError::Invalid("duplicate cache batch key".into()));
            }
            saw_uppercase |= uppercase;
            let (expected, total) = frame_sizes(frame.width, frame.height)?;
            if frame.rgba.len() as u64 != expected {
                return Err(ProjectError::Invalid("invalid frame payload".into()));
            }
            reserved = reserved
                .checked_add(total)
                .ok_or_else(|| ProjectError::Invalid("cache batch byte count overflow".into()))?;
            if reserved > MAX_BATCH_BYTES || reserved > self.budget {
                return Err(ProjectError::Invalid(
                    "cache batch exceeds byte limit".into(),
                ));
            }
            order.push(path.clone());
            if pending.insert(path, total).is_some() {
                return Err(ProjectError::Invalid("duplicate cache batch key".into()));
            }
        }
        let owner = self.writer_lock()?;
        // Reserve the largest ordered publication prefix, including the
        // starting files, so a shrinking write can fund a later growing one.
        let batch_reserved = self.evict_batch(&pending, &order, protected)?;
        if !batch_reserved && protected.is_some() {
            // The conservative reservation could not fit: keep existing payloads intact.
            return Ok(false);
        }
        // One marked stage is reused for the bounded batch; process loss releases its owner lock.
        let stage = self.cache_stage()?;
        for &(key, frame) in frames {
            let path = self.path(key)?;
            let (_, total) = frame_sizes(frame.width, frame.height)?;
            if !batch_reserved {
                // Mixed shrinking and growing replacements may need serial reservation.
                self.evict(total, 1, Some(&path))?;
            }
            publish_cache_payload(&stage, &path, frame)?;
        }
        drop(stage);
        drop(owner);
        Ok(true)
    }

    fn cache_stage(&self) -> Result<staging::OwnedStage, ProjectError> {
        // Keep recovery scans separate from the potentially large committed payload directory.
        let parent = storage_directory(&self.project_root, &[".rve", "cache", ".staging"], true)?;
        staging::OwnedStage::new(
            &parent,
            staging::StageKind::CacheFrame,
            &staging::SweepLimits::default(),
        )
        .map_err(|error| ProjectError::Invalid(error.to_string()))
    }

    fn evict_batch(
        &self,
        replacements: &std::collections::BTreeMap<PathBuf, u64>,
        order: &[PathBuf],
        protected: Option<&BTreeSet<String>>,
    ) -> Result<bool, ProjectError> {
        cache_directory(&self.project_root, false)?;
        let mut entries = Vec::new();
        let mut total = 0_u128;
        let mut scanned = 0_usize;
        let mut old_sizes = std::collections::BTreeMap::new();
        let mut protected_entries = 0usize;
        let mut protected_bytes = 0u128;
        let mut aliases = Vec::new();
        let uppercase_targets = replacements
            .keys()
            .any(|path| cache_name_has_uppercase(path));
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            scanned += 1;
            if scanned > 16_416 {
                return Err(ProjectError::Invalid(
                    "cache directory scan exceeds 16416-entry work budget".into(),
                ));
            }
            let path = entry.path();
            let metadata = path.symlink_metadata()?;
            if path.extension().is_some_and(|ext| ext == "rgba") {
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    return Err(ProjectError::Invalid(
                        "cache payload entries must be regular files".into(),
                    ));
                }
                if replacements.contains_key(&path) {
                    old_sizes.insert(path, metadata.len());
                    continue;
                }
                total += u128::from(metadata.len());
                let modified = metadata.modified()?;
                if protected.is_some_and(|keys| {
                    path.file_stem()
                        .and_then(|stem| stem.to_str())
                        .is_some_and(|key| recovery_key_is_protected(keys, key))
                }) {
                    protected_entries += 1;
                    protected_bytes += u128::from(metadata.len());
                    continue;
                }
                // Defer possible spelling aliases until the complete scan establishes
                // whether the target also has a distinct exact directory entry.
                if (uppercase_targets || cache_name_has_uppercase(&path))
                    && let Some(target) =
                        replacements.keys().find(|target| case_alias(&path, target))
                {
                    aliases.push((entries.len(), target.clone()));
                }
                entries.push(std::cmp::Reverse((
                    modified,
                    entries.len(),
                    path,
                    metadata.len(),
                )));
            }
        }
        // Multiple folded matches are ambiguous; retain conservative accounting for them.
        let mut alias_counts = std::collections::BTreeMap::new();
        for (_, target) in &aliases {
            *alias_counts.entry(target.clone()).or_insert(0usize) += 1;
        }
        // Process descending indices so removals cannot invalidate an unvisited candidate.
        for (index, target) in aliases.into_iter().rev() {
            if alias_counts[&target] == 1
                && !old_sizes.contains_key(&target)
                && cache_alias_target_exists(&target)?
            {
                let std::cmp::Reverse((_, _, _, size)) = entries.swap_remove(index);
                total -= u128::from(size);
                old_sizes.insert(target, size);
            }
        }
        let peak = batch_prefix_peak(replacements, &old_sizes, order);
        if peak > u128::from(self.budget) {
            // No files were removed; retain existing per-frame quota checks.
            return Ok(false);
        }
        let reserved_bytes = peak;
        let mut remaining = entries.len() + protected_entries;
        if cache_payload_fits(total, reserved_bytes, self.budget)
            && remaining.saturating_add(replacements.len()) <= 16_384
        {
            return Ok(true);
        }
        // Check feasibility before deleting any unprotected payload.
        if !cache_payload_fits(protected_bytes, reserved_bytes, self.budget)
            || protected_entries.saturating_add(replacements.len()) > 16_384
        {
            return Ok(false);
        }
        let mut oldest = std::collections::BinaryHeap::from(entries);
        while !cache_payload_fits(total, reserved_bytes, self.budget)
            || remaining.saturating_add(replacements.len()) > 16_384
        {
            let Some(std::cmp::Reverse((_, _, path, size))) = oldest.pop() else {
                return Err(ProjectError::Invalid(
                    "cache batch cannot fit reservation".into(),
                ));
            };
            fs::remove_file(path)?;
            total -= u128::from(size);
            remaining -= 1;
        }
        Ok(true)
    }

    pub(super) fn path(&self, key: &str) -> Result<PathBuf, ProjectError> {
        cache_directory(&self.project_root, false)?;
        if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ProjectError::Invalid("invalid cache key".into()));
        }
        let path = self.root.join(format!("{key}.rgba"));
        if path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(ProjectError::Invalid("cache entry is a symlink".into()));
        }
        Ok(path)
    }

    pub(super) fn evict(
        &self,
        reserved_bytes: u64,
        reserved_entries: usize,
        replacement: Option<&Path>,
    ) -> Result<(), ProjectError> {
        self.evict_protecting(
            reserved_bytes,
            reserved_entries,
            replacement,
            &BTreeSet::new(),
        )?;
        Ok(())
    }

    fn evict_protecting(
        &self,
        reserved_bytes: u64,
        reserved_entries: usize,
        replacement: Option<&Path>,
        protected: &BTreeSet<String>,
    ) -> Result<bool, ProjectError> {
        cache_directory(&self.project_root, false)?;
        let mut entries = Vec::new();
        let mut total = 0u128;
        let mut scanned = 0usize;
        let mut evictable_bytes = 0u128;
        let mut protected_entries = 0usize;
        let mut replacement_seen = false;
        let mut alias_index = None;
        let mut alias_count = 0usize;
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            scanned += 1;
            if scanned > 16_416 {
                return Err(ProjectError::Invalid(
                    "cache directory scan exceeds 16416-entry work budget".into(),
                ));
            }
            let path = entry.path();
            let metadata = path.symlink_metadata()?;
            if path.extension().is_some_and(|e| e == "rgba") {
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    return Err(ProjectError::Invalid(
                        "cache payload entries must be regular files".into(),
                    ));
                }
                // Account for the replacement once, via its reserved new size and entry.
                if replacement.is_some_and(|replacement| replacement == path) {
                    replacement_seen = true;
                    continue;
                }
                total += u128::from(metadata.len());
                // Preserve the ordinary scan's timestamp validation even for protected entries.
                let modified = metadata.modified()?;
                if path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(|key| recovery_key_is_protected(protected, key))
                {
                    protected_entries += 1;
                    continue;
                }
                evictable_bytes += u128::from(metadata.len());
                if replacement.is_some_and(|target| case_alias(&path, target)) {
                    alias_index = Some(entries.len());
                    alias_count += 1;
                }
                // The directory order is an explicit tie-breaker, matching the former stable sort.
                entries.push(std::cmp::Reverse((
                    modified,
                    entries.len(),
                    path,
                    metadata.len(),
                )));
            }
        }
        if !replacement_seen
            && alias_count == 1
            && let (Some(index), Some(target)) = (alias_index, replacement)
            && cache_alias_target_exists(target)?
        {
            // The alternate spelling resolves to the scanned entry; charge only the new payload.
            let std::cmp::Reverse((_, _, _, size)) = entries.swap_remove(index);
            total -= u128::from(size);
            evictable_bytes -= u128::from(size);
        }
        let mut remaining = entries.len().saturating_add(protected_entries);
        if cache_payload_fits(total, u128::from(reserved_bytes), self.budget)
            && remaining.saturating_add(reserved_entries) <= 16_384
        {
            // Admission below both limits needs no ordering or heap construction.
            return Ok(true);
        }
        // Determine feasibility before removing anything; protected hints never replace the scan.
        if !cache_payload_fits(
            total - evictable_bytes,
            u128::from(reserved_bytes),
            self.budget,
        ) || protected_entries.saturating_add(reserved_entries) > 16_384
        {
            return Ok(false);
        }
        // Heapify once in linear time and remove only as many oldest entries as needed.
        let mut oldest = std::collections::BinaryHeap::from(entries);
        while !cache_payload_fits(total, u128::from(reserved_bytes), self.budget)
            || remaining.saturating_add(reserved_entries) > 16_384
        {
            let Some(std::cmp::Reverse((_, _, path, size))) = oldest.pop() else {
                break;
            };
            fs::remove_file(path)?;
            total -= u128::from(size);
            remaining -= 1;
        }
        Ok(true)
    }
}

// Different spellings can only alias here when their ASCII cache filenames fold equally.
pub(super) fn cache_name_has_uppercase(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.bytes().any(|byte| byte.is_ascii_uppercase()))
}

pub(super) fn case_alias(path: &Path, target: &Path) -> bool {
    path != target
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                target
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|target| name.eq_ignore_ascii_case(target))
            })
}

// A complete locked scan found no exact name; an existing target therefore
// resolves through a differently cased directory name on this filesystem.
pub(super) fn cache_alias_target_exists(target: &Path) -> Result<bool, ProjectError> {
    match fs::symlink_metadata(target) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => Ok(true),
        Ok(_) => Err(ProjectError::Invalid(
            "cache entry is not a regular file".into(),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

// Valid hex hints have bounded length and count; borrow the usual lowercase set.
pub(super) fn normalized_recovery_keys(
    keys: &BTreeSet<String>,
) -> std::borrow::Cow<'_, BTreeSet<String>> {
    if keys
        .iter()
        .any(|key| key.bytes().any(|byte| byte.is_ascii_uppercase()))
    {
        std::borrow::Cow::Owned(keys.iter().map(|key| key.to_ascii_lowercase()).collect())
    } else {
        std::borrow::Cow::Borrowed(keys)
    }
}

pub(super) fn recovery_key_is_protected(keys: &BTreeSet<String>, key: &str) -> bool {
    // Ordinary unprotected stores need no per-name case scan.
    !keys.is_empty()
        && (keys.contains(key)
            || (key.bytes().any(|byte| byte.is_ascii_uppercase())
                && keys.contains(&key.to_ascii_lowercase())))
}

pub(super) fn cache_payload_fits(total: u128, reserved: u128, budget: u64) -> bool {
    // A bounded directory can contain multiple hostile u64-sized payloads.
    // Saturating a narrow total before later eviction would lose their excess.
    total
        .checked_add(reserved)
        .is_some_and(|sum| sum <= u128::from(budget))
}

pub(super) fn batch_prefix_peak(
    replacements: &std::collections::BTreeMap<PathBuf, u64>,
    old_sizes: &std::collections::BTreeMap<PathBuf, u64>,
    order: &[PathBuf],
) -> u128 {
    // At most 32 distinct entries participate. Wide arithmetic preserves a
    // hostile old size instead of undercharging after saturating subtraction.
    let mut current: u128 = old_sizes.values().map(|size| u128::from(*size)).sum();
    let mut peak = current;
    for path in order {
        current -= u128::from(old_sizes.get(path).copied().unwrap_or(0));
        current += u128::from(replacements[path]);
        peak = peak.max(current);
    }
    peak
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod cache_prefix_tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn payload_quota_retains_excess_after_large_entry_eviction() {
        let huge = u128::from(u64::MAX);
        // A narrow saturating sum would incorrectly admit both records at
        // u64::MAX, then lose the second record entirely after removing one.
        let total = huge * 2;
        assert!(!cache_payload_fits(total, 0, u64::MAX));
        assert!(!cache_payload_fits(total - huge, 1, u64::MAX));
        assert!(cache_payload_fits(total - huge, 0, u64::MAX));
        // Protected bytes and a new reservation must also be jointly feasible.
        assert!(!cache_payload_fits(huge - 10, 11, u64::MAX));
        assert!(cache_payload_fits(huge - 10, 10, u64::MAX));
        assert!(!cache_payload_fits(u128::MAX, 1, u64::MAX));
    }

    #[test]
    fn batch_peak_respects_publication_order_and_wide_old_sizes() {
        let a = PathBuf::from("a");
        let b = PathBuf::from("b");
        let old = BTreeMap::from([(a.clone(), 64), (b.clone(), 64)]);
        let new = BTreeMap::from([(a.clone(), 52), (b.clone(), 72)]);
        // Shrinking first permits one reservation at the original 128-byte
        // bound. Growing first still requires the real 136-byte prefix peak.
        assert_eq!(batch_prefix_peak(&new, &old, &[a.clone(), b.clone()]), 128);
        assert_eq!(batch_prefix_peak(&new, &old, &[b.clone(), a.clone()]), 136);
        let old = BTreeMap::from([(a.clone(), u64::MAX), (b.clone(), u64::MAX)]);
        assert_eq!(
            batch_prefix_peak(&new, &old, &[a, b]),
            u128::from(u64::MAX) * 2
        );
    }
}

pub(super) fn scoped_font_dependencies(
    fonts: &[rve_scene::FontAsset],
    hashes: &[(String, String)],
    scopes: &BTreeSet<Vec<String>>,
) -> Result<(serde_json::Value, serde_json::Value), ProjectError> {
    let mut ordered_fonts = Vec::with_capacity(scopes.len());
    let mut ordered_hashes = Vec::with_capacity(scopes.len());
    for scope in scopes {
        let mut descriptors = Vec::with_capacity(scope.len());
        let mut bytes = Vec::with_capacity(scope.len());
        for id in scope {
            // A missing captured input is an error, never a silently weakened cache key.
            descriptors.push(
                fonts
                    .iter()
                    .find(|font| &font.id == id)
                    .ok_or_else(|| ProjectError::Invalid("font scope descriptor missing".into()))?,
            );
            bytes.push(
                hashes
                    .iter()
                    .find(|(font, _)| font == id)
                    .ok_or_else(|| ProjectError::Invalid("font scope snapshot missing".into()))?,
            );
        }
        ordered_fonts.push(descriptors);
        ordered_hashes.push(bytes);
    }
    Ok((
        serde_json::to_value(ordered_fonts)?,
        serde_json::to_value(ordered_hashes)?,
    ))
}

pub(super) fn record_content_dependencies(
    content: &Content,
    assets: &mut BTreeSet<String>,
    needs_fonts: &mut bool,
) {
    match content {
        Content::Svg { asset, .. }
        | Content::Image { asset, .. }
        | Content::ImageRegion { asset, .. }
        | Content::IndexedImage { asset, .. }
        | Content::VideoClip { asset, .. } => {
            assets.insert(asset.clone());
        }
        Content::Scene3dAsset(model) => {
            // A compact scene depends on the captured GLB even though its geometry is prepared.
            assets.insert(model.asset.clone());
        }
        Content::Scene3dTextured { textures, .. } => {
            // Color and surface-property PNGs can independently change this frame.
            assets.extend(textures.all_material_bindings().map(|binding| binding.asset.clone()));
        }
        // Shaped field coverage has the same immutable font/fallback dependencies as ordinary text.
        Content::Text { .. } | Content::GlyphField { .. } => *needs_fonts = true,
        // The shared evaluated tree collects active descendant dependencies with their own clocks.
        Content::Composition { .. } => {}
        Content::Vector { shape } => {
            for source in
                std::iter::once(&shape.source).chain(shape.morph.iter().map(|morph| &morph.target))
            {
                if let rve_scene::VectorSource::SvgPath { asset, .. } = source {
                    assets.insert(asset.clone());
                }
            }
        }
        Content::BrushStroke { stroke } => {
            // Both immutable SVG bindings remain dependencies even at a morph endpoint.
            for source in std::iter::once(&stroke.source)
                .chain(stroke.morph.iter().map(|morph| &morph.target))
            {
                if let rve_scene::VectorSource::SvgPath { asset, .. } = source {
                    assets.insert(asset.clone());
                }
            }
        }
        Content::Rect { .. }
        | Content::Circle { .. }
        | Content::Particles { .. }
        // Native 3D sources embed their geometry and have no external asset dependencies.
        | Content::Scene3d { .. }
        | Content::LiquidField { .. } => {}
    }
}

pub(super) fn publish_cache_payload(
    stage: &staging::OwnedStage,
    destination: &Path,
    frame: &Frame,
) -> Result<(), ProjectError> {
    // The private marked stage owns this payload; legacy unmarked partials are never swept.
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(stage.payload())?;
    write_cache_frame(&mut file, frame)?;
    file.sync_all()?;
    drop(file);
    // Both paths are under the same verified project filesystem; rename publishes one whole record.
    fs::rename(stage.payload(), destination)?;
    Ok(())
}

pub(super) fn write_cache_frame(
    writer: &mut impl Write,
    frame: &Frame,
) -> Result<(), ProjectError> {
    // Borrow the admitted RGBA payload instead of allocating a second frame-sized
    // record. Both write_all calls complete before the staged file is synced/published.
    let mut header = [0u8; 48];
    header[..8].copy_from_slice(b"RVEFRM01");
    header[8..12].copy_from_slice(&frame.width.to_le_bytes());
    header[12..16].copy_from_slice(&frame.height.to_le_bytes());
    header[16..].copy_from_slice(blake3::hash(&frame.rgba).as_bytes());
    writer.write_all(&header)?;
    writer.write_all(&frame.rgba)?;
    Ok(())
}

pub(super) fn read_cache_frame(
    reader: &mut impl Read,
    width: u32,
    height: u32,
    expected: u64,
) -> Result<Option<Frame>, ProjectError> {
    let mut header = [0u8; 48];
    if let Err(error) = reader.read_exact(&mut header) {
        return if error.kind() == std::io::ErrorKind::UnexpectedEof {
            Ok(None)
        } else {
            Err(error.into())
        };
    }
    // Reject malformed headers before allocating an otherwise valid-size payload.
    if &header[..8] != b"RVEFRM01"
        || header[8..12] != width.to_le_bytes()
        || header[12..16] != height.to_le_bytes()
    {
        return Ok(None);
    }
    let length = usize::try_from(expected)
        .map_err(|_| ProjectError::Invalid("cache frame exceeds address space".into()))?;
    let mut rgba = vec![0u8; length];
    if let Err(error) = reader.read_exact(&mut rgba) {
        return if error.kind() == std::io::ErrorKind::UnexpectedEof {
            Ok(None)
        } else {
            Err(error.into())
        };
    }
    // A file can grow or shrink after its descriptor metadata was read. Preserve
    // the previous exact-size admission instead of trusting the earlier length.
    let mut trailing = [0u8; 1];
    match reader.read_exact(&mut trailing) {
        Ok(()) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {}
        Err(error) => return Err(error.into()),
    }
    if blake3::hash(&rgba).as_bytes() != &header[16..48] {
        return Ok(None);
    }
    Ok(Some(Frame {
        width,
        height,
        rgba,
    }))
}

pub(super) fn frame_sizes(width: u32, height: u32) -> Result<(u64, u64), ProjectError> {
    if width == 0 || height == 0 {
        return Err(ProjectError::Invalid(
            "frame dimensions must be positive".into(),
        ));
    }
    let payload = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| ProjectError::Invalid("frame bytes overflow".into()))?;
    let total = payload
        .checked_add(48)
        .ok_or_else(|| ProjectError::Invalid("frame header bytes overflow".into()))?;
    Ok((payload, total))
}

pub(super) fn cache_directory(project_root: &Path, create: bool) -> Result<PathBuf, ProjectError> {
    storage_directory(project_root, &[".rve", "cache"], create)
}

pub(super) fn storage_directory(
    project_root: &Path,
    components: &[&str],
    create: bool,
) -> Result<PathBuf, ProjectError> {
    let mut current = project_root.to_path_buf();
    for component in components {
        current.push(component);
        let metadata = match fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if create && error.kind() == std::io::ErrorKind::NotFound => {
                match fs::create_dir(&current) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.into()),
                }
                fs::symlink_metadata(&current)?
            }
            Err(error) => return Err(error.into()),
        };
        // Inspect each ancestor before creating its child; a pre-existing symlink causes no writes.
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(ProjectError::Invalid(
                "cache directories must be real directories, never symlinks".into(),
            ));
        }
        let canonical = fs::canonicalize(&current)?;
        if !canonical.starts_with(project_root) {
            return Err(ProjectError::Invalid("cache escapes project root".into()));
        }
    }
    Ok(current)
}
