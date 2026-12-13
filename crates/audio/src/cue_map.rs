//! Exact metadata projection through a track's source trim, loop and sample-rate conversion.
use crate::{AudioError, AudioLimits, TimelineTrack, WordCue, validate_word_cues};

pub(crate) fn map_track_cues(
    track: &TimelineTrack,
    source_rate: u32,
    source_total: u64,
    output_rate: u32,
    cues: &[WordCue],
    limits: &AudioLimits,
) -> Result<Vec<WordCue>, AudioError> {
    validate_word_cues(cues, source_total, limits)?;
    let source_end = track.source_end_sample.unwrap_or(source_total);
    let length = source_end
        .checked_sub(track.source_start_sample)
        .filter(|length| *length != 0)
        .ok_or_else(|| {
            AudioError::Invalid("cue projection requires a positive source trim".into())
        })?;
    let duration = track
        .end_sample
        .checked_sub(track.start_sample)
        .filter(|duration| *duration != 0)
        .ok_or_else(|| {
            AudioError::Invalid("cue projection requires a positive track interval".into())
        })?;
    if source_rate == 0 || output_rate == 0 || source_end > source_total {
        return Err(AudioError::Invalid(
            "cue projection rate or source bounds invalid".into(),
        ));
    }
    track
        .playback_rate
        .validate()
        .map_err(|error| AudioError::Invalid(error.to_string()))?;
    // The same exact source-to-output ratio drives both the FFT and word boundaries.
    let source_clock = u128::from(source_rate) * u128::from(track.playback_rate.numerator);
    let output_clock = u128::from(output_rate) * u128::from(track.playback_rate.denominator);
    // A finite source flushes to the resampler's nearest-rounded length; later
    // track samples are silence padding and must not inherit word metadata.
    let duration = if track.looped {
        duration
    } else {
        let numerator = u128::from(length) * output_clock;
        let quotient = numerator / source_clock;
        let remainder = numerator % source_clock;
        let rounded = quotient + u128::from(remainder >= source_clock - remainder);
        // Clamp before narrowing: a valid short track may have an enormous finite source.
        duration.min(u64::try_from(rounded).unwrap_or(u64::MAX))
    };
    let selected: Vec<_> = cues
        .iter()
        .filter(|cue| cue.start_sample < source_end && cue.end_sample > track.source_start_sample)
        .collect();
    if selected.is_empty() {
        return Ok(Vec::new());
    }
    let needed = (u128::from(duration) * source_clock).div_ceil(output_clock);
    let repeats = if track.looped {
        needed.div_ceil(u128::from(length))
    } else {
        1
    };
    // Candidate visits are bounded before traversing an arbitrarily long looped
    // timeline, even if downsampling would collapse many tiny cue intervals.
    if repeats
        .checked_mul(selected.len() as u128)
        .is_none_or(|count| count > limits.max_cues as u128)
    {
        return Err(AudioError::Limit(
            "cue projection candidate budget exceeded".into(),
        ));
    }
    let scale = |position: u128| {
        position
            .checked_mul(output_clock)
            .map(|value| value.div_ceil(source_clock).min(u128::from(duration)))
            .ok_or(AudioError::Overflow)
    };
    let mut result = Vec::new();
    let mut bytes = 0usize;
    for repeat in 0..repeats {
        let base = repeat
            .checked_mul(u128::from(length))
            .ok_or(AudioError::Overflow)?;
        for cue in &selected {
            let start = base
                + u128::from(
                    cue.start_sample.max(track.source_start_sample) - track.source_start_sample,
                );
            let end = base + u128::from(cue.end_sample.min(source_end) - track.source_start_sample);
            let start = scale(start)?;
            let end = scale(end)?;
            if start == end {
                continue;
            }
            bytes = bytes
                .checked_add(cue.text.len())
                .ok_or(AudioError::Overflow)?;
            if bytes > limits.max_cue_text_bytes {
                return Err(AudioError::Limit(
                    "projected cue UTF-8 budget exceeded".into(),
                ));
            }
            // Narrow only after the local boundary is clipped to the admitted
            // u64 track duration; the absolute track offset stays integer.
            result.push(WordCue {
                text: cue.text.clone(),
                start_sample: track
                    .start_sample
                    .checked_add(u64::try_from(start).map_err(|_| AudioError::Overflow)?)
                    .ok_or(AudioError::Overflow)?,
                end_sample: track
                    .start_sample
                    .checked_add(u64::try_from(end).map_err(|_| AudioError::Overflow)?)
                    .ok_or(AudioError::Overflow)?,
            });
        }
    }
    validate_word_cues(&result, track.end_sample, limits)?;
    Ok(result)
}
