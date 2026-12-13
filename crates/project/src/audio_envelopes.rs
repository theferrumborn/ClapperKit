//! Private disk-backed envelope snapshots for a captured mixed audio timeline.
use super::{AudioInputs, Cursor, Snapshot, audio_error};
use crate::{
    ProjectError,
    staging::{OwnedStage, StageKind, SweepLimits, sweep},
    storage_directory,
};
use rve_audio::{
    AudioLimits, AudioSource,
    envelope::{EnvelopeMeasure, EnvelopeReader, EnvelopeSpec, write_source_cancellable},
};
use rve_scene::{FrameRate, FrameSample, Scene};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, OpenOptions},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const HARD_PAYLOAD_BYTES: u64 = 64 * 1024 * 1024;
const HARD_STORE_BYTES: u64 = 256 * 1024 * 1024;
const HARD_ANALYSIS_FRAMES: u64 = 384_000 * 3600;

#[derive(Debug, Clone, Copy)]
pub struct EnvelopeLimits {
    pub max_payload_bytes: u64,
    pub max_store_bytes: u64,
    pub max_analysis_frames: u64,
}

impl Default for EnvelopeLimits {
    fn default() -> Self {
        Self {
            max_payload_bytes: HARD_PAYLOAD_BYTES,
            max_store_bytes: HARD_STORE_BYTES,
            max_analysis_frames: HARD_ANALYSIS_FRAMES,
        }
    }
}

impl EnvelopeLimits {
    fn validate(self) -> Result<(), ProjectError> {
        if self.max_payload_bytes == 0
            || self.max_payload_bytes > HARD_PAYLOAD_BYTES
            || self.max_store_bytes == 0
            || self.max_store_bytes > HARD_STORE_BYTES
            || self.max_analysis_frames == 0
            || self.max_analysis_frames > HARD_ANALYSIS_FRAMES
        {
            return Err(ProjectError::Invalid(
                "invalid envelope resource limits".into(),
            ));
        }
        Ok(())
    }
}

struct Capture {
    reader: Mutex<EnvelopeReader<Cursor>>,
    snapshot: Arc<Snapshot>,
    identity: String,
    bytes: u64,
    spec: EnvelopeSpec,
    scene_signature: blake3::Hash,
}

/// Shared lifetime pins the private file and serializes seek+read operations.
#[derive(Clone)]
pub struct EnvelopeSnapshot {
    inner: Arc<Capture>,
}

impl EnvelopeSnapshot {
    pub fn identity(&self) -> &str {
        &self.inner.identity
    }
    pub fn disk_bytes(&self) -> u64 {
        self.inner.bytes
    }
    pub fn spec(&self) -> EnvelopeSpec {
        self.inner.spec
    }
    pub fn sample_frame(&self, fps: FrameRate, sample: FrameSample) -> Result<f32, ProjectError> {
        self.inner
            .reader
            .lock()
            .map_err(|_| ProjectError::Invalid("envelope reader lock poisoned".into()))?
            .sample_frame(fps, sample)
            .map_err(audio_error)
    }

    fn verify_cancellable(&self, cancelled: &dyn Fn() -> bool) -> Result<bool, ProjectError> {
        let mut cursor = Cursor {
            snapshot: self.inner.snapshot.clone(),
            position: 0,
        };
        let mut hash = blake3::Hasher::new();
        let mut total = 0u64;
        let mut buffer = [0u8; 65_536];
        loop {
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            let count = cursor.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            total = total
                .checked_add(count as u64)
                .ok_or_else(|| ProjectError::Invalid("envelope checksum length overflow".into()))?;
            if total > self.inner.bytes {
                return Ok(false);
            }
            hash.update(&buffer[..count]);
        }
        Ok(total == self.inner.bytes
            && hash.finalize().to_hex().as_str() == self.inner.snapshot.digest.as_str())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EnvelopeCacheStats {
    pub entries: usize,
    pub retained_bytes: u64,
    pub hits: u64,
    pub builds: u64,
    pub corrupt_entries: u64,
}

#[derive(Default)]
struct EnvelopeCacheState {
    entries: BTreeMap<[u8; 32], EnvelopeSnapshot>,
    order: VecDeque<[u8; 32]>,
    stats: EnvelopeCacheStats,
}

/// In-process LRU for private immutable captures; no entry survives the last cache owner.
pub struct EnvelopeCache {
    max_bytes: u64,
    max_entries: usize,
    state: Mutex<EnvelopeCacheState>,
    build: Mutex<()>,
}

impl EnvelopeCache {
    pub fn new(max_bytes: u64, max_entries: usize) -> Result<Self, ProjectError> {
        if max_bytes == 0 || max_bytes > HARD_PAYLOAD_BYTES || !(1..=16).contains(&max_entries) {
            return Err(ProjectError::Invalid(
                "invalid envelope cache limits".into(),
            ));
        }
        Ok(Self {
            max_bytes,
            max_entries,
            state: Mutex::new(EnvelopeCacheState::default()),
            build: Mutex::new(()),
        })
    }

    pub fn stats(&self) -> Result<EnvelopeCacheStats, ProjectError> {
        Ok(self
            .state
            .lock()
            .map_err(|_| ProjectError::Invalid("envelope cache lock poisoned".into()))?
            .stats)
    }

    fn get(
        &self,
        key: [u8; 32],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<EnvelopeSnapshot>, ProjectError> {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let candidate = self
            .state
            .lock()
            .map_err(|_| ProjectError::Invalid("envelope cache lock poisoned".into()))?
            .entries
            .get(&key)
            .cloned();
        let Some(candidate) = candidate else {
            return Ok(None);
        };
        // Recheck every byte before cross-project reuse; an active same-user writer is outside this cache's trust boundary.
        let valid = candidate.verify_cancellable(cancelled)?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| ProjectError::Invalid("envelope cache lock poisoned".into()))?;
        let still_current = state
            .entries
            .get(&key)
            .is_some_and(|entry| Arc::ptr_eq(&entry.inner, &candidate.inner));
        if !valid {
            if still_current {
                let removed = state.entries.remove(&key).expect("entry just checked");
                state.order.retain(|entry| *entry != key);
                state.stats.retained_bytes = state
                    .stats
                    .retained_bytes
                    .saturating_sub(removed.disk_bytes());
                state.stats.entries = state.entries.len();
                state.stats.corrupt_entries = state.stats.corrupt_entries.saturating_add(1);
                drop(state);
                drop(removed);
            }
            return Ok(None);
        }
        if still_current {
            state.order.retain(|entry| *entry != key);
            state.order.push_back(key);
            state.stats.hits = state.stats.hits.saturating_add(1);
        }
        Ok(Some(candidate))
    }

    fn insert(&self, key: [u8; 32], snapshot: EnvelopeSnapshot) -> Result<(), ProjectError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| ProjectError::Invalid("envelope cache lock poisoned".into()))?;
        state.stats.builds = state.stats.builds.saturating_add(1);
        if snapshot.disk_bytes() > self.max_bytes {
            return Ok(());
        }
        let mut retired = Vec::new();
        if let Some(old) = state.entries.remove(&key) {
            state.stats.retained_bytes =
                state.stats.retained_bytes.saturating_sub(old.disk_bytes());
            state.order.retain(|entry| *entry != key);
            retired.push(old);
        }
        while state.entries.len() >= self.max_entries
            || state
                .stats
                .retained_bytes
                .saturating_add(snapshot.disk_bytes())
                > self.max_bytes
        {
            let Some(oldest) = state.order.pop_front() else {
                drop(state);
                drop(retired);
                return Err(ProjectError::Invalid(
                    "envelope cache order diverged".into(),
                ));
            };
            let Some(old) = state.entries.remove(&oldest) else {
                drop(state);
                drop(retired);
                return Err(ProjectError::Invalid("envelope cache entry missing".into()));
            };
            state.stats.retained_bytes =
                state.stats.retained_bytes.saturating_sub(old.disk_bytes());
            retired.push(old);
        }
        state.stats.retained_bytes += snapshot.disk_bytes();
        state.entries.insert(key, snapshot);
        state.order.push_back(key);
        state.stats.entries = state.entries.len();
        // Stage cleanup may touch the filesystem; never perform it while holding the cache mutex.
        drop(state);
        drop(retired);
        Ok(())
    }

    fn lock_build(
        &self,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<std::sync::MutexGuard<'_, ()>, ProjectError> {
        loop {
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            match self.build.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    return Err(ProjectError::Invalid(
                        "envelope cache build lock poisoned".into(),
                    ));
                }
            }
        }
    }
}

impl rve_render::AudioEnvelopeProvider for EnvelopeSnapshot {
    fn identity(&self) -> blake3::Hash {
        // Bind prepared frames to this private capture without exposing its filesystem path.
        blake3::hash(EnvelopeSnapshot::identity(self).as_bytes())
    }
    fn scene_signature(&self) -> blake3::Hash {
        self.inner.scene_signature
    }
    fn resident_bytes(&self) -> u64 {
        16_384
    }
    fn window_samples(&self) -> u32 {
        self.spec().window_samples
    }
    fn measure(&self) -> rve_scene::AudioEnvelopeMeasure {
        match self.spec().measure {
            EnvelopeMeasure::Rms => rve_scene::AudioEnvelopeMeasure::Rms,
            EnvelopeMeasure::Peak => rve_scene::AudioEnvelopeMeasure::Peak,
        }
    }
    fn sample_frame(&self, fps: FrameRate, sample: FrameSample) -> Result<f32, String> {
        let position = fps
            .sample_ticks_floor(sample, self.spec().format.sample_rate)
            .map_err(|error| error.to_string())?;
        // Root samples beyond the floor-rounded audio endpoint represent silence.
        if position >= self.spec().total_samples {
            return Ok(0.0);
        }
        EnvelopeSnapshot::sample_frame(self, fps, sample).map_err(|error| error.to_string())
    }
}

/// Defers the sequential analysis until preview or an already-cancellable render job needs it.
pub(crate) struct DeferredEnvelope {
    inputs: AudioInputs,
    scene: Scene,
    root: PathBuf,
    spec: EnvelopeSpec,
    identity: blake3::Hash,
    scene_signature: blake3::Hash,
    cache: Option<Arc<EnvelopeCache>>,
    ready: Mutex<Option<EnvelopeSnapshot>>,
}

impl std::fmt::Debug for DeferredEnvelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeferredEnvelope")
            .field("spec", &self.spec)
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

impl DeferredEnvelope {
    pub(crate) fn new(
        inputs: &AudioInputs,
        scene: &Scene,
        root: &Path,
        window: u32,
        measure: EnvelopeMeasure,
        cache: Option<Arc<EnvelopeCache>>,
    ) -> Result<Self, ProjectError> {
        let original = scene
            .audio
            .as_ref()
            .ok_or_else(|| ProjectError::Invalid("audio timeline is missing".into()))?;
        // Only root mix data is copied; cues and the potentially large visual graph are not retained twice.
        let audio = rve_scene::AudioTimeline {
            sample_rate: original.sample_rate,
            channels: original.channels,
            assets: original.assets.clone(),
            tracks: original.tracks.clone(),
            word_cues: Vec::new(),
        };
        let total = audio
            .total_samples(scene.fps, scene.duration_frames)
            .map_err(ProjectError::Invalid)?;
        let spec = EnvelopeSpec {
            format: rve_audio::AudioFormat {
                sample_rate: audio.sample_rate,
                channels: audio.channels,
            },
            total_samples: total,
            window_samples: window,
            measure,
        };
        let limits = EnvelopeLimits::default();
        if total > limits.max_analysis_frames {
            return Err(ProjectError::Invalid(
                "envelope analysis frame budget exceeded".into(),
            ));
        }
        spec.storage_bytes(&AudioLimits::default(), limits.max_payload_bytes)
            .map_err(audio_error)?;
        let scene_signature = rve_render::audio_scene_signature(scene)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        let encoded = serde_json::to_vec(&(
            scene_signature.to_hex().to_string(),
            inputs.hashes(),
            window,
            match measure {
                EnvelopeMeasure::Rms => "rms",
                EnvelopeMeasure::Peak => "peak",
            },
        ))?;
        let mut identity = blake3::Hasher::new();
        identity.update(b"rve-deferred-envelope-v1");
        identity.update(&encoded);
        let analysis_scene = Scene {
            authoring: None,
            authoring_instances: vec![],
            schema_version: 3,
            name: "captured audio analysis".into(),
            width: 1,
            height: 1,
            fps: scene.fps,
            duration_frames: scene.duration_frames,
            seed: 0,
            background: [0.0; 4],
            fonts: Vec::new(),
            // Audio analysis has no scoped font dependencies.
            font_scope: None,
            assets: Vec::new(),
            audio: Some(audio),
            layers: Vec::new(),
            compositions: Vec::new(),
            camera: None,
            rig: None,
            output: None,
        };
        Ok(Self {
            inputs: inputs.clone(),
            scene: analysis_scene,
            root: root.to_path_buf(),
            spec,
            identity: identity.finalize(),
            scene_signature,
            cache,
            ready: Mutex::new(None),
        })
    }

    pub(crate) fn prepare(
        &self,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<EnvelopeSnapshot, ProjectError> {
        // Waiters remain cancellable while another caller prepares the same immutable envelope.
        let mut ready = loop {
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            match self.ready.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    return Err(ProjectError::Invalid(
                        "envelope preparation lock poisoned".into(),
                    ));
                }
            }
        };
        if let Some(snapshot) = ready.as_ref() {
            return Ok(snapshot.clone());
        }
        let key = *self.identity.as_bytes();
        if let Some(cache) = &self.cache {
            if let Some(snapshot) = cache.get(key, cancelled)? {
                *ready = Some(snapshot.clone());
                return Ok(snapshot);
            }
            // Misses serialize only construction; existing cache hits remain available concurrently.
            let _build = cache.lock_build(cancelled)?;
            if let Some(snapshot) = cache.get(key, cancelled)? {
                *ready = Some(snapshot.clone());
                return Ok(snapshot);
            }
            let snapshot = self.inputs.capture_envelope_cancellable(
                &self.scene,
                &self.root,
                self.spec.window_samples,
                self.spec.measure,
                EnvelopeLimits::default(),
                cancelled,
            )?;
            cache.insert(key, snapshot.clone())?;
            *ready = Some(snapshot.clone());
            return Ok(snapshot);
        }
        let snapshot = self.inputs.capture_envelope_cancellable(
            &self.scene,
            &self.root,
            self.spec.window_samples,
            self.spec.measure,
            EnvelopeLimits::default(),
            cancelled,
        )?;
        *ready = Some(snapshot.clone());
        Ok(snapshot)
    }
}

impl rve_render::AudioEnvelopeProvider for DeferredEnvelope {
    fn identity(&self) -> blake3::Hash {
        self.identity
    }
    fn scene_signature(&self) -> blake3::Hash {
        self.scene_signature
    }
    // Bounded audio asset/track descriptors and snapshot references fit this conservative reservation.
    fn resident_bytes(&self) -> u64 {
        1_048_576
    }
    fn window_samples(&self) -> u32 {
        self.spec.window_samples
    }
    fn measure(&self) -> rve_scene::AudioEnvelopeMeasure {
        match self.spec.measure {
            EnvelopeMeasure::Rms => rve_scene::AudioEnvelopeMeasure::Rms,
            EnvelopeMeasure::Peak => rve_scene::AudioEnvelopeMeasure::Peak,
        }
    }
    fn sample_frame(&self, fps: FrameRate, sample: FrameSample) -> Result<f32, String> {
        let snapshot = self.prepare(&|| false).map_err(|error| error.to_string())?;
        rve_render::AudioEnvelopeProvider::sample_frame(&snapshot, fps, sample)
    }
}

struct HashWriter<W> {
    inner: W,
    hash: blake3::Hasher,
}
impl<W: Write> Write for HashWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = self.inner.write(bytes)?;
        self.hash.update(&bytes[..count]);
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

// Refuse unknown store entries instead of deleting or following user-controlled paths.
fn store_bytes(root: &Path) -> Result<u64, ProjectError> {
    let mut bytes = 0u64;
    let mut count = 0usize;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        count += 1;
        if count > 4096 {
            return Err(ProjectError::Invalid(
                "envelope store entry budget exceeded".into(),
            ));
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let metadata = match entry.path().symlink_metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        if metadata.file_type().is_symlink() {
            return Err(ProjectError::Invalid(
                "envelope store rejects symlinks".into(),
            ));
        }
        if metadata.is_file() && (name == "owner.lock" || name == ".rve-staging.lock") {
            bytes = bytes
                .checked_add(metadata.len())
                .ok_or_else(|| ProjectError::Invalid("envelope store size overflow".into()))?;
        } else if metadata.is_dir()
            && name.starts_with(".rve-envelope-")
            && name.ends_with(".partial")
        {
            let children = match fs::read_dir(entry.path()) {
                Ok(children) => children,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            let mut child_count = 0;
            for child in children {
                let child = child?;
                child_count += 1;
                let child_name = child.file_name();
                if child_count > 2 || (child_name != "owner.lock" && child_name != "payload.env") {
                    return Err(ProjectError::Invalid(
                        "unexpected envelope stage entry".into(),
                    ));
                }
                let metadata = match child.path().symlink_metadata() {
                    Ok(metadata) => metadata,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error.into()),
                };
                if !metadata.is_file() || metadata.file_type().is_symlink() {
                    return Err(ProjectError::Invalid("invalid envelope stage entry".into()));
                }
                bytes = bytes
                    .checked_add(metadata.len())
                    .ok_or_else(|| ProjectError::Invalid("envelope store size overflow".into()))?;
            }
        } else {
            return Err(ProjectError::Invalid(
                "unexpected envelope store entry".into(),
            ));
        }
    }
    Ok(bytes)
}

impl AudioInputs {
    /// Capture one mixed timeline envelope; no source file is reopened after audio admission.
    pub fn capture_envelope(
        &self,
        scene: &Scene,
        root: &Path,
        window_samples: u32,
        measure: EnvelopeMeasure,
        limits: EnvelopeLimits,
    ) -> Result<EnvelopeSnapshot, ProjectError> {
        self.capture_envelope_cancellable(scene, root, window_samples, measure, limits, || false)
    }

    /// Cancel checks cover waiting for the store lock and every bounded audio pull.
    pub fn capture_envelope_cancellable(
        &self,
        scene: &Scene,
        root: &Path,
        window_samples: u32,
        measure: EnvelopeMeasure,
        limits: EnvelopeLimits,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<EnvelopeSnapshot, ProjectError> {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        limits.validate()?;
        crate::validate(scene)?;
        let mut source = self.timeline_source_cancellable(scene, &mut cancelled)?;
        if source.total_samples() > limits.max_analysis_frames {
            return Err(ProjectError::Invalid(
                "envelope analysis frame budget exceeded".into(),
            ));
        }
        let audio_limits = AudioLimits::default();
        let spec = EnvelopeSpec {
            format: source.format(),
            total_samples: source.total_samples(),
            window_samples,
            measure,
        };
        let bytes = spec
            .storage_bytes(&audio_limits, limits.max_payload_bytes)
            .map_err(audio_error)?;
        // The project root may contain relative components; compare canonical ancestors consistently.
        let root = root.canonicalize()?;
        let directory = storage_directory(&root, &[".rve", "audio-envelopes"], true)?;
        let owner_path = directory.join("owner.lock");
        if fs::symlink_metadata(&owner_path)
            .is_ok_and(|metadata| !metadata.is_file() || metadata.file_type().is_symlink())
        {
            return Err(ProjectError::Invalid(
                "envelope store lock must be a regular file".into(),
            ));
        }
        let owner = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(owner_path)?;
        loop {
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            match owner.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
            }
        }
        sweep(&directory, StageKind::Envelope, &SweepLimits::default())
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        let used = store_bytes(&directory)?;
        // Reserve room for the owned-stage marker and namespace bookkeeping as well as the payload.
        if used
            .checked_add(bytes)
            .and_then(|n| n.checked_add(4096))
            .is_none_or(|n| n > limits.max_store_bytes)
        {
            return Err(ProjectError::Invalid(
                "envelope store byte budget exceeded".into(),
            ));
        }
        let stage = OwnedStage::new(&directory, StageKind::Envelope, &SweepLimits::default())
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        let path = stage.payload().to_path_buf();
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&path)?;
        let output = HashWriter {
            inner: BufWriter::with_capacity(65_536, file),
            hash: blake3::Hasher::new(),
        };
        let output = write_source_cancellable(
            output,
            spec,
            &mut source,
            &audio_limits,
            limits.max_payload_bytes,
            &mut cancelled,
        )
        .map_err(audio_error)?;
        // Do not publish an envelope derived from a corrupted private input snapshot.
        self.verify_cancellable(&mut cancelled)?;
        let digest = output.hash.finalize().to_hex().to_string();
        let file = output
            .inner
            .into_inner()
            .map_err(|error| error.into_error())?;
        file.sync_all()?;
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        if file.metadata()?.len() != bytes {
            return Err(ProjectError::Invalid(
                "envelope captured length mismatch".into(),
            ));
        }
        let provenance = serde_json::to_vec(&(
            &scene.audio,
            scene.fps,
            scene.duration_frames,
            self.hashes(),
            &digest,
        ))?;
        let mut identity = blake3::Hasher::new();
        identity.update(b"rve-envelope-capture-v1");
        identity.update(&provenance);
        let scene_signature = rve_render::audio_scene_signature(scene)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        let snapshot = Arc::new(Snapshot {
            file: Mutex::new(Some(file)),
            path,
            digest,
            bytes,
            _stage: stage,
        });
        let reader = EnvelopeReader::open(
            Cursor {
                snapshot: snapshot.clone(),
                position: 0,
            },
            &audio_limits,
            limits.max_payload_bytes,
        )
        .map_err(audio_error)?;
        Ok(EnvelopeSnapshot {
            inner: Arc::new(Capture {
                reader: Mutex::new(reader),
                snapshot,
                identity: identity.finalize().to_hex().to_string(),
                bytes,
                spec,
                scene_signature,
            }),
        })
    }
}
