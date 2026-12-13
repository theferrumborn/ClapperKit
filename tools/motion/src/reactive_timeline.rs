//! Analyze an immutable, bounded WAV snapshot on the global frame clock.
use crate::Fps;
use rve_audio::{AudioLimits, AudioSource, WavSource};
use std::{
    io::{Cursor, Read, Seek},
    path::Path,
    sync::Arc,
};

trait SnapshotRead: Read + Seek + Send {}
impl<T: Read + Seek + Send> SnapshotRead for T {}

struct SharedAudio(Arc<Vec<u8>>);
impl AsRef<[u8]> for SharedAudio {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

pub(crate) struct ReactiveSource {
    wav: WavSource<Box<dyn SnapshotRead>>,
    limits: AudioLimits,
    captured: Arc<Vec<u8>>,
    captured_bytes: u64,
    captured_hash: String,
}

impl ReactiveSource {
    #[cfg(test)]
    pub(crate) fn open(root: &Path, relative: &str) -> Result<Self, String> {
        Self::open_with_byte_limit(
            root,
            relative,
            crate::analysis_budget::DEFAULT_ANALYSIS_BYTES,
        )
    }

    pub(crate) fn open_with_byte_limit(
        root: &Path,
        relative: &str,
        max_bytes: u64,
    ) -> Result<Self, String> {
        if !rve_scene::safe_relative_path(relative) {
            return Err("analysis audio must use a safe relative path".into());
        }
        let root = std::fs::canonicalize(root).map_err(|error| error.to_string())?;
        // Read-only admission uses one rooted descriptor and never creates a project cache.
        let maximum = rve_scene::ResourceLimits::default()
            .max_audio_asset_bytes
            .min(max_bytes);
        let captured = Arc::new(
            rve_graphics::read_project_asset(&root, Path::new(relative), maximum)
                .map_err(|error| format!("cannot capture analysis audio: {error}"))?,
        );
        let captured_bytes =
            u64::try_from(captured.len()).map_err(|_| "analysis input length overflow")?;
        let captured_hash = rve_project::import_source::hash_bytes(captured.as_slice());
        let reader = Cursor::new(SharedAudio(Arc::clone(&captured)));
        let limits = AudioLimits::default();
        let wav = WavSource::new(Box::new(reader) as Box<dyn SnapshotRead>, &limits)
            .map_err(|error| format!("invalid analysis WAV: {error}"))?;
        Ok(Self {
            wav,
            limits,
            captured,
            captured_bytes,
            captured_hash,
        })
    }

    pub(crate) fn captured_bytes(&self) -> u64 {
        self.captured_bytes
    }

    pub(crate) fn captured_hash(&self) -> &str {
        &self.captured_hash
    }

    /// Bound actual decoded sample work before allocating the RMS window.
    pub(crate) fn work_samples(&self, fps: Fps, start: u64, duration: u32) -> Result<u64, String> {
        let clock = rve_scene::FrameRate {
            numerator: fps.numerator,
            denominator: fps.denominator,
        };
        let format = self.wav.format();
        let end = start
            .checked_add(u64::from(duration))
            .ok_or("reactive frame overflow")?;
        let first = clock
            .frame_ticks_floor(start, format.sample_rate)
            .map_err(|error| error.to_string())?
            .min(self.wav.total_samples());
        let last = clock
            .frame_ticks_floor(end, format.sample_rate)
            .map_err(|error| error.to_string())?
            .min(self.wav.total_samples());
        last.checked_sub(first)
            .and_then(|n| n.checked_mul(u64::from(format.channels)))
            .ok_or_else(|| "reactive sample work overflow".into())
    }

    /// The sole backing allocation is immutable while any reader is alive.
    pub(crate) fn verify_snapshot(&self) -> Result<(), String> {
        if self.captured.len() as u64 != self.captured_bytes {
            return Err("analysis snapshot length changed".into());
        }
        Ok(())
    }

    pub(crate) fn window(
        &mut self,
        fps: Fps,
        start: u64,
        duration: u32,
    ) -> Result<Vec<f64>, String> {
        let clock = rve_scene::FrameRate {
            numerator: fps.numerator,
            denominator: fps.denominator,
        };
        let format = self.wav.format();
        let samples = self.wav.total_samples();
        let first = clock
            .frame_ticks_floor(start, format.sample_rate)
            .map_err(|error| error.to_string())?
            .min(samples);
        self.wav
            .seek_sample(first)
            .map_err(|error| error.to_string())?;
        let mut result = Vec::new();
        result
            .try_reserve_exact(duration as usize)
            .map_err(|error| error.to_string())?;
        for local in 0..u64::from(duration) {
            let frame = start.checked_add(local).ok_or("reactive frame overflow")?;
            let next = frame.checked_add(1).ok_or("reactive frame overflow")?;
            let begin = clock
                .frame_ticks_floor(frame, format.sample_rate)
                .map_err(|error| error.to_string())?
                .min(samples);
            let end = clock
                .frame_ticks_floor(next, format.sample_rate)
                .map_err(|error| error.to_string())?
                .min(samples);
            let mut remaining = end
                .checked_sub(begin)
                .ok_or("reactive sample clock underflow")?;
            let mut sum = 0.0_f64;
            let mut count = 0_u64;
            while remaining > 0 {
                let request = usize::try_from(remaining.min(self.limits.max_block_frames as u64))
                    .map_err(|error| error.to_string())?;
                let block = self
                    .wav
                    .read_block(request)
                    .map_err(|error| error.to_string())?
                    .ok_or("analysis WAV ended unexpectedly")?;
                let frames = block.samples.len() / usize::from(format.channels);
                if frames == 0
                    || frames > request
                    || block.samples.len() % usize::from(format.channels) != 0
                {
                    return Err("invalid analysis audio block".into());
                }
                for value in block.samples {
                    if !value.is_finite() {
                        return Err("analysis audio contains a nonfinite sample".into());
                    }
                    sum += f64::from(value) * f64::from(value);
                    count += 1;
                }
                remaining -= frames as u64;
            }
            result.push(if count == 0 {
                0.0
            } else {
                (sum / count as f64).sqrt().clamp(0.0, 1.0)
            });
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn windows_use_absolute_fractional_clock_and_silence_after_eof() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "reactive-stream-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        fs::create_dir_all(&root).unwrap();
        let count = 300_u32;
        let sample = |n: u64| ((n % 41) * 200) as i16;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + count * 2).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&1000_u32.to_le_bytes());
        wav.extend_from_slice(&2000_u32.to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(count * 2).to_le_bytes());
        for n in 0..count {
            wav.extend_from_slice(&sample(u64::from(n)).to_le_bytes());
        }
        fs::write(root.join("analysis.wav"), &wav).unwrap();
        let mut source = ReactiveSource::open(&root, "analysis.wav").unwrap();
        // Later source edits cannot alter overlapping windows of the captured input.
        wav[44..].fill(0);
        fs::write(root.join("analysis.wav"), &wav).unwrap();
        let fps = Fps {
            numerator: 30000,
            denominator: 1001,
        };
        for (start, length) in [(0, 7), (4, 8), (11, 2)] {
            let actual = source.window(fps, start, length).unwrap();
            for (local, value) in actual.iter().enumerate() {
                let frame = start + local as u64;
                let begin = (frame * 1000 * 1001 / 30000).min(u64::from(count));
                let end = ((frame + 1) * 1000 * 1001 / 30000).min(u64::from(count));
                let expected = if begin == end {
                    0.0
                } else {
                    ((begin..end)
                        .map(|n| {
                            let x = f64::from(sample(n)) / 32768.0;
                            x * x
                        })
                        .sum::<f64>()
                        / (end - begin) as f64)
                        .sqrt()
                };
                assert!(
                    (value - expected).abs() < 1e-12,
                    "frame {frame}: {value} vs {expected}"
                );
            }
        }
        assert!(ReactiveSource::open(&root, "../analysis.wav").is_err());
        let mut stereo = Vec::new();
        stereo.extend_from_slice(b"RIFF");
        stereo.extend_from_slice(&(36_u32 + 80 * 4).to_le_bytes());
        stereo.extend_from_slice(b"WAVEfmt ");
        stereo.extend_from_slice(&16_u32.to_le_bytes());
        stereo.extend_from_slice(&1_u16.to_le_bytes());
        stereo.extend_from_slice(&2_u16.to_le_bytes());
        stereo.extend_from_slice(&1000_u32.to_le_bytes());
        stereo.extend_from_slice(&4000_u32.to_le_bytes());
        stereo.extend_from_slice(&4_u16.to_le_bytes());
        stereo.extend_from_slice(&16_u16.to_le_bytes());
        stereo.extend_from_slice(b"data");
        stereo.extend_from_slice(&(80_u32 * 4).to_le_bytes());
        for _ in 0..80 {
            stereo.extend_from_slice(&16384_i16.to_le_bytes());
            stereo.extend_from_slice(&0_i16.to_le_bytes());
        }
        fs::write(root.join("stereo.wav"), stereo).unwrap();
        let mut stereo_source = ReactiveSource::open(&root, "stereo.wav").unwrap();
        let values = stereo_source
            .window(
                Fps {
                    numerator: 25,
                    denominator: 1,
                },
                0,
                2,
            )
            .unwrap();
        assert!(
            values
                .iter()
                .all(|value| (*value - (0.125_f64).sqrt()).abs() < 1e-12)
        );
        #[cfg(unix)]
        {
            let outside = root.with_extension("outside.wav");
            fs::write(&outside, &wav).unwrap();
            std::os::unix::fs::symlink(&outside, root.join("escape.wav")).unwrap();
            assert!(ReactiveSource::open(&root, "escape.wav").is_err());
        }
    }
}
