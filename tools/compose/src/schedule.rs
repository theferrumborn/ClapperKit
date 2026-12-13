//! Frame-exact, composable motion scheduling for code-first scenes.
//!
//! Sequence, parallel, stagger, waits and bounded repeats are compiled to the
//! existing transform tracks; no coroutine runtime or browser is required.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::{Animation, Easing, Film, Keyframe};

const MAX_DEPTH: usize = 64;
const MAX_NODES: usize = 65_536;
const MAX_TWEENS: usize = 16_384;
const MAX_REPEATS: u32 = 4096;

/// The transform properties supported by the native scene track evaluator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionProperty {
    X,
    Y,
    ScaleX,
    ScaleY,
    RotationDegrees,
    Opacity,
}

impl MotionProperty {
    fn name(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::ScaleX => "scale_x",
            Self::ScaleY => "scale_y",
            Self::RotationDegrees => "rotation_degrees",
            Self::Opacity => "opacity",
        }
    }
}

/// A declarative motion tree. Durations and stagger offsets are integer frames.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Motion {
    Wait(u32),
    Tween {
        layer: String,
        property: MotionProperty,
        from: f64,
        to: f64,
        duration: u32,
        #[serde(with = "easing_wire")]
        easing: Easing,
    },
    SampledTween {
        layer: String,
        property: MotionProperty,
        from: f64,
        to: f64,
        duration: u32,
        curve: crate::interpolate::Curve,
    },
    Sequence(Vec<Motion>),
    Parallel(Vec<Motion>),
    Stagger {
        offset: u32,
        children: Vec<Motion>,
    },
    Repeat {
        count: u32,
        child: Box<Motion>,
    },
}

// Keep the wire names stable while the SDK easing type remains independent of serde.
mod easing_wire {
    use crate::Easing;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Wire {
        Linear,
        EaseInOut,
        EaseIn,
        EaseOut,
        Step,
    }

    pub fn serialize<S: Serializer>(value: &Easing, serializer: S) -> Result<S::Ok, S::Error> {
        match value {
            Easing::Linear => Wire::Linear,
            Easing::EaseInOut => Wire::EaseInOut,
            Easing::EaseIn => Wire::EaseIn,
            Easing::EaseOut => Wire::EaseOut,
            Easing::Step => Wire::Step,
        }
        .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Easing, D::Error> {
        Ok(match Wire::deserialize(deserializer)? {
            Wire::Linear => Easing::Linear,
            Wire::EaseInOut => Easing::EaseInOut,
            Wire::EaseIn => Easing::EaseIn,
            Wire::EaseOut => Easing::EaseOut,
            Wire::Step => Easing::Step,
        })
    }
}

/// Compiled per-layer tracks with an explicit schedule duration.
#[derive(Clone, Debug)]
pub struct MotionSchedule {
    pub duration_frames: u32,
    pub tracks: BTreeMap<String, Vec<Animation>>,
}

#[derive(Clone)]
struct Tween {
    start: u32,
    end: u32,
    from: f64,
    to: f64,
    easing: Easing,
}

#[derive(Default)]
struct Builder {
    nodes: usize,
    count: usize,
    tracks: BTreeMap<(String, MotionProperty), Vec<Tween>>,
}

impl Motion {
    pub fn tween(
        layer: impl Into<String>,
        property: MotionProperty,
        from: f64,
        to: f64,
        duration: u32,
        easing: Easing,
    ) -> Self {
        Self::Tween {
            layer: layer.into(),
            property,
            from,
            to,
            duration,
            easing,
        }
    }

    /// Bake an interpolation curve into one-frame linear segments for scene tracks.
    /// Values match the curve at integer frames; fractional samples are linear
    /// approximations between adjacent frames.
    pub fn sampled_tween(
        layer: impl Into<String>,
        property: MotionProperty,
        from: f64,
        to: f64,
        duration: u32,
        curve: crate::interpolate::Curve,
    ) -> Result<Self, String> {
        use crate::interpolate::{InterpolationOptions, interpolate};

        if duration == 0 || duration as u64 > MAX_TWEENS as u64 {
            return Err("sampled motion duration exceeds the tween budget or is zero".into());
        }
        let layer = layer.into();
        if layer.is_empty() || layer.len() > 256 {
            return Err("motion tween requires a layer of at most 256 bytes".into());
        }
        let options = InterpolationOptions {
            curves: vec![curve],
            ..Default::default()
        };
        let input_range = [0.0, f64::from(duration)];
        let output_range = [from, to];
        let mut previous = interpolate(0.0, &input_range, &output_range, &options)?;
        let mut segments = Vec::with_capacity(duration as usize);
        for frame in 1..=duration {
            let next = interpolate(f64::from(frame), &input_range, &output_range, &options)?;
            // Shared endpoints avoid discontinuities when the scheduler joins segments.
            segments.push(Self::tween(
                layer.clone(),
                property,
                previous,
                next,
                1,
                Easing::Linear,
            ));
            previous = next;
        }
        Ok(Self::Sequence(segments))
    }
    pub fn sequence(children: impl IntoIterator<Item = Motion>) -> Self {
        Self::Sequence(children.into_iter().collect())
    }
    pub fn parallel(children: impl IntoIterator<Item = Motion>) -> Self {
        Self::Parallel(children.into_iter().collect())
    }
    pub fn stagger(offset: u32, children: impl IntoIterator<Item = Motion>) -> Self {
        Self::Stagger {
            offset,
            children: children.into_iter().collect(),
        }
    }
    pub fn repeat(self, count: u32) -> Self {
        Self::Repeat {
            count,
            child: Box::new(self),
        }
    }

    /// Repeat a tween and its time-reversed return as a continuous motion.
    /// `cycles` counts complete outward-and-return journeys.
    pub fn ping_pong(
        layer: impl Into<String>,
        property: MotionProperty,
        from: f64,
        to: f64,
        duration: u32,
        cycles: u32,
        easing: Easing,
    ) -> Result<Self, String> {
        if cycles > MAX_REPEATS {
            return Err("motion repeat limit exceeded".into());
        }
        // A return journey must reverse the easing curve as well as its endpoints.
        let return_easing = match easing {
            Easing::Linear => Easing::Linear,
            Easing::EaseInOut => Easing::EaseInOut,
            Easing::EaseIn => Easing::EaseOut,
            Easing::EaseOut => Easing::EaseIn,
            Easing::Step => return Err("ping-pong does not support step easing".into()),
        };
        let layer = layer.into();
        Ok(Self::sequence([
            Self::tween(layer.clone(), property, from, to, duration, easing),
            Self::tween(layer, property, to, from, duration, return_easing),
        ])
        .repeat(cycles))
    }

    /// Resolve nested scheduling and reject property conflicts and discontinuities.
    pub fn compile(&self) -> Result<MotionSchedule, String> {
        let mut builder = Builder::default();
        let duration_frames = builder.visit(self, 0, 0)?;
        let mut tracks = BTreeMap::<String, Vec<Animation>>::new();
        for ((layer, property), mut tweens) in builder.tracks {
            tweens.sort_by_key(|tween| (tween.start, tween.end));
            let mut keys: Vec<Keyframe> = Vec::new();
            for tween in tweens {
                if let Some(previous) = keys.last_mut() {
                    if tween.start < previous.frame {
                        return Err(format!(
                            "overlapping {} animations on {layer}",
                            property.name()
                        ));
                    }
                    if tween.from != previous.value {
                        return Err(format!(
                            "discontinuous {} animation on {layer}",
                            property.name()
                        ));
                    }
                    if tween.start == previous.frame {
                        previous.easing = tween.easing;
                    } else {
                        // Hold the previous value through a gap before starting the next interpolation.
                        keys.push(Keyframe::with_easing(tween.start, tween.from, tween.easing));
                    }
                } else {
                    keys.push(Keyframe::with_easing(tween.start, tween.from, tween.easing));
                }
                keys.push(Keyframe::linear(tween.end, tween.to));
            }
            tracks
                .entry(layer)
                .or_default()
                .push(Animation::new(property.name(), keys));
        }
        Ok(MotionSchedule {
            duration_frames,
            tracks,
        })
    }
}

impl Builder {
    fn visit(&mut self, node: &Motion, start: u32, depth: usize) -> Result<u32, String> {
        if depth >= MAX_DEPTH || self.nodes >= MAX_NODES {
            return Err("motion tree exceeds scheduling limits".into());
        }
        self.nodes += 1;
        match node {
            Motion::Wait(duration) => start
                .checked_add(*duration)
                .ok_or_else(|| "motion frame overflow".into()),
            Motion::SampledTween {
                layer,
                property,
                from,
                to,
                duration,
                curve,
            } => {
                // Lower authored curves to the same bounded segments used by Rust callers.
                let sampled =
                    Motion::sampled_tween(layer.clone(), *property, *from, *to, *duration, *curve)?;
                self.visit(&sampled, start, depth + 1)
            }
            Motion::Tween {
                layer,
                property,
                from,
                to,
                duration,
                easing,
            } => {
                if layer.is_empty()
                    || layer.len() > 256
                    || !from.is_finite()
                    || !to.is_finite()
                    || *duration == 0
                {
                    return Err(
                        "motion tween requires a layer, finite values and positive duration".into(),
                    );
                }
                if *property == MotionProperty::Opacity
                    && (!(0.0..=1.0).contains(from) || !(0.0..=1.0).contains(to))
                {
                    return Err("motion opacity values must be in 0..=1".into());
                }
                if self.count >= MAX_TWEENS {
                    return Err("motion tween limit exceeded".into());
                }
                self.count += 1;
                let end = start
                    .checked_add(*duration)
                    .ok_or("motion frame overflow")?;
                self.tracks
                    .entry((layer.clone(), *property))
                    .or_default()
                    .push(Tween {
                        start,
                        end,
                        from: *from,
                        to: *to,
                        easing: *easing,
                    });
                Ok(end)
            }
            Motion::Sequence(children) => {
                let mut end = start;
                for child in children {
                    end = self.visit(child, end, depth + 1)?;
                }
                Ok(end)
            }
            Motion::Parallel(children) => {
                let mut end = start;
                for child in children {
                    end = end.max(self.visit(child, start, depth + 1)?);
                }
                Ok(end)
            }
            Motion::Stagger { offset, children } => {
                let mut end = start;
                for (index, child) in children.iter().enumerate() {
                    let index =
                        u32::try_from(index).map_err(|_| "motion stagger exceeds frame range")?;
                    let position = start
                        .checked_add(offset.checked_mul(index).ok_or("motion stagger overflow")?)
                        .ok_or("motion stagger overflow")?;
                    end = end.max(self.visit(child, position, depth + 1)?);
                }
                Ok(end)
            }
            Motion::Repeat { count, child } => {
                if *count > MAX_REPEATS {
                    return Err("motion repeat limit exceeded".into());
                }
                let mut end = start;
                for _ in 0..*count {
                    end = self.visit(child, end, depth + 1)?;
                }
                Ok(end)
            }
        }
    }
}

impl Film {
    /// Attach a schedule atomically; existing tracks and out-of-window motion are rejected.
    pub fn with_motion(mut self, motion: &Motion) -> Result<Self, String> {
        let schedule = motion.compile()?;
        if schedule.duration_frames > self.duration_frames {
            return Err("motion exceeds film duration".into());
        }
        for (id, tracks) in &schedule.tracks {
            let mut matches = self.layers.iter().filter(|layer| layer.id == *id);
            let layer = matches
                .next()
                .ok_or_else(|| format!("motion layer {id} not found"))?;
            if matches.next().is_some() {
                return Err(format!("motion layer {id} is ambiguous"));
            }
            for track in tracks {
                if layer
                    .animations
                    .iter()
                    .any(|existing| existing.property == track.property)
                {
                    return Err(format!(
                        "motion property {} already exists on {id}",
                        track.property
                    ));
                }
                let last = track.keyframes.last().ok_or("empty motion track")?;
                let first = track.keyframes.first().ok_or("empty motion track")?;
                let end = if layer.end_frame == 0 {
                    self.duration_frames
                } else {
                    layer.end_frame
                };
                if first.frame < layer.start_frame || last.frame > end {
                    return Err(format!("motion lies outside layer {id} visibility"));
                }
            }
        }
        for (id, mut tracks) in schedule.tracks {
            let layer = self
                .layers
                .iter_mut()
                .find(|layer| layer.id == id)
                .ok_or("motion layer disappeared")?;
            for track in &mut tracks {
                if track
                    .keyframes
                    .first()
                    .is_some_and(|key| key.frame > layer.start_frame)
                {
                    let base = match track.property.as_str() {
                        "x" => layer.x,
                        "y" => layer.y,
                        "scale_x" => layer.scale_x,
                        "scale_y" => layer.scale_y,
                        "rotation_degrees" => layer.rotation_degrees,
                        "opacity" => layer.opacity,
                        _ => return Err("unknown motion property".into()),
                    };
                    // Native tracks hold their first key backwards; preserve the authored base until the tween starts.
                    track.keyframes.insert(
                        0,
                        Keyframe::with_easing(layer.start_frame, base, Easing::Step),
                    );
                }
            }
            layer.animations.extend(tracks);
        }
        Ok(self)
    }
}
