// A single owned worker, bounded snapshots and durable status records, with honest restart interruption.
use crate::*;
use std::collections::{BTreeMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::sync::Condvar;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub(crate) const RECORD_BYTES: u64 = 64 * 1024;
// Reserve the current complete bounded scene/font/media envelope before reading a project snapshot.
const SNAPSHOT_RESERVATION: u64 = 16 * 1024 * 1024
    + 64 * 1024 * 1024
    + 128 * 1024 * 1024
    + 1024 * 1024
    + 64 * 1024
    + 4 * 1024 * 1024;
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

// Per-attempt local policies are not fields of the frozen render request.
pub(crate) struct JobPolicies {
    pub preserve_recovery_cache: bool,
    pub allow_rf64: bool,
    pub cli_tiles: usize,
    pub cache_batch_size: usize,
}

struct Entry {
    status: JobStatus,
    cancel: Arc<AtomicBool>,
    // Local-only encoder policy is kept out of the public JobStatus/MCP wire contract.
    cli_tiles: usize,
}
struct Work {
    id: String,
    project: Project,
    output: PathBuf,
    audio: Option<bundle::BundleAudioPaths>,
    options: RenderSettings,
    bytes: u64,
    expected_source_identity: Option<String>,
    // This per-attempt cache hint is never part of the persisted wire contract.
    preserve_recovery_cache: bool,
    // RF64 remains a local CLI policy, not part of the frozen dispatch schema.
    allow_rf64: bool,
    cli_tiles: usize,
    cache_batch_size: usize,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct JobRecord {
    record_version: u32,
    #[serde(deserialize_with = "deserialize_record_status")]
    status: JobStatus,
    status_blake3: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cli_tiles: Option<usize>,
}

fn deserialize_record_status<'de, D>(deserializer: D) -> Result<JobStatus, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = <Box<serde_json::value::RawValue> as serde::Deserialize>::deserialize(deserializer)?;
    decode_exact_record_status(raw.get()).map_err(serde::de::Error::custom)
}

fn decode_exact_record_status(raw: &str) -> Result<JobStatus, serde_json::Error> {
    // First enforce the complete strict typed contract, including duplicate and unknown fields.
    let mut status: JobStatus = serde_json::from_str(raw)?;
    #[derive(serde::Deserialize)]
    struct Timings {
        elapsed_seconds: Box<serde_json::value::RawValue>,
        render_seconds: Box<serde_json::value::RawValue>,
        pixel_conversion_seconds: Box<serde_json::value::RawValue>,
        encoder_seconds: Box<serde_json::value::RawValue>,
        mux_seconds: Box<serde_json::value::RawValue>,
    }
    #[derive(serde::Deserialize)]
    struct StatusTimings {
        stats: Option<Timings>,
    }
    let timings: StatusTimings = serde_json::from_str(raw)?;
    if let (Some(stats), Some(timings)) = (&mut status.stats, timings.stats) {
        fn exact(raw: &serde_json::value::RawValue) -> Result<f64, serde_json::Error> {
            // Default serde_json decimal parsing can lose one ULP. Recover only these stored
            // diagnostic floats with Rust's correctly rounded parser; Scene parsing is unchanged.
            raw.get()
                .parse::<f64>()
                .map_err(<serde_json::Error as serde::de::Error>::custom)
        }
        stats.elapsed_seconds = exact(&timings.elapsed_seconds)?;
        stats.render_seconds = exact(&timings.render_seconds)?;
        stats.pixel_conversion_seconds = exact(&timings.pixel_conversion_seconds)?;
        stats.encoder_seconds = exact(&timings.encoder_seconds)?;
        stats.mux_seconds = exact(&timings.mux_seconds)?;
    }
    Ok(status)
}
struct State {
    entries: BTreeMap<String, Entry>,
    queue: VecDeque<Work>,
    snapshot_bytes: u64,
    shutdown: bool,
}
struct Shared {
    directory: PathBuf,
    limits: AgentLimits,
    state: Mutex<State>,
    changed: Condvar,
    render_lane: Arc<Mutex<()>>,
}

pub(crate) struct Registry {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
    // Standard-library OS file locks are released on process exit, unlike stale PID lock files.
    _owner: File,
}

pub(crate) struct SnapshotLease {
    shared: Arc<Shared>,
    bytes: u64,
}

impl SnapshotLease {
    pub(crate) fn shrink(&mut self, actual: u64) -> Result<(), AgentError> {
        if actual > self.bytes {
            return Err(AgentError::new(
                ErrorCode::Capacity,
                "snapshot exceeds reserved input envelope",
            ));
        }
        let mut state = lock(&self.shared.state)?;
        state.snapshot_bytes -= self.bytes - actual;
        self.bytes = actual;
        Ok(())
    }
}

impl Drop for SnapshotLease {
    fn drop(&mut self) {
        if self.bytes != 0
            && let Ok(mut state) = self.shared.state.lock()
        {
            state.snapshot_bytes = state.snapshot_bytes.saturating_sub(self.bytes);
        }
    }
}

impl Registry {
    pub(crate) fn open(
        root: &Path,
        limits: AgentLimits,
        render_lane: Arc<Mutex<()>>,
    ) -> Result<Self, AgentError> {
        if !(1..=8).contains(&limits.max_active_jobs)
            || !(1..=1024).contains(&limits.max_records)
            || limits.max_snapshot_bytes < SNAPSHOT_RESERVATION
            || limits.max_registry_bytes < RECORD_BYTES
        {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "invalid job/count/input/record budgets",
            ));
        }
        for name in [".rve", ".rve/jobs"] {
            let relative = Path::new(name);
            let path = checked_path(root, relative, false)?;
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
            if !checked_path(root, relative, true)?.is_dir() {
                return Err(AgentError::new(
                    ErrorCode::UnsafePath,
                    "registry ancestor is not a directory",
                ));
            }
        }
        let owner_path = checked_path(root, Path::new(".rve/agent.lock"), false)?;
        let owner = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(owner_path)?;
        owner.try_lock().map_err(|error| {
            AgentError::new(
                ErrorCode::Busy,
                format!("engine root already owned or cannot be locked: {error}"),
            )
        })?;
        let directory = root.join(".rve/jobs");
        let shared = Arc::new(Shared {
            directory,
            limits,
            state: Mutex::new(State {
                entries: BTreeMap::new(),
                queue: VecDeque::new(),
                snapshot_bytes: 0,
                shutdown: false,
            }),
            changed: Condvar::new(),
            render_lane,
        });
        {
            let mut state = lock(&shared.state)?;
            // Refuse an unbounded hostile directory rather than allocating one entry per disk file.
            let mut seen = 0usize;
            for item in fs::read_dir(&shared.directory)? {
                seen += 1;
                if seen > 2048 {
                    return Err(AgentError::new(
                        ErrorCode::Capacity,
                        "registry directory exceeds scan budget",
                    ));
                }
                let item = item?;
                if item.file_type()?.is_symlink() {
                    return Err(AgentError::new(
                        ErrorCode::UnsafePath,
                        "registry records cannot be symlinks",
                    ));
                }
                if item
                    .path()
                    .extension()
                    .is_none_or(|extension| extension != "json")
                {
                    if owned_record_partial(&item.file_name().to_string_lossy())
                        && item.file_type()?.is_file()
                    {
                        // The process lock proves no previous engine writer is still using this owned staging file.
                        fs::remove_file(item.path())?;
                        continue;
                    }
                    return Err(AgentError::new(
                        ErrorCode::InvalidRequest,
                        "unknown file in owned job registry",
                    ));
                }
                let (mut status, cli_tiles) =
                    decode_record_with_tuning(&read_record(&item.path(), RECORD_BYTES)?)?;
                validate_id(&status.job_id)?;
                if item.file_name() != format!("{}.json", status.job_id).as_str() {
                    return Err(AgentError::new(
                        ErrorCode::InvalidRequest,
                        "registry ID/name mismatch",
                    ));
                }
                if !status.state.is_terminal() {
                    status.state = JobState::Interrupted;
                    status.updated_unix_ms = now();
                    status.error = Some(AgentError::new(
                        ErrorCode::Interrupted,
                        "previous owner stopped; no automatic resume or output-completion inference",
                    ));
                    persist(&shared, &status, cli_tiles)?;
                }
                state.entries.insert(
                    status.job_id.clone(),
                    Entry {
                        status,
                        cancel: Arc::new(AtomicBool::new(false)),
                        cli_tiles,
                    },
                );
                // Each retained record reserves its full possible size, not just today's small JSON.
                trim(&shared, &mut state, false)?;
            }
        }
        let worker_shared = shared.clone();
        let worker = thread::Builder::new()
            .name("rve-render-jobs".into())
            .spawn(move || worker(worker_shared))?;
        Ok(Self {
            shared,
            worker: Some(worker),
            _owner: owner,
        })
    }

    pub(crate) fn reserve_snapshot(&self) -> Result<SnapshotLease, AgentError> {
        let mut state = lock(&self.shared.state)?;
        let reserved = state
            .snapshot_bytes
            .checked_add(SNAPSHOT_RESERVATION)
            .ok_or_else(|| AgentError::new(ErrorCode::Capacity, "snapshot byte overflow"))?;
        if state.shutdown || reserved > self.shared.limits.max_snapshot_bytes {
            return Err(AgentError::new(
                ErrorCode::Capacity,
                "aggregate snapshot input budget busy",
            ));
        }
        state.snapshot_bytes = reserved;
        Ok(SnapshotLease {
            shared: self.shared.clone(),
            bytes: SNAPSHOT_RESERVATION,
        })
    }

    pub(crate) fn check_admission(&self) -> Result<(), AgentError> {
        let state = lock(&self.shared.state)?;
        if state.shutdown || active(&state) >= self.shared.limits.max_active_jobs {
            return Err(AgentError::new(
                ErrorCode::Capacity,
                "active/queued render budget full",
            ));
        }
        Ok(())
    }

    pub(crate) fn check_resume_tiles(&self, id: &str, tiles: usize) -> Result<(), AgentError> {
        validate_id(id)?;
        let state = lock(&self.shared.state)?;
        let prior = state.entries.get(id).ok_or_else(|| {
            AgentError::new(ErrorCode::NotFound, "resume job not found or evicted")
        })?;
        // Fail before reading the scene or taking audio snapshots if the attempt changes tuning.
        if prior.cli_tiles != tiles {
            return Err(AgentError::new(
                ErrorCode::Conflict,
                "resume encoder tile target changed",
            ));
        }
        Ok(())
    }

    pub(crate) fn check_output_available(&self, path: &Path) -> Result<(), AgentError> {
        let state = lock(&self.shared.state)?;
        if state.entries.values().any(|entry| {
            !entry.status.state.is_terminal()
                && std::iter::once(&entry.status.output)
                    .chain(entry.status.audio_output.iter())
                    .chain(entry.status.sync_manifest.iter())
                    .any(|owned| owned == path)
        }) {
            return Err(AgentError::new(
                ErrorCode::Conflict,
                "an admitted render job owns this output",
            ));
        }
        Ok(())
    }

    pub(crate) fn submit(
        &self,
        request: RenderVideo,
        snapshot: Snapshot,
        output: PathBuf,
        audio: Option<bundle::BundleAudioPaths>,
        policy: JobPolicies,
    ) -> Result<JobStatus, AgentError> {
        let JobPolicies {
            preserve_recovery_cache,
            allow_rf64,
            cli_tiles,
            cache_batch_size,
        } = policy;
        let project = &snapshot.project;
        let mut state = lock(&self.shared.state)?;
        let expected_source_identity = match &request.resume_job_id {
            Some(id) => {
                validate_id(id)?;
                let prior = state.entries.get(id).ok_or_else(|| {
                    AgentError::new(ErrorCode::NotFound, "resume job not found or evicted")
                })?;
                if prior.cli_tiles != cli_tiles {
                    return Err(AgentError::new(
                        ErrorCode::Conflict,
                        "resume encoder tile target changed",
                    ));
                }
                Some(resume_identity(&prior.status, &request, project)?)
            }
            None => None,
        };
        if state.shutdown || active(&state) >= self.shared.limits.max_active_jobs {
            return Err(AgentError::new(
                ErrorCode::Capacity,
                "active/queued render budget full",
            ));
        }
        let requested = std::iter::once(&request.output)
            .chain(request.audio_output.iter())
            .chain(request.sync_manifest.iter())
            .collect::<Vec<_>>();
        if state.entries.values().any(|entry| {
            !entry.status.state.is_terminal()
                && std::iter::once(&entry.status.output)
                    .chain(entry.status.audio_output.iter())
                    .chain(entry.status.sync_manifest.iter())
                    .any(|path| requested.contains(&path))
        }) {
            return Err(AgentError::new(
                ErrorCode::Conflict,
                "another admitted job owns this output",
            ));
        }
        trim(&self.shared, &mut state, true)?;
        let created = now();
        let mut hash = blake3::Hasher::new();
        hash.update(
            format!(
                "{}:{}:{}:{}",
                std::process::id(),
                created,
                SEQUENCE.fetch_add(1, Ordering::Relaxed),
                project.content_hash
            )
            .as_bytes(),
        );
        let id = hash.finalize().to_hex()[..32].to_string();
        if state.entries.contains_key(&id)
            || self
                .shared
                .directory
                .join(format!("{id}.json"))
                .try_exists()?
        {
            return Err(AgentError::new(ErrorCode::Conflict, "job ID collision"));
        }
        let status = JobStatus {
            job_id: id.clone(),
            state: JobState::Queued,
            scene: request.scene,
            output: request.output,
            audio_output: request.audio_output,
            sync_manifest: request.sync_manifest,
            content_hash: project.content_hash.clone(),
            backend: request.backend,
            options: request.options.clone(),
            resume_from: request.resume_job_id,
            checkpoint: Some(ExportCheckpoint {
                version: 1,
                engine_build_identity: engine_build_identity().into(),
                source_identity: None,
                width: project.scene.width,
                height: project.scene.height,
                fps_numerator: project.scene.fps.numerator,
                fps_denominator: project.scene.fps.denominator,
                duration_frames: project.scene.duration_frames,
                frames_encoded: 0,
                frames_requested: 0,
                cache_hits: 0,
                cache_misses: 0,
            }),
            progress: JobProgress {
                frames_encoded: 0,
                total_frames: project.scene.duration_frames,
                frames_requested: 0,
                cache_hits: 0,
                cache_misses: 0,
                rendered_output_frames: 0,
                temporal_samples_rendered: 0,
                gpu_readbacks: 0,
                max_temporal_buffer_bytes: 0,
                max_prepared_metadata_bytes: 0,
                renderer_peak_admitted_gpu_bytes: 0,
            },
            stats: None,
            audio_stats: None,
            error: None,
            cancellation_requested: false,
            created_unix_ms: created,
            updated_unix_ms: created,
        };
        persist(&self.shared, &status, cli_tiles)?;
        let Snapshot { project, mut lease } = snapshot;
        let bytes = lease.bytes;
        lease.bytes = 0;
        state.entries.insert(
            id.clone(),
            Entry {
                status: status.clone(),
                cancel: Arc::new(AtomicBool::new(false)),
                cli_tiles,
            },
        );
        state.queue.push_back(Work {
            id,
            project,
            output,
            audio,
            options: request.options,
            bytes,
            expected_source_identity,
            preserve_recovery_cache,
            allow_rf64,
            cli_tiles,
            cache_batch_size,
        });
        self.shared.changed.notify_one();
        Ok(status)
    }

    pub(crate) fn status(&self, id: &str) -> Result<JobStatus, AgentError> {
        validate_id(id)?;
        lock(&self.shared.state)?
            .entries
            .get(id)
            .map(|entry| entry.status.clone())
            .ok_or_else(|| {
                AgentError::new(
                    ErrorCode::NotFound,
                    "job not found or terminal record evicted",
                )
            })
    }

    pub(crate) fn cancel(&self, id: &str) -> Result<JobStatus, AgentError> {
        validate_id(id)?;
        let mut state = lock(&self.shared.state)?;
        let entry = state.entries.get_mut(id).ok_or_else(|| {
            AgentError::new(
                ErrorCode::NotFound,
                "job not found or terminal record evicted",
            )
        })?;
        if entry.status.state.is_terminal() {
            return Ok(entry.status.clone());
        }
        entry.cancel.store(true, Ordering::Release);
        entry.status.cancellation_requested = true;
        if entry.status.state == JobState::Queued {
            entry.status.state = JobState::Cancelled;
        }
        entry.status.updated_unix_ms = now();
        let status = entry.status.clone();
        let cli_tiles = entry.cli_tiles;
        if status.state == JobState::Cancelled
            && let Some(index) = state.queue.iter().position(|work| work.id == id)
        {
            let work = state.queue.remove(index).expect("position came from queue");
            state.snapshot_bytes -= work.bytes;
            drop(work); // Queued cancellation immediately drops the owned input snapshot.
        }
        persist(&self.shared, &status, cli_tiles)?;
        Ok(status)
    }

    pub(crate) fn usage(&self) -> Result<RegistryUsage, AgentError> {
        let state = lock(&self.shared.state)?;
        Ok(RegistryUsage {
            active_jobs: active(&state),
            queued_jobs: state.queue.len(),
            snapshot_bytes: state.snapshot_bytes,
            retained_records: state.entries.len(),
            reserved_record_bytes: state.entries.len() as u64 * RECORD_BYTES,
        })
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        if let Ok(mut state) = self.shared.state.lock() {
            state.shutdown = true;
            for entry in state.entries.values_mut() {
                if !entry.status.state.is_terminal() {
                    entry.cancel.store(true, Ordering::Release);
                    entry.status.cancellation_requested = true;
                    if entry.status.state == JobState::Queued {
                        entry.status.state = JobState::Cancelled;
                        entry.status.updated_unix_ms = now();
                        let _ = persist(&self.shared, &entry.status, entry.cli_tiles);
                    }
                }
            }
            while let Some(work) = state.queue.pop_front() {
                state.snapshot_bytes -= work.bytes;
            }
            self.shared.changed.notify_one();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // Closing this handle alone does not release an open-file-description lock while a
        // duplicate/inherited descriptor survives. The worker has stopped, so release ownership now.
        let _ = self._owner.unlock();
    }
}

fn active(state: &State) -> usize {
    state
        .entries
        .values()
        .filter(|entry| !entry.status.state.is_terminal())
        .count()
}

fn trim(shared: &Shared, state: &mut State, admitting: bool) -> Result<(), AgentError> {
    let extra = usize::from(admitting);
    while state.entries.len() + extra > shared.limits.max_records
        || (state.entries.len() as u64 + extra as u64) * RECORD_BYTES
            > shared.limits.max_registry_bytes
    {
        let oldest = state
            .entries
            .iter()
            .filter(|(_, entry)| entry.status.state.is_terminal())
            .min_by_key(|(_, entry)| (entry.status.updated_unix_ms, entry.status.created_unix_ms))
            .map(|(id, _)| id.clone())
            .ok_or_else(|| {
                AgentError::new(ErrorCode::Capacity, "registry full of nonterminal jobs")
            })?;
        fs::remove_file(shared.directory.join(format!("{oldest}.json")))?;
        state.entries.remove(&oldest);
    }
    Ok(())
}

fn record_hash(status: &JobStatus, cli_tiles: usize) -> Result<String, AgentError> {
    let payload = serde_json::to_vec(status)?;
    if cli_tiles == 0 {
        // Version 1 byte identity remains unchanged for default jobs.
        return Ok(blake3::hash(&payload).to_hex().to_string());
    }
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-cli-job-tile-record-v2\0");
    hash.update(&(cli_tiles as u64).to_le_bytes());
    hash.update(&payload);
    Ok(hash.finalize().to_hex().to_string())
}

fn persist(shared: &Shared, status: &JobStatus, cli_tiles: usize) -> Result<(), AgentError> {
    let record = JobRecord {
        record_version: if cli_tiles == 0 { 1 } else { 2 },
        status: status.clone(),
        status_blake3: record_hash(status, cli_tiles)?,
        cli_tiles: (cli_tiles != 0).then_some(cli_tiles),
    };
    let bytes = serde_json::to_vec_pretty(&record)?;
    if bytes.len() as u64 > RECORD_BYTES {
        return Err(AgentError::new(
            ErrorCode::Capacity,
            "job record exceeds byte budget",
        ));
    }
    let path = shared.directory.join(format!("{}.json", status.job_id));
    if fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return Err(AgentError::new(
            ErrorCode::UnsafePath,
            "job record became a symlink",
        ));
    }
    rve_project::atomic_write(&path, &bytes)?;
    // The selected local filesystem supports directory sync; failure is surfaced, not called durable.
    File::open(&shared.directory)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
pub(crate) fn decode_record(bytes: &[u8]) -> Result<JobStatus, AgentError> {
    decode_record_with_tuning(bytes).map(|(status, _)| status)
}

fn decode_record_with_tuning(bytes: &[u8]) -> Result<(JobStatus, usize), AgentError> {
    let value: serde_json::Value = serde_json::from_slice(bytes)?;
    if value.get("record_version").is_none() {
        // Legacy status files remain inspectable but cannot supply an unverified resume checkpoint.
        let raw: Box<serde_json::value::RawValue> = serde_json::from_slice(bytes)?;
        let mut status = decode_exact_record_status(raw.get())?;
        status.checkpoint = None;
        return Ok((status, 0));
    }
    // Preserve the original numeric tokens until the typed status has restored exact timings.
    let record: JobRecord = serde_json::from_slice(bytes)?;
    let cli_tiles = match (record.record_version, record.cli_tiles) {
        // A V1 record never admitted this field, including an explicit null.
        (1, None) if value.get("cli_tiles").is_none() => 0,
        (2, Some(tiles @ (2 | 4 | 8))) => tiles,
        _ => {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "job checkpoint record version or tile target invalid",
            ));
        }
    };
    if record_hash(&record.status, cli_tiles)? != record.status_blake3 {
        return Err(AgentError::new(
            ErrorCode::InvalidRequest,
            "job checkpoint record version or integrity hash mismatch",
        ));
    }
    if let Some(checkpoint) = &record.status.checkpoint
        && (checkpoint.version != 1
            || !valid_hash(&checkpoint.engine_build_identity)
            || checkpoint
                .source_identity
                .as_ref()
                .is_some_and(|identity| !valid_hash(identity))
            // A verified checksum does not make an impossible source clock or
            // acquisition history valid. No frame can encode before it is requested.
            || checkpoint.width == 0
            || checkpoint.height == 0
            || checkpoint.fps_numerator == 0
            || checkpoint.fps_denominator == 0
            || checkpoint.duration_frames == 0
            || checkpoint.frames_encoded > checkpoint.duration_frames
            || checkpoint.frames_requested > checkpoint.duration_frames
            || checkpoint.frames_encoded > checkpoint.frames_requested
            || checkpoint.source_identity.is_none()
                && (checkpoint.frames_encoded != 0
                    || checkpoint.frames_requested != 0
                    || checkpoint.cache_hits != 0
                    || checkpoint.cache_misses != 0)
            || checkpoint.source_identity.is_some()
                && if record.status.options.frame_cache {
                    checkpoint.cache_hits.checked_add(checkpoint.cache_misses)
                        != Some(checkpoint.frames_requested)
                } else {
                    checkpoint.cache_hits != 0 || checkpoint.cache_misses != 0
                })
    {
        return Err(AgentError::new(
            ErrorCode::InvalidRequest,
            "invalid lossless-source checkpoint",
        ));
    }
    Ok((record.status, cli_tiles))
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn resume_identity(
    prior: &JobStatus,
    request: &RenderVideo,
    project: &Project,
) -> Result<String, AgentError> {
    if !matches!(
        prior.state,
        JobState::Interrupted | JobState::Cancelled | JobState::Failed
    ) {
        return Err(AgentError::new(
            ErrorCode::Conflict,
            "resume requires an interrupted, cancelled or failed job",
        ));
    }
    let checkpoint = prior.checkpoint.as_ref().ok_or_else(|| {
        AgentError::new(
            ErrorCode::InvalidRequest,
            "legacy job has no verified checkpoint; submit a fresh job to recompute",
        )
    })?;
    if checkpoint.version != 1
        || checkpoint.engine_build_identity != engine_build_identity()
        || prior.content_hash != project.content_hash
        || prior.scene != request.scene
        || prior.output != request.output
        || prior.audio_output != request.audio_output
        || prior.sync_manifest != request.sync_manifest
        || prior.backend != request.backend
        || prior.options != request.options
        || checkpoint.width != project.scene.width
        || checkpoint.height != project.scene.height
        || checkpoint.duration_frames != project.scene.duration_frames
        || checkpoint.fps_numerator != project.scene.fps.numerator
        || checkpoint.fps_denominator != project.scene.fps.denominator
    {
        return Err(AgentError::new(
            ErrorCode::Conflict,
            "resume inputs, paths, settings, backend, dimensions, timing or engine build changed; use a fresh incremental job",
        ));
    }
    checkpoint.source_identity.clone().ok_or_else(|| {
        AgentError::new(
            ErrorCode::InvalidRequest,
            "job stopped before lossless-source identity was checkpointed; submit a fresh job",
        )
    })
}

fn change(
    shared: &Shared,
    id: &str,
    update: impl FnOnce(&mut JobStatus),
) -> Result<(), AgentError> {
    let mut state = lock(&shared.state)?;
    let entry = state
        .entries
        .get_mut(id)
        .ok_or_else(|| AgentError::new(ErrorCode::Internal, "active job disappeared"))?;
    update(&mut entry.status);
    entry.status.updated_unix_ms = now();
    if let Err(error) = persist(shared, &entry.status, entry.cli_tiles) {
        entry.cancel.store(true, Ordering::Release);
        entry.status.error = Some(error.clone());
        if entry.status.state.is_terminal() {
            entry.status.state = JobState::Failed;
        }
        return Err(error);
    }
    Ok(())
}

fn worker(shared: Arc<Shared>) {
    loop {
        let work = {
            let mut state = match shared.state.lock() {
                Ok(state) => state,
                Err(_) => return,
            };
            while state.queue.is_empty() && !state.shutdown {
                state = match shared.changed.wait(state) {
                    Ok(state) => state,
                    Err(_) => return,
                };
            }
            if state.shutdown {
                return;
            }
            let work = state.queue.pop_front().expect("queue was checked");
            // Dequeue and state transition are atomic with queued cancellation.
            state
                .entries
                .get_mut(&work.id)
                .expect("admitted queue entry")
                .status
                .state = JobState::Running;
            work
        };
        let id = work.id.clone();
        let bytes = work.bytes;
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute(&shared, &work)));
        let result = result.unwrap_or_else(|_| {
            Err(AgentError::new(
                ErrorCode::Internal,
                "render worker panicked",
            ))
        });
        drop(work); // Completed records never retain scene/font/asset snapshots or encoder objects.
        if let Ok(mut state) = shared.state.lock() {
            state.snapshot_bytes -= bytes;
        }
        let _ = change(&shared, &id, |status| match result {
            Ok(stats) => {
                status.state = JobState::Completed;
                status.progress.frames_encoded = stats.video.frames_encoded;
                status.stats = Some(stats.video.into());
                status.audio_stats = stats.audio.map(Into::into);
                status.error = None;
            }
            Err(error) => {
                status.state = if error.code == ErrorCode::Cancelled {
                    JobState::Cancelled
                } else {
                    JobState::Failed
                };
                status.error = Some(error);
            }
        });
    }
}

fn execute(shared: &Shared, work: &Work) -> Result<bundle::BundleStats, AgentError> {
    change(shared, &work.id, |status| status.state = JobState::Running)?;
    let (cancel, backend) = {
        let state = lock(&shared.state)?;
        let entry = &state.entries[&work.id];
        (entry.cancel.clone(), entry.status.backend)
    };
    if cancel.load(Ordering::Acquire) {
        return Err(AgentError::new(
            ErrorCode::Cancelled,
            "job cancelled before rendering",
        ));
    }
    // A job ID already exists, so long audio analysis can be cancelled before rendering starts.
    work.project
        .prepare_audio_envelope(|| cancel.load(Ordering::Acquire))?;
    render_in_lane(&shared.render_lane, || {
        if cancel.load(Ordering::Acquire) {
            return Err(AgentError::new(
                ErrorCode::Cancelled,
                "job cancelled before rendering",
            ));
        }
        let mut last_save = Instant::now();
        let mut persist_error = None;
        let tuning = rve_media::ExportTuning::default()
            .with_tile_target(work.cli_tiles)
            .map_err(|error| AgentError::new(ErrorCode::InvalidRequest, error.to_string()))?;
        let result = bundle::export_bundle_with_recovery_tuning(
            &work.project,
            &work.output,
            work.audio.as_ref(),
            backend.into(),
            &(&work.options).into(),
            &tuning,
            work.options.frame_cache,
            work.options.pipeline,
            work.cache_batch_size,
            work.preserve_recovery_cache,
            work.allow_rf64,
            &cancel,
            |progress| {
                let source_identity = progress
                    .source
                    .identity
                    .map(|identity| blake3::Hash::from_bytes(identity).to_hex().to_string());
                if work
                    .expected_source_identity
                    .as_ref()
                    .is_some_and(|expected| source_identity.as_ref() != Some(expected))
                {
                    persist_error = Some(AgentError::new(
                        ErrorCode::Conflict,
                        "resume source/adapter identity changed before first frame; no cached frame was read",
                    ));
                    cancel.store(true, Ordering::Release);
                    return;
                }
                // Progress is visible on every callback; bounded checkpoint writes avoid per-frame disk churn.
                if progress.frames_encoded.is_multiple_of(30)
                    || last_save.elapsed().as_millis() >= 250
                    || progress.frames_encoded == progress.total_frames
                {
                    if let Err(error) = change(shared, &work.id, |status| {
                        status.progress = progress.into();
                        if let Some(checkpoint) = &mut status.checkpoint {
                            checkpoint.source_identity = source_identity;
                            checkpoint.frames_encoded = progress.frames_encoded;
                            checkpoint.frames_requested = progress.source.frames_requested;
                            checkpoint.cache_hits = progress.source.cache_hits;
                            checkpoint.cache_misses = progress.source.cache_misses;
                        }
                    }) {
                        persist_error = Some(error);
                        cancel.store(true, Ordering::Release);
                    }
                    last_save = Instant::now();
                } else if let Ok(mut state) = shared.state.lock()
                    && let Some(entry) = state.entries.get_mut(&work.id)
                {
                    entry.status.progress = progress.into();
                }
            },
        );
        if let Some(error) = persist_error {
            return Err(error);
        }
        result
    })
}

fn render_in_lane<T>(
    lane: &Mutex<()>,
    operation: impl FnOnce() -> Result<T, AgentError>,
) -> Result<T, AgentError> {
    // The lane stores no renderer state. Catch inside its guard's lifetime so
    // one failed render drops all local resources without poisoning later jobs.
    let _lane = lock(lane)?;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(operation)).unwrap_or_else(|_| {
        Err(AgentError::new(
            ErrorCode::Internal,
            "render worker panicked",
        ))
    })
}

fn validate_id(id: &str) -> Result<(), AgentError> {
    if id.len() != 32
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(AgentError::new(
            ErrorCode::InvalidRequest,
            "job ID must be 32 lowercase hexadecimal characters",
        ));
    }
    Ok(())
}

fn owned_record_partial(name: &str) -> bool {
    let Some(body) = name
        .strip_prefix('.')
        .and_then(|name| name.strip_suffix(".write.partial"))
    else {
        return false;
    };
    let Some((id, sequence)) = body.split_once(".json.") else {
        return false;
    };
    validate_id(id).is_ok()
        && sequence.split_once('-').is_some_and(|(pid, counter)| {
            !pid.is_empty()
                && !counter.is_empty()
                && pid.bytes().all(|byte| byte.is_ascii_digit())
                && counter.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

pub(crate) fn owned_temporary(output: &Path) -> Result<PathBuf, AgentError> {
    let name = output
        .file_name()
        .ok_or_else(|| AgentError::new(ErrorCode::UnsafePath, "output has no filename"))?;
    for _ in 0..32 {
        let mut temporary = name.to_os_string();
        temporary.push(format!(
            ".rve-agent-{}-{}.partial",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let path = output.with_file_name(temporary);
        match File::create_new(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(AgentError::new(
        ErrorCode::Conflict,
        "cannot reserve output temporary file",
    ))
}

#[cfg(test)]
mod checkpoint_float_tests {
    use super::*;

    const FAILED_RECORD: &[u8] = include_bytes!("../tests/fixtures/checkpoint-exact-timing.json");

    #[test]
    fn exact_timings_recover_a_previously_written_checkpoint_without_changing_its_hash() {
        let status = decode_record(FAILED_RECORD).unwrap();
        assert_eq!(status.state, JobState::Completed);
        assert_eq!(
            status.stats.as_ref().unwrap().mux_seconds.to_bits(),
            0x3f93_28e9_1c27_97b9
        );
        let record: JobRecord = serde_json::from_slice(FAILED_RECORD).unwrap();
        assert_eq!(
            blake3::hash(&serde_json::to_vec(&status).unwrap())
                .to_hex()
                .as_str(),
            record.status_blake3
        );
        // Unversioned legacy records also retain their diagnostic float bits.
        let legacy = decode_record(&serde_json::to_vec(&status).unwrap()).unwrap();
        assert!(legacy.checkpoint.is_none());
        assert_eq!(
            legacy.stats.unwrap().mux_seconds.to_bits(),
            0x3f93_28e9_1c27_97b9
        );
    }

    #[test]
    fn timing_roundtrips_keep_exact_bits_and_integrity_rejects_corruption() {
        let mut status = decode_record(FAILED_RECORD).unwrap();
        let mut sequence = 0x7f4a_7c15_9e37_79b9_u64;
        for _ in 0..128 {
            let stats = status.stats.as_mut().unwrap();
            for timing in [
                &mut stats.elapsed_seconds,
                &mut stats.render_seconds,
                &mut stats.pixel_conversion_seconds,
                &mut stats.encoder_seconds,
                &mut stats.mux_seconds,
            ] {
                // Deterministic finite doubles cover many nontrivial shortest decimal encodings.
                sequence = sequence.wrapping_mul(6364136223846793005).wrapping_add(1);
                *timing = f64::from_bits((sequence & ((1_u64 << 52) - 1)) | (1020_u64 << 52));
            }
            let payload = serde_json::to_vec(&status).unwrap();
            let record = JobRecord {
                record_version: 1,
                status: status.clone(),
                status_blake3: blake3::hash(&payload).to_hex().to_string(),
                cli_tiles: None,
            };
            let encoded = serde_json::to_vec_pretty(&record).unwrap();
            let restored = decode_record(&encoded).unwrap();
            assert_eq!(serde_json::to_vec(&restored).unwrap(), payload);
        }
        let raw = std::str::from_utf8(FAILED_RECORD).unwrap();
        for corrupt in [
            raw.replace("0.018710749000000002", "0.018710750000000002"),
            raw.replace("\"frames_encoded\": 3", "\"frames_encoded\": 2"),
            raw.replacen(
                "\"record_version\": 1,",
                "\"record_version\": 1, \"unknown\": true,",
                1,
            ),
            raw.replacen("\"mux_seconds\":", "\"unknown\": 0, \"mux_seconds\":", 1),
            raw.replacen(
                "\"mux_seconds\":",
                "\"mux_seconds\": 0, \"mux_seconds\":",
                1,
            ),
            raw.replacen(
                "\"record_version\": 1,",
                "\"record_version\": 1, \"record_version\": 1,",
                1,
            ),
        ] {
            assert!(decode_record(corrupt.as_bytes()).is_err());
        }
    }

    #[test]
    fn versioned_tile_record_authenticates_tuning_and_keeps_v1_strict() {
        let status = decode_record(FAILED_RECORD).unwrap();
        let record = JobRecord {
            record_version: 2,
            status_blake3: record_hash(&status, 4).unwrap(),
            status,
            cli_tiles: Some(4),
        };
        let encoded = serde_json::to_vec(&record).unwrap();
        assert_eq!(decode_record_with_tuning(&encoded).unwrap().1, 4);
        let mut value: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
        // A valid status hash must not allow the encoder settings to be swapped or omitted.
        value["cli_tiles"] = serde_json::json!(8);
        assert!(decode_record(&serde_json::to_vec(&value).unwrap()).is_err());
        value["cli_tiles"] = serde_json::json!(3);
        assert!(decode_record(&serde_json::to_vec(&value).unwrap()).is_err());
        // Even a correctly recomputed digest cannot admit an unsupported target.
        value["status_blake3"] = serde_json::json!(record_hash(&record.status, 3).unwrap());
        assert!(decode_record(&serde_json::to_vec(&value).unwrap()).is_err());
        value.as_object_mut().unwrap().remove("cli_tiles");
        assert!(decode_record(&serde_json::to_vec(&value).unwrap()).is_err());
        let mut old: serde_json::Value = serde_json::from_slice(FAILED_RECORD).unwrap();
        old["cli_tiles"] = serde_json::Value::Null;
        assert!(decode_record(&serde_json::to_vec(&old).unwrap()).is_err());
    }

    #[test]
    fn verified_checkpoint_rejects_impossible_source_clocks_and_counters() {
        let original = decode_record(FAILED_RECORD).unwrap();
        let encode = |status: JobStatus| {
            serde_json::to_vec(&JobRecord {
                record_version: 1,
                status_blake3: blake3::hash(&serde_json::to_vec(&status).unwrap())
                    .to_hex()
                    .to_string(),
                status,
                cli_tiles: None,
            })
            .unwrap()
        };
        for invalid in 0..7 {
            let mut status = original.clone();
            let checkpoint = status.checkpoint.as_mut().unwrap();
            match invalid {
                0 => checkpoint.width = 0,
                1 => checkpoint.height = 0,
                2 => checkpoint.fps_numerator = 0,
                3 => checkpoint.fps_denominator = 0,
                4 => checkpoint.duration_frames = 0,
                5 => {
                    checkpoint.frames_requested = 2;
                    checkpoint.cache_hits = 1;
                }
                _ => checkpoint.source_identity = None,
            }
            // Recompute the integrity digest: semantic admission must also reject
            // impossible values when the record's serialization checksum is valid.
            let error = decode_record(&encode(status)).unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidRequest, "case {invalid}");
        }
        // An initial checkpoint has no source identity until acquisition starts.
        let mut initial = original.clone();
        initial.state = JobState::Queued;
        initial.stats = None;
        initial.progress = JobProgress {
            frames_encoded: 0,
            total_frames: 3,
            frames_requested: 0,
            cache_hits: 0,
            cache_misses: 0,
            rendered_output_frames: 0,
            temporal_samples_rendered: 0,
            gpu_readbacks: 0,
            max_temporal_buffer_bytes: 0,
            max_prepared_metadata_bytes: 0,
            renderer_peak_admitted_gpu_bytes: 0,
        };
        let checkpoint = initial.checkpoint.as_mut().unwrap();
        checkpoint.source_identity = None;
        checkpoint.frames_encoded = 0;
        checkpoint.frames_requested = 0;
        checkpoint.cache_hits = 0;
        checkpoint.cache_misses = 0;
        assert!(decode_record(&encode(initial)).is_ok());
        // Uncached rendering still requests frames while its hit/miss counters stay zero.
        let mut uncached = original;
        uncached.options.frame_cache = false;
        let checkpoint = uncached.checkpoint.as_mut().unwrap();
        checkpoint.cache_hits = 0;
        checkpoint.cache_misses = 0;
        assert!(decode_record(&encode(uncached)).is_ok());
    }
}

#[cfg(all(test, unix))]
mod owner_tests {
    use super::*;

    struct Root(PathBuf);
    impl Root {
        fn new() -> Self {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../.tmp")
                .join(format!(
                    "registry-owner-{}-{}",
                    std::process::id(),
                    SEQUENCE.fetch_add(1, Ordering::Relaxed)
                ));
            fs::create_dir_all(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }
    }
    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn open(root: &Path) -> Result<Registry, AgentError> {
        Registry::open(root, AgentLimits::default(), Arc::new(Mutex::new(())))
    }
    fn assert_owned(root: &Path) {
        let error = open(root)
            .err()
            .expect("a live registry must retain exclusive root ownership");
        assert_eq!(error.code, ErrorCode::Busy);
    }

    #[test]
    fn dropping_registry_releases_ownership_even_while_a_duplicate_file_description_survives() {
        let root = Root::new();
        let registry = open(&root.0).unwrap();
        // A duplicate shares the lock's open-file description, as a transient fork inheritance can.
        // No timing-dependent subprocess, unsafe descriptor manipulation or retry is needed.
        let inherited = registry._owner.try_clone().unwrap();
        assert_owned(&root.0);
        drop(registry);
        let reopened =
            open(&root.0).expect("Registry::drop must release ownership after joining its worker");
        assert_owned(&root.0);
        // Closing the old description must not release a later owner's independent lock.
        drop(inherited);
        assert_owned(&root.0);
        drop(reopened);
        drop(open(&root.0).unwrap());
    }
}

#[cfg(test)]
mod render_unwind_tests {
    use super::*;
    use rve_media::{ExportOptions, FrameSource, MediaError, export_mp4_with_source};
    use rve_render::Frame;
    use serde_json::json;

    struct Frames {
        panic: bool,
    }
    impl FrameSource for Frames {
        fn frame(&mut self, scene: &Scene, _: u64) -> Result<Frame, MediaError> {
            assert!(!self.panic, "injected render panic after export staging");
            Ok(Frame {
                width: scene.width,
                height: scene.height,
                rgba: vec![255; scene.width as usize * scene.height as usize * 4],
            })
        }
    }

    #[test]
    fn render_panic_cleans_staging_and_does_not_poison_the_shared_lane() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "render-lane-unwind-{}-{}",
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&root).unwrap();
        let scene: Scene = serde_json::from_value(json!({"schema_version":2,
            "name":"lane recovery", "width":32,"height":32,
            "fps":{"numerator":30,"denominator":1},"duration_frames":2,
            "background":[0,0,0,1],"fonts":[],"layers":[]}))
        .unwrap();
        let lane = Mutex::new(());
        let output = root.join("video.mp4");
        let options = ExportOptions {
            threads: 1,
            ..ExportOptions::default()
        };
        let cancel = AtomicBool::new(false);
        let attempt = |panic| {
            render_in_lane(&lane, || {
                export_mp4_with_source(
                    &scene,
                    &mut Frames { panic },
                    &output,
                    &options,
                    &cancel,
                    |_| {},
                )
                .map_err(|error| AgentError::new(ErrorCode::Render, error))
            })
        };
        let error = attempt(true).unwrap_err();
        assert_eq!(error.code, ErrorCode::Internal);
        // Export staging unwinds before the catch returns, and lane exclusion
        // remains usable for the next fresh renderer/encoder attempt.
        assert!(!lane.is_poisoned());
        assert!(lane.try_lock().is_ok());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        assert_eq!(attempt(false).unwrap().frames_encoded, 2);
        assert!(output.is_file());
        fs::remove_dir_all(root).unwrap();
    }
}
