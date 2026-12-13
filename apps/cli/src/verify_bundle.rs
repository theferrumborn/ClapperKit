//! Verify bundle hashes and clocks, optionally decoding a private WAV capture.

use rve_project::staging::{OwnedStage, StageKind, SweepLimits};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    error::Error,
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    path::Path,
};

pub(super) const DEFAULT_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Deserialize)]
struct Manifest {
    format: String,
    video: Video,
    audio: Audio,
}

#[derive(Deserialize)]
struct Video {
    blake3: String,
    frames: u64,
    fps: FrameRate,
    pts_origin: PtsOrigin,
    #[serde(default, deserialize_with = "optional_non_null")]
    source_frame_range: Option<SourceFrameRange>,
}

#[derive(Deserialize)]
struct SourceFrameRange {
    start: u64,
    end_exclusive: u64,
}

#[derive(Deserialize)]
struct FrameRate {
    numerator: u32,
    denominator: u32,
}

#[derive(Deserialize)]
struct PtsOrigin {
    value: i64,
    timescale: u32,
}

#[derive(Deserialize)]
struct Audio {
    blake3: String,
    sample_rate: u32,
    channels: u16,
    sample_frames: u64,
    sample_origin: u64,
    boundary_rounding: String,
    #[serde(default, deserialize_with = "optional_non_null")]
    source_start_sample: Option<u64>,
}

// Omission is the legacy format; a present but null selection is malformed.
fn optional_non_null<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

fn same_identity(before: &Metadata, after: &Metadata) -> bool {
    if before.len() != after.len() || before.modified().ok() != after.modified().ok() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        before.dev() == after.dev() && before.ino() == after.ino()
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn open_explicit(path: &Path) -> Result<(File, Metadata), Box<dyn Error>> {
    // A manifest path is untrusted metadata; only explicit arguments reach here.
    let before = fs::symlink_metadata(path)?;
    if !before.is_file() || before.file_type().is_symlink() {
        return Err("expected an explicit regular file, not a final-component symlink".into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Reject symlinks and avoid blocking if the path is swapped for a FIFO.
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() || !same_identity(&before, &opened) {
        return Err("file changed while opening".into());
    }
    Ok((file, opened))
}

fn check_unchanged(path: &Path, file: &File, opened: &Metadata) -> Result<(), Box<dyn Error>> {
    let current = fs::symlink_metadata(path)?;
    if !current.is_file()
        || current.file_type().is_symlink()
        || !same_identity(opened, &file.metadata()?)
        || !same_identity(opened, &current)
    {
        return Err("file changed during verification".into());
    }
    Ok(())
}

fn hash_bounded(
    reader: &mut impl Read,
    initial_len: u64,
    max_bytes: Option<u64>,
) -> Result<(u64, blake3::Hash), Box<dyn Error>> {
    // Reject before the first read, then never exceed the caller's byte budget.
    if max_bytes.is_some_and(|max| initial_len > max) {
        return Err("WAV input exceeds the selected byte budget".into());
    }
    // Consume at most one extra byte when the caller's budget permits it.
    let limit = initial_len
        .checked_add(1)
        .ok_or("file length exceeds verifiable range")?;
    let limit = max_bytes.map_or(limit, |max| limit.min(max));
    let mut limited = reader.take(limit);
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0u8; 65_536];
    let mut bytes = 0u64;
    loop {
        let read = limited.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        bytes = bytes
            .checked_add(read as u64)
            .ok_or("file length overflow")?;
        hasher.update(&buffer[..read]);
    }
    Ok((bytes, hasher.finalize()))
}

fn check_hash(path: &Path, expected: &str, max_bytes: Option<u64>) -> Result<u64, Box<dyn Error>> {
    if expected.len() != 64
        || !expected
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("manifest BLAKE3 must be 64 lowercase hexadecimal characters".into());
    }
    let (mut file, opened) = open_explicit(path)?;
    let (bytes, digest) = hash_bounded(&mut file, opened.len(), max_bytes)?;
    check_unchanged(path, &file, &opened)?;
    if bytes != opened.len() || digest.to_hex().as_str() != expected {
        return Err("file contents do not match the manifest BLAKE3".into());
    }
    Ok(bytes)
}

struct CapturedMedia {
    // The payload descriptor must close before the stage guard removes private files.
    file: File,
    bytes: u64,
    _stage: OwnedStage,
}

fn capture_wav(
    path: &Path,
    expected: &str,
    max_bytes: u64,
    snapshot_dir: &Path,
) -> Result<CapturedMedia, Box<dyn Error>> {
    capture_media(
        path,
        expected,
        max_bytes,
        snapshot_dir,
        StageKind::AudioInput,
        "WAV",
    )
}

fn capture_media(
    path: &Path,
    expected: &str,
    max_bytes: u64,
    snapshot_dir: &Path,
    kind: StageKind,
    label: &str,
) -> Result<CapturedMedia, Box<dyn Error>> {
    if expected.len() != 64
        || !expected
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("manifest BLAKE3 must be 64 lowercase hexadecimal characters".into());
    }
    let (mut source, opened) = open_explicit(path)?;
    if opened.len() > max_bytes {
        return Err(format!("{label} input exceeds the selected byte budget").into());
    }
    let directory = fs::symlink_metadata(snapshot_dir)?;
    if !directory.is_dir() || directory.file_type().is_symlink() {
        return Err(
            format!("{label} snapshot directory must be an explicit existing directory").into(),
        );
    }
    let stage = OwnedStage::new(snapshot_dir, kind, &SweepLimits::default())?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut payload = options.open(stage.payload())?;
    let limit = opened
        .len()
        .checked_add(1)
        .ok_or("file length exceeds verifiable range")?
        .min(max_bytes);
    let mut limited = (&mut source).take(limit);
    let mut buffer = [0u8; 65_536];
    let mut hash = blake3::Hasher::new();
    let mut bytes = 0u64;
    loop {
        let count = limited.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        bytes = bytes
            .checked_add(count as u64)
            .ok_or("media snapshot length overflow")?;
        // Hash precisely the copied bytes, never allocating the whole media file.
        payload.write_all(&buffer[..count])?;
        hash.update(&buffer[..count]);
    }
    check_unchanged(path, &source, &opened)?;
    if bytes != opened.len() || hash.finalize().to_hex().as_str() != expected {
        return Err(format!("captured {label} contents do not match the manifest BLAKE3").into());
    }
    payload.sync_all()?;
    drop(payload);
    // Later inspection uses this capture; the original path is never reopened.
    let (file, captured) = open_explicit(stage.payload())?;
    if captured.len() != bytes {
        return Err(format!("{label} snapshot changed while opening").into());
    }
    Ok(CapturedMedia {
        file,
        bytes,
        _stage: stage,
    })
}

pub(super) fn verify(
    manifest_path: &Path,
    video: &Path,
    audio: &Path,
    max_manifest_bytes: u64,
) -> Result<Value, Box<dyn Error>> {
    verify_with_options(
        manifest_path,
        video,
        audio,
        max_manifest_bytes,
        VerificationOptions::default(),
    )
}

#[derive(Default)]
pub(super) struct VerificationOptions<'a> {
    pub wav: Option<(u64, &'a Path)>,
    pub video_timing: Option<(super::verify_video_timing::TimingLimits, &'a Path)>,
}

pub(super) fn verify_with_wav(
    manifest_path: &Path,
    video: &Path,
    audio: &Path,
    max_manifest_bytes: u64,
    max_wav_bytes: u64,
    snapshot_dir: &Path,
) -> Result<Value, Box<dyn Error>> {
    if max_wav_bytes == 0 {
        return Err("WAV byte budget must be positive".into());
    }
    verify_with_options(
        manifest_path,
        video,
        audio,
        max_manifest_bytes,
        VerificationOptions {
            wav: Some((max_wav_bytes, snapshot_dir)),
            video_timing: None,
        },
    )
}

pub(super) fn verify_with_options(
    manifest_path: &Path,
    video: &Path,
    audio: &Path,
    max_manifest_bytes: u64,
    options: VerificationOptions<'_>,
) -> Result<Value, Box<dyn Error>> {
    if options.wav.is_some_and(|(bytes, _)| bytes == 0) {
        return Err("WAV byte budget must be positive".into());
    }
    if !(1..=MAX_MANIFEST_BYTES).contains(&max_manifest_bytes) {
        return Err("manifest byte budget must be between 1 and 67108864".into());
    }
    let (mut file, opened) = open_explicit(manifest_path)?;
    if opened.len() > max_manifest_bytes {
        return Err("sync manifest exceeds the selected byte budget".into());
    }
    let mut data = Vec::new();
    // Bound the read even if the source grows after its metadata was checked.
    (&mut file)
        .take(max_manifest_bytes + 1)
        .read_to_end(&mut data)?;
    check_unchanged(manifest_path, &file, &opened)?;
    if data.len() as u64 > max_manifest_bytes || data.len() as u64 != opened.len() {
        return Err("sync manifest changed or exceeds the selected byte budget".into());
    }
    let manifest: Manifest = serde_json::from_slice(&data)?;
    if manifest.format != "rve-sync-v1"
        || manifest.video.frames == 0
        || manifest.video.fps.numerator == 0
        || manifest.video.fps.denominator == 0
        || manifest.audio.sample_rate == 0
        || manifest.audio.channels == 0
        || manifest.audio.sample_origin != 0
        || manifest.video.pts_origin.value != 0
        || manifest.video.pts_origin.timescale != manifest.video.fps.numerator
        || manifest.audio.boundary_rounding != "floor"
    {
        return Err("unsupported or invalid sync manifest clock".into());
    }
    let expected_samples = u128::from(manifest.video.frames)
        .checked_mul(u128::from(manifest.video.fps.denominator))
        .and_then(|n| n.checked_mul(u128::from(manifest.audio.sample_rate)))
        .ok_or("sync manifest clock overflow")?
        / u128::from(manifest.video.fps.numerator);
    if expected_samples != u128::from(manifest.audio.sample_frames) {
        return Err("sync manifest audio length disagrees with its video clock".into());
    }
    match (
        &manifest.video.source_frame_range,
        manifest.audio.source_start_sample,
    ) {
        (None, None) => {}
        (Some(range), Some(start_sample)) => {
            // The source offset uses the same floor clock as the bundle exporter.
            if range.end_exclusive.checked_sub(range.start) != Some(manifest.video.frames) {
                return Err(
                    "sync manifest source frame range disagrees with its video length".into(),
                );
            }
            let expected_start = u128::from(range.start)
                .checked_mul(u128::from(manifest.video.fps.denominator))
                .and_then(|n| n.checked_mul(u128::from(manifest.audio.sample_rate)))
                .ok_or("sync manifest source clock overflow")?
                / u128::from(manifest.video.fps.numerator);
            if expected_start != u128::from(start_sample) {
                return Err(
                    "sync manifest source audio offset disagrees with its video clock".into(),
                );
            }
        }
        _ => return Err("sync manifest source range and audio offset must appear together".into()),
    }
    let (video_bytes, video_timing) = if let Some((limits, snapshot_dir)) = options.video_timing {
        // Reject impossible expectations and parser budgets before any disk capture.
        super::verify_video_timing::validate_limits(
            manifest.video.fps.numerator,
            manifest.video.fps.denominator,
            manifest.video.frames,
            limits,
        )?;
        let mut captured = capture_media(
            video,
            &manifest.video.blake3,
            limits.max_file_bytes,
            snapshot_dir,
            StageKind::Bundle,
            "video",
        )?;
        let summary = super::verify_video_timing::verify_reader(
            &mut captured.file,
            captured.bytes,
            manifest.video.fps.numerator,
            manifest.video.fps.denominator,
            manifest.video.frames,
            limits,
        )?;
        // Release video disk storage before capturing WAV; stages are never kept together.
        (captured.bytes, Some(summary))
    } else {
        (check_hash(video, &manifest.video.blake3, None)?, None)
    };
    if let Some((max_bytes, snapshot_dir)) = options.wav {
        let mut captured = capture_wav(audio, &manifest.audio.blake3, max_bytes, snapshot_dir)?;
        let wav = super::verify_wav::verify_wav_reader(
            &mut captured.file,
            captured.bytes,
            manifest.audio.sample_rate,
            manifest.audio.channels,
            manifest.audio.sample_frames,
            max_bytes,
        )?;
        return Ok(with_video_timing(
            json!({
                "valid": true,
                "scope": "explicit-file-blake3-manifest-clock-and-wav-audio-stream",
                "video_bytes": video_bytes,
                "audio_bytes": captured.bytes,
                "frames": manifest.video.frames,
                "sample_frames": wav.sample_frames,
                "wav_sample_rate": wav.sample_rate,
                "wav_channels": wav.channels,
                "wav_verified": true,
                "wav_snapshot_verified": true,
                "limitations": "does not decode video, authenticate manifest, prove synchronized playback, or guarantee an atomic snapshot of all bundle files; private staging is not protection against same-privilege tampering"
            }),
            video_timing,
        ));
    }
    let audio_bytes = check_hash(audio, &manifest.audio.blake3, None)?;
    Ok(with_video_timing(
        json!({
            "valid": true,
            "scope": "explicit-file-blake3-and-manifest-clock-only",
            "video_bytes": video_bytes,
            "audio_bytes": audio_bytes,
            "frames": manifest.video.frames,
            "sample_frames": manifest.audio.sample_frames,
            "limitations": "does not decode media, verify manifest authenticity, or prove synchronized playback"
        }),
        video_timing,
    ))
}

fn with_video_timing(
    mut report: Value,
    timing: Option<super::verify_video_timing::TimingSummary>,
) -> Value {
    if let Some(timing) = timing {
        // Container samples are declarations; no decoded-frame claim is made.
        report["scope"] = json!(if report["wav_verified"] == true {
            "explicit-file-blake3-manifest-clock-wav-and-container-timing"
        } else {
            "explicit-file-blake3-manifest-clock-and-container-timing"
        });
        report["video_timing_verified"] = json!(true);
        report["video_snapshot_verified"] = json!(true);
        report["video_timing"] = json!({"track_id":timing.track_id,"timescale":timing.timescale,
            "declared_samples":timing.samples,"fragments":timing.fragments,"duration_ticks":timing.duration_ticks});
        // Container timing alone must not imply that the audio stream was decoded.
        report["limitations"] = json!(if report["wav_verified"] == true {
            "does not decode AV1, validate AV1 configuration or mvex/trex, establish player duration, authenticate manifest, prove synchronized playback, or guarantee an atomic whole-bundle snapshot; private staging is not protection against same-privilege tampering"
        } else {
            "does not decode AV1 or audio, validate AV1 configuration or mvex/trex, establish player duration, authenticate manifest, prove synchronized playback, or guarantee an atomic whole-bundle snapshot; private staging is not protection against same-privilege tampering"
        });
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../.tmp")
                .join(format!(
                    "verify-bundle-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
            fs::create_dir_all(&root).unwrap();
            fs::write(root.join("video.bin"), b"video bytes").unwrap();
            fs::write(root.join("audio.bin"), b"audio bytes").unwrap();
            Self(root)
        }

        fn manifest(&self) -> Value {
            // The fake paths must never be opened: caller-supplied paths are authoritative.
            json!({"format":"rve-sync-v1", "video":{"path":"/not/trusted/video", "blake3":blake3::hash(b"video bytes").to_hex().to_string(), "frames":150, "fps":{"numerator":30000,"denominator":1001}, "pts_origin":{"value":0,"timescale":30000}}, "audio":{"path":"/not/trusted/audio", "blake3":blake3::hash(b"audio bytes").to_hex().to_string(), "sample_rate":44100, "channels":2, "sample_frames":220720, "sample_origin":0, "boundary_rounding":"floor"}})
        }

        fn run(&self, manifest: &Value) -> Result<Value, Box<dyn Error>> {
            let path = self.0.join("manifest.json");
            fs::write(&path, serde_json::to_vec(manifest).unwrap()).unwrap();
            verify(
                &path,
                &self.0.join("video.bin"),
                &self.0.join("audio.bin"),
                DEFAULT_MANIFEST_BYTES,
            )
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn verifies_explicit_files_and_fractional_clock_without_opening_embedded_paths() {
        let fixture = Fixture::new();
        let result = fixture.run(&fixture.manifest()).unwrap();
        assert_eq!(
            result["scope"],
            "explicit-file-blake3-and-manifest-clock-only"
        );
        assert_eq!(result["sample_frames"], 220720);
        assert_eq!(result["video_bytes"], 11);
    }

    #[test]
    fn source_frame_range_metadata_requires_matching_fractional_audio_clock() {
        let fixture = Fixture::new();
        let mut value = fixture.manifest();
        // Existing manifests have no source selection fields.
        assert!(fixture.run(&value).is_ok());
        value["video"]["source_frame_range"] = json!({"start":2,"end_exclusive":152});
        value["audio"]["source_start_sample"] = json!(2942);
        assert!(fixture.run(&value).is_ok());

        value["audio"]["source_start_sample"] = json!(2943);
        assert!(fixture.run(&value).is_err());
        value["audio"]["source_start_sample"] = json!(2942);
        value["video"]["source_frame_range"]["end_exclusive"] = json!(151);
        assert!(fixture.run(&value).is_err());
        value["video"]["source_frame_range"]["end_exclusive"] = json!(1);
        assert!(fixture.run(&value).is_err());
        value["video"]["source_frame_range"] = json!({"start":2,"end_exclusive":152});
        value["audio"]
            .as_object_mut()
            .unwrap()
            .remove("source_start_sample");
        assert!(fixture.run(&value).is_err());
        value["audio"]["source_start_sample"] = json!(2942);
        value["video"]
            .as_object_mut()
            .unwrap()
            .remove("source_frame_range");
        assert!(fixture.run(&value).is_err());
        value["video"]["source_frame_range"] = Value::Null;
        assert!(fixture.run(&value).is_err());
        value["video"]["source_frame_range"] = json!({"start":2,"end_exclusive":152});
        value["audio"]["source_start_sample"] = Value::Null;
        assert!(fixture.run(&value).is_err());

        // Even when the output sample length fits, a remote source offset may not fit u64.
        value["video"]["source_frame_range"] =
            json!({"start":u64::MAX - 1,"end_exclusive":u64::MAX});
        value["video"]["frames"] = json!(1);
        value["video"]["fps"] = json!({"numerator":1,"denominator":u32::MAX});
        value["video"]["pts_origin"]["timescale"] = json!(1);
        value["audio"]["sample_rate"] = json!(u32::MAX);
        value["audio"]["sample_frames"] = json!(u64::from(u32::MAX) * u64::from(u32::MAX));
        value["audio"]["source_start_sample"] = json!(u64::MAX);
        assert!(fixture.run(&value).is_err());
    }

    fn pcm_wav() -> Vec<u8> {
        let mut wav = b"RIFF".to_vec();
        wav.extend_from_slice(&44u32.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&48_000u32.to_le_bytes());
        wav.extend_from_slice(&192_000u32.to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&8u32.to_le_bytes());
        wav.extend_from_slice(&[0u8; 8]);
        wav
    }

    fn assert_no_capture(parent: &Path) {
        assert!(
            !fs::read_dir(parent)
                .unwrap()
                .map(Result::unwrap)
                .any(|entry| entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".rve-audio-")
                    || entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".rve-bundle-"))
        );
    }

    fn retained_video() -> Vec<u8> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .find(|p| {
                p.join("fixtures/skill-audio-current-v1/project-sync/video.mp4")
                    .is_file()
            })
            .expect("retained video fixture root");
        fs::read(root.join("fixtures/skill-audio-current-v1/project-sync/video.mp4"))
            .unwrap()
    }

    fn timing_limits(bytes: u64) -> super::super::verify_video_timing::TimingLimits {
        super::super::verify_video_timing::TimingLimits {
            max_file_bytes: bytes,
            max_boxes: 10_000,
            max_metadata_bytes: 1_000_000,
            max_samples: 1000,
        }
    }

    #[test]
    fn video_capture_survives_mutation_and_timing_errors_clean_stages() {
        let fixture = Fixture::new();
        let video = fixture.0.join("video.bin");
        let original = retained_video();
        fs::write(&video, &original).unwrap();
        let hash = blake3::hash(&original).to_hex().to_string();
        let mut captured = capture_media(
            &video,
            &hash,
            original.len() as u64,
            &fixture.0,
            StageKind::Bundle,
            "video",
        )
        .unwrap();
        // Same-length mutation cannot change what the captured descriptor parses.
        fs::write(&video, vec![0; original.len()]).unwrap();
        let summary = super::super::verify_video_timing::verify_reader(
            &mut captured.file,
            captured.bytes,
            30000,
            1001,
            150,
            timing_limits(captured.bytes),
        )
        .unwrap();
        assert_eq!(summary.samples, 150);
        drop(captured);
        assert_no_capture(&fixture.0);

        fs::write(&video, &original).unwrap();
        assert!(
            capture_media(
                &video,
                &hash,
                original.len() as u64 - 1,
                &fixture.0,
                StageKind::Bundle,
                "video"
            )
            .is_err()
        );
        assert!(
            capture_media(
                &video,
                &"0".repeat(64),
                original.len() as u64,
                &fixture.0,
                StageKind::Bundle,
                "video"
            )
            .is_err()
        );
        assert_no_capture(&fixture.0);

        let mut data = fixture.manifest();
        data["video"]["blake3"] = json!(hash);
        let path = fixture.0.join("manifest.json");
        fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
        let report = verify_with_options(
            &path,
            &video,
            &fixture.0.join("audio.bin"),
            DEFAULT_MANIFEST_BYTES,
            VerificationOptions {
                wav: None,
                video_timing: Some((timing_limits(original.len() as u64), &fixture.0)),
            },
        )
        .unwrap();
        assert_eq!(report["video_snapshot_verified"], true);
        assert_eq!(report["video_timing"]["declared_samples"], 150);
        // Video timing inspection does not inspect the separately supplied audio stream.
        assert!(report["limitations"].as_str().unwrap().contains("or audio"));
        assert!(report.get("wav_verified").is_none());
        assert_no_capture(&fixture.0);

        // Match the corrupted file's hash, so rejection must come from timing inspection.
        let mut broken = original.clone();
        let trun = broken.windows(4).position(|b| b == b"trun").unwrap();
        broken[trun + 16..trun + 20].copy_from_slice(&1000u32.to_be_bytes());
        fs::write(&video, &broken).unwrap();
        data["video"]["blake3"] = json!(blake3::hash(&broken).to_hex().to_string());
        fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
        let error = verify_with_options(
            &path,
            &video,
            &fixture.0.join("audio.bin"),
            DEFAULT_MANIFEST_BYTES,
            VerificationOptions {
                wav: None,
                video_timing: Some((timing_limits(broken.len() as u64), &fixture.0)),
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("sample duration mismatch"));
        assert_no_capture(&fixture.0);
        let mut invalid = timing_limits(broken.len() as u64);
        invalid.max_samples = 149;
        let error = verify_with_options(
            &path,
            &fixture.0.join("absent"),
            &fixture.0.join("audio.bin"),
            DEFAULT_MANIFEST_BYTES,
            VerificationOptions {
                wav: None,
                video_timing: Some((invalid, &fixture.0)),
            },
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("invalid timing or resource limit")
        );
        assert_no_capture(&fixture.0);
    }

    #[test]
    fn wav_capture_survives_original_mutation_and_cleans_success_and_errors() {
        let fixture = Fixture::new();
        let audio = fixture.0.join("audio.bin");
        let wav = pcm_wav();
        fs::write(&audio, &wav).unwrap();
        let expected = blake3::hash(&wav).to_hex().to_string();
        let mut captured = capture_wav(&audio, &expected, 1024, &fixture.0).unwrap();
        // Mutate the original after capture: decoding must still observe the hashed WAV.
        fs::write(&audio, b"replaced source").unwrap();
        let report = super::super::verify_wav::verify_wav_reader(
            &mut captured.file,
            captured.bytes,
            48_000,
            2,
            2,
            1024,
        )
        .unwrap();
        assert_eq!(report.sample_frames, 2);
        drop(captured);
        assert_no_capture(&fixture.0);

        fs::write(&audio, &wav).unwrap();
        assert!(capture_wav(&audio, &"0".repeat(64), 1024, &fixture.0).is_err());
        assert_no_capture(&fixture.0);
        assert!(capture_wav(&audio, &expected, 1, &fixture.0).is_err());
        assert_no_capture(&fixture.0);
        assert!(capture_wav(&audio, &expected, 1024, &fixture.0.join("missing")).is_err());
    }

    #[test]
    fn opt_in_decodes_wav_and_preserves_hash_only_default() {
        let fixture = Fixture::new();
        let manifest_path = fixture.0.join("manifest.json");
        let video = fixture.0.join("video.bin");
        let audio = fixture.0.join("audio.bin");
        let fake = fixture.manifest();
        fs::write(&manifest_path, serde_json::to_vec(&fake).unwrap()).unwrap();
        // Fake bytes still pass hash-only verification but never pass WAV decoding.
        assert!(verify(&manifest_path, &video, &audio, DEFAULT_MANIFEST_BYTES).is_ok());
        assert!(
            verify_with_wav(
                &manifest_path,
                &video,
                &audio,
                DEFAULT_MANIFEST_BYTES,
                1024,
                &fixture.0
            )
            .is_err()
        );

        let mut wav = pcm_wav();
        fs::write(&audio, &wav).unwrap();
        let mut data = fake;
        data["video"]["frames"] = json!(1);
        data["video"]["fps"]["numerator"] = json!(24_000);
        data["video"]["fps"]["denominator"] = json!(1);
        data["video"]["pts_origin"]["timescale"] = json!(24_000);
        data["audio"]["blake3"] = json!(blake3::hash(&wav).to_hex().to_string());
        data["audio"]["sample_rate"] = json!(48_000);
        data["audio"]["sample_frames"] = json!(2);
        fs::write(&manifest_path, serde_json::to_vec(&data).unwrap()).unwrap();
        let report = verify_with_wav(
            &manifest_path,
            &video,
            &audio,
            DEFAULT_MANIFEST_BYTES,
            1024,
            &fixture.0,
        )
        .unwrap();
        assert_eq!(report["wav_verified"], true);
        assert_eq!(report["wav_snapshot_verified"], true);
        assert_eq!(report["sample_frames"], 2);
        let error = verify_with_wav(
            &manifest_path,
            &video,
            &audio,
            DEFAULT_MANIFEST_BYTES,
            1,
            &fixture.0,
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("WAV input exceeds the selected byte budget")
        );
        data["audio"]["channels"] = json!(1);
        fs::write(&manifest_path, serde_json::to_vec(&data).unwrap()).unwrap();
        assert!(
            verify_with_wav(
                &manifest_path,
                &video,
                &audio,
                DEFAULT_MANIFEST_BYTES,
                1024,
                &fixture.0
            )
            .is_err()
        );
        // Update the hash after truncation so the WAV decoder must detect the damaged stream.
        data["audio"]["channels"] = json!(2);
        wav.pop();
        fs::write(&audio, &wav).unwrap();
        data["audio"]["blake3"] = json!(blake3::hash(&wav).to_hex().to_string());
        fs::write(&manifest_path, serde_json::to_vec(&data).unwrap()).unwrap();
        assert!(
            verify_with_wav(
                &manifest_path,
                &video,
                &audio,
                DEFAULT_MANIFEST_BYTES,
                1024,
                &fixture.0
            )
            .is_err()
        );
        assert_no_capture(&fixture.0);
    }

    #[test]
    fn rejects_hash_clock_and_format_corruption() {
        let fixture = Fixture::new();
        let mut value = fixture.manifest();
        value["audio"]["sample_frames"] = json!(220721);
        assert!(fixture.run(&value).is_err());
        value = fixture.manifest();
        value["video"]["fps"]["numerator"] = json!(0);
        assert!(fixture.run(&value).is_err());
        value = fixture.manifest();
        value["format"] = json!("other");
        assert!(fixture.run(&value).is_err());
        value = fixture.manifest();
        value["audio"]["blake3"] = json!("F".repeat(64));
        assert!(fixture.run(&value).is_err());
        fs::write(fixture.0.join("video.bin"), b"changed bytes").unwrap();
        assert!(fixture.run(&fixture.manifest()).is_err());
    }

    #[test]
    fn supports_large_cue_manifest_and_enforces_selected_budget() {
        let fixture = Fixture::new();
        let mut value = fixture.manifest();
        // 1 MiB of admissible cue text plus JSON structure exceeds the old cap.
        let text = "a".repeat(1024);
        value["word_cues"] = Value::Array(
            (0..1024)
                .map(|i| json!({"text":text,"start_sample":i,"end_sample":i + 1}))
                .collect(),
        );
        let bytes = serde_json::to_vec_pretty(&value).unwrap();
        assert!(bytes.len() > 1024 * 1024);
        let path = fixture.0.join("large.json");
        fs::write(&path, &bytes).unwrap();
        let video = fixture.0.join("video.bin");
        let audio = fixture.0.join("audio.bin");
        assert!(verify(&path, &video, &audio, DEFAULT_MANIFEST_BYTES).is_ok());
        assert!(verify(&path, &video, &audio, bytes.len() as u64 - 1).is_err());
        assert!(verify(&path, &video, &audio, bytes.len() as u64).is_ok());
        assert!(verify(&path, &video, &audio, 0).is_err());
        assert!(verify(&path, &video, &audio, MAX_MANIFEST_BYTES + 1).is_err());
    }

    #[test]
    fn growing_reader_is_bounded_to_opened_length_plus_one() {
        struct GrowingReader {
            bytes_read: usize,
        }
        impl Read for GrowingReader {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                // A source which never reaches EOF models continued growth.
                buffer.fill(7);
                self.bytes_read += buffer.len();
                Ok(buffer.len())
            }
        }
        let mut reader = GrowingReader { bytes_read: 0 };
        let (bytes, _) = hash_bounded(&mut reader, 100, None).unwrap();
        assert_eq!(bytes, 101);
        assert_eq!(reader.bytes_read, 101);
        assert!(hash_bounded(&mut reader, u64::MAX, None).is_err());
        let mut reader = GrowingReader { bytes_read: 0 };
        assert!(hash_bounded(&mut reader, 101, Some(100)).is_err());
        assert_eq!(reader.bytes_read, 0);
        let (bytes, _) = hash_bounded(&mut reader, 100, Some(100)).unwrap();
        assert_eq!(bytes, 100);
        assert_eq!(reader.bytes_read, 100);
        let mut reader = GrowingReader { bytes_read: 0 };
        let (bytes, _) = hash_bounded(&mut reader, 99, Some(100)).unwrap();
        assert_eq!(bytes, 100);
        assert_eq!(reader.bytes_read, 100);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_final_component_symlink() {
        let fixture = Fixture::new();
        let manifest = fixture.0.join("manifest.json");
        fs::write(&manifest, serde_json::to_vec(&fixture.manifest()).unwrap()).unwrap();
        let link = fixture.0.join("video-link.bin");
        std::os::unix::fs::symlink(fixture.0.join("video.bin"), &link).unwrap();
        assert!(
            verify(
                &manifest,
                &link,
                &fixture.0.join("audio.bin"),
                DEFAULT_MANIFEST_BYTES
            )
            .is_err()
        );
    }
}
