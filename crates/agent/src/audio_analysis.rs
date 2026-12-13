//! Bounded, read-only analysis of the captured root audio mix.
use rve_audio::{AudioError, AudioLimits, AudioSource, BeatEstimator, SpectrumAnalyzer};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

const MAX_ANALYSIS_SAMPLES: u64 = 100_000_000;
const MAX_REPORTED_ONSETS: usize = 256;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BeatAnalysis {
    pub bpm: f64,
    /// Fraction of eligible inter-onset intervals near their median; not a probability.
    pub confidence: f64,
    pub interval_samples: u64,
    pub intervals: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AudioAnalysis {
    pub sample_rate: u32,
    pub channels: u16,
    /// Root audio timeline length in sample frames, not interleaved channel values.
    pub total_samples: u64,
    /// Number of sample frames in the analyzed prefix.
    pub analyzed_samples: u64,
    /// Whether the prefix covers the entire declared mix; not a claim of analysis accuracy.
    pub complete: bool,
    pub fft_size: usize,
    pub fft_hop_samples: usize,
    pub rms: Vec<f64>,
    pub peak: Vec<f32>,
    /// At most 256 FFT window start positions, not sample-accurate transient or beat times.
    pub onset_window_starts: Vec<u64>,
    pub onset_count: u64,
    /// Additional detected windows omitted from the bounded timestamp list.
    pub omitted_onsets: u64,
    pub beat_heuristic: Option<BeatAnalysis>,
}

pub fn analyze<S: AudioSource>(
    source: &mut S,
    total_samples: u64,
    max_samples: u64,
    fft_size: usize,
) -> Result<AudioAnalysis, AudioError> {
    analyze_cancellable(source, total_samples, max_samples, fft_size, &mut || false)
}

pub fn analyze_cancellable<S: AudioSource>(
    source: &mut S,
    total_samples: u64,
    max_samples: u64,
    fft_size: usize,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<AudioAnalysis, AudioError> {
    if max_samples == 0 || max_samples > MAX_ANALYSIS_SAMPLES {
        return Err(AudioError::Limit(
            "analysis sample budget must be 1..=100000000".into(),
        ));
    }
    let limits = AudioLimits::default();
    let format = source.format();
    format.validate(&limits)?;
    let mut fft = SpectrumAnalyzer::new(format.sample_rate, fft_size, &limits)?;
    let mut beat = BeatEstimator::new(format.sample_rate)?;
    let mut mono = Vec::with_capacity(fft_size);
    let mut onset_window_starts = Vec::new();
    let mut onset_count = 0u64;
    let mut sum_squares = vec![0.0f64; usize::from(format.channels)];
    let mut peak = vec![0.0f32; usize::from(format.channels)];
    let mut position = 0u64;
    let stop = total_samples.min(max_samples);
    let mut window_start = 0u64;
    while position < stop {
        if cancelled() {
            return Err(AudioError::Cancelled);
        }
        let requested =
            usize::try_from((stop - position).min(4096)).map_err(|_| AudioError::Overflow)?;
        let block = source
            .read_block_cancellable(requested, cancelled)?
            .ok_or_else(|| {
                AudioError::Invalid("audio source ended before declared timeline".into())
            })?;
        block.validate(&limits)?;
        if block.format != format
            || block.start_sample != position
            || block.frames() == 0
            || block.frames() > requested
        {
            return Err(AudioError::Invalid(
                "analysis source returned discontinuous or oversized PCM".into(),
            ));
        }
        for frame in block.samples.chunks_exact(usize::from(format.channels)) {
            let mut sum = 0.0f64;
            for (channel, sample) in frame.iter().enumerate() {
                let sample64 = f64::from(*sample);
                sum += sample64;
                sum_squares[channel] += sample64 * sample64;
                peak[channel] = peak[channel].max(sample.abs());
            }
            // The mono analysis signal is the arithmetic mean; channel cancellation is possible.
            mono.push((sum / f64::from(format.channels)) as f32);
            position += 1;
            if mono.len() == fft_size {
                let spectral = fft.analyze_mono(&mono, window_start)?;
                if spectral.onset {
                    beat.push_onset(window_start)?;
                    onset_count += 1;
                    if onset_window_starts.len() < MAX_REPORTED_ONSETS {
                        onset_window_starts.push(window_start);
                    }
                }
                mono.clear();
                window_start = position;
            }
        }
    }
    if cancelled() {
        return Err(AudioError::Cancelled);
    }
    if !mono.is_empty() {
        // The final incomplete window is zero-padded by SpectrumAnalyzer.
        let spectral = fft.analyze_mono(&mono, window_start)?;
        if spectral.onset {
            beat.push_onset(window_start)?;
            onset_count += 1;
            if onset_window_starts.len() < MAX_REPORTED_ONSETS {
                onset_window_starts.push(window_start);
            }
        }
    }
    let rms = sum_squares
        .into_iter()
        .map(|sum| {
            if position == 0 {
                0.0
            } else {
                (sum / position as f64).sqrt()
            }
        })
        .collect();
    Ok(AudioAnalysis {
        sample_rate: format.sample_rate,
        channels: format.channels,
        total_samples,
        analyzed_samples: position,
        complete: position == total_samples,
        fft_size,
        fft_hop_samples: fft_size,
        rms,
        peak,
        omitted_onsets: onset_count - onset_window_starts.len() as u64,
        onset_window_starts,
        onset_count,
        beat_heuristic: beat.estimate().map(|result| BeatAnalysis {
            bpm: result.bpm,
            confidence: result.confidence,
            interval_samples: result.interval_samples,
            intervals: result.intervals,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_audio::{AudioFormat, PcmBlock};

    struct Source {
        samples: Vec<f32>,
        position: usize,
        chunk: usize,
    }
    impl AudioSource for Source {
        fn format(&self) -> AudioFormat {
            AudioFormat {
                sample_rate: 48_000,
                channels: 2,
            }
        }
        fn read_block(&mut self, max: usize) -> Result<Option<PcmBlock>, AudioError> {
            if self.position == self.samples.len() / 2 {
                return Ok(None);
            }
            let count = max
                .min(self.chunk)
                .min(self.samples.len() / 2 - self.position);
            let start = self.position;
            self.position += count;
            PcmBlock::new(
                start as u64,
                self.format(),
                self.samples[start * 2..self.position * 2].to_vec(),
                &AudioLimits::default(),
            )
            .map(Some)
        }
    }
    fn source(chunk: usize) -> Source {
        // Opposite channels test that stereo RMS is retained even if mono analysis cancels.
        Source {
            samples: (0..5000).flat_map(|_| [0.5, -0.5]).collect(),
            position: 0,
            chunk,
        }
    }
    #[test]
    fn bounded_analysis_is_chunk_invariant_and_does_not_claim_unread_suffix() {
        let first = analyze(&mut source(4096), 5000, 3000, 1024).unwrap();
        let second = analyze(&mut source(73), 5000, 3000, 1024).unwrap();
        assert_eq!(
            serde_json::to_value(&first).unwrap(),
            serde_json::to_value(&second).unwrap()
        );
        assert_eq!(first.analyzed_samples, 3000);
        assert!(!first.complete);
        assert_eq!(first.rms, [0.5, 0.5]);
        assert_eq!(first.peak, [0.5, 0.5]);
        assert_eq!(first.onset_count, 0);
        assert!(first.beat_heuristic.is_none());
        assert!(analyze(&mut source(20), 6000, 6000, 1024).is_err());
        assert!(analyze(&mut source(20), 5000, 0, 1024).is_err());
        assert!(analyze(&mut source(20), 5000, 5000, 1000).is_err());
    }

    #[test]
    fn onset_report_caps_output_but_keeps_counting() {
        // Isolated impulses meet the detector's 125 ms refractory interval at 48 kHz.
        let frames = 257 * 6000 + 16;
        let mut input = Source {
            samples: vec![0.0; frames * 2],
            position: 0,
            chunk: 4096,
        };
        for index in 0..257 {
            let sample = index * 6000 + 8;
            input.samples[sample * 2] = 0.5;
            input.samples[sample * 2 + 1] = 0.5;
        }
        let report = analyze(&mut input, frames as u64, frames as u64, 16).unwrap();
        assert!(report.complete);
        assert_eq!(report.onset_count, 257);
        assert_eq!(report.onset_window_starts.len(), 256);
        assert_eq!(report.omitted_onsets, 1);
    }

    #[test]
    fn abandoned_analysis_stops_between_pcm_pulls() {
        let mut source = source(73);
        let mut checks = 0;
        let result = analyze_cancellable(&mut source, 5000, 5000, 1024, &mut || {
            checks += 1;
            checks >= 5
        });
        assert!(matches!(result, Err(AudioError::Cancelled)));
        assert!(source.position > 0 && source.position < 5000);
    }
}
