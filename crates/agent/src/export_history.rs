//! Bounded local accounting for RVE export jobs and their captured scene snapshots.
//!
//! Records describe the engine's own results; they do not verify a decoded output.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use rve_project::Project;
use serde::Serialize;
use serde_json::{Value, json};

const SCHEMA: &str = "rustvideo.rve-export.v1";
const HISTORY_DIR: &str = "rustvideo-export-history";
const RECEIPT_PREFIX: &str = "rve-export-";
const SNAPSHOT_PREFIX: &str = ".rustvideo-export-scene-";
const MAX_RECEIPT_BYTES: usize = 512 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;
const MAX_HISTORY_BYTES: usize = 8 * 1024 * 1024;
const MAX_ENTRIES: usize = 64;
const MAX_SCANNED: usize = 4096;
const MAX_WARNINGS: usize = 16;
const MAX_MESSAGE_BYTES: usize = 4096;
const MAX_PATH_BYTES: usize = 16 * 1024;
const MAX_VALUE_NODES: usize = 65_536;
const MAX_VALUE_DEPTH: usize = 32;

static NEXT_JOB: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportOutcome {
    Completed,
    Failed,
    Cancelled,
}

impl ExportOutcome {
    fn name(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ExportCompletion {
    pub job_id: String,
    pub output_path: PathBuf,
    pub settings: Value,
    pub started_unix_ms: u64,
    pub finished_unix_ms: u64,
    pub wall_seconds: f64,
    pub outcome: ExportOutcome,
    pub message: String,
    pub stats: Option<Value>,
}

#[derive(Clone, Debug)]
pub struct ExportHistoryEntry {
    pub record: Value,
    pub receipt_path: Option<PathBuf>,
    pub persistence_error: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct LoadedHistory {
    pub entries: Vec<ExportHistoryEntry>,
    pub warnings: Vec<String>,
    pub truncated: bool,
}

/// Captures only the project location for a background history read.
#[derive(Clone, Debug)]
pub struct HistoryScope {
    root: PathBuf,
}

impl HistoryScope {
    pub fn root(&self) -> &Path {
        &self.root
    }
}

/// Explicit filesystem inspection does not require opening a scene or decoding its assets.
pub fn scope_from_root(root: &Path) -> Result<HistoryScope, String> {
    if root.as_os_str().is_empty() {
        return Err("export history needs an explicit project directory".into());
    }
    let root = fs::canonicalize(root).map_err(|error| error.to_string())?;
    if !fs::metadata(&root)
        .map_err(|error| error.to_string())?
        .is_dir()
    {
        return Err("export history project root must be a directory".into());
    }
    Ok(HistoryScope { root })
}

/// Creating a scope never probes storage or clones a scene or media snapshot.
pub fn scope(project: &Project) -> Result<HistoryScope, String> {
    if project.is_in_memory() {
        return Err("memory-only projects cannot access export history".into());
    }
    if !project.root.is_absolute() {
        return Err("project root must be absolute".into());
    }
    Ok(HistoryScope {
        root: project.root.clone(),
    })
}

/// Time is metadata, not a source of video timestamps or rendering determinism.
pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

/// Exclusive publication handles even the unlikely case of a reused process ID and clock.
pub fn new_job_id() -> String {
    format!(
        "{:020}-{:010}-{:020}",
        unix_ms(),
        std::process::id(),
        NEXT_JOB.fetch_add(1, Ordering::Relaxed)
    )
}

fn valid_job_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_'))
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|ch| ch.is_ascii_digit() || (b'a'..=b'f').contains(&ch))
}

fn uint_range(value: Option<&Value>, min: u64, max: u64) -> bool {
    value
        .and_then(Value::as_u64)
        .is_some_and(|number| (min..=max).contains(&number))
}

fn finite_nonnegative(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_f64)
        .is_some_and(|number| number.is_finite() && number >= 0.0)
}

fn valid_settings(settings: &Value) -> bool {
    matches!(
        settings.get("renderer").and_then(Value::as_str),
        Some("cpu" | "gpu")
    ) && settings.get("encoder").and_then(Value::as_str) == Some("rav1e")
        && settings.get("encoder_execution").and_then(Value::as_str) == Some("cpu")
        && uint_range(settings.get("speed"), 0, 10)
        && uint_range(settings.get("quantizer"), 0, 255)
        && uint_range(settings.get("threads"), 1, 64)
        && uint_range(settings.get("fragment_frames"), 1, 1_000_000)
        && matches!(
            settings.get("requested_tiles").and_then(Value::as_u64),
            Some(0 | 2 | 4 | 8)
        )
        && settings.get("pipeline").is_some_and(Value::is_boolean)
        && settings.get("frame_cache").is_some_and(Value::is_boolean)
}

fn valid_input_groups(inputs: &Value) -> bool {
    ["fonts", "assets", "audio"].into_iter().all(|group| {
        let Some(items) = inputs.get(group).and_then(Value::as_array) else {
            return false;
        };
        let mut ids = std::collections::BTreeSet::new();
        items.iter().all(|item| {
            let Some(pair) = item.as_array().filter(|pair| pair.len() == 2) else {
                return false;
            };
            let Some(id) = pair[0]
                .as_str()
                .filter(|id| !id.is_empty() && id.len() <= MAX_PATH_BYTES)
            else {
                return false;
            };
            pair[1].as_str().is_some_and(valid_hash) && ids.insert(id)
        })
    })
}

fn valid_stats(stats: &Value, has_audio: bool, expected_frames: u64, completed: bool) -> bool {
    let Some(video) = stats.get("video").and_then(Value::as_object) else {
        return false;
    };
    let Some(submitted) = video.get("frames_submitted").and_then(Value::as_u64) else {
        return false;
    };
    let Some(encoded) = video.get("frames_encoded").and_then(Value::as_u64) else {
        return false;
    };
    if completed
        && (submitted != expected_frames
            || encoded != expected_frames
            || !uint_range(video.get("bytes_written"), 1, u64::MAX)
            || !uint_range(video.get("fragments_written"), 1, u64::MAX))
    {
        return false;
    }
    if [
        "bytes_written",
        "fragments_written",
        "max_fragment_payload_bytes",
        "max_buffered_fragment_samples",
        "max_in_flight_frames",
    ]
    .into_iter()
    .any(|name| video.get(name).and_then(Value::as_u64).is_none())
        || [
            "elapsed_seconds",
            "render_seconds",
            "pixel_conversion_seconds",
            "encoder_seconds",
            "mux_seconds",
        ]
        .into_iter()
        .any(|name| !finite_nonnegative(video.get(name)))
    {
        return false;
    }
    let Some(source) = video.get("source").and_then(Value::as_object) else {
        return false;
    };
    if [
        "frames_requested",
        "cache_hits",
        "cache_misses",
        "rendered_output_frames",
        "temporal_samples_rendered",
        "gpu_readbacks",
        "max_temporal_buffer_bytes",
        "max_prepared_metadata_bytes",
        "renderer_peak_admitted_gpu_bytes",
    ]
    .into_iter()
    .any(|name| source.get(name).and_then(Value::as_u64).is_none())
    {
        return false;
    }
    match source.get("identity") {
        Some(Value::Null) => {}
        Some(Value::Array(bytes))
            if bytes.len() == 32 && bytes.iter().all(|byte| uint_range(Some(byte), 0, 255)) => {}
        _ => return false,
    }
    // Validate only canonical kernel masks. Per-pixel guidance cannot
    // share private state across independent wavefront dispatches.
    let backend = stats.get("backend").and_then(Value::as_str);
    let cinema_gpu = backend.is_some_and(|tag| {
        let stem = tag
            .strip_suffix("-rt")
            .or_else(|| tag.strip_suffix("-rt2"))
            .or_else(|| tag.strip_suffix("-rt3"))
            .or_else(|| tag.strip_suffix("-rt3i"))
            .unwrap_or(tag);
        if let Some((mode, mask)) = stem.rsplit_once("-v7-") {
            return matches!(mode, "cinema-auto" | "cinema-adaptive" | "cinema-fixed")
                && mask.len() == 2
                && u8::from_str_radix(mask, 16)
                    .is_ok_and(|m| (16..128).contains(&m) && m & 34 != 34);
        }
        stem.rsplit_once("-v6-").is_some_and(|(mode, mask)| {
            matches!(mode, "cinema-auto" | "cinema-adaptive" | "cinema-fixed")
                && mask.len() == 1
                && mask.as_bytes()[0].is_ascii_hexdigit()
        })
    });
    if (!cinema_gpu
        && !matches!(
            backend,
            Some(
                "cpu-linear-v1"
                    | "cinema-linear-v1"
                    | "cinema-linear-v2"
                    | "cinema-fixed-v3"
                    | "cinema-adaptive-v3"
                    | "cinema-adaptive-v4"
                    | "cinema-fixed-v4"
                    | "cinema-auto-v4"
                    | "cinema-adaptive-v5"
                    | "cinema-fixed-v5"
                    | "cinema-auto-v5"
                    | "vello-linear-v1"
            )
        ))
        || !matches!(
            stats.get("gpu_adapter"),
            Some(Value::Null | Value::String(_))
        )
    {
        return false;
    }
    if has_audio {
        stats.get("audio_samples").and_then(Value::as_u64).is_some()
            // Metadata follows the shared audio contract; it does not expand a codec route's limits.
            && uint_range(stats.get("sample_rate"), 1, u64::from(rve_audio::AudioLimits::default().max_sample_rate))
            && uint_range(stats.get("channels"), 1, 8)
            && stats.get("audio").is_none()
    } else {
        stats.get("audio") == Some(&Value::Null) && stats.get("audio_samples").is_none()
    }
}

fn short(value: &str, max: usize) -> String {
    if value.len() <= max {
        return value.to_owned();
    }
    let mut end = max;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &value[..end])
}

fn checked_value(value: &Value) -> Result<(), String> {
    let mut pending = vec![(value, 0usize)];
    let mut count = 0usize;
    while let Some((value, depth)) = pending.pop() {
        count += 1;
        if count > MAX_VALUE_NODES || depth > MAX_VALUE_DEPTH {
            return Err("export metadata exceeds its node or depth budget".into());
        }
        match value {
            Value::String(value) if value.len() > MAX_PATH_BYTES => {
                return Err("export metadata contains an oversized string".into());
            }
            Value::Array(items) => {
                if items.len()
                    > MAX_VALUE_NODES
                        .saturating_sub(count)
                        .saturating_sub(pending.len())
                {
                    return Err("export metadata exceeds its node budget".into());
                }
                pending
                    .try_reserve(items.len())
                    .map_err(|_| "cannot allocate export metadata validation")?;
                pending.extend(items.iter().map(|item| (item, depth + 1)));
            }
            Value::Object(items) => {
                if items.keys().any(|key| key.len() > MAX_PATH_BYTES) {
                    return Err("export metadata contains an oversized key".into());
                }
                if items.len()
                    > MAX_VALUE_NODES
                        .saturating_sub(count)
                        .saturating_sub(pending.len())
                {
                    return Err("export metadata exceeds its node budget".into());
                }
                pending
                    .try_reserve(items.len())
                    .map_err(|_| "cannot allocate export metadata validation")?;
                pending.extend(items.values().map(|item| (item, depth + 1)));
            }
            _ => {}
        }
    }
    Ok(())
}

struct BoundedBuffer {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for BoundedBuffer {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        let size = self
            .bytes
            .len()
            .checked_add(input.len())
            .filter(|size| *size <= self.limit)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "JSON byte budget exceeded")
            })?;
        self.bytes
            .try_reserve(size - self.bytes.len())
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::OutOfMemory,
                    "cannot allocate export metadata",
                )
            })?;
        self.bytes.extend_from_slice(input);
        Ok(input.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn bounded_json<T: Serialize>(value: &T, limit: usize) -> Result<Vec<u8>, String> {
    let mut buffer = BoundedBuffer {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut buffer, value)
        .map_err(|error| format!("export metadata serialization: {error}"))?;
    Ok(buffer.bytes)
}

fn checked_root(path: &Path) -> Result<PathBuf, String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| format!("project root: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("project root must be a real directory".into());
    }
    let root = fs::canonicalize(path).map_err(|error| format!("project root: {error}"))?;
    if root != path {
        return Err("project root is not canonical".into());
    }
    Ok(root)
}

fn project_root(project: &Project) -> Result<PathBuf, String> {
    // A file-free preview must fail before even probing a path or creating a directory.
    let scope = scope(project)?;
    checked_root(&scope.root)
}

fn history_dir(root: &Path, create: bool) -> Result<Option<PathBuf>, String> {
    let directory = root.join(HISTORY_DIR);
    let metadata = match fs::symlink_metadata(&directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound && !create => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match fs::create_dir(&directory) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(format!("create export history directory: {error}")),
            }
            fs::symlink_metadata(&directory)
                .map_err(|error| format!("export history directory: {error}"))?
        }
        Err(error) => return Err(format!("export history directory: {error}")),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("export history directory must be a real directory, not a symlink".into());
    }
    let canonical = fs::canonicalize(&directory)
        .map_err(|error| format!("export history directory: {error}"))?;
    if canonical.parent() != Some(root)
        || canonical.file_name() != Some(std::ffi::OsStr::new(HISTORY_DIR))
    {
        return Err("export history directory escapes the project root".into());
    }
    Ok(Some(canonical))
}

fn existing_snapshot_matches(path: &Path, expected: &[u8]) -> Result<bool, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("snapshot metadata: {error}")),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("existing export snapshot must be a regular file, not a symlink".into());
    }
    let bytes = rve_project::read_bounded_file(path, MAX_SNAPSHOT_BYTES as u64)
        .map_err(|error| format!("read existing export snapshot: {error}"))?;
    if bytes != expected {
        return Err("existing content-addressed snapshot has different bytes".into());
    }
    Ok(true)
}

fn publish_snapshot(
    project: &Project,
    root: &Path,
    bytes: &[u8],
    hash: &str,
    cancelled: &impl Fn() -> bool,
) -> Result<String, String> {
    let name = format!("{SNAPSHOT_PREFIX}{hash}.json");
    let path = root.join(&name);
    if cancelled() {
        return Err("export metadata persistence cancelled".into());
    }
    if existing_snapshot_matches(&path, bytes)? {
        return Ok(name);
    }
    project
        .check_output(&path)
        .map_err(|error| format!("snapshot destination: {error}"))?;
    if cancelled() {
        return Err("export metadata persistence cancelled".into());
    }
    if let Err(error) = rve_project::atomic_write_new(&path, bytes) {
        // Another job may have published the same immutable scene while this job was finishing.
        if existing_snapshot_matches(&path, bytes)? {
            return Ok(name);
        }
        return Err(format!("publish export snapshot: {error}"));
    }
    Ok(name)
}

fn joined_errors(first: Option<String>, second: impl Into<String>) -> Option<String> {
    let second = short(&second.into(), MAX_MESSAGE_BYTES);
    Some(match first {
        Some(first) => short(&format!("{first}; {second}"), MAX_MESSAGE_BYTES),
        None => second,
    })
}

struct MatchBytes<'a> {
    expected: &'a [u8],
    offset: usize,
}

impl Write for MatchBytes<'_> {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        let end = self.offset.checked_add(input.len()).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "snapshot length overflow")
        })?;
        if self.expected.get(self.offset..end) != Some(input) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "snapshot round-trip bytes differ",
            ));
        }
        self.offset = end;
        Ok(input.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn checked_scene_bytes(scene: &rve_scene::Scene) -> Result<Vec<u8>, String> {
    let bytes = bounded_json(scene, MAX_SNAPSHOT_BYTES)?;
    // Use the version-aware scene parser and verify both typed values and canonical bytes.
    let decoded = rve_scene::parse_scene_bytes_with_limit(&bytes, MAX_SNAPSHOT_BYTES as u64)
        .map_err(|error| format!("snapshot readback: {error}"))?;
    if &decoded != scene {
        return Err("snapshot readback differs from the captured scene".into());
    }
    let mut comparison = MatchBytes {
        expected: &bytes,
        offset: 0,
    };
    serde_json::to_writer(&mut comparison, &decoded)
        .map_err(|error| format!("snapshot readback serialization: {error}"))?;
    if comparison.offset != bytes.len() {
        return Err("snapshot readback byte length differs".into());
    }
    Ok(bytes)
}

/// Record a finished worker without changing its actual output outcome if accounting fails.
pub fn finish(project: &Project, completion: ExportCompletion) -> ExportHistoryEntry {
    finish_cancellable(project, completion, || false)
}

/// Cancel accounting cooperatively when the owning editor goes away.
pub fn finish_cancellable(
    project: &Project,
    completion: ExportCompletion,
    cancelled: impl Fn() -> bool,
) -> ExportHistoryEntry {
    let scene_path = project.scene_path.to_str();
    let output_path = completion.output_path.to_str();
    let mut error = None;
    if !valid_job_id(&completion.job_id) {
        error = joined_errors(error, "invalid export job ID");
    }
    if !valid_hash(&project.content_hash) {
        error = joined_errors(error, "invalid captured project content hash");
    }
    if scene_path.is_none()
        || output_path.is_none()
        || scene_path.is_some_and(|path| path.len() > MAX_PATH_BYTES)
        || output_path.is_some_and(|path| path.len() > MAX_PATH_BYTES)
    {
        error = joined_errors(
            error,
            "scene or output path is not representable within the metadata limit",
        );
    }
    if !completion.wall_seconds.is_finite() || completion.wall_seconds < 0.0 {
        error = joined_errors(error, "invalid export wall duration");
    }
    if !valid_settings(&completion.settings) {
        error = joined_errors(error, "invalid export settings");
    }
    if completion.outcome == ExportOutcome::Completed && completion.stats.is_none() {
        error = joined_errors(error, "completed export has no statistics");
    }
    if completion.stats.as_ref().is_some_and(|stats| {
        !valid_stats(
            stats,
            project.scene.audio.is_some(),
            project.scene.duration_frames,
            completion.outcome == ExportOutcome::Completed,
        )
    }) {
        error = joined_errors(error, "invalid export statistics");
    }
    let input_hashes = project
        .asset_hashes
        .iter()
        .chain(&project.media_asset_hashes)
        .chain(&project.audio_asset_hashes);
    // Reject an oversized identity list before expanding it into an owned JSON tree.
    let inputs_safe = input_hashes.clone().count() <= MAX_VALUE_NODES
        && input_hashes
            .clone()
            .try_fold(0usize, |bytes, (id, hash)| {
                if id.len() > MAX_PATH_BYTES || !valid_hash(hash) {
                    return None;
                }
                bytes
                    .checked_add(id.len().checked_mul(6)?)?
                    .checked_add(hash.len() + 16)
                    .filter(|total| *total <= MAX_RECEIPT_BYTES)
            })
            .is_some();
    if !inputs_safe {
        error = joined_errors(
            error,
            "captured input identities exceed the metadata budget or contain an invalid hash",
        );
    }
    let settings_safe = checked_value(&completion.settings).is_ok()
        && bounded_json(&completion.settings, MAX_RECEIPT_BYTES).is_ok();
    let stats_safe = completion.stats.as_ref().is_none_or(|stats| {
        checked_value(stats).is_ok() && bounded_json(stats, MAX_RECEIPT_BYTES).is_ok()
    });
    if !settings_safe || !stats_safe {
        error = joined_errors(error, "export metadata exceeds its shape budget");
    }
    let settings = if settings_safe {
        completion.settings
    } else {
        Value::Null
    };
    let stats = if stats_safe { completion.stats } else { None };
    // Optional metadata must not enter the cache helper's fork-inheritance panic path.
    let fingerprint_process_scoped = rve_render::renderer_fingerprint_is_process_scoped();
    let build_identity = (!fingerprint_process_scoped).then(crate::engine_build_identity);
    let mut record = json!({
        "schema": SCHEMA, "job_id": short(&completion.job_id, 128), "outcome": completion.outcome.name(),
        // A process-scoped fallback is explicitly unknown for reproducible build provenance.
        "engine": {"agent_package_version": env!("CARGO_PKG_VERSION"),
            "build_identity": build_identity,
            "renderer_fingerprint_process_scoped": fingerprint_process_scoped},
        "scene": {
            "path": scene_path.map(|path| short(path, MAX_PATH_BYTES)), "name": short(&project.scene.name, MAX_MESSAGE_BYTES),
            "width": project.scene.width, "height": project.scene.height,
            "fps": {"numerator": project.scene.fps.numerator, "denominator": project.scene.fps.denominator},
            "duration_frames": project.scene.duration_frames, "has_audio": project.scene.audio.is_some(), "snapshot_content_hash": short(&project.content_hash, 64),
            "snapshot_file": Value::Null, "snapshot_blake3": Value::Null, "snapshot_error": Value::Null
        },
        "output": {"path": output_path.map(|path| short(path, MAX_PATH_BYTES))},
        "settings": settings,
        "timing": {"started_unix_ms": completion.started_unix_ms, "finished_unix_ms": completion.finished_unix_ms,
            "wall_seconds": if completion.wall_seconds.is_finite() && completion.wall_seconds >= 0.0 { Some(completion.wall_seconds) } else { None },
            "interpretation": "engine stage intervals retain their original definitions and may overlap"},
        "stats": stats, "message": short(&completion.message, MAX_MESSAGE_BYTES),
        "captured_inputs": if inputs_safe { json!({"fonts": &project.asset_hashes, "assets": &project.media_asset_hashes, "audio": &project.audio_asset_hashes}) } else { Value::Null },
        "captured_inputs_error": if inputs_safe { None } else { Some("captured input identities are unavailable") },
        "independent_media_verification": false
    });
    // Never touch a directory when the editor is showing its explicit in-memory preview.
    if project.is_in_memory() {
        error = joined_errors(error, "memory-only projects cannot publish export history");
    }
    if cancelled() {
        error = joined_errors(error, "export metadata persistence cancelled");
    }
    if let Err(issue) = bounded_json(&record, MAX_RECEIPT_BYTES) {
        error = joined_errors(error, issue);
        // Keep failed accounting entries small even when a caller supplies oversized metadata.
        record["stats"] = Value::Null;
        if bounded_json(&record, MAX_RECEIPT_BYTES).is_err() {
            record["settings"] = json!({"unavailable": "record size limit exceeded"});
        }
        if bounded_json(&record, MAX_RECEIPT_BYTES).is_err() {
            record["captured_inputs"] = Value::Null;
            record["captured_inputs_error"] = json!("record size limit exceeded");
        }
    }
    if error.is_some() {
        return ExportHistoryEntry {
            record,
            receipt_path: None,
            persistence_error: error,
        };
    }

    let result = (|| -> Result<(PathBuf, Option<String>), String> {
        if cancelled() {
            return Err("export metadata persistence cancelled".into());
        }
        let root = project_root(project)?;
        if cancelled() {
            return Err("export metadata persistence cancelled".into());
        }
        // Validate captured input paths before creating an absent history directory.
        project
            .check_output(&root.join(HISTORY_DIR))
            .map_err(|error| format!("history directory destination: {error}"))?;
        if cancelled() {
            return Err("export metadata persistence cancelled".into());
        }
        let directory =
            history_dir(&root, true)?.ok_or("export history directory is unavailable")?;
        if cancelled() {
            return Err("export metadata persistence cancelled".into());
        }
        let mut warning = None;
        let scene_result = checked_scene_bytes(&project.scene);
        if cancelled() {
            return Err("export metadata persistence cancelled".into());
        }
        match scene_result {
            Ok(scene_bytes) => {
                let hash = blake3::hash(&scene_bytes).to_hex().to_string();
                match publish_snapshot(project, &root, &scene_bytes, &hash, &cancelled) {
                    Ok(name) => {
                        record["scene"]["snapshot_file"] = Value::String(name);
                        record["scene"]["snapshot_blake3"] = Value::String(hash);
                    }
                    Err(issue) => warning = joined_errors(warning, issue),
                }
            }
            Err(issue) => warning = joined_errors(warning, issue),
        }
        if let Some(issue) = &warning {
            record["scene"]["snapshot_error"] = Value::String(issue.clone());
        }
        // Do not publish a receipt that this version of the loader would reject.
        if !valid_receipt(&record, &completion.job_id) {
            return Err("export receipt contains invalid metadata".into());
        }
        let bytes = bounded_json(&record, MAX_RECEIPT_BYTES)?;
        let receipt = directory.join(format!("{RECEIPT_PREFIX}{}.json", completion.job_id));
        if cancelled() {
            return Err("export metadata persistence cancelled".into());
        }
        project
            .check_output(&receipt)
            .map_err(|error| format!("receipt destination: {error}"))?;
        // Unique jobs publish atomically without replacing any existing record or input.
        if cancelled() {
            return Err("export metadata persistence cancelled".into());
        }
        rve_project::atomic_write_new(&receipt, &bytes)
            .map_err(|error| format!("publish export receipt: {error}"))?;
        Ok((receipt, warning))
    })();
    match result {
        Ok((receipt_path, warning)) => ExportHistoryEntry {
            record,
            receipt_path: Some(receipt_path),
            persistence_error: warning,
        },
        Err(issue) => ExportHistoryEntry {
            record,
            receipt_path: None,
            persistence_error: joined_errors(error, issue),
        },
    }
}

fn valid_receipt(record: &Value, job_id: &str) -> bool {
    // Earlier v1 receipts omit engine provenance; a present block must be complete and bounded.
    if let Some(engine) = record.get("engine") {
        if engine
            .get("agent_package_version")
            .and_then(Value::as_str)
            .is_none_or(|value| value.is_empty() || value.len() > 128)
        {
            return false;
        }
        match engine
            .get("renderer_fingerprint_process_scoped")
            .and_then(Value::as_bool)
        {
            Some(true) if engine.get("build_identity") == Some(&Value::Null) => {}
            Some(false)
                if engine
                    .get("build_identity")
                    .and_then(Value::as_str)
                    .is_some_and(valid_hash) => {}
            _ => return false,
        }
    }
    if record.get("schema").and_then(Value::as_str) != Some(SCHEMA)
        || record.get("job_id").and_then(Value::as_str) != Some(job_id)
        || !matches!(
            record.get("outcome").and_then(Value::as_str),
            Some("completed" | "failed" | "cancelled")
        )
        || record
            .get("independent_media_verification")
            .and_then(Value::as_bool)
            != Some(false)
        || !record.get("settings").is_some_and(valid_settings)
        || !uint_range(record.pointer("/timing/started_unix_ms"), 0, u64::MAX)
        || !uint_range(record.pointer("/timing/finished_unix_ms"), 0, u64::MAX)
        || !finite_nonnegative(record.pointer("/timing/wall_seconds"))
        || !record.get("output").is_some_and(Value::is_object)
        || !(record
            .get("captured_inputs")
            .is_some_and(valid_input_groups)
            || (record.get("captured_inputs") == Some(&Value::Null)
                && record
                    .get("captured_inputs_error")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty() && s.len() <= MAX_MESSAGE_BYTES)))
        || record
            .get("message")
            .and_then(Value::as_str)
            .is_none_or(|value| value.len() > MAX_MESSAGE_BYTES + 3)
        || checked_value(record).is_err()
    {
        return false;
    }
    let Some(scene) = record.get("scene").and_then(Value::as_object) else {
        return false;
    };
    if scene
        .get("path")
        .and_then(Value::as_str)
        .is_none_or(|path| path.is_empty() || path.len() > MAX_PATH_BYTES)
        || scene
            .get("name")
            .and_then(Value::as_str)
            .is_none_or(|name| name.is_empty() || name.len() > MAX_MESSAGE_BYTES + 3)
        || !uint_range(scene.get("width"), 1, u32::MAX as u64)
        || !uint_range(scene.get("height"), 1, u32::MAX as u64)
        || !uint_range(scene.get("duration_frames"), 1, u64::MAX)
        || !uint_range(record.pointer("/scene/fps/numerator"), 1, u32::MAX as u64)
        || !uint_range(record.pointer("/scene/fps/denominator"), 1, u32::MAX as u64)
        || scene
            .get("snapshot_content_hash")
            .and_then(Value::as_str)
            .is_none_or(|hash| !valid_hash(hash))
        || record
            .pointer("/output/path")
            .and_then(Value::as_str)
            .is_none_or(|path| path.is_empty() || path.len() > MAX_PATH_BYTES)
    {
        return false;
    }
    let Some(has_audio) = scene.get("has_audio").and_then(Value::as_bool) else {
        return false;
    };
    let expected_frames = scene
        .get("duration_frames")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let completed = record.get("outcome").and_then(Value::as_str) == Some("completed");
    match record.get("stats") {
        Some(Value::Null) if !completed => {}
        Some(stats) if valid_stats(stats, has_audio, expected_frames, completed) => {}
        _ => return false,
    }
    match (scene.get("snapshot_file"), scene.get("snapshot_blake3")) {
        (Some(Value::Null), Some(Value::Null)) => scene
            .get("snapshot_error")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty() && s.len() <= MAX_MESSAGE_BYTES + 3),
        (Some(Value::String(name)), Some(Value::String(hash))) if valid_hash(hash) => {
            scene.get("snapshot_error") == Some(&Value::Null)
                && name == &format!("{SNAPSHOT_PREFIX}{hash}.json")
        }
        _ => false,
    }
}

// Finished time, rather than the ID's start time, determines the newest jobs.
fn receipt_key(entry: &ExportHistoryEntry) -> (u64, &str) {
    (
        entry
            .record
            .pointer("/timing/finished_unix_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        entry
            .record
            .get("job_id")
            .and_then(Value::as_str)
            .unwrap_or(""),
    )
}

fn warn(history: &mut LoadedHistory, message: impl AsRef<str>) {
    if history.warnings.len() < MAX_WARNINGS {
        history
            .warnings
            .push(short(message.as_ref(), MAX_MESSAGE_BYTES));
    } else {
        history.truncated = true;
    }
}

/// Read only bounded receipt metadata from one project directory; never open stored output paths.
pub fn load(project: &Project, cancelled: impl Fn() -> bool) -> Result<LoadedHistory, String> {
    load_scoped(&scope(project)?, cancelled)
}

/// Read using a previously captured path-only scope on a background worker.
pub fn load_scoped(
    scope: &HistoryScope,
    cancelled: impl Fn() -> bool,
) -> Result<LoadedHistory, String> {
    if cancelled() {
        return Err("export history loading cancelled".into());
    }
    let root = checked_root(&scope.root)?;
    if cancelled() {
        return Err("export history loading cancelled".into());
    }
    let Some(directory) = history_dir(&root, false)? else {
        return Ok(LoadedHistory::default());
    };
    if cancelled() {
        return Err("export history loading cancelled".into());
    }
    let mut history = LoadedHistory::default();
    let mut names = Vec::new();
    let entries =
        fs::read_dir(&directory).map_err(|error| format!("read export history: {error}"))?;
    let mut scanned = 0usize;
    for item in entries.take(MAX_SCANNED) {
        if cancelled() {
            return Err("export history loading cancelled".into());
        }
        scanned += 1;
        let item = match item {
            Ok(item) => item,
            Err(error) => {
                warn(&mut history, format!("history entry: {error}"));
                continue;
            }
        };
        let name = match item.file_name().into_string() {
            Ok(name) => name,
            Err(_) => {
                warn(&mut history, "history contains a non-UTF-8 filename");
                continue;
            }
        };
        let Some(job_id) = name
            .strip_prefix(RECEIPT_PREFIX)
            .and_then(|name| name.strip_suffix(".json"))
        else {
            continue;
        };
        if !valid_job_id(job_id) {
            warn(&mut history, "history contains an invalid receipt filename");
            continue;
        }
        let kind = match item.file_type() {
            Ok(kind) => kind,
            Err(error) => {
                warn(&mut history, format!("history entry type: {error}"));
                continue;
            }
        };
        if kind.is_symlink() || !kind.is_file() {
            warn(&mut history, "history receipt is not a regular file");
            continue;
        }
        names.push(name);
    }
    // Reaching the cap is reported conservatively without fetching an extra entry.
    if scanned == MAX_SCANNED {
        history.truncated = true;
    }
    // The job ID begins with its start time; sorting is deterministic within the scanned set.
    names.sort_unstable_by(|left, right| right.cmp(left));
    let mut read_bytes = 0usize;
    for name in names {
        if cancelled() {
            return Err("export history loading cancelled".into());
        }
        let path = directory.join(&name);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                warn(&mut history, format!("{}: {error}", short(&name, 160)));
                continue;
            }
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            warn(&mut history, "history receipt is not a regular file");
            continue;
        }
        let canonical = match fs::canonicalize(&path) {
            Ok(path) if path.parent() == Some(directory.as_path()) => path,
            Ok(_) => {
                warn(
                    &mut history,
                    "history receipt escapes the project directory",
                );
                continue;
            }
            Err(error) => {
                warn(&mut history, format!("{}: {error}", short(&name, 160)));
                continue;
            }
        };
        if cancelled() {
            return Err("export history loading cancelled".into());
        }
        // Reserve the bounded reader's extra probe byte before any file is opened.
        let remaining = MAX_HISTORY_BYTES - read_bytes;
        if remaining <= 1 {
            history.truncated = true;
            break;
        }
        let limit = MAX_RECEIPT_BYTES.min(remaining - 1);
        let bytes = match rve_project::read_bounded_file(&canonical, limit as u64) {
            Ok(bytes) => bytes,
            Err(error) => {
                // An error may follow a partial read, so debit the entire possible probe.
                read_bytes += limit + 1;
                warn(&mut history, format!("{}: {error}", short(&name, 160)));
                if read_bytes >= MAX_HISTORY_BYTES {
                    history.truncated = true;
                    break;
                }
                continue;
            }
        };
        read_bytes = read_bytes
            .checked_add(bytes.len())
            .ok_or("history byte counter overflow")?;
        let record: Value = match serde_json::from_slice(&bytes) {
            Ok(record) => record,
            Err(error) => {
                warn(
                    &mut history,
                    format!("{}: invalid JSON: {error}", short(&name, 160)),
                );
                continue;
            }
        };
        let job_id = name
            .strip_prefix(RECEIPT_PREFIX)
            .and_then(|name| name.strip_suffix(".json"))
            .unwrap_or("");
        if !valid_receipt(&record, job_id) {
            warn(
                &mut history,
                format!("{}: invalid export receipt", short(&name, 160)),
            );
            continue;
        }
        let persistence_error = record
            .pointer("/scene/snapshot_error")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let entry = ExportHistoryEntry {
            record,
            receipt_path: Some(path),
            persistence_error,
        };
        if history.entries.len() < MAX_ENTRIES {
            history.entries.push(entry);
        } else {
            history.truncated = true;
            if let Some((index, oldest)) = history
                .entries
                .iter()
                .enumerate()
                .min_by(|(_, left), (_, right)| receipt_key(left).cmp(&receipt_key(right)))
                && receipt_key(&entry) > receipt_key(oldest)
            {
                history.entries[index] = entry;
            }
        }
    }
    history
        .entries
        .sort_by(|left, right| receipt_key(right).cmp(&receipt_key(left)));
    Ok(history)
}

#[cfg(test)]
mod cinema_receipts {
    #[test]
    fn accepts_cinema_without_accepting_arbitrary_backends() {
        // A receipt must retain its backend identity even without a hardware adapter.
        let mut stats = serde_json::json!({
            "backend":"cinema-linear-v1","gpu_adapter":null,"audio":null,
            "video":{"frames_submitted":1,"frames_encoded":1,"bytes_written":100,
                "fragments_written":1,"max_fragment_payload_bytes":50,
                "max_buffered_fragment_samples":1,"max_in_flight_frames":1,
                "elapsed_seconds":1,"render_seconds":1,"pixel_conversion_seconds":0,
                "encoder_seconds":0,"mux_seconds":0,
                "source":{"frames_requested":1,"cache_hits":0,"cache_misses":1,
                    "rendered_output_frames":1,"temporal_samples_rendered":1,
                    "gpu_readbacks":0,"max_temporal_buffer_bytes":0,
                    "max_prepared_metadata_bytes":1024,"renderer_peak_admitted_gpu_bytes":0,
                    "identity":null}}
        });
        assert!(super::valid_stats(&stats, false, 1, true));
        // Hardware and software receipts must not collide or accept free-form masks.
        for tag in [
            "cinema-auto-v6-0",
            "cinema-adaptive-v6-f-rt",
            "cinema-auto-v6-0-rt2",
            "cinema-auto-v6-0-rt3",
            "cinema-auto-v6-0-rt3i",
            "cinema-auto-v7-70-rt3i",
            "cinema-fixed-v6-2",
        ] {
            stats["backend"] = tag.into();
            assert!(super::valid_stats(&stats, false, 1, true), "{tag}");
        }
        for tag in [
            "unknown",
            "cinema-auto-v6-10",
            "cinema-auto-v7-22",
            "cinema-auto-v7-80",
            "cinema-auto-v6-g",
            "cinema-fixed-v6-0-rt-rt",
        ] {
            stats["backend"] = tag.into();
            assert!(!super::valid_stats(&stats, false, 1, true), "{tag}");
        }
    }
}
