//! Independently count a supplied WAV's samples; this does not validate a video.

use rve_audio::{AudioLimits, AudioSource, WavSource};
use std::{
    error::Error,
    fs::{self, Metadata, OpenOptions},
    io::{Read, Seek},
    path::Path,
};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct WavVerification {
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_frames: u64,
    pub bytes: u64,
}

#[allow(
    dead_code,
    reason = "Used by the standalone WAV validation harness and path-wrapper tests"
)]
fn same_identity(a: &Metadata, b: &Metadata) -> bool {
    if a.len() != b.len() || a.modified().ok() != b.modified().ok() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        a.dev() == b.dev() && a.ino() == b.ino()
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Decode the admitted PCM WAV or supported RF64 to EOF in bounded blocks.
#[allow(
    dead_code,
    reason = "The CLI decodes its captured descriptor; the standalone harness retains this path wrapper"
)]
pub(super) fn verify_wav(
    path: &Path,
    expected_rate: u32,
    expected_channels: u16,
    expected_frames: u64,
    max_input_bytes: u64,
) -> Result<WavVerification, Box<dyn Error>> {
    let before = fs::symlink_metadata(path)?;
    if !before.is_file() || before.file_type().is_symlink() {
        return Err("expected a regular WAV file, not a final-component symlink".into());
    }
    if before.len() > max_input_bytes {
        return Err("WAV input exceeds the selected byte budget".into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Do not follow a substituted symlink or block on a substituted FIFO.
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let mut file = options.open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() || !same_identity(&before, &opened) {
        return Err("WAV changed while opening".into());
    }
    let result = verify_wav_reader(
        &mut file,
        opened.len(),
        expected_rate,
        expected_channels,
        expected_frames,
        max_input_bytes,
    )?;
    let current = fs::symlink_metadata(path)?;
    if !current.is_file()
        || current.file_type().is_symlink()
        || !same_identity(&opened, &file.metadata()?)
        || !same_identity(&opened, &current)
    {
        return Err("WAV changed during verification".into());
    }
    Ok(result)
}

/// Decode an already captured seekable stream without reopening its original path.
pub(super) fn verify_wav_reader(
    reader: impl Read + Seek,
    bytes: u64,
    expected_rate: u32,
    expected_channels: u16,
    expected_frames: u64,
    max_input_bytes: u64,
) -> Result<WavVerification, Box<dyn Error>> {
    if bytes > max_input_bytes {
        return Err("WAV input exceeds the selected byte budget".into());
    }
    let limits = AudioLimits {
        max_input_bytes,
        ..AudioLimits::default()
    };
    let mut source = WavSource::new_with_rf64(reader, &limits)?;
    let format = source.format();
    if format.sample_rate != expected_rate || format.channels != expected_channels {
        return Err("WAV format disagrees with the expected audio clock".into());
    }
    if source.total_samples() != expected_frames {
        return Err("WAV declared frame count disagrees with the expected count".into());
    }
    let mut frames = 0_u64;
    while let Some(block) = source.read_block(4096)? {
        // Check continuity and bounded progress rather than trusting the header alone.
        let count = u64::try_from(block.frames())?;
        if count == 0 || count > 4096 || block.start_sample != frames || block.format != format {
            return Err("WAV decoder returned an invalid or discontinuous block".into());
        }
        frames = frames
            .checked_add(count)
            .ok_or("WAV frame count overflow")?;
        if frames > expected_frames {
            return Err("WAV decoded beyond the expected frame count".into());
        }
    }
    if frames != expected_frames {
        return Err("WAV ended before the expected frame count".into());
    }
    Ok(WavVerification {
        sample_rate: format.sample_rate,
        channels: format.channels,
        sample_frames: frames,
        bytes,
    })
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
            let path = std::env::temp_dir().join(format!(
                "rve-wav-verify-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn pcm16(rf64: bool) -> Vec<u8> {
        let data = [0u8, 0, 1, 0, 255, 255, 2, 0];
        let mut bytes = Vec::new();
        if rf64 {
            // Two stereo frames in the supported RF64 ds64 layout.
            bytes.extend_from_slice(b"RF64\xff\xff\xff\xffWAVEds64");
            bytes.extend_from_slice(&28u32.to_le_bytes());
            bytes.extend_from_slice(&80u64.to_le_bytes());
            bytes.extend_from_slice(&(data.len() as u64).to_le_bytes());
            bytes.extend_from_slice(&2u64.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
        } else {
            bytes.extend_from_slice(b"RIFF");
            bytes.extend_from_slice(&(36u32 + data.len() as u32).to_le_bytes());
            bytes.extend_from_slice(b"WAVE");
        }
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&48_000u32.to_le_bytes());
        bytes.extend_from_slice(&192_000u32.to_le_bytes());
        bytes.extend_from_slice(&4u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(if rf64 { u32::MAX } else { data.len() as u32 }).to_le_bytes());
        bytes.extend_from_slice(&data);
        bytes
    }

    #[test]
    fn decodes_riff_and_rf64_and_rejects_mismatched_expectations() {
        let fixture = Fixture::new();
        for rf64 in [false, true] {
            let path = fixture.0.join(if rf64 { "test.rf64" } else { "test.wav" });
            fs::write(&path, pcm16(rf64)).unwrap();
            let result = verify_wav(&path, 48_000, 2, 2, 1024).unwrap();
            assert_eq!(result.sample_frames, 2);
            assert!(verify_wav(&path, 44_100, 2, 2, 1024).is_err());
            assert!(verify_wav(&path, 48_000, 1, 2, 1024).is_err());
            assert!(verify_wav(&path, 48_000, 2, 3, 1024).is_err());
            assert!(verify_wav(&path, 48_000, 2, 2, 1).is_err());
        }
    }

    #[test]
    fn rejects_truncated_or_non_wav_input() {
        let fixture = Fixture::new();
        for rf64 in [false, true] {
            let path = fixture
                .0
                .join(if rf64 { "short.rf64" } else { "short.wav" });
            let mut bytes = pcm16(rf64);
            bytes.pop();
            fs::write(&path, bytes).unwrap();
            assert!(verify_wav(&path, 48_000, 2, 2, 1024).is_err());
        }
        let path = fixture.0.join("invalid.wav");
        fs::write(&path, b"not a WAV").unwrap();
        assert!(verify_wav(&path, 48_000, 2, 2, 1024).is_err());
    }

    #[test]
    fn counts_across_multiple_streaming_blocks() {
        let fixture = Fixture::new();
        let path = fixture.0.join("longer.wav");
        let format = rve_audio::AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let limits = AudioLimits::default();
        let mut bytes = std::io::Cursor::new(Vec::new());
        let mut sink = rve_audio::WavSink::new(&mut bytes, format, &limits).unwrap();
        // Ten thousand frames require three independent bounded pulls.
        let block = rve_audio::PcmBlock::new(0, format, vec![0.25; 20_000], &limits).unwrap();
        sink.write_block(&block).unwrap();
        sink.finalize().unwrap();
        fs::write(&path, bytes.into_inner()).unwrap();
        assert_eq!(
            verify_wav(&path, 48_000, 2, 10_000, 100_000)
                .unwrap()
                .sample_frames,
            10_000
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_final_component_symlink() {
        let fixture = Fixture::new();
        let path = fixture.0.join("source.wav");
        let link = fixture.0.join("link.wav");
        fs::write(&path, pcm16(false)).unwrap();
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(verify_wav(&link, 48_000, 2, 2, 1024).is_err());
    }
}
