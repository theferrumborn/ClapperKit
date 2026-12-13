//! Disk-backed immutable WAV inputs keep long audio files out of project snapshot RAM.

#[path = "audio_envelopes.rs"]
mod envelope_store;
pub(crate) use envelope_store::DeferredEnvelope;
pub use envelope_store::{EnvelopeCache, EnvelopeCacheStats, EnvelopeLimits, EnvelopeSnapshot};

use super::staging::{OwnedStage, StageKind, SweepLimits, sweep};
use super::{ProjectError, same_file, storage_directory};
use rve_audio::{
    AudioError, AudioLimits, AudioSource, ChannelMap, TimelineAsset, TimelineLimits, TimelinePlan,
    TimelineSource, TimelineTrack, WavSource,
};
use rve_scene::{ResourceLimits, Scene};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug, Default)]
pub struct AudioInputs {
    assets: BTreeMap<String, Arc<Snapshot>>,
    bytes: u64,
    // Explicit CLI admission carries its same byte quotas into every later timeline reopen.
    rf64_limits: Option<TimelineLimits>,
}

#[derive(Debug)]
struct Snapshot {
    file: Mutex<Option<File>>,
    path: PathBuf,
    digest: String,
    bytes: u64,
    _stage: OwnedStage,
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        // Close before unlinking for Windows as well as Unix; the last cursor owns this lifetime.
        let file = match self.file.get_mut() {
            Ok(file) => file.take(),
            Err(error) => error.into_inner().take(),
        };
        drop(file);
        // The marked stage guard then closes its owner lock and cleans only authenticated private data.
    }
}

struct Cursor {
    snapshot: Arc<Snapshot>,
    position: u64,
}

impl Read for Cursor {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut guard = self
            .snapshot
            .file
            .lock()
            .map_err(|_| io::Error::other("audio snapshot lock poisoned"))?;
        let file = guard
            .as_mut()
            .ok_or_else(|| io::Error::other("audio snapshot is closed"))?;
        // File clones can share an OS seek cursor. Serialize seek+read using our own logical position.
        file.seek(SeekFrom::Start(self.position))?;
        let count = file.read(buffer)?;
        self.position = self
            .position
            .checked_add(count as u64)
            .ok_or_else(|| io::Error::other("audio cursor overflow"))?;
        Ok(count)
    }
}

impl Seek for Cursor {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let position = match position {
            SeekFrom::Start(value) => i128::from(value),
            SeekFrom::Current(value) => i128::from(self.position) + i128::from(value),
            SeekFrom::End(value) => i128::from(self.snapshot.bytes) + i128::from(value),
        };
        self.position = u64::try_from(position)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid audio seek"))?;
        Ok(self.position)
    }
}

fn audio_error(error: AudioError) -> ProjectError {
    match error {
        AudioError::Cancelled => ProjectError::Cancelled,
        error => ProjectError::Invalid(error.to_string()),
    }
}

/// Capture one WAV to the existing bounded disk store before deriving its clock and identity.
pub(crate) fn probe_import_wav(
    root: &Path,
    relative: &str,
) -> Result<(rve_audio::AudioFormat, u64, String), ProjectError> {
    // The minimal scene is only a capture request; output mix settings are not inferred from it.
    let scene: Scene = crate::generated_scene::parse_generated_scene(&serde_json::json!({
        "schema_version": rve_scene::SCHEMA_VERSION, "name":"WAV import probe", "width":1,"height":1,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,"background":[0.0,0.0,0.0,0.0],
        "fonts":[],"layers":[],"audio":{"sample_rate":48000,"channels":2,
            "assets":[{"id":"probe","path":relative}],"tracks":[],"word_cues":[]}
    })).map_err(ProjectError::Invalid)?;
    let inputs = AudioInputs::load(&scene, root, &ResourceLimits::default())?;
    let digest = inputs
        .hashes()
        .into_iter()
        .find(|(id, _)| id == "probe")
        .map(|(_, digest)| digest)
        .ok_or_else(|| ProjectError::Invalid("missing WAV probe snapshot".into()))?;
    // Re-open the same immutable snapshot, not the original potentially changing path.
    let reader = inputs.open_snapshot_reader("probe")?;
    let source = WavSource::new(reader, &AudioLimits::default()).map_err(audio_error)?;
    Ok((source.format(), source.total_samples(), digest))
}

impl AudioInputs {
    // Recheck captured bytes before publishing analysis so damaged inputs cannot poison reuse.
    fn verify_cancellable(&self, cancelled: &mut impl FnMut() -> bool) -> Result<(), ProjectError> {
        let mut buffer = [0_u8; 65_536];
        for snapshot in self.assets.values() {
            let mut cursor = Cursor {
                snapshot: snapshot.clone(),
                position: 0,
            };
            let mut hash = blake3::Hasher::new();
            let mut bytes = 0_u64;
            loop {
                if cancelled() {
                    return Err(ProjectError::Cancelled);
                }
                let count = cursor.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                bytes = bytes.checked_add(count as u64).ok_or_else(|| {
                    ProjectError::Invalid("audio snapshot length overflow".into())
                })?;
                if bytes > snapshot.bytes {
                    return Err(ProjectError::Invalid(
                        "captured audio snapshot changed during analysis".into(),
                    ));
                }
                hash.update(&buffer[..count]);
            }
            if bytes != snapshot.bytes || hash.finalize().to_hex().as_str() != snapshot.digest {
                return Err(ProjectError::Invalid(
                    "captured audio snapshot changed during analysis".into(),
                ));
            }
        }
        Ok(())
    }

    pub fn load(scene: &Scene, root: &Path, limits: &ResourceLimits) -> Result<Self, ProjectError> {
        Self::load_cancellable(scene, root, limits, || false)
    }

    /// Copy and validate captured WAV inputs while checking cancellation between bounded operations.
    pub fn load_cancellable(
        scene: &Scene,
        root: &Path,
        limits: &ResourceLimits,
        cancelled: impl FnMut() -> bool,
    ) -> Result<Self, ProjectError> {
        Self::load_with_rf64_policy(scene, root, limits, false, cancelled)
    }

    pub(crate) fn load_with_rf64_policy(
        scene: &Scene,
        root: &Path,
        limits: &ResourceLimits,
        allow_rf64: bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Self, ProjectError> {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let Some(audio) = &scene.audio else {
            return Ok(Self::default());
        };
        if audio.assets.len() > limits.max_audio_assets {
            return Err(ProjectError::Invalid(
                "audio asset count exceeds snapshot budget".into(),
            ));
        }
        if audio.assets.is_empty() {
            return Ok(Self::default());
        }
        let directory = storage_directory(root, &[".rve", "audio-inputs"], true)?;
        let lock_path = directory.join("owner.lock");
        if fs::symlink_metadata(&lock_path)
            .is_ok_and(|metadata| !metadata.is_file() || metadata.file_type().is_symlink())
        {
            return Err(ProjectError::Invalid(
                "audio store lock must be a regular file".into(),
            ));
        }
        let owner = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        // One store writer at a time also makes the aggregate disk-byte admission meaningful.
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
        sweep(&directory, StageKind::AudioInput, &SweepLimits::default())
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        let mut stored = 0u64;
        let mut entries = 0usize;
        for entry in fs::read_dir(&directory)? {
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            let entry = entry?;
            entries += 1;
            if entries > 4096 {
                return Err(ProjectError::Invalid(
                    "audio snapshot store entry budget exhausted".into(),
                ));
            }
            let metadata = match entry.path().symlink_metadata() {
                Ok(metadata) => metadata,
                // A last reader can concurrently drop and clean its private stage while we count.
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            if metadata.file_type().is_symlink() {
                return Err(ProjectError::Invalid(
                    "audio store rejects symlink entries".into(),
                ));
            }
            let bytes = if metadata.is_file() {
                metadata.len()
            } else if metadata.is_dir()
                && entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".rve-audio-")
            {
                let mut bytes = 0u64;
                let mut children = 0;
                let directory = match fs::read_dir(entry.path()) {
                    Ok(directory) => directory,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error.into()),
                };
                for child in directory {
                    if cancelled() {
                        return Err(ProjectError::Cancelled);
                    }
                    children += 1;
                    if children > 8 {
                        return Err(ProjectError::Invalid(
                            "audio snapshot child work budget exceeded".into(),
                        ));
                    }
                    let child = child?;
                    let metadata = match child.path().symlink_metadata() {
                        Ok(metadata) => metadata,
                        Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                        Err(error) => return Err(error.into()),
                    };
                    if !metadata.is_file() || metadata.file_type().is_symlink() {
                        return Err(ProjectError::Invalid(
                            "audio snapshot children must be regular files".into(),
                        ));
                    }
                    bytes = bytes.checked_add(metadata.len()).ok_or_else(|| {
                        ProjectError::Invalid("audio snapshot bytes overflow".into())
                    })?;
                }
                bytes
            } else {
                return Err(ProjectError::Invalid("unexpected audio store entry".into()));
            };
            stored = stored
                .checked_add(bytes)
                .ok_or_else(|| ProjectError::Invalid("audio store byte overflow".into()))?;
        }
        let audio_limits = AudioLimits {
            max_input_bytes: limits.max_audio_asset_bytes,
            ..AudioLimits::default()
        };
        let mut inputs = Self::default();
        if allow_rf64 {
            inputs.rf64_limits = Some(TimelineLimits {
                audio: audio_limits.clone(),
                max_assets: limits.max_audio_assets,
                max_tracks: limits.max_audio_tracks,
                max_active_tracks: limits.max_active_audio_tracks,
                max_total_input_bytes: limits.max_total_audio_asset_bytes,
            });
        }
        for asset in &audio.assets {
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            if inputs.assets.contains_key(&asset.id) {
                return Err(ProjectError::Invalid("duplicate audio asset ID".into()));
            }
            // Reuse the descriptor-anchored asset opener for disk-backed audio snapshots.
            let mut source = rve_graphics::open_project_asset(root, Path::new(&asset.path))
                .map_err(|error| ProjectError::Invalid(error.to_string()))?;
            let metadata = source.metadata()?;
            if !metadata.is_file() || metadata.len() > limits.max_audio_asset_bytes {
                return Err(ProjectError::Invalid(
                    "audio source is not a regular file within input byte budget".into(),
                ));
            }
            let stage = OwnedStage::new(&directory, StageKind::AudioInput, &SweepLimits::default())
                .map_err(|error| ProjectError::Invalid(error.to_string()))?;
            let path = stage.payload().to_path_buf();
            stored = stored
                .checked_add(stage.directory().join("owner.lock").metadata()?.len())
                .ok_or_else(|| ProjectError::Invalid("audio store byte overflow".into()))?;
            let mut options = OpenOptions::new();
            options.read(true).write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let file = options.open(&path)?;
            // The guard owns cleanup immediately, including parse/copy/sync failures.
            let mut snapshot = Snapshot {
                file: Mutex::new(Some(file)),
                path,
                digest: String::new(),
                bytes: 0,
                _stage: stage,
            };
            let mut hasher = blake3::Hasher::new();
            let mut buffer = [0u8; 65_536];
            loop {
                if cancelled() {
                    return Err(ProjectError::Cancelled);
                }
                let count = source.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                let next = snapshot
                    .bytes
                    .checked_add(count as u64)
                    .ok_or_else(|| ProjectError::Invalid("audio input byte overflow".into()))?;
                let next_stored = stored
                    .checked_add(count as u64)
                    .ok_or_else(|| ProjectError::Invalid("audio store byte overflow".into()))?;
                if next > limits.max_audio_asset_bytes
                    || next_stored > limits.max_total_audio_asset_bytes
                {
                    return Err(ProjectError::Invalid(
                        "audio input/aggregate snapshot disk byte budget exceeded".into(),
                    ));
                }
                snapshot
                    .file
                    .get_mut()
                    .map_err(|_| ProjectError::Invalid("audio snapshot lock poisoned".into()))?
                    .as_mut()
                    .expect("owned open file")
                    .write_all(&buffer[..count])?;
                hasher.update(&buffer[..count]);
                snapshot.bytes = next;
                stored = next_stored;
            }
            snapshot
                .file
                .get_mut()
                .map_err(|_| ProjectError::Invalid("audio snapshot lock poisoned".into()))?
                .as_mut()
                .expect("owned open file")
                .sync_all()?;
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            snapshot.digest = hasher.finalize().to_hex().to_string();
            inputs.bytes = inputs
                .bytes
                .checked_add(snapshot.bytes)
                .ok_or_else(|| ProjectError::Invalid("audio input bytes overflow".into()))?;
            let snapshot = Arc::new(snapshot);
            // Full bounded PCM validation detects truncated/nonfinite data before a job is admitted.
            let reader = BufReader::with_capacity(
                65_536,
                Cursor {
                    snapshot: snapshot.clone(),
                    position: 0,
                },
            );
            #[cfg(feature = "audio-decode")]
            let mut wav: Box<dyn AudioSource> = {
                let mut reader = reader;
                let mut signature = [0u8; 12];
                if snapshot.bytes >= 12 {
                    reader.read_exact(&mut signature)?;
                }
                reader.seek(SeekFrom::Start(0))?;
                // Preserve strict WAV framing while validating compressed snapshots through the decoder.
                if (&signature[..4] == b"RIFF" || (allow_rf64 && &signature[..4] == b"RF64"))
                    && &signature[8..] == b"WAVE"
                {
                    Box::new(
                        if allow_rf64 {
                            WavSource::new_with_rf64(reader, &audio_limits)
                        } else {
                            WavSource::new(reader, &audio_limits)
                        }
                        .map_err(audio_error)?,
                    )
                } else {
                    Box::new(
                        rve_audio::SymphoniaSource::open_reader(reader, &audio_limits)
                            .map_err(audio_error)?,
                    )
                }
            };
            #[cfg(not(feature = "audio-decode"))]
            let mut wav = if allow_rf64 {
                WavSource::new_with_rf64(reader, &audio_limits)
            } else {
                WavSource::new(reader, &audio_limits)
            }
            .map_err(audio_error)?;
            loop {
                if cancelled() {
                    return Err(ProjectError::Cancelled);
                }
                if wav
                    .read_block_cancellable(audio_limits.max_block_frames, &mut cancelled)
                    .map_err(audio_error)?
                    .is_none()
                {
                    break;
                }
            }
            inputs.assets.insert(asset.id.clone(), snapshot);
        }
        drop(owner);
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        Ok(inputs)
    }

    pub fn hashes(&self) -> Vec<(String, String)> {
        self.assets
            .iter()
            .map(|(id, value)| (id.clone(), value.digest.clone()))
            .collect()
    }
    /// Byte length of the captured input, without reopening its source path.
    pub fn snapshot_bytes(&self, id: &str) -> Option<u64> {
        self.assets.get(id).map(|snapshot| snapshot.bytes)
    }

    /// Open a fresh seekable cursor over the captured input, keeping its snapshot alive.
    pub fn open_snapshot_reader(
        &self,
        id: &str,
    ) -> Result<impl Read + Seek + Send + 'static, ProjectError> {
        let snapshot = self
            .assets
            .get(id)
            .ok_or_else(|| ProjectError::Invalid(format!("audio snapshot `{id}` not found")))?;
        // Each cursor owns its logical offset, independent of other users of the snapshot.
        Ok(Cursor {
            snapshot: snapshot.clone(),
            position: 0,
        })
    }

    /// Copy a captured input using bounded memory, verifying its original length and digest.
    ///
    /// `byte_budget` is checked before any output. An error can leave partial or
    /// untrusted bytes in `output`, so callers must stage and discard on failure;
    /// this method does not flush, publish, or protect the destination from aliasing.
    /// Cancellation is observed between reads and writes, not inside a blocking I/O call.
    pub fn copy_snapshot_cancellable<W: Write>(
        &self,
        id: &str,
        output: &mut W,
        byte_budget: u64,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<u64, ProjectError> {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let snapshot = self
            .assets
            .get(id)
            .ok_or_else(|| ProjectError::Invalid(format!("missing captured audio input {id}")))?;
        if snapshot.bytes > byte_budget {
            return Err(ProjectError::Invalid(
                "audio snapshot exceeds copy budget".into(),
            ));
        }
        let mut cursor = Cursor {
            snapshot: snapshot.clone(),
            position: 0,
        };
        let mut buffer = [0_u8; 65_536];
        let mut length = 0_u64;
        let mut hash = blake3::Hasher::new();
        loop {
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            let count = cursor.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            length = length
                .checked_add(count as u64)
                .ok_or_else(|| ProjectError::Invalid("audio snapshot length overflow".into()))?;
            // Never write bytes beyond the captured length, even if the file grows.
            if length > snapshot.bytes {
                return Err(ProjectError::Invalid(
                    "captured audio snapshot changed during copy".into(),
                ));
            }
            hash.update(&buffer[..count]);
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            output.write_all(&buffer[..count])?;
        }
        if length != snapshot.bytes || hash.finalize().to_hex().as_str() != snapshot.digest {
            return Err(ProjectError::Invalid(
                "captured audio snapshot changed during copy".into(),
            ));
        }
        Ok(length)
    }

    pub fn disk_bytes(&self) -> u64 {
        self.bytes
    }
    pub fn resident_bytes(&self) -> u64 {
        // Conservative metadata accounting; audio payload stays on disk and DSP buffers are separate.
        self.assets
            .iter()
            .map(|(id, value)| 16_384u64 + id.len() as u64 + value.path.as_os_str().len() as u64)
            .sum()
    }

    pub fn protects(&self, output: &Path) -> Result<bool, ProjectError> {
        for asset in self.assets.values() {
            if same_file(output, &asset.path)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn timeline_source(&self, scene: &Scene) -> Result<TimelineSource, ProjectError> {
        self.timeline_source_cancellable(scene, || false)
    }

    pub fn timeline_source_cancellable(
        &self,
        scene: &Scene,
        cancelled: impl FnMut() -> bool,
    ) -> Result<TimelineSource, ProjectError> {
        let audio = scene
            .audio
            .as_ref()
            .ok_or_else(|| ProjectError::Invalid("scene has no audio timeline".into()))?;
        let mut assets = BTreeMap::new();
        for (id, snapshot) in &self.assets {
            let snapshot = snapshot.clone();
            let factory = move || -> Result<rve_audio::timeline::TimelineReader, AudioError> {
                Ok(Box::new(BufReader::with_capacity(
                    65_536,
                    Cursor {
                        snapshot: snapshot.clone(),
                        position: 0,
                    },
                )))
            };
            assets.insert(
                id.clone(),
                if self.rf64_limits.is_some() {
                    TimelineAsset::new_with_rf64(factory)
                } else {
                    TimelineAsset::new(factory)
                },
            );
        }
        let tracks = audio
            .tracks
            .iter()
            .map(|track| {
                Ok(TimelineTrack {
                    id: track.id.clone(),
                    asset: track.asset.clone(),
                    start_sample: scene
                        .fps
                        .frame_ticks_floor(track.start_frame, audio.sample_rate)
                        .map_err(|error| ProjectError::Invalid(error.to_string()))?,
                    end_sample: scene
                        .fps
                        .frame_ticks_floor(track.end_frame, audio.sample_rate)
                        .map_err(|error| ProjectError::Invalid(error.to_string()))?,
                    source_start_sample: track.source_start_sample,
                    source_end_sample: track.source_end_sample,
                    // Older tracks retain their historical unit-rate source clock.
                    playback_rate: track.playback_rate.unwrap_or(rve_scene::FrameRate {
                        numerator: 1,
                        denominator: 1,
                    }),
                    transition: track
                        .transition
                        .map(|transition| rve_audio::TransitionFade {
                            fade_in: transition.fade_in.map(|range| rve_audio::SampleRange {
                                start: range.start,
                                end: range.end,
                            }),
                            fade_out: transition.fade_out.map(|range| rve_audio::SampleRange {
                                start: range.start,
                                end: range.end,
                            }),
                        }),
                    gain: track.gain,
                    channel_map: ChannelMap {
                        weights: track.channel_map.clone(),
                    },
                    fade_in_samples: track.fade_in_samples,
                    fade_out_samples: track.fade_out_samples,
                    looped: track.looped,
                })
            })
            .collect::<Result<Vec<_>, ProjectError>>()?;
        let plan = TimelinePlan::for_scene(
            rve_audio::AudioFormat {
                sample_rate: audio.sample_rate,
                channels: audio.channels,
            },
            scene.fps,
            scene.duration_frames,
            tracks,
        )
        .map_err(audio_error)?;
        TimelineSource::new_cancellable(
            plan,
            assets,
            self.rf64_limits
                .as_ref()
                .unwrap_or(&TimelineLimits::default()),
            cancelled,
        )
        .map_err(audio_error)
    }
}
