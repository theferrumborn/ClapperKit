//! Scene audio uses integer output samples and source-sample trims, never accumulated seconds.

use crate::{FrameRate, ResourceLimits, ValidationError, safe_relative_path, valid_id};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioTimeline {
    /// Output sample rate in samples per second.
    pub sample_rate: u32,
    /// Number of output audio channels.
    pub channels: u16,
    /// Declared audio files.
    pub assets: Vec<AudioAsset>,
    /// Audio placements mixed on the scene clock.
    pub tracks: Vec<AudioTrack>,
    #[serde(default)]
    /// Timed word cues in output samples.
    pub word_cues: Vec<AudioWordCue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioAsset {
    /// Audio asset identifier.
    pub id: String,
    /// Project-relative WAV file path.
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioTrack {
    /// Unique audio track identifier.
    pub id: String,
    /// ID of the source audio asset.
    pub asset: String,
    /// First scene frame of the placement, inclusive.
    pub start_frame: u64,
    /// First scene frame after the placement, exclusive.
    pub end_frame: u64,
    #[serde(default)]
    /// First source sample frame of the trim, inclusive.
    pub source_start_sample: u64,
    /// First source sample frame after the trim, exclusive; omitted uses the source end.
    pub source_end_sample: Option<u64>,
    /// Scene26 playback speed; absent means the historical unit rate.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_rate"
    )]
    #[schemars(with = "Option<FrameRate>")]
    pub playback_rate: Option<FrameRate>,
    /// Scene27 optional absolute scene-sample transition envelopes.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_transition"
    )]
    #[schemars(with = "Option<AudioTransition>")]
    pub transition: Option<AudioTransition>,
    #[serde(default = "unit_gain")]
    /// Linear amplitude multiplier.
    pub gain: f32,
    #[serde(default)]
    /// Fade-in duration in output sample frames.
    pub fade_in_samples: u64,
    #[serde(default)]
    /// Fade-out duration in output sample frames.
    pub fade_out_samples: u64,
    #[serde(default, rename = "loop")]
    /// Repeat the trimmed source within the placement.
    pub looped: bool,
    /// Output-by-source channel gain matrix.
    pub channel_map: Vec<Vec<f32>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioSampleRange {
    /// First output sample frame in the range, inclusive.
    pub start: u64,
    /// First output sample frame after the range, exclusive.
    pub end: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioTransition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional fade-in range in absolute output sample frames.
    pub fade_in: Option<AudioSampleRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional fade-out range in absolute output sample frames.
    pub fade_out: Option<AudioSampleRange>,
}

// Preserve field presence through the scene version gate, including explicit null.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AudioTrackWire {
    id: String,
    asset: String,
    start_frame: u64,
    end_frame: u64,
    #[serde(default)]
    source_start_sample: u64,
    source_end_sample: Option<u64>,
    #[serde(default)]
    playback_rate: super::Presence<Option<FrameRate>>,
    #[serde(default)]
    transition: super::Presence<Option<AudioTransition>>,
    #[serde(default = "unit_gain")]
    gain: f32,
    #[serde(default)]
    fade_in_samples: u64,
    #[serde(default)]
    fade_out_samples: u64,
    #[serde(default, rename = "loop")]
    looped: bool,
    channel_map: Vec<Vec<f32>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AudioTimelineWire {
    sample_rate: u32,
    channels: u16,
    assets: Vec<AudioAsset>,
    tracks: Vec<AudioTrackWire>,
    #[serde(default)]
    word_cues: Vec<AudioWordCue>,
}
impl AudioTimelineWire {
    pub(super) fn into_timeline(self, version: u32) -> Result<AudioTimeline, String> {
        let tracks = self
            .tracks
            .into_iter()
            .map(|track| {
                if version < 26 && track.playback_rate.present() {
                    return Err(
                        "audio track playback_rate requires schema v26, including null".into(),
                    );
                }
                if version < 27 && track.transition.present() {
                    return Err("audio track transition requires schema v27, including null".into());
                }
                Ok(AudioTrack {
                    id: track.id,
                    asset: track.asset,
                    start_frame: track.start_frame,
                    end_frame: track.end_frame,
                    source_start_sample: track.source_start_sample,
                    source_end_sample: track.source_end_sample,
                    playback_rate: track.playback_rate.into_value(),
                    transition: track.transition.into_value(),
                    gain: track.gain,
                    fade_in_samples: track.fade_in_samples,
                    fade_out_samples: track.fade_out_samples,
                    looped: track.looped,
                    channel_map: track.channel_map,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(AudioTimeline {
            sample_rate: self.sample_rate,
            channels: self.channels,
            assets: self.assets,
            tracks,
            word_cues: self.word_cues,
        })
    }
}

fn unit_gain() -> f32 {
    1.0
}

fn deserialize_present_rate<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<FrameRate>, D::Error> {
    // Standalone track edits used to reject this key; do not silently erase an explicit null.
    FrameRate::deserialize(deserializer).map(Some)
}

fn deserialize_present_transition<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<AudioTransition>, D::Error> {
    // Standalone edits may not silently erase a field absent from older schemas.
    AudioTransition::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioWordCue {
    /// Cue text associated with the word or phrase.
    pub text: String,
    /// First output sample frame of the cue, inclusive.
    pub start_sample: u64,
    /// First output sample frame after the cue, exclusive.
    pub end_sample: u64,
}

impl AudioTimeline {
    pub fn total_samples(&self, fps: FrameRate, duration_frames: u64) -> Result<u64, String> {
        fps.frame_ticks_floor(duration_frames, self.sample_rate)
            .map_err(|error| error.to_string())
    }

    pub(super) fn validation_errors(
        &self,
        fps: FrameRate,
        duration: u64,
        limits: &ResourceLimits,
    ) -> Vec<ValidationError> {
        let mut errors = Vec::new();
        let mut fail = |path: String, message: &str| {
            errors.push(ValidationError {
                path,
                message: message.into(),
            })
        };
        if self.sample_rate == 0 || self.sample_rate > 384_000 || !(1..=2).contains(&self.channels)
        {
            fail(
                "audio".into(),
                "audio output needs 1–2 channels and a sample rate in 1..=384000",
            );
        }
        if self.assets.len() > limits.max_audio_assets
            || self.tracks.len() > limits.max_audio_tracks
            || self.word_cues.len() > limits.max_audio_cues
        {
            fail(
                "audio".into(),
                "audio asset/track/cue collection exceeds resource budget",
            );
            return errors;
        }
        let total = match self.total_samples(fps, duration) {
            Ok(total) if total > 0 => total,
            _ => {
                fail(
                    "audio.sample_rate".into(),
                    "scene duration cannot be represented as a positive u64 audio sample-frame count",
                );
                return errors;
            }
        };
        let mut assets = BTreeSet::new();
        for (index, asset) in self.assets.iter().enumerate() {
            if !valid_id(&asset.id) || !assets.insert(asset.id.as_str()) {
                fail(
                    format!("audio.assets[{index}].id"),
                    "audio asset ID must be valid and unique",
                );
            }
            if !safe_relative_path(&asset.path) {
                fail(
                    format!("audio.assets[{index}].path"),
                    "audio asset path must be safe and project-relative",
                );
            }
        }
        let mut ids = BTreeSet::new();
        let mut events = Vec::new();
        for (index, track) in self.tracks.iter().enumerate() {
            let path = format!("audio.tracks[{index}]");
            if let Some(transition) = track.transition {
                for (name, range) in [
                    ("fade_in", transition.fade_in),
                    ("fade_out", transition.fade_out),
                ] {
                    if range.is_some_and(|range| range.start >= range.end || range.end > total) {
                        fail(
                            format!("{path}.transition.{name}"),
                            "transition must be a nonempty sample window within the scene",
                        );
                    }
                }
            }
            if track
                .playback_rate
                .is_some_and(|rate| rate.validate().is_err())
            {
                fail(
                    format!("{path}.playback_rate"),
                    "playback rate must be positive",
                );
            }
            if !valid_id(&track.id) || !ids.insert(track.id.as_str()) {
                fail(
                    format!("{path}.id"),
                    "audio track ID must be valid and unique",
                );
            }
            if !assets.contains(track.asset.as_str()) {
                fail(format!("{path}.asset"), "unknown audio asset ID");
            }
            if track.start_frame >= track.end_frame || track.end_frame > duration {
                fail(
                    format!("{path}.start_frame"),
                    "track frame window must be nonempty and inside the scene",
                );
            } else {
                match (
                    fps.frame_ticks_floor(track.start_frame, self.sample_rate),
                    fps.frame_ticks_floor(track.end_frame, self.sample_rate),
                ) {
                    (Ok(start), Ok(end)) if start < end => {
                        // Use the same independently rounded frame boundaries as the
                        // audio timeline, including alternating NTSC sample lengths.
                        let length = end - start;
                        if track.fade_in_samples > length {
                            fail(
                                format!("{path}.fade_in_samples"),
                                "fade length cannot exceed the track's output sample interval",
                            );
                        }
                        if track.fade_out_samples > length {
                            fail(
                                format!("{path}.fade_out_samples"),
                                "fade length cannot exceed the track's output sample interval",
                            );
                        }
                        events.push((start, 1i32));
                        events.push((end, -1i32));
                    }
                    _ => fail(
                        format!("{path}.end_frame"),
                        "track window must span at least one representable output sample",
                    ),
                }
            }
            if track
                .source_end_sample
                .is_some_and(|end| end <= track.source_start_sample)
            {
                fail(
                    format!("{path}.source_end_sample"),
                    "source trim must be nonempty; actual WAV bounds are checked at admission",
                );
            }
            if !track.gain.is_finite() || track.gain.abs() > 16.0 {
                fail(
                    format!("{path}.gain"),
                    "finite gain with absolute value <=16 required",
                );
            }
            if track.channel_map.len() != usize::from(self.channels)
                || track.channel_map.iter().any(|row| {
                    row.is_empty()
                        || row.len() > 16
                        || row
                            .iter()
                            .any(|value| !value.is_finite() || value.abs() > 16.0)
                })
                || track
                    .channel_map
                    .windows(2)
                    .any(|rows| rows[0].len() != rows[1].len())
            {
                fail(
                    format!("{path}.channel_map"),
                    "matrix must be output channels × 1..=16 source channels with finite weights <=16 in magnitude",
                );
            }
        }
        // End events precede starts, so adjacent half-open tracks do not consume a joint work slot.
        events.sort_unstable();
        let mut active = 0i32;
        for (_, change) in events {
            active += change;
            if active.max(0) as usize > limits.max_active_audio_tracks {
                fail(
                    "audio.tracks".into(),
                    "peak active audio tracks exceeds resource budget",
                );
                break;
            }
        }
        let mut last_end = 0;
        let mut text_bytes = 0usize;
        for (index, cue) in self.word_cues.iter().enumerate() {
            text_bytes = text_bytes.saturating_add(cue.text.len());
            if cue.text.trim().is_empty()
                || cue.text.len() > 1024
                || cue.start_sample < last_end
                || cue.start_sample >= cue.end_sample
                || cue.end_sample > total
            {
                fail(
                    format!("audio.word_cues[{index}]"),
                    "word cues need nonblank UTF-8 and ordered nonoverlapping positive sample intervals inside the scene",
                );
            }
            last_end = cue.end_sample;
        }
        if text_bytes > limits.max_text_bytes {
            fail(
                "audio.word_cues".into(),
                "word cue UTF-8 text exceeds resource budget",
            );
        }
        errors
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fade_limits_use_each_fractional_frame_boundary() {
        let fps = FrameRate::new(30_000, 1001).unwrap();
        let mut audio = AudioTimeline {
            sample_rate: 48_000,
            channels: 1,
            assets: vec![AudioAsset {
                id: "a".into(),
                path: "audio.wav".into(),
            }],
            tracks: vec![AudioTrack {
                id: "t".into(),
                asset: "a".into(),
                start_frame: 0,
                end_frame: 1,
                source_start_sample: 0,
                source_end_sample: None,
                playback_rate: None,
                transition: None,
                gain: 1.0,
                fade_in_samples: 1601,
                fade_out_samples: 1601,
                looped: false,
                channel_map: vec![vec![1.0]],
            }],
            word_cues: vec![],
        };
        let limits = ResourceLimits::default();
        assert!(audio.validation_errors(fps, 3, &limits).is_empty());
        audio.tracks[0].fade_in_samples = 1602;
        assert!(
            audio
                .validation_errors(fps, 3, &limits)
                .iter()
                .any(|e| { e.path == "audio.tracks[0].fade_in_samples" })
        );
        // The next one-frame interval is 1602 samples, not a rounded constant.
        audio.tracks[0].start_frame = 1;
        audio.tracks[0].end_frame = 2;
        audio.tracks[0].fade_in_samples = 1602;
        audio.tracks[0].fade_out_samples = 1602;
        assert!(audio.validation_errors(fps, 3, &limits).is_empty());
        audio.tracks[0].fade_in_samples = 1603;
        audio.tracks[0].fade_out_samples = 1603;
        let errors = audio.validation_errors(fps, 3, &limits);
        assert!(
            errors
                .iter()
                .any(|e| e.path == "audio.tracks[0].fade_in_samples")
        );
        assert!(
            errors
                .iter()
                .any(|e| e.path == "audio.tracks[0].fade_out_samples")
        );
    }
}
