//! Bounded PCM blocks and sample-domain operations, independent of scene JSON or media muxing.

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub mod analysis;
pub mod audio_report;
pub mod clock;
mod cue_map;
#[cfg(feature = "decode")]
pub mod decode;
pub mod envelope;
pub mod fx;
pub mod mix;
pub mod music;
pub mod resample;
pub mod sfx;
pub mod spectral_onset;
pub mod tempo_grid;
pub mod timeline;
pub mod transient;
pub mod wav;
pub use analysis::{
    BeatEstimate, BeatEstimator, SpectralFrame, SpectrumAnalyzer, WaveformStats, waveform,
};
pub use clock::{Rounding, SampleClock, WordCue, validate_word_cues};
#[cfg(feature = "decode")]
pub use decode::SymphoniaSource;
pub use mix::{ChannelMap, Fade, MixInput, SampleRange, TransitionFade, mix_block};
pub use resample::{BlockResampler, ResampledSource};
pub use spectral_onset::{
    SPECTRAL_ONSET_VERSION, SpectralOnset, SpectralOnsetConfig, SpectralOnsetDetector,
};
pub use timeline::{
    AudioReadSeek, TimelineAsset, TimelineLimits, TimelinePlan, TimelineReader, TimelineSource,
    TimelineTrack,
};
pub use transient::{
    FrameSuggestion, TRANSIENT_ANALYSIS_VERSION, TransientConfig, TransientDetector, TransientEvent,
};
pub use wav::{
    Pcm16Quantization, WavSink, WavSource, WavStats, export_wav, export_wav_exact,
    export_wav_exact_with_quantization, pcm16_wav_data_bytes, pcm16_wave_data_bytes,
    quantize_pcm16_sample,
};

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("invalid audio: {0}")]
    Invalid(String),
    #[error("audio resource limit: {0}")]
    Limit(String),
    #[error("audio counter overflow")]
    Overflow,
    #[error("audio operation cancelled")]
    Cancelled,
    #[error("audio I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("WAV: {0}")]
    Wav(#[from] hound::Error),
    #[error("resampling: {0}")]
    Resample(String),
    #[error("decoding: {0}")]
    Decode(String),
}

#[derive(Debug, Clone)]
pub struct AudioLimits {
    // Decoder packet budgets complement the public PCM block budget.
    pub max_decode_packet_frames: usize,
    pub max_decode_packet_bytes: usize,
    pub max_channels: u16,
    pub max_sample_rate: u32,
    pub max_block_frames: usize,
    pub max_fft_size: usize,
    pub max_input_bytes: u64,
    pub max_cues: usize,
    pub max_cue_text_bytes: usize,
}

impl Default for AudioLimits {
    fn default() -> Self {
        Self {
            max_decode_packet_frames: 65_536,
            max_decode_packet_bytes: 1_048_576,
            max_channels: 16,
            max_sample_rate: 384_000,
            max_block_frames: 16_384,
            max_fft_size: 65_536,
            max_input_bytes: 4 * 1024 * 1024 * 1024,
            max_cues: 100_000,
            max_cue_text_bytes: 1_048_576,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioFormat {
    pub fn validate(self, limits: &AudioLimits) -> Result<(), AudioError> {
        if self.sample_rate == 0
            || self.sample_rate > limits.max_sample_rate
            || self.channels == 0
            || self.channels > limits.max_channels
        {
            return Err(AudioError::Limit(
                "sample rate/channel count outside configured budgets".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PcmBlock {
    pub start_sample: u64,
    pub format: AudioFormat,
    pub samples: Vec<f32>,
}

impl PcmBlock {
    pub fn new(
        start_sample: u64,
        format: AudioFormat,
        samples: Vec<f32>,
        limits: &AudioLimits,
    ) -> Result<Self, AudioError> {
        let value = Self {
            start_sample,
            format,
            samples,
        };
        value.validate(limits)?;
        Ok(value)
    }
    pub fn frames(&self) -> usize {
        self.samples
            .len()
            .checked_div(usize::from(self.format.channels))
            .unwrap_or(0)
    }
    pub fn validate(&self, limits: &AudioLimits) -> Result<(), AudioError> {
        self.format.validate(limits)?;
        if !self
            .samples
            .len()
            .is_multiple_of(usize::from(self.format.channels))
            || self.frames() > limits.max_block_frames
        {
            return Err(AudioError::Limit(
                "interleaved block shape/frame budget invalid".into(),
            ));
        }
        if self.samples.iter().any(|sample| !sample.is_finite()) {
            return Err(AudioError::Invalid("nonfinite PCM sample".into()));
        }
        self.start_sample
            .checked_add(self.frames() as u64)
            .ok_or(AudioError::Overflow)?;
        Ok(())
    }
}

pub trait AudioSource {
    fn format(&self) -> AudioFormat;
    fn read_block(&mut self, max_frames: usize) -> Result<Option<PcmBlock>, AudioError>;
    // Sources with internal replay or multiple pulls override this to check inside their work.
    fn read_block_cancellable(
        &mut self,
        max_frames: usize,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Option<PcmBlock>, AudioError> {
        if cancelled() {
            return Err(AudioError::Cancelled);
        }
        self.read_block(max_frames)
    }
}
