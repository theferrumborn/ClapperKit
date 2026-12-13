use crate::AnimationError;
use rve_core::FrameSample;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackDirection {
    #[default]
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

/// An integer-frame clip with half-open iterations and an optional unbounded repeat count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimelineMapping {
    /// First frame at which this mapping can start.
    pub start_frame: u64,
    /// Delay before playback starts, in frames.
    pub delay_frames: u64,
    /// Extra delay in frames per stagger index.
    pub stagger_frames: u64,
    /// Duration of one iteration in frames.
    pub duration_frames: u64,
    /// None repeats for every representable input frame; Some(0) is invalid.
    pub iterations: Option<u64>,
    /// Playback direction for successive iterations.
    pub direction: PlaybackDirection,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimelineSample {
    pub local_frame: u64,
    /// This iteration index belongs to the innermost stage when sampling a chain.
    pub iteration: u64,
    /// In a chain this is the XOR of all stage directions, i.e. net time orientation.
    pub reversed: bool,
    pub progress: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimelineSampleAt {
    pub local: FrameSample,
    pub iteration: u64,
    pub reversed: bool,
    pub progress: f64,
}

impl From<TimelineSample> for TimelineSampleAt {
    fn from(sample: TimelineSample) -> Self {
        Self {
            local: FrameSample::integer(sample.local_frame),
            iteration: sample.iteration,
            reversed: sample.reversed,
            progress: sample.progress,
        }
    }
}

impl TimelineMapping {
    pub fn map_sample(
        &self,
        sample: FrameSample,
        stagger_index: u64,
    ) -> Result<Option<TimelineSampleAt>, AnimationError> {
        if sample.is_integral() {
            return self
                .map(sample.whole(), stagger_index)
                .map(|sample| sample.map(Into::into));
        }
        self.validate()?;
        let start = u128::from(self.start_frame)
            + u128::from(self.delay_frames)
            + u128::from(self.stagger_frames) * u128::from(stagger_index);
        if u128::from(sample.whole()) < start {
            return Ok(None);
        }
        let elapsed = sample
            .checked_sub_integer(start as u64)
            .map_err(|_| AnimationError::Overflow("mapping fractional timeline onset"))?;
        let iteration = elapsed.whole() / self.duration_frames;
        if self.iterations.is_some_and(|count| iteration >= count) {
            return Ok(None);
        }
        let reversed = match self.direction {
            PlaybackDirection::Normal => false,
            PlaybackDirection::Reverse => true,
            PlaybackDirection::Alternate => !iteration.is_multiple_of(2),
            PlaybackDirection::AlternateReverse => iteration.is_multiple_of(2),
        };
        let offset = FrameSample::new(
            elapsed.whole() % self.duration_frames,
            elapsed.numerator(),
            elapsed.denominator(),
        )
        .map_err(|_| AnimationError::Overflow("mapping fractional timeline remainder"))?;
        // The final unit interval holds the last authored knot; never interpolate across a loop cut.
        let held = offset.min(FrameSample::integer(self.duration_frames - 1));
        let local = if reversed {
            held.checked_reverse_about(self.duration_frames - 1)
                .map_err(|_| AnimationError::Overflow("reversing fractional timeline"))?
        } else {
            held
        };
        let progress = if self.duration_frames == 1 {
            0.0
        } else {
            local.ratio_between(0, self.duration_frames - 1)
        };
        Ok(Some(TimelineSampleAt {
            local,
            iteration,
            reversed,
            progress,
        }))
    }
    pub fn validate(&self) -> Result<(), AnimationError> {
        if self.duration_frames == 0 || self.iterations == Some(0) {
            return Err(AnimationError::Invalid(
                "timeline duration and finite iteration count must be positive".into(),
            ));
        }
        Ok(())
    }

    pub fn map(
        &self,
        frame: u64,
        stagger_index: u64,
    ) -> Result<Option<TimelineSample>, AnimationError> {
        self.validate()?;
        // Wider arithmetic distinguishes an unreachable future clip from wrapping into frame zero.
        let start = u128::from(self.start_frame)
            + u128::from(self.delay_frames)
            + u128::from(self.stagger_frames) * u128::from(stagger_index);
        if u128::from(frame) < start {
            return Ok(None);
        }
        // start <= frame <= u64::MAX proves the subtraction and cast are representable.
        let elapsed = frame - start as u64;
        let iteration = elapsed / self.duration_frames;
        if self.iterations.is_some_and(|count| iteration >= count) {
            return Ok(None);
        }
        let reversed = match self.direction {
            PlaybackDirection::Normal => false,
            PlaybackDirection::Reverse => true,
            PlaybackDirection::Alternate => !iteration.is_multiple_of(2),
            PlaybackDirection::AlternateReverse => iteration.is_multiple_of(2),
        };
        let offset = elapsed % self.duration_frames;
        let local_frame = if reversed {
            self.duration_frames - 1 - offset
        } else {
            offset
        };
        // A one-frame clip has one sample at progress zero, including reverse playback.
        let progress = if self.duration_frames == 1 {
            0.0
        } else {
            local_frame as f64 / (self.duration_frames - 1) as f64
        };
        Ok(Some(TimelineSample {
            local_frame,
            iteration,
            reversed,
            progress,
        }))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimelineStage {
    /// Clock mapping applied by this stage.
    pub mapping: TimelineMapping,
    /// Index multiplied by the mapping stagger delay.
    pub stagger_index: u64,
}

/// Stages are evaluated outermost first; inactive parents make every descendant inactive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimelineChain {
    /// Ordered clock mapping stages.
    pub stages: Vec<TimelineStage>,
}

impl TimelineChain {
    pub fn map_sample(
        &self,
        sample: FrameSample,
        max_depth: usize,
    ) -> Result<Option<TimelineSampleAt>, AnimationError> {
        if sample.is_integral() {
            return self
                .map(sample.whole(), max_depth)
                .map(|sample| sample.map(Into::into));
        }
        self.validate(max_depth)?;
        let mut local = sample;
        let mut reversed = false;
        let mut result = None;
        for stage in &self.stages {
            let Some(mut sample) = stage.mapping.map_sample(local, stage.stagger_index)? else {
                return Ok(None);
            };
            local = sample.local;
            reversed ^= sample.reversed;
            sample.reversed = reversed;
            result = Some(sample);
        }
        Ok(result)
    }
    pub fn validate(&self, max_depth: usize) -> Result<(), AnimationError> {
        if self.stages.is_empty() {
            return Err(AnimationError::Invalid(
                "timeline chain requires a stage".into(),
            ));
        }
        if self.stages.len() > max_depth {
            return Err(AnimationError::WorkLimit {
                resource: "timeline depth",
                requested: self.stages.len() as u128,
                limit: max_depth as u128,
            });
        }
        // Validate inactive descendants too, so seeking does not hide malformed configuration.
        for stage in &self.stages {
            stage.mapping.validate()?;
        }
        Ok(())
    }

    pub fn map(
        &self,
        frame: u64,
        max_depth: usize,
    ) -> Result<Option<TimelineSample>, AnimationError> {
        self.validate(max_depth)?;
        let mut local = frame;
        let mut reversed = false;
        let mut result = None;
        for stage in &self.stages {
            let Some(mut sample) = stage.mapping.map(local, stage.stagger_index)? else {
                return Ok(None);
            };
            local = sample.local_frame;
            reversed ^= sample.reversed;
            sample.reversed = reversed;
            result = Some(sample);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn clip(duration_frames: u64) -> TimelineMapping {
        TimelineMapping {
            start_frame: 0,
            delay_frames: 0,
            stagger_frames: 0,
            duration_frames,
            iterations: None,
            direction: PlaybackDirection::Normal,
        }
    }

    #[test]
    fn fractional_loops_hold_authored_tail_and_reverse_without_cross_cut_blending() {
        let mut value = clip(4);
        assert_eq!(
            value
                .map_sample(FrameSample::new(2, 1, 2).unwrap(), 0)
                .unwrap()
                .unwrap()
                .local,
            FrameSample::new(2, 1, 2).unwrap()
        );
        assert_eq!(
            value
                .map_sample(FrameSample::new(3, 1023, 1024).unwrap(), 0)
                .unwrap()
                .unwrap()
                .local,
            FrameSample::integer(3)
        );
        assert_eq!(
            value
                .map_sample(FrameSample::integer(4), 0)
                .unwrap()
                .unwrap()
                .local,
            FrameSample::integer(0)
        );
        value.direction = PlaybackDirection::Reverse;
        assert_eq!(
            value
                .map_sample(FrameSample::new(2, 1, 2).unwrap(), 0)
                .unwrap()
                .unwrap()
                .local,
            FrameSample::new(0, 1, 2).unwrap()
        );
        assert_eq!(
            value
                .map_sample(FrameSample::new(3, 1, 2).unwrap(), 0)
                .unwrap()
                .unwrap()
                .local,
            FrameSample::integer(0)
        );
        value.direction = PlaybackDirection::Alternate;
        assert_eq!(
            value
                .map_sample(FrameSample::new(4, 1, 2).unwrap(), 0)
                .unwrap()
                .unwrap()
                .local,
            FrameSample::new(2, 1, 2).unwrap()
        );
        value.iterations = Some(1);
        assert!(
            value
                .map_sample(FrameSample::new(3, 1, 2).unwrap(), 0)
                .unwrap()
                .is_some()
        );
        assert!(
            value
                .map_sample(FrameSample::integer(4), 0)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn fractional_delay_chain_and_unreachable_huge_onset_remain_exact() {
        let mut value = clip(4);
        value.start_frame = 5;
        value.delay_frames = 2;
        value.stagger_frames = 3;
        assert!(
            value
                .map_sample(FrameSample::new(18, 3, 4).unwrap(), 4)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            value
                .map_sample(FrameSample::new(19, 1, 4).unwrap(), 4)
                .unwrap()
                .unwrap()
                .local,
            FrameSample::new(0, 1, 4).unwrap()
        );
        value.start_frame = u64::MAX;
        value.delay_frames = u64::MAX;
        value.stagger_frames = u64::MAX;
        assert!(
            value
                .map_sample(FrameSample::new(u64::MAX, 1, 2).unwrap(), u64::MAX)
                .unwrap()
                .is_none()
        );
        let mut outer = clip(4);
        outer.direction = PlaybackDirection::Reverse;
        let mut inner = clip(2);
        inner.direction = PlaybackDirection::Alternate;
        let chain = TimelineChain {
            stages: vec![
                TimelineStage {
                    mapping: outer,
                    stagger_index: 0,
                },
                TimelineStage {
                    mapping: inner,
                    stagger_index: 0,
                },
            ],
        };
        let sample = chain
            .map_sample(FrameSample::new(0, 1, 4).unwrap(), 16)
            .unwrap()
            .unwrap();
        assert_eq!(sample.local, FrameSample::new(0, 1, 4).unwrap());
        assert!(!sample.reversed);
        let single = clip(1)
            .map_sample(FrameSample::new(u64::MAX, 3, 4).unwrap(), 0)
            .unwrap()
            .unwrap();
        assert_eq!(single.local, FrameSample::integer(0));
        assert_eq!(single.progress, 0.0);
    }

    #[test]
    fn all_integer_samples_preserve_legacy_timeline_bits() {
        for direction in [
            PlaybackDirection::Normal,
            PlaybackDirection::Reverse,
            PlaybackDirection::Alternate,
            PlaybackDirection::AlternateReverse,
        ] {
            for duration in [1, 2, 3, 127, u64::MAX] {
                let mut value = clip(duration);
                value.direction = direction;
                for frame in [0, 1, 2, 127, (1 << 53) + 3, u64::MAX] {
                    assert_eq!(
                        value.map_sample(FrameSample::integer(frame), 0).unwrap(),
                        value.map(frame, 0).unwrap().map(Into::into)
                    );
                }
            }
        }
    }

    #[test]
    fn delay_stagger_and_half_open_repeats() {
        let mut value = clip(4);
        value.start_frame = 2;
        value.delay_frames = 3;
        value.stagger_frames = 2;
        value.iterations = Some(2);
        assert_eq!(value.map(8, 2).unwrap(), None);
        assert_eq!(value.map(9, 2).unwrap().unwrap().local_frame, 0);
        assert_eq!(value.map(12, 2).unwrap().unwrap().progress, 1.0);
        assert_eq!(value.map(13, 2).unwrap().unwrap().iteration, 1);
        assert_eq!(value.map(17, 2).unwrap(), None);
    }

    #[test]
    fn all_directions_and_single_sample() {
        for (direction, expected) in [
            (PlaybackDirection::Normal, [0, 1, 2, 0, 1, 2]),
            (PlaybackDirection::Reverse, [2, 1, 0, 2, 1, 0]),
            (PlaybackDirection::Alternate, [0, 1, 2, 2, 1, 0]),
            (PlaybackDirection::AlternateReverse, [2, 1, 0, 0, 1, 2]),
        ] {
            let mut value = clip(3);
            value.direction = direction;
            for (frame, expected) in expected.into_iter().enumerate() {
                assert_eq!(
                    value.map(frame as u64, 0).unwrap().unwrap().local_frame,
                    expected
                );
            }
            value.duration_frames = 1;
            assert_eq!(value.map(u64::MAX, 0).unwrap().unwrap().progress, 0.0);
        }
    }

    #[test]
    fn huge_times_do_not_wrap_and_finite_end_need_not_fit_u64() {
        let mut value = clip(u64::MAX);
        value.start_frame = u64::MAX - 2;
        value.iterations = Some(u64::MAX);
        assert_eq!(value.map(u64::MAX, 0).unwrap().unwrap().local_frame, 2);
        value.delay_frames = u64::MAX;
        value.stagger_frames = u64::MAX;
        assert_eq!(value.map(u64::MAX, u64::MAX).unwrap(), None);
        value.duration_frames = 0;
        assert!(value.map(0, 0).is_err());
    }

    #[test]
    fn nesting_preserves_parent_inactivity_and_net_direction() {
        let mut parent = clip(10);
        parent.direction = PlaybackDirection::Reverse;
        let mut child = clip(4);
        child.start_frame = 2;
        child.iterations = Some(1);
        child.direction = PlaybackDirection::Reverse;
        let value = TimelineChain {
            stages: vec![
                TimelineStage {
                    mapping: parent,
                    stagger_index: 0,
                },
                TimelineStage {
                    mapping: child,
                    stagger_index: 0,
                },
            ],
        };
        assert_eq!(value.map(0, 2).unwrap(), None);
        let sample = value.map(4, 2).unwrap().unwrap();
        assert_eq!(sample.local_frame, 0);
        assert!(!sample.reversed);
        assert_eq!(value.map(7, 2).unwrap().unwrap().local_frame, 3);
        assert!(value.map(4, 1).is_err());
        let invalid = TimelineChain { stages: vec![] };
        assert!(invalid.map(0, 2).is_err());
    }

    proptest! {
        #[test]
        fn random_access_modulo_and_reverse_identity(frame in any::<u64>(), duration in 1u64..1_000_000) {
            let mut value = clip(duration);
            let first = value.map(frame, 0).unwrap().unwrap();
            let _ = value.map(u64::MAX, 0);
            prop_assert_eq!(value.map(frame, 0).unwrap().unwrap(), first);
            prop_assert_eq!(first.local_frame, frame % duration);
            value.direction = PlaybackDirection::Reverse;
            let reversed = value.map(frame, 0).unwrap().unwrap();
            prop_assert_eq!(reversed.local_frame + first.local_frame, duration - 1);
        }

        #[test]
        fn widened_delay_stagger_reference(frame in any::<u64>(), start in any::<u64>(), delay in any::<u64>(), stagger in any::<u64>(), index in any::<u64>(), duration in 1u64..10000, iterations in 1u64..100) {
            let mapping = TimelineMapping { start_frame: start, delay_frames: delay, stagger_frames: stagger,
                duration_frames: duration, iterations: Some(iterations), direction: PlaybackDirection::Alternate };
            let sample = mapping.map(frame, index).unwrap();
            let onset = u128::from(start) + u128::from(delay) + u128::from(stagger) * u128::from(index);
            let elapsed = u128::from(frame).checked_sub(onset);
            let active = elapsed.is_some_and(|time| time / u128::from(duration) < u128::from(iterations));
            prop_assert_eq!(sample.is_some(), active);
        }

        #[test]
        fn nested_mapping_matches_explicit_composition(frame in any::<u64>(), parent_duration in 1u64..10000, child_duration in 1u64..100, delay in 0u64..100) {
            let mut parent = clip(parent_duration);
            parent.direction = PlaybackDirection::Alternate;
            let mut child = clip(child_duration);
            child.delay_frames = delay;
            child.direction = PlaybackDirection::Reverse;
            let parent_sample = parent.map(frame, 0).unwrap().unwrap();
            let mut reference = child.map(parent_sample.local_frame, 0).unwrap();
            if let Some(sample) = &mut reference { sample.reversed ^= parent_sample.reversed; }
            let chain = TimelineChain { stages: vec![TimelineStage { mapping: parent, stagger_index: 0 }, TimelineStage { mapping: child, stagger_index: 0 }] };
            prop_assert_eq!(chain.map(frame, 2).unwrap(), reference);
        }
    }
}
