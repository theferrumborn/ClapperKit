//! Independently authored synthesis, sample fades, resampling and streaming analysis demonstration.
use rve_audio::*;
use rve_core::FrameRate;
use serde_json::json;
use std::{fs, io::Write, path::PathBuf, sync::atomic::AtomicBool};

struct Original {
    next: u64,
    limits: AudioLimits,
}
impl AudioSource for Original {
    fn format(&self) -> AudioFormat {
        AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        }
    }
    fn read_block(&mut self, max: usize) -> Result<Option<PcmBlock>, AudioError> {
        if self.next == 480_000 {
            return Ok(None);
        }
        let frames = max.min((480_000 - self.next) as usize);
        let mono = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        };
        let samples = (self.next..self.next + frames as u64)
            .map(|sample| {
                let t = sample as f64 / 48_000.0;
                let attack = (sample % 24_000) as f64 / 48_000.0;
                (0.12 * libm::sin(std::f64::consts::TAU * 440.0 * t)
                    + 0.5
                        * libm::exp(-attack * 95.0)
                        * libm::sin(std::f64::consts::TAU * 2100.0 * t)) as f32
            })
            .collect();
        let block = PcmBlock::new(self.next, mono, samples, &self.limits)?;
        let map = ChannelMap {
            weights: vec![vec![1.0], vec![0.7]],
        };
        let fade = Fade {
            start_sample: 0,
            end_sample: 480_000,
            fade_in_samples: 2400,
            fade_out_samples: 4800,
        };
        let mixed = mix_block(
            self.format(),
            self.next,
            frames,
            &[MixInput {
                block: &block,
                gain: 1.0,
                fade,
                channel_map: &map,
            }],
            &self.limits,
        )?;
        self.next += frames as u64;
        Ok(Some(mixed))
    }
}
struct Analyzed<S: AudioSource> {
    source: S,
    fft: SpectrumAnalyzer,
    beat: BeatEstimator,
    mono: Vec<f32>,
    window_start: u64,
    frames: u64,
    square: [f64; 2],
    peak: [f32; 2],
    onsets: Vec<u64>,
    limits: AudioLimits,
}
impl<S: AudioSource> Analyzed<S> {
    fn analyze_window(&mut self) -> Result<(), AudioError> {
        let spectrum = self.fft.analyze_mono(&self.mono, self.window_start)?;
        if spectrum.onset {
            self.beat.push_onset(spectrum.start_sample)?;
            self.onsets.push(spectrum.start_sample);
        }
        self.window_start += self.mono.len() as u64;
        self.mono.clear();
        Ok(())
    }
}
impl<S: AudioSource> AudioSource for Analyzed<S> {
    fn format(&self) -> AudioFormat {
        self.source.format()
    }
    fn read_block(&mut self, max: usize) -> Result<Option<PcmBlock>, AudioError> {
        let Some(block) = self.source.read_block(max)? else {
            if !self.mono.is_empty() {
                self.analyze_window()?;
            }
            return Ok(None);
        };
        let stats = waveform(&block, &self.limits)?;
        for channel in 0..2 {
            self.square[channel] += stats.rms[channel].powi(2) * stats.frames as f64;
            self.peak[channel] = self.peak[channel].max(stats.peak[channel]);
        }
        self.frames += block.frames() as u64;
        // Fixed windows prevent output block boundaries from changing the novelty calculation.
        for frame in block.samples.chunks_exact(2) {
            self.mono.push((frame[0] + frame[1]) * 0.5);
            if self.mono.len() == 1024 {
                self.analyze_window()?;
            }
        }
        Ok(Some(block))
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: original_audio OUTPUT_DIRECTORY (new directory)")?,
    );
    fs::create_dir(&directory)?;
    let limits = AudioLimits::default();
    let source = ResampledSource::new(
        Original {
            next: 0,
            limits: limits.clone(),
        },
        44_100,
        1024,
        &limits,
    )?;
    let delay = source.startup_delay_samples();
    let mut analyzed = Analyzed {
        source,
        fft: SpectrumAnalyzer::new(44_100, 1024, &limits)?,
        beat: BeatEstimator::new(44_100)?,
        mono: Vec::with_capacity(1024),
        window_start: 0,
        frames: 0,
        square: [0.0; 2],
        peak: [0.0; 2],
        onsets: vec![],
        limits: limits.clone(),
    };
    let stats = export_wav(
        &directory.join("original-10s.wav"),
        &mut analyzed,
        777,
        &AtomicBool::new(false),
        &limits,
    )?;
    assert_eq!(stats.sample_frames, 441_000);
    // Read the complete published file through an independent pull source, without retaining PCM.
    let mut verify = WavSource::new(fs::File::open(directory.join("original-10s.wav"))?, &limits)?;
    let mut verified = 0u64;
    while let Some(block) = verify.read_block(4093)? {
        assert_eq!(block.start_sample, verified);
        verified += block.frames() as u64;
    }
    assert_eq!(verified, 441_000);
    #[cfg(feature = "decode")]
    let symphonia_verified = {
        let mut verify = SymphoniaSource::open(&directory.join("original-10s.wav"), &limits)?;
        let mut count = 0;
        while let Some(block) = verify.read_block(4093)? {
            assert_eq!(block.start_sample, count);
            count += block.frames() as u64;
        }
        assert_eq!(count, 441_000);
        Some(count)
    };
    #[cfg(not(feature = "decode"))]
    let symphonia_verified: Option<u64> = None;
    let words = [
        "Ses",
        "örnekleri",
        "tam",
        "sayılarla",
        "zamana",
        "bağlanır.",
    ];
    let cues: Vec<_> = words
        .iter()
        .enumerate()
        .map(|(index, text)| WordCue {
            text: (*text).into(),
            start_sample: index as u64 * 66_150,
            end_sample: index as u64 * 66_150 + 44_100,
        })
        .collect();
    validate_word_cues(&cues, 441_000, &limits)?;
    let fps = FrameRate {
        numerator: 60_000,
        denominator: 1001,
    };
    let report = json!({"authorship":"original mathematical synthesis; manually authored Turkish cues", "wav":stats,"source_sample_frames":480_000,"source_sample_rate":48_000,"resampling_startup_delay_removed_output_samples":delay,"rms":analyzed.square.map(|value|libm::sqrt(value/analyzed.frames as f64)),"peak":analyzed.peak,"onset_window_starts":analyzed.onsets,"beat_heuristic":analyzed.beat.estimate(),"designed_click_bpm":120,"fft_size":1024,"cue_authority":"manual, not speech recognition","word_cues":cues,"fractional_fps":{"numerator":60000,"denominator":1001,"frame_600_sample_floor":SampleClock::new(44_100)?.frame_to_sample(fps,600,Rounding::Floor)?},"audio_video_muxed":false,"hound_verified_sample_frames":verified,"symphonia_verified_sample_frames":symphonia_verified});
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join("analysis.json"))?;
    file.write_all(&serde_json::to_vec_pretty(&report)?)?;
    file.sync_all()?;
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}
