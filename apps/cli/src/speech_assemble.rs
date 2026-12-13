//! Assemble recorded dialogue takes and sample-accurate cue timings.
use clap::Args;
use rve_audio::{
    AudioError, AudioFormat, AudioLimits, AudioSource, Pcm16Quantization, PcmBlock, WavSource,
    export_wav_exact_with_quantization,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    error::Error,
    fs::File,
    io::{BufReader, Read},
    path::PathBuf,
    sync::atomic::AtomicBool,
};

#[derive(Args)]
pub struct SpeechAssemble {
    /// UTF-8 JSON manifest with relative WAV or PCM16LE paths and per-take pauses in milliseconds.
    pub manifest: PathBuf,
    /// New PCM16 WAV destination; existing files are never replaced.
    #[arg(long)]
    pub output: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    takes: Vec<Take>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Take {
    speaker: String,
    voice: String,
    text: String,
    wav: Option<String>,
    pcm16le: Option<RawTake>,
    #[serde(default)]
    pause_before_ms: u32,
    #[serde(default)]
    pause_after_ms: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTake {
    path: String,
    sample_rate: u32,
    channels: u16,
}

struct RawSource {
    file: File,
    format: AudioFormat,
    remaining: u64,
    position: u64,
    limits: AudioLimits,
}

impl AudioSource for RawSource {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn read_block(&mut self, max_frames: usize) -> Result<Option<PcmBlock>, AudioError> {
        if self.remaining == 0 {
            return Ok(None);
        }
        let frames = self.remaining.min(max_frames as u64) as usize;
        let mut bytes = vec![0; frames * usize::from(self.format.channels) * 2];
        self.file.read_exact(&mut bytes)?;
        // PCM16 conversion is exact in f32, including the -32768 endpoint.
        let samples = bytes
            .chunks_exact(2)
            .map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0)
            .collect();
        let block = PcmBlock::new(self.position, self.format, samples, &self.limits)?;
        self.remaining -= frames as u64;
        self.position += frames as u64;
        Ok(Some(block))
    }
}

enum Segment {
    Silence(u64),
    Take {
        source: Box<dyn AudioSource>,
        remaining: u64,
    },
}

struct Dialogue {
    format: AudioFormat,
    segments: std::collections::VecDeque<Segment>,
    hasher: blake3::Hasher,
    fingerprints: Vec<blake3::Hash>,
    position: u64,
    limits: AudioLimits,
}

impl AudioSource for Dialogue {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn read_block(&mut self, max_frames: usize) -> Result<Option<PcmBlock>, AudioError> {
        // Each emitted block uses the destination clock, even across take boundaries.
        loop {
            let Some(segment) = self.segments.front_mut() else {
                return Ok(None);
            };
            match segment {
                Segment::Silence(remaining) => {
                    if *remaining == 0 {
                        self.segments.pop_front();
                        continue;
                    }
                    let count = (*remaining).min(max_frames as u64) as usize;
                    *remaining -= count as u64;
                    let samples = vec![0.0; count * usize::from(self.format.channels)];
                    let block = PcmBlock::new(self.position, self.format, samples, &self.limits)?;
                    self.position += count as u64;
                    return Ok(Some(block));
                }
                Segment::Take { source, remaining } => {
                    if let Some(mut block) = source.read_block(max_frames)? {
                        // Hash decoded samples in a defined byte order. Pauses belong to the edit,
                        // so moving this recording leaves its alignment fingerprint unchanged.
                        for samples in block.samples.chunks(256) {
                            let mut bytes = [0; 1024];
                            for (sample, dst) in samples.iter().zip(bytes.chunks_exact_mut(4)) {
                                dst.copy_from_slice(&sample.to_le_bytes());
                            }
                            self.hasher.update(&bytes[..samples.len() * 4]);
                        }
                        *remaining -= block.frames() as u64;
                        if *remaining == 0 {
                            self.fingerprints.push(self.hasher.finalize());
                            self.hasher.reset();
                        }
                        block.start_sample = self.position;
                        self.position += block.frames() as u64;
                        return Ok(Some(block));
                    }
                    self.segments.pop_front();
                }
            }
        }
    }
}

// Both assembly and line revision use the same admission and sample-clock rules.
fn prepare(
    manifest: &Manifest,
    root: &std::path::Path,
) -> Result<(Dialogue, u64, Vec<Value>), Box<dyn Error>> {
    if manifest.version != 1 || manifest.takes.is_empty() || manifest.takes.len() > 1024 {
        return Err("manifest requires version 1 and 1..=1024 takes".into());
    }
    let limits = AudioLimits::default();
    let mut format = None;
    let mut segments = std::collections::VecDeque::new();
    let mut cues = Vec::new();
    let mut position = 0_u64;
    for take in &manifest.takes {
        if take.speaker.trim().is_empty()
            || take.voice.trim().is_empty()
            || take.text.trim().is_empty()
            || take.speaker.len() > 256
            || take.voice.len() > 256
            || take.text.len() > 4096
            || take.pause_before_ms > 300_000
            || take.pause_after_ms > 300_000
        {
            return Err("invalid speaker, voice, text, pause or relative WAV path".into());
        }
        let (relative, raw) = match (&take.wav, &take.pcm16le) {
            (Some(path), None) => (path, None),
            (None, Some(raw)) => (&raw.path, Some(raw)),
            _ => return Err("each take needs exactly one of wav or pcm16le".into()),
        };
        if !rve_scene::safe_relative_path(relative) {
            return Err("take path must be relative and stay inside the manifest directory".into());
        }
        let path = root.join(relative).canonicalize()?;
        if !path.starts_with(root) {
            return Err("take path resolves outside the manifest directory".into());
        }
        let file = crate::dialogue_cut::open_audio(&path)?;
        let (source, current, take_frames): (Box<dyn AudioSource>, AudioFormat, u64) =
            if let Some(raw) = raw {
                let format = AudioFormat {
                    sample_rate: raw.sample_rate,
                    channels: raw.channels,
                };
                format.validate(&limits)?;
                let bytes = file.metadata()?.len();
                let frame_bytes = u64::from(raw.channels) * 2;
                if bytes == 0 || bytes % frame_bytes != 0 {
                    return Err(
                        "PCM16LE take must contain a whole number of nonempty sample frames".into(),
                    );
                }
                let frames = bytes / frame_bytes;
                (
                    Box::new(RawSource {
                        file,
                        format,
                        remaining: frames,
                        position: 0,
                        limits: limits.clone(),
                    }),
                    format,
                    frames,
                )
            } else {
                let source = WavSource::new(BufReader::new(file), &limits)?;
                let current = source.format();
                let frames = source.total_samples();
                (Box::new(source), current, frames)
            };
        if take_frames == 0 {
            return Err("a take may not be empty".into());
        }
        if format.is_some_and(|previous| previous != current) {
            return Err("all takes must share sample rate and channel count".into());
        }
        format = Some(current);
        let pause = |ms: u32| u64::from(ms) * u64::from(current.sample_rate) / 1000;
        let before = pause(take.pause_before_ms);
        let after = pause(take.pause_after_ms);
        let start = position
            .checked_add(before)
            .ok_or("sample clock overflow")?;
        let end = start
            .checked_add(take_frames)
            .ok_or("sample clock overflow")?;
        position = end.checked_add(after).ok_or("sample clock overflow")?;
        cues.push(json!({
            "speaker": take.speaker, "voice": take.voice, "text": take.text,
            "source": relative, "start_sample": start, "end_sample": end,
            "start": start as f64 / f64::from(current.sample_rate),
            "end": end as f64 / f64::from(current.sample_rate)
        }));
        segments.push_back(Segment::Silence(before));
        segments.push_back(Segment::Take {
            source,
            remaining: take_frames,
        });
        segments.push_back(Segment::Silence(after));
    }
    let format = format.ok_or("no takes")?;
    let dialogue = Dialogue {
        format,
        segments,
        hasher: blake3::Hasher::new_derive_key("RustVideo take alignment samples v1"),
        fingerprints: Vec::with_capacity(cues.len()),
        position: 0,
        limits: limits.clone(),
    };
    Ok((dialogue, position, cues))
}

// Metadata checks do not decode or publish a new audio file.
pub(super) fn inspect_manifest(
    document: &Value,
    root: &std::path::Path,
) -> Result<(AudioFormat, u64, Vec<Value>), Box<dyn Error>> {
    let manifest: Manifest = serde_json::from_value(document.clone())?;
    let (dialogue, position, cues) = prepare(&manifest, root)?;
    Ok((dialogue.format, position, cues))
}

pub fn run(args: SpeechAssemble) -> Result<Value, Box<dyn Error>> {
    let manifest: Manifest =
        serde_json::from_slice(&crate::read_bounded_file(&args.manifest, 1024 * 1024)?)?;
    let root = args
        .manifest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."))
        .canonicalize()?;
    let (mut dialogue, position, mut cues) = prepare(&manifest, &root)?;
    let format = dialogue.format;
    let limits = AudioLimits::default();
    export_wav_exact_with_quantization(
        &args.output,
        &mut dialogue,
        position,
        4096,
        &AtomicBool::new(false),
        &limits,
        Pcm16Quantization::ExactCodes,
    )?;
    for (cue, samples) in cues.iter_mut().zip(dialogue.fingerprints) {
        // Include the playback clock and channel layout as well as the recorded waveform.
        let mut identity = blake3::Hasher::new_derive_key("RustVideo take alignment v1");
        identity.update(&format.sample_rate.to_le_bytes());
        identity.update(&format.channels.to_le_bytes());
        identity.update(samples.as_bytes());
        cue["take_blake3"] = json!(identity.finalize().to_hex().as_str());
    }
    Ok(json!({
        "output": args.output, "sample_rate": format.sample_rate, "channels": format.channels,
        "sample_frames": position, "cues": cues,
        "scope": "Authored take spans, including silence present within each source recording."
    }))
}
