//! Bounded alternative tempo-grid hypotheses from approximate onset times.
//!
//! This reports competing periodic explanations, not musical beat certainty.
use crate::AudioError;
use serde::Serialize;
use std::{cmp::Ordering, collections::BTreeSet};

const MAX_ONSETS: usize = 64;
const MAX_HYPOTHESES: usize = 8;
const MAX_GRID_POSITIONS: usize = 4096;
const LOCAL_WINDOW_ONSETS: usize = 32;
const LOCAL_WINDOW_STEP: usize = 16;
const MIN_LOCAL_ONSETS: usize = 8;
const MAX_LOCAL_WINDOWS: usize = 64;
const MAX_LOCAL_INPUTS: usize = 16_384;

/// A bounded prefix of a periodic grid in a half-open sample interval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TempoGridPositions {
    pub total_positions: u64,
    pub truncated: bool,
    pub samples: Vec<u64>,
}

/// Project a hypothesis into `[start_sample, end_sample)` without extrapolating
/// past the caller's chosen interval. Positions are suggestions, not beat proof.
pub fn tempo_grid_positions(
    anchor_sample: u64,
    interval_samples: u64,
    start_sample: u64,
    end_sample: u64,
    max_positions: usize,
) -> Result<TempoGridPositions, AudioError> {
    if interval_samples == 0
        || start_sample > end_sample
        || !(1..=MAX_GRID_POSITIONS).contains(&max_positions)
    {
        return Err(AudioError::Invalid(
            "invalid tempo grid interval, range or position budget".into(),
        ));
    }
    // u128 prevents overflow when a distant anchor is reduced modulo a large period.
    let period = u128::from(interval_samples);
    let offset =
        (u128::from(anchor_sample) % period + period - u128::from(start_sample) % period) % period;
    let first = u128::from(start_sample) + offset;
    let end = u128::from(end_sample);
    let total = if first >= end {
        0
    } else {
        (end - 1 - first) / period + 1
    };
    let total_positions = u64::try_from(total).map_err(|_| AudioError::Overflow)?;
    let count = total_positions.min(max_positions as u64) as usize;
    let mut samples = Vec::with_capacity(count);
    for index in 0..count {
        samples
            .push(u64::try_from(first + index as u128 * period).map_err(|_| AudioError::Overflow)?);
    }
    Ok(TempoGridPositions {
        total_positions,
        truncated: total_positions > count as u64,
        samples,
    })
}

/// A periodic explanation of approximate onset samples; values are not probabilities.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TempoGridHypothesis {
    pub interval_samples: u64,
    pub bpm: f64,
    pub anchor_sample: u64,
    pub matched_onsets: usize,
    pub missed_grid_positions: u64,
    pub residual_samples: u64,
}

/// An observed local span and competing periodic explanations of its onsets.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocalTempoWindow {
    pub onset_start_index: usize,
    pub onset_end_index_exclusive: usize,
    pub start_sample: u64,
    pub last_onset_sample: u64,
    pub hypotheses: Vec<TempoGridHypothesis>,
}

/// A bounded page of overlapping local windows; candidates are not beat labels.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocalTempoPage {
    pub windows: Vec<LocalTempoWindow>,
    pub next_onset_index: Option<usize>,
}

/// Analyze a page of overlapping 32-onset windows, advancing by 16 onsets.
///
/// Candidate ranking is local and may choose an incorrect tempo or octave;
/// empty candidates and an input/output cutoff must be reported by the caller.
/// Reuse `next_onset_index` to inspect later windows without skipping overlaps.
pub fn local_tempo_windows_cancellable(
    sample_rate: u32,
    onsets: &[u64],
    start_index: usize,
    max_windows: usize,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<LocalTempoPage, AudioError> {
    if cancelled() {
        return Err(AudioError::Cancelled);
    }
    if !(1_000..=384_000).contains(&sample_rate)
        || onsets.len() > MAX_LOCAL_INPUTS
        || start_index > onsets.len()
        || !(1..=MAX_LOCAL_WINDOWS).contains(&max_windows)
        || onsets.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(AudioError::Invalid(
            "invalid local tempo window input".into(),
        ));
    }
    let mut windows = Vec::with_capacity(max_windows);
    let mut index = start_index;
    while onsets.len().saturating_sub(index) >= MIN_LOCAL_ONSETS && windows.len() < max_windows {
        let end = index.saturating_add(LOCAL_WINDOW_ONSETS).min(onsets.len());
        let selected = &onsets[index..end];
        // Each local fit has a fixed small work bound and its own cancellation checks.
        let hypotheses = tempo_grid_hypotheses_cancellable(sample_rate, selected, cancelled)?;
        windows.push(LocalTempoWindow {
            onset_start_index: index,
            onset_end_index_exclusive: end,
            start_sample: selected[0],
            last_onset_sample: selected[selected.len() - 1],
            hypotheses,
        });
        index += LOCAL_WINDOW_STEP;
    }
    let next_onset_index =
        (onsets.len().saturating_sub(index) >= MIN_LOCAL_ONSETS).then_some(index);
    Ok(LocalTempoPage {
        windows,
        next_onset_index,
    })
}

fn better(a: &TempoGridHypothesis, b: &TempoGridHypothesis) -> Ordering {
    // Prefer support, then occupied-grid fraction, then average timing residual.
    let a_span = u128::from(a.missed_grid_positions) + a.matched_onsets as u128;
    let b_span = u128::from(b.missed_grid_positions) + b.matched_onsets as u128;
    a.matched_onsets
        .cmp(&b.matched_onsets)
        .then_with(|| {
            ((a.matched_onsets as u128) * b_span).cmp(&((b.matched_onsets as u128) * a_span))
        })
        .then_with(|| {
            ((u128::from(b.residual_samples)) * a.matched_onsets as u128)
                .cmp(&(u128::from(a.residual_samples) * b.matched_onsets as u128))
        })
        .then_with(|| b.interval_samples.cmp(&a.interval_samples))
        .then_with(|| b.anchor_sample.cmp(&a.anchor_sample))
}

/// Return up to eight distinct, ranked 60–240 BPM grid candidates.
///
/// `onsets` are approximate source-clock suggestions, not assumed ground-truth beats.
/// Distinct tempi within five percent are coalesced; half/double-time candidates remain.
/// At most 64 increasing onsets, eight pair subdivisions and every input anchor are
/// considered. A 20 ms tolerance defines matching and is not an accuracy guarantee.
pub fn tempo_grid_hypotheses(
    sample_rate: u32,
    onsets: &[u64],
) -> Result<Vec<TempoGridHypothesis>, AudioError> {
    tempo_grid_hypotheses_cancellable(sample_rate, onsets, &mut || false)
}

/// As above, with cooperative checks while evaluating candidate phases.
pub fn tempo_grid_hypotheses_cancellable(
    sample_rate: u32,
    onsets: &[u64],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Vec<TempoGridHypothesis>, AudioError> {
    if cancelled() {
        return Err(AudioError::Cancelled);
    }
    if !(1_000..=384_000).contains(&sample_rate)
        || onsets.len() > MAX_ONSETS
        || onsets.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(AudioError::Invalid(
            "tempo grid needs 1000..384000 Hz and at most 64 increasing onsets".into(),
        ));
    }
    if onsets.len() < 3 {
        return Ok(Vec::new());
    }
    let rate = u64::from(sample_rate);
    let min_period = rate.div_ceil(4);
    let max_period = rate;
    let tolerance = (rate / 50).max(1);
    let mut candidates = BTreeSet::new();
    for (i, &a) in onsets.iter().enumerate() {
        for &b in &onsets[i + 1..] {
            let delta = b - a;
            if delta > max_period * 8 + 4 {
                break;
            }
            for divisor in 1..=8u64 {
                let period = (delta + divisor / 2) / divisor;
                if (min_period..=max_period).contains(&period) {
                    candidates.insert(period);
                }
            }
        }
    }
    let mut ranked = Vec::with_capacity(candidates.len());
    for period in candidates {
        let mut best: Option<TempoGridHypothesis> = None;
        for &anchor in onsets {
            // Poll outside the inner event loop; no partial candidate list is returned.
            if cancelled() {
                return Err(AudioError::Cancelled);
            }
            let mut matched = 0usize;
            let mut first = 0i128;
            let mut last = 0i128;
            let mut residual = 0u64;
            let mut last_error = 0u64;
            for &sample in onsets {
                let delta = i128::from(sample) - i128::from(anchor);
                let step = (delta + i128::from(period / 2)).div_euclid(i128::from(period));
                let error = (delta - step * i128::from(period)).unsigned_abs() as u64;
                if error <= tolerance {
                    if matched != 0 && step == last {
                        // Only the nearest suggestion contributes to one grid position.
                        if error < last_error {
                            residual = residual - last_error + error;
                            last_error = error;
                        }
                    } else {
                        if matched == 0 {
                            first = step;
                        }
                        last = step;
                        matched += 1;
                        residual += error;
                        last_error = error;
                    }
                }
            }
            if matched < 3 {
                continue;
            }
            let span = u64::try_from(last - first + 1).map_err(|_| AudioError::Overflow)?;
            let candidate = TempoGridHypothesis {
                interval_samples: period,
                bpm: 60.0 * f64::from(sample_rate) / period as f64,
                anchor_sample: anchor,
                matched_onsets: matched,
                missed_grid_positions: span - matched as u64,
                residual_samples: residual,
            };
            if best
                .as_ref()
                .is_none_or(|old| better(&candidate, old).is_gt())
            {
                best = Some(candidate);
            }
        }
        if let Some(candidate) = best {
            ranked.push(candidate);
        }
    }
    ranked.sort_unstable_by(|a, b| better(b, a));
    let mut result: Vec<TempoGridHypothesis> = Vec::new();
    for candidate in ranked {
        if result.iter().any(|existing| {
            existing
                .interval_samples
                .abs_diff(candidate.interval_samples)
                * 100
                <= existing.interval_samples * 5
        }) {
            continue;
        }
        result.push(candidate);
        if result.len() == MAX_HYPOTHESES {
            break;
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AudioFormat, AudioLimits, PcmBlock, SpectralOnsetConfig, SpectralOnsetDetector};

    #[test]
    fn local_windows_page_without_skipping_and_show_a_tempo_change() {
        let mut onsets: Vec<u64> = (0..32).map(|i| 4000 * i).collect();
        // A later section has a different period, not merely a phase offset.
        let boundary = *onsets.last().unwrap();
        onsets.extend((1..=32).map(|i| boundary + 6000 * i));
        let all = local_tempo_windows_cancellable(8000, &onsets, 0, 64, &mut || false).unwrap();
        assert_eq!(all.windows.len(), 4);
        assert_eq!(all.next_onset_index, None);
        assert_eq!(all.windows[0].hypotheses[0].interval_samples, 4000);
        assert_eq!(all.windows[3].hypotheses[0].interval_samples, 6000);
        let first = local_tempo_windows_cancellable(8000, &onsets, 0, 2, &mut || false).unwrap();
        let next = first.next_onset_index.unwrap();
        let second =
            local_tempo_windows_cancellable(8000, &onsets, next, 2, &mut || false).unwrap();
        assert_eq!(next, 32);
        assert_eq!([first.windows, second.windows].concat(), all.windows);
        assert_eq!(second.next_onset_index, None);
        assert!(local_tempo_windows_cancellable(8000, &onsets, 65, 1, &mut || false).is_err());
        assert!(local_tempo_windows_cancellable(8000, &onsets, 0, 0, &mut || false).is_err());
        assert!(local_tempo_windows_cancellable(8000, &[3, 3], 0, 1, &mut || false).is_err());
        assert!(matches!(
            local_tempo_windows_cancellable(8000, &onsets, 0, 1, &mut || true),
            Err(AudioError::Cancelled)
        ));
        let mut checks = 0;
        assert!(matches!(
            local_tempo_windows_cancellable(8000, &onsets, 0, 2, &mut || {
                checks += 1;
                checks == 4
            }),
            Err(AudioError::Cancelled)
        ));
    }

    #[test]
    fn positions_keep_phase_range_cap_and_large_clocks() {
        let grid = tempo_grid_positions(11, 4, 0, 20, 3).unwrap();
        assert_eq!(grid.samples, [3, 7, 11]);
        assert_eq!(grid.total_positions, 5);
        assert!(grid.truncated);
        assert_eq!(
            tempo_grid_positions(1, 4, 10, 20, 8).unwrap().samples,
            [13, 17]
        );
        assert_eq!(
            tempo_grid_positions(0, 2, 7, 7, 2).unwrap().total_positions,
            0
        );
        assert_eq!(
            tempo_grid_positions(u64::MAX - 2, 4, u64::MAX - 10, u64::MAX, 8)
                .unwrap()
                .samples,
            [u64::MAX - 10, u64::MAX - 6, u64::MAX - 2]
        );
        assert_eq!(
            tempo_grid_positions(0, 1, 0, u64::MAX, 1)
                .unwrap()
                .total_positions,
            u64::MAX
        );
        assert!(tempo_grid_positions(0, 0, 0, 1, 1).is_err());
        assert!(tempo_grid_positions(0, 1, 1, 0, 1).is_err());
        assert!(tempo_grid_positions(0, 1, 0, 1, 0).is_err());
        assert!(tempo_grid_positions(0, 1, 0, 1, MAX_GRID_POSITIONS + 1).is_err());
    }

    #[test]
    fn missing_attacks_keep_the_grid_and_outliers_are_not_counted_as_beats() {
        let mut onsets: Vec<u64> = (0..12)
            .filter(|&i| i != 6)
            .map(|i| 4_000 * i + 173)
            .collect();
        onsets.push(6_511);
        onsets.sort_unstable();
        let candidates = tempo_grid_hypotheses(8_000, &onsets).unwrap();
        let expected = candidates
            .iter()
            .find(|c| c.interval_samples.abs_diff(4_000) <= 40)
            .unwrap();
        assert_eq!(expected.matched_onsets, 11);
        assert_eq!(expected.missed_grid_positions, 1);
        // A double-time explanation remains visible, rather than claiming unique musical tempo.
        assert!(
            candidates
                .iter()
                .any(|c| c.interval_samples.abs_diff(2_000) <= 40)
        );
        assert!(tempo_grid_hypotheses(8_000, &[3, 3, 4]).is_err());
        assert!(tempo_grid_hypotheses(8_000, &(0..65).collect::<Vec<_>>()).is_err());
        assert!(tempo_grid_hypotheses(0, &[1, 2, 3]).is_err());
        let doubled = tempo_grid_hypotheses(8_000, &[0, 50, 4_000, 4_050, 8_000, 8_050]).unwrap();
        let one_per_beat = doubled
            .iter()
            .find(|candidate| candidate.interval_samples == 4_000)
            .unwrap();
        assert_eq!(
            (one_per_beat.matched_onsets, one_per_beat.residual_samples),
            (3, 0)
        );
    }

    #[test]
    fn spectral_flux_suggestions_feed_a_missing_kick_grid() {
        let rate = 8_000u32;
        let mut samples = vec![0.0f32; 64_000];
        // Short decaying kick-like tones, one missing beat and a weaker off-grid accent.
        for beat in 0..16usize {
            if beat == 6 {
                continue;
            }
            let start = beat * 4_000 + 400;
            for offset in 0..400 {
                let envelope = (-5.0 * offset as f64 / 400.0).exp();
                samples[start + offset] += (0.8
                    * envelope
                    * (std::f64::consts::TAU * 120.0 * offset as f64 / f64::from(rate)).sin())
                    as f32;
            }
        }
        for offset in 0..200 {
            samples[6_900 + offset] += (0.25
                * (-4.0 * offset as f64 / 200.0).exp()
                * (std::f64::consts::TAU * 300.0 * offset as f64 / f64::from(rate)).sin())
                as f32;
        }
        let format = AudioFormat {
            sample_rate: rate,
            channels: 1,
        };
        let limits = AudioLimits::default();
        let mut detector = SpectralOnsetDetector::new(
            format,
            0,
            SpectralOnsetConfig {
                fft_size: 256,
                threshold: 0.0001,
                refractory_samples: 1_500,
                max_frames: samples.len() as u64,
                max_events: 64,
            },
            &limits,
        )
        .unwrap();
        for (index, chunk) in samples.chunks(2048).enumerate() {
            detector
                .push(
                    &PcmBlock::new((index * 2048) as u64, format, chunk.to_vec(), &limits).unwrap(),
                )
                .unwrap();
        }
        detector.finish().unwrap();
        let events: Vec<_> = detector.events().iter().map(|event| event.sample).collect();
        let candidates = tempo_grid_hypotheses(rate, &events).unwrap();
        assert!(
            candidates
                .iter()
                .any(|c| c.interval_samples.abs_diff(4_000) <= 160 && c.matched_onsets >= 12),
            "events={events:?}, candidates={candidates:?}"
        );
    }

    #[test]
    fn large_absolute_clocks_remain_exact_and_deterministic() {
        let start = u64::MAX - 50_000;
        let input: Vec<_> = (0..10).map(|i| start + i * 4_000).collect();
        let a = tempo_grid_hypotheses(8_000, &input).unwrap();
        let b = tempo_grid_hypotheses(8_000, &input).unwrap();
        assert_eq!(a, b);
        assert_eq!(a[0].interval_samples, 4_000);
        assert_eq!(a[0].matched_onsets, 10);
        assert_eq!(a[0].missed_grid_positions, 0);
        let mut checks = 0;
        assert!(matches!(
            tempo_grid_hypotheses_cancellable(8_000, &input, &mut || {
                checks += 1;
                checks == 3
            }),
            Err(AudioError::Cancelled)
        ));
    }
}
