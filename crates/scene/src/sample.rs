//! One dispatch layer keeps legacy integer knots and rational scene evaluation coherent.
use crate::{FrameSample, Keyframe, Layer, MotionPathAnimation, Track, Transform};
use rve_animation::{AnimationError, CompiledPath, PathSample, TimelineChain};

pub(crate) trait SceneTime: Copy + Ord + std::fmt::Display {
    fn integer(frame: u64) -> Self;
    fn ratio(self, first: u64, last: u64) -> f64;
    fn keyframes(self, keys: &[Keyframe]) -> f64;
    fn track(self, track: &Track) -> f64;
    fn subtract(self, frames: u64) -> Option<Self>;
    fn mapping(self, chain: &TimelineChain) -> Result<Option<(Self, bool)>, AnimationError>;
    fn path_sample(
        self,
        path: &CompiledPath,
        progress: f64,
        reversed: bool,
    ) -> Result<PathSample, AnimationError>;

    fn local(self, layer: &Layer) -> Option<Self> {
        layer.timeline.as_ref().map_or(Some(self), |chain| {
            self.mapping(chain).ok().flatten().map(|item| item.0)
        })
    }
    fn origin_local(self, layer: &Layer) -> Option<Self> {
        if layer.timeline.is_some() {
            self.local(layer)
        } else {
            self.subtract(layer.start_frame)
        }
    }
    fn active(self, layer: &Layer, duration: u64) -> bool {
        self >= Self::integer(layer.start_frame)
            && self < Self::integer(layer.end_frame.unwrap_or(duration))
            && self < Self::integer(duration)
            && self.local(layer).is_some()
    }
    fn transform(self, mut transform: Transform, tracks: &[Track]) -> Transform {
        for track in tracks {
            let value = self.track(track);
            match track.property {
                crate::Property::X => transform.x = value,
                crate::Property::Y => transform.y = value,
                crate::Property::ScaleX => transform.scale_x = value,
                crate::Property::ScaleY => transform.scale_y = value,
                crate::Property::RotationDegrees => transform.rotation_degrees = value,
                crate::Property::Opacity => transform.opacity = value.clamp(0.0, 1.0),
            }
        }
        transform
    }
    fn layer_transform(self, layer: &Layer) -> Transform {
        self.local(layer)
            .unwrap_or_else(|| Self::integer(0))
            .transform(layer.transform, &layer.animations)
    }
    fn progress(self, motion: &MotionPathAnimation) -> f64 {
        // A hard step changes only at the exact rational boundary, never after float rounding.
        if motion.easing == crate::Easing::Step {
            return if self >= Self::integer(motion.end_frame) {
                1.0
            } else {
                0.0
            };
        }
        motion
            .easing
            .evaluate(self.ratio(motion.start_frame, motion.end_frame))
    }
}
impl SceneTime for u64 {
    fn integer(frame: u64) -> Self {
        frame
    }
    fn ratio(self, first: u64, last: u64) -> f64 {
        if self <= first {
            0.0
        } else if self >= last {
            1.0
        } else {
            (self - first) as f64 / (last - first) as f64
        }
    }
    fn keyframes(self, keys: &[Keyframe]) -> f64 {
        rve_animation::evaluate_keyframes(keys, self)
    }
    fn track(self, track: &Track) -> f64 {
        track.evaluate(self)
    }
    fn subtract(self, frames: u64) -> Option<Self> {
        self.checked_sub(frames)
    }
    fn mapping(self, chain: &TimelineChain) -> Result<Option<(Self, bool)>, AnimationError> {
        Ok(chain
            .map(self, 16)?
            .map(|sample| (sample.local_frame, sample.reversed)))
    }
    fn path_sample(
        self,
        path: &CompiledPath,
        progress: f64,
        reversed: bool,
    ) -> Result<PathSample, AnimationError> {
        path.sample_timeline(rve_animation::TimelineSample {
            local_frame: self,
            iteration: 0,
            reversed,
            progress,
        })
    }
}
impl SceneTime for FrameSample {
    fn integer(frame: u64) -> Self {
        Self::integer(frame)
    }
    fn ratio(self, first: u64, last: u64) -> f64 {
        // Integral requests preserve the legacy arithmetic path, including endpoint rounding.
        if self.is_integral() {
            <u64 as SceneTime>::ratio(self.whole(), first, last)
        } else {
            self.ratio_between(first, last)
        }
    }
    fn keyframes(self, keys: &[Keyframe]) -> f64 {
        rve_animation::evaluate_keyframes_sample(keys, self)
    }
    fn track(self, track: &Track) -> f64 {
        track.evaluate_sample(self)
    }
    fn subtract(self, frames: u64) -> Option<Self> {
        self.checked_sub_integer(frames).ok()
    }
    fn mapping(self, chain: &TimelineChain) -> Result<Option<(Self, bool)>, AnimationError> {
        Ok(chain
            .map_sample(self, 16)?
            .map(|sample| (sample.local, sample.reversed)))
    }
    fn path_sample(
        self,
        path: &CompiledPath,
        progress: f64,
        reversed: bool,
    ) -> Result<PathSample, AnimationError> {
        path.sample_timeline_at(rve_animation::TimelineSampleAt {
            local: self,
            iteration: 0,
            reversed,
            progress,
        })
    }
}
