//! Version-four geometry-only vectors; source paint is replaced by the enclosing layer paint.

use crate::sample::SceneTime;
use crate::{AssetKind, Easing, ResourceLimits, ValidationError};
pub use rve_core::vector::{
    FillRule, LineCap, LineJoin, PathCommand, Polyline, RevealRange, StrokeStyle, VectorLimits,
    VectorPath,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum VectorSource {
    Inline {
        /// Editable vector path commands.
        path: VectorPath,
    },
    SvgPath {
        /// ID of the declared SVG asset.
        asset: String,
        /// ID of the path inside the SVG asset.
        path_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorShape {
    /// Inline or SVG path used by the shape.
    pub source: VectorSource,
    #[serde(default = "filled")]
    /// Fill the path when true.
    pub fill: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional outline style.
    pub stroke: Option<StrokeStyle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional animated visible path range.
    pub reveal: Option<VectorReveal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional morph toward a matching target path.
    pub morph: Option<VectorMorph>,
}
fn filled() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorReveal {
    #[schemars(length(min = 1))]
    /// Ordered keyframes for the visible path range.
    pub keyframes: Vec<VectorRevealKeyframe>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorRevealKeyframe {
    /// Frame at which the range is reached.
    pub frame: u64,
    /// Visible start and end fractions along the path.
    pub range: RevealRange,
    #[serde(default)]
    /// Interpolation from this key to the next.
    pub easing: Easing,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorMorph {
    /// Target path with matching topology.
    pub target: VectorSource,
    #[schemars(length(min = 1))]
    /// Ordered morph progress keyframes.
    pub keyframes: Vec<VectorMorphKeyframe>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorMorphKeyframe {
    /// Frame at which the progress is reached.
    pub frame: u64,
    #[schemars(range(min = 0, max = 1))]
    /// Morph interpolation amount from zero to one.
    pub progress: f64,
    #[serde(default)]
    /// Interpolation from this key to the next.
    pub easing: Easing,
}

/// A command endpoint and the first local frame whose reveal fraction reaches it.
#[derive(Debug, Clone, PartialEq)]
pub struct RevealLandmarkFrame {
    pub command_index: usize,
    pub subpath_index: usize,
    pub point: [f64; 2],
    pub distance: f64,
    pub fraction: f64,
    pub local_frame: u64,
}

/// Locate authored command endpoints in a simple forward reveal, using the same
/// bounded flattened geometry and frame evaluator. The caller supplies the
/// renderer-equivalent tolerance and must map local frames through any parent
/// clocks, visibility, dashes, transforms or audio timeline separately. This is
/// not a claim that any particular pixel is visible at that frame.
pub fn linear_reveal_landmark_frames(
    shape: &VectorShape,
    limits: &VectorLimits,
) -> Result<Vec<RevealLandmarkFrame>, rve_core::vector::VectorError> {
    use rve_core::vector::VectorError;
    let VectorSource::Inline { path } = &shape.source else {
        return Err(VectorError::Invalid(
            "landmarks require a resolved inline path",
        ));
    };
    if shape.stroke.is_none() || shape.morph.is_some() {
        return Err(VectorError::Invalid(
            "landmarks require a static stroked path",
        ));
    }
    let Some(reveal) = &shape.reveal else {
        return Err(VectorError::Invalid("landmarks require a reveal track"));
    };
    let [first, last] = reveal.keyframes.as_slice() else {
        return Err(VectorError::Invalid(
            "landmarks require exactly two reveal keys",
        ));
    };
    if first.frame >= last.frame
        || first.range.start != 0.0
        || first.range.end != 0.0
        || last.range.start != 0.0
        || last.range.end != 1.0
        || first.easing != Easing::Linear
    {
        return Err(VectorError::Invalid(
            "landmarks require linear forward reveal from zero to one",
        ));
    }
    let (compiled, landmarks) = path.compile_with_landmarks(limits)?;
    if compiled.length() == 0.0 {
        return Err(VectorError::Invalid(
            "zero-length path has no reveal positions",
        ));
    }
    let mut work = 0_usize;
    let mut result = Vec::with_capacity(landmarks.len());
    for mark in landmarks {
        let fraction = mark.fraction.expect("positive compiled path length");
        let (mut low, mut high) = (first.frame, last.frame);
        // Search actual evaluated integer frames: no float conversion of wide frame indices.
        while low < high {
            work = work
                .checked_add(1)
                .ok_or(VectorError::Limit("landmark search work"))?;
            if work > limits.max_work {
                return Err(VectorError::Limit("landmark search work"));
            }
            let middle = low + (high - low) / 2;
            if shape.reveal_at(middle).end >= fraction {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        result.push(RevealLandmarkFrame {
            command_index: mark.command_index,
            subpath_index: mark.subpath_index,
            point: mark.point,
            distance: mark.distance,
            fraction,
            local_frame: low,
        });
    }
    Ok(result)
}

/// Find the first integer-frame crossings within an eased two-key forward reveal.
///
/// Unlike the linear binary search, this evaluates every admitted frame in
/// order, so overshooting and non-monotonic easing cannot hide an earlier
/// crossing. The scan is bounded by `limits.max_work`; parent clocks, visibility,
/// transformed geometry and audible events remain the caller's responsibility.
pub fn scan_reveal_landmark_frames(
    shape: &VectorShape,
    limits: &VectorLimits,
) -> Result<Vec<RevealLandmarkFrame>, rve_core::vector::VectorError> {
    use rve_core::vector::VectorError;
    let VectorSource::Inline { path } = &shape.source else {
        return Err(VectorError::Invalid(
            "landmarks require a resolved inline path",
        ));
    };
    if shape.stroke.is_none() || shape.morph.is_some() {
        return Err(VectorError::Invalid(
            "landmarks require a static stroked path",
        ));
    }
    let Some(reveal) = &shape.reveal else {
        return Err(VectorError::Invalid("landmarks require a reveal track"));
    };
    let [first, last] = reveal.keyframes.as_slice() else {
        return Err(VectorError::Invalid(
            "landmarks require exactly two reveal keys",
        ));
    };
    if first.frame >= last.frame
        || first.range.start != 0.0
        || first.range.end != 0.0
        || last.range.start != 0.0
        || last.range.end != 1.0
        || first.easing.validate().is_err()
    {
        return Err(VectorError::Invalid(
            "landmarks require a valid forward reveal from zero to one",
        ));
    }
    let (compiled, landmarks) = path.compile_with_landmarks(limits)?;
    if compiled.length() == 0.0 {
        return Err(VectorError::Invalid(
            "zero-length path has no reveal positions",
        ));
    }
    // One easing evaluation may perform up to 122 bisection steps; account for
    // that work up front, including frames after an early crossing.
    let frames = u128::from(last.frame) - u128::from(first.frame) + 1;
    let cost = frames.checked_mul(128).and_then(|n| {
        (landmarks.len() as u128)
            .checked_mul(3)
            .and_then(|marks| n.checked_add(marks))
    });
    if cost.is_none_or(|n| n > limits.max_work as u128) {
        return Err(VectorError::Limit("landmark scan work"));
    }
    if landmarks
        .windows(2)
        .any(|pair| pair[0].distance > pair[1].distance)
    {
        return Err(VectorError::Numerical("landmark order"));
    }
    let mut result = Vec::with_capacity(landmarks.len());
    for offset in 0..frames {
        let frame = first
            .frame
            .checked_add(
                u64::try_from(offset).map_err(|_| VectorError::Limit("landmark scan work"))?,
            )
            .ok_or(VectorError::Limit("landmark scan work"))?;
        let end = shape.reveal_at(frame).end;
        if !end.is_finite() {
            return Err(VectorError::Numerical("reveal evaluation"));
        }
        while let Some(mark) = landmarks.get(result.len()) {
            let fraction = mark
                .fraction
                .ok_or(VectorError::Numerical("landmark fraction"))?;
            if end < fraction {
                break;
            }
            result.push(RevealLandmarkFrame {
                command_index: mark.command_index,
                subpath_index: mark.subpath_index,
                point: mark.point,
                distance: mark.distance,
                fraction,
                local_frame: frame,
            });
        }
        if result.len() == landmarks.len() {
            break;
        }
    }
    if result.len() != landmarks.len() {
        return Err(VectorError::Numerical("unreached reveal landmark"));
    }
    Ok(result)
}

// Clamp easing overshoot before interpolation so reveal ordering and morph's [0,1] contract hold.
fn interval<T, S: SceneTime>(
    keys: &[T],
    frame: S,
    time: impl Fn(&T) -> u64,
    easing: impl Fn(&T) -> Easing,
) -> (usize, usize, f64) {
    let next = keys.partition_point(|key| S::integer(time(key)) <= frame);
    if next == 0 {
        return (0, 0, 0.0);
    }
    if next == keys.len() {
        return (next - 1, next - 1, 0.0);
    }
    let a = next - 1;
    let curve = easing(&keys[a]);
    // The partition proves this is strictly before the next key, including huge intervals.
    let t = if curve == Easing::Step {
        0.0
    } else {
        curve
            .evaluate(frame.ratio(time(&keys[a]), time(&keys[next])))
            .clamp(0.0, 1.0)
    };
    (a, next, t)
}
// Borrowed geometry keeps the legacy vector wire stable while sharing source admission and clocks.
#[derive(Debug, Clone, Copy)]
pub struct PathGeometryRef<'a> {
    pub source: &'a VectorSource,
    pub reveal: Option<&'a VectorReveal>,
    pub morph: Option<&'a VectorMorph>,
}

impl VectorShape {
    pub fn path_geometry(&self) -> PathGeometryRef<'_> {
        PathGeometryRef {
            source: &self.source,
            reveal: self.reveal.as_ref(),
            morph: self.morph.as_ref(),
        }
    }
    pub fn reveal_at(&self, frame: u64) -> RevealRange {
        self.path_geometry().reveal_at(frame)
    }
    pub fn reveal_at_sample(&self, frame: crate::FrameSample) -> RevealRange {
        self.path_geometry().reveal_at_sample(frame)
    }
    pub fn morph_at(&self, frame: u64) -> f64 {
        self.path_geometry().morph_at(frame)
    }
    pub fn morph_at_sample(&self, frame: crate::FrameSample) -> f64 {
        self.path_geometry().morph_at_sample(frame)
    }
    pub(crate) fn validation_errors(
        &self,
        limits: &ResourceLimits,
        assets: &BTreeMap<&str, AssetKind>,
        duration: u64,
        path: &str,
    ) -> Vec<ValidationError> {
        let mut errors = Vec::new();
        let mut fail = |field: &str, message: String| {
            errors.push(ValidationError {
                path: format!("{path}.{field}"),
                message,
            })
        };
        if !self.fill && self.stroke.is_none() {
            fail("fill", "vector requires fill or stroke".into());
        }
        if self.reveal.is_some() && self.stroke.is_none() {
            fail("reveal", "arc reveal requires a stroke".into());
        }
        // Retain the legacy diagnostic order while sharing each borrowed validation stage.
        errors.extend(
            self.path_geometry()
                .source_validation_errors(limits, assets, path),
        );
        let mut fail = |field: &str, message: String| {
            errors.push(ValidationError {
                path: format!("{path}.{field}"),
                message,
            })
        };
        if let Some(stroke) = &self.stroke {
            if let Err(error) = stroke.validate(&limits.vector) {
                fail("stroke", error.to_string());
            }
            if stroke.width > limits.max_abs_coordinate {
                fail("stroke.width", "stroke exceeds coordinate budget".into());
            }
        }
        errors.extend(
            self.path_geometry()
                .track_validation_errors(limits, duration, path),
        );
        errors
    }
    pub(crate) fn keyframe_count(&self) -> usize {
        self.path_geometry().keyframe_count()
    }
    pub(crate) fn command_count(&self) -> usize {
        self.path_geometry().command_count()
    }
}

impl PathGeometryRef<'_> {
    // Preserve exact scene clocks; each primitive applies this interval to its own geometry.
    pub fn reveal_at(&self, frame: u64) -> RevealRange {
        self.reveal_time(frame)
    }
    pub fn reveal_at_sample(&self, frame: crate::FrameSample) -> RevealRange {
        self.reveal_time(frame)
    }
    fn reveal_time<T: SceneTime>(&self, frame: T) -> RevealRange {
        let Some(track) = self.reveal.filter(|track| !track.keyframes.is_empty()) else {
            return RevealRange::default();
        };
        let (a, b, t) = interval(&track.keyframes, frame, |key| key.frame, |key| key.easing);
        let (a, b) = (track.keyframes[a].range, track.keyframes[b].range);
        RevealRange {
            start: a.start * (1.0 - t) + b.start * t,
            end: a.end * (1.0 - t) + b.end * t,
        }
    }
    pub fn morph_at(&self, frame: u64) -> f64 {
        self.morph_time(frame)
    }
    pub fn morph_at_sample(&self, frame: crate::FrameSample) -> f64 {
        self.morph_time(frame)
    }
    fn morph_time<T: SceneTime>(&self, frame: T) -> f64 {
        let Some(track) = self.morph.filter(|track| !track.keyframes.is_empty()) else {
            return 0.0;
        };
        let (a, b, t) = interval(&track.keyframes, frame, |key| key.frame, |key| key.easing);
        track.keyframes[a].progress * (1.0 - t) + track.keyframes[b].progress * t
    }

    pub(crate) fn source_validation_errors(
        &self,
        limits: &ResourceLimits,
        assets: &BTreeMap<&str, AssetKind>,
        path: &str,
    ) -> Vec<ValidationError> {
        let mut errors = Vec::new();
        let mut fail = |field: &str, message: String| {
            errors.push(ValidationError {
                path: format!("{path}.{field}"),
                message,
            })
        };
        for (field, source) in std::iter::once(("source", self.source))
            .chain(self.morph.iter().map(|m| ("morph.target", &m.target)))
        {
            match source {
                VectorSource::Inline { path: source } => {
                    if let Err(error) = source.validate(&limits.vector) {
                        fail(field, error.to_string());
                    }
                    if source
                        .control_bounds(&limits.vector)
                        .ok()
                        .flatten()
                        .is_some_and(|b| {
                            b.min
                                .into_iter()
                                .chain(b.max)
                                .any(|v| v.abs() > limits.max_abs_coordinate)
                        })
                    {
                        fail(field, "vector coordinates exceed coordinate budget".into());
                    }
                }
                VectorSource::SvgPath { asset, path_id } => {
                    if assets.get(asset.as_str()) != Some(&AssetKind::Svg) {
                        fail(
                            field,
                            "named vector path requires a declared SVG asset".into(),
                        );
                    }
                    if !crate::valid_id(path_id) {
                        fail(field, "path_id must contain 1–128 ASCII letters, digits, underscores, dots or hyphens".into());
                    }
                }
            }
        }
        errors
    }
    pub(crate) fn track_validation_errors(
        &self,
        limits: &ResourceLimits,
        duration: u64,
        path: &str,
    ) -> Vec<ValidationError> {
        let mut errors = Vec::new();
        let mut fail = |field: &str, message: String| {
            errors.push(ValidationError {
                path: format!("{path}.{field}"),
                message,
            })
        };
        if let Some(track) = &self.reveal {
            if track.keyframes.is_empty() || track.keyframes.len() > limits.max_keyframes {
                fail(
                    "reveal.keyframes",
                    "reveal requires a bounded nonempty keyframe list".into(),
                );
            } else {
                for (index, key) in track.keyframes.iter().enumerate() {
                    if key.frame >= duration
                        || index > 0 && key.frame <= track.keyframes[index - 1].frame
                    {
                        fail("reveal.keyframes", "reveal frames must strictly increase within the content clock duration".into());
                        break;
                    }
                    if let Err(error) = key.range.validate() {
                        fail("reveal.keyframes", error.to_string());
                        break;
                    }
                    if let Err(error) = key.easing.validate() {
                        fail("reveal.keyframes", error);
                        break;
                    }
                }
            }
        }
        if let Some(track) = &self.morph {
            if track.keyframes.is_empty() || track.keyframes.len() > limits.max_keyframes {
                fail(
                    "morph.keyframes",
                    "morph requires a bounded nonempty keyframe list".into(),
                );
            } else {
                for (index, key) in track.keyframes.iter().enumerate() {
                    if key.frame >= duration
                        || index > 0 && key.frame <= track.keyframes[index - 1].frame
                    {
                        fail(
                            "morph.keyframes",
                            "morph frames must strictly increase within the content clock duration"
                                .into(),
                        );
                        break;
                    }
                    if !key.progress.is_finite() || !(0.0..=1.0).contains(&key.progress) {
                        fail(
                            "morph.keyframes",
                            "morph progress must be finite and in [0,1]".into(),
                        );
                        break;
                    }
                    if let Err(error) = key.easing.validate() {
                        fail("morph.keyframes", error);
                        break;
                    }
                }
            }
            if let (VectorSource::Inline { path: a }, VectorSource::Inline { path: b }) =
                (self.source, &track.target)
            {
                // Validate correspondence even when the first rendered frame has progress zero.
                if let Err(error) = a.morph(b, 0.0, &limits.vector) {
                    fail("morph.target", error.to_string());
                }
            }
        }
        errors
    }
    pub(crate) fn validation_errors(
        &self,
        limits: &ResourceLimits,
        assets: &BTreeMap<&str, AssetKind>,
        duration: u64,
        path: &str,
    ) -> Vec<ValidationError> {
        let mut errors = self.source_validation_errors(limits, assets, path);
        errors.extend(self.track_validation_errors(limits, duration, path));
        errors
    }
    pub(crate) fn keyframe_count(&self) -> usize {
        self.reveal
            .as_ref()
            .map_or(0, |t| t.keyframes.len())
            .saturating_add(self.morph.as_ref().map_or(0, |t| t.keyframes.len()))
    }
    pub(crate) fn command_count(&self) -> usize {
        let count = |s: &VectorSource| match s {
            VectorSource::Inline { path } => path.commands.len(),
            _ => 0,
        };
        count(self.source).saturating_add(self.morph.as_ref().map_or(0, |t| count(&t.target)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Scene, migrate_to_v3, migrate_to_v4, schema_json_for_version};
    use serde_json::{Value, json};

    #[test]
    fn linear_reveal_landmarks_use_first_crossing_and_exact_audio_clock() {
        let value = json!({"source":{"type":"inline","path":{"commands":[
            {"type":"move","to":[0,0]},{"type":"line","to":[3,0]},{"type":"line","to":[3,4]}]}},
            "fill":false,"stroke":{"width":1},"reveal":{"keyframes":[
                {"frame":10,"range":{"start":0,"end":0}},
                {"frame":110,"range":{"start":0,"end":1}}]}});
        let shape: VectorShape = serde_json::from_value(value).unwrap();
        let marks = linear_reveal_landmark_frames(&shape, &VectorLimits::default()).unwrap();
        assert_eq!(
            marks.iter().map(|m| m.local_frame).collect::<Vec<_>>(),
            [53, 110]
        );
        assert_eq!(marks[0].fraction, 3.0 / 7.0);
        assert!(shape.reveal_at(52).end < marks[0].fraction);
        assert!(shape.reveal_at(53).end >= marks[0].fraction);
        let fps = rve_core::FrameRate::new(30_000, 1_001).unwrap();
        assert_eq!(
            fps.frame_ticks_floor(marks[0].local_frame, 48_000).unwrap(),
            84_884
        );
        // A wide starting frame must not be rounded through an f64 absolute-frame conversion.
        let mut wide = shape.clone();
        let base = (1_u64 << 54) + 7;
        wide.reveal.as_mut().unwrap().keyframes[0].frame = base;
        wide.reveal.as_mut().unwrap().keyframes[1].frame = base + 100;
        let marks = linear_reveal_landmark_frames(&wide, &VectorLimits::default()).unwrap();
        assert_eq!(marks[0].local_frame, base + 43);
        assert_eq!(marks[1].local_frame, base + 100);
    }

    #[test]
    fn eased_landmark_scan_finds_first_crossings_and_preserves_wide_clocks() {
        let value = json!({"source":{"type":"inline","path":{"commands":[
            {"type":"move","to":[0,0]},{"type":"line","to":[4,0]},{"type":"line","to":[5,0]}]}},
            "fill":false,"stroke":{"width":1},"reveal":{"keyframes":[
                {"frame":10,"range":{"start":0,"end":0}},
                {"frame":110,"range":{"start":0,"end":1}}]}});
        let mut shape: VectorShape = serde_json::from_value(value).unwrap();
        for easing in [
            Easing::Linear,
            Easing::Step,
            Easing::CubicBezier {
                x1: 0.42,
                y1: 0.0,
                x2: 0.58,
                y2: 1.0,
            },
            Easing::Bounce,
            Easing::Elastic,
            Easing::Spring {
                mass: 1.0,
                stiffness: 100.0,
                damping: 10.0,
                initial_velocity: 0.0,
            },
        ] {
            shape.reveal.as_mut().unwrap().keyframes[0].easing = easing;
            let marks = scan_reveal_landmark_frames(&shape, &VectorLimits::default()).unwrap();
            for mark in &marks {
                // Exhaustive reference verifies the first crossing even if easing reverses.
                let expected = (10..=110)
                    .find(|frame| shape.reveal_at(*frame).end >= mark.fraction)
                    .unwrap();
                assert_eq!(mark.local_frame, expected, "{easing:?}");
            }
            if easing == Easing::Step {
                assert_eq!(
                    marks.iter().map(|m| m.local_frame).collect::<Vec<_>>(),
                    [110, 110]
                );
            }
            if easing == Easing::Bounce {
                let after_first = (marks[0].local_frame + 1..110)
                    .any(|frame| shape.reveal_at(frame).end < marks[0].fraction);
                assert!(after_first, "control must cross and then recede");
            }
        }
        shape.reveal.as_mut().unwrap().keyframes[0].easing = Easing::Linear;
        let linear = linear_reveal_landmark_frames(&shape, &VectorLimits::default()).unwrap();
        assert_eq!(
            scan_reveal_landmark_frames(&shape, &VectorLimits::default()).unwrap(),
            linear
        );
        let base = (1_u64 << 54) + 7;
        shape.reveal.as_mut().unwrap().keyframes[0].frame = base;
        shape.reveal.as_mut().unwrap().keyframes[1].frame = base + 100;
        let wide = scan_reveal_landmark_frames(&shape, &VectorLimits::default()).unwrap();
        assert_eq!(wide[0].local_frame, base + 80);
        assert_eq!(wide[1].local_frame, base + 100);
        let limits = VectorLimits {
            max_work: 128 * 101 + 5,
            ..Default::default()
        };
        assert!(matches!(
            scan_reveal_landmark_frames(&shape, &limits),
            Err(rve_core::vector::VectorError::Limit("landmark scan work"))
        ));
        shape.reveal.as_mut().unwrap().keyframes[0].frame = 0;
        shape.reveal.as_mut().unwrap().keyframes[1].frame = u64::MAX;
        // Admission fails before attempting a duration-sized scan.
        assert!(matches!(
            scan_reveal_landmark_frames(&shape, &VectorLimits::default()),
            Err(rve_core::vector::VectorError::Limit("landmark scan work"))
        ));
    }

    #[test]
    fn landmark_reveal_query_rejects_unsupported_shapes_and_limits() {
        let mut value = shape();
        value.as_object_mut().unwrap().remove("morph");
        let mut changed: VectorShape = serde_json::from_value(value).unwrap();
        changed.reveal.as_mut().unwrap().keyframes[0].easing = Easing::Bounce;
        assert!(linear_reveal_landmark_frames(&changed, &VectorLimits::default()).is_err());
        changed.reveal.as_mut().unwrap().keyframes[0].easing = Easing::Linear;
        changed.source = VectorSource::SvgPath {
            asset: "svg".into(),
            path_id: "trace".into(),
        };
        assert!(linear_reveal_landmark_frames(&changed, &VectorLimits::default()).is_err());
        let mut value = shape();
        value.as_object_mut().unwrap().remove("morph");
        let shape: VectorShape = serde_json::from_value(value).unwrap();
        let limits = VectorLimits {
            max_work: 2,
            ..VectorLimits::default()
        };
        assert!(linear_reveal_landmark_frames(&shape, &limits).is_err());
    }
    fn path() -> Value {
        json!({"commands":[{"type":"move","to":[2,8]},{"type":"line","to":[26,8]}]})
    }
    fn shape() -> Value {
        json!({"source":{"type":"inline","path":path()},"fill":false,"stroke":{"width":2},
        "reveal":{"keyframes":[{"frame":0,"range":{"start":0,"end":0}},{"frame":8,"range":{"start":0,"end":1}}]},
        "morph":{"target":{"type":"inline","path":path()},"keyframes":[{"frame":0,"progress":0},{"frame":8,"progress":1}]}})
    }
    fn scene(shape: Value) -> Scene {
        serde_json::from_value(json!({"schema_version":4,"name":"vector contract","width":32,"height":32,
        "fps":{"numerator":60,"denominator":1},"duration_frames":16,"background":[0,0,0,0],"fonts":[],"layers":[
        {"id":"path","color":[1,1,1,1],"content":{"type":"vector","shape":shape}}]})).unwrap()
    }
    #[test]
    fn old_contracts_reject_vector_content_in_layer_and_mask_and_null_keys() {
        let original = serde_json::to_value(scene(shape())).unwrap();
        for version in 1..=3 {
            let mut value = original.clone();
            value["schema_version"] = version.into();
            assert!(serde_json::from_value::<Scene>(value.clone()).is_err());
            value["layers"][0]["mask"] = json!({"content":value["layers"][0]["content"]});
            value["layers"][0]["content"] = json!({"type":"circle","radius":3});
            assert!(serde_json::from_value::<Scene>(value).is_err());
            let mut value = original.clone();
            value["schema_version"] = version.into();
            value["layers"][0]["content"] = json!({"type":"circle","radius":3,"shape":null});
            assert!(serde_json::from_value::<Scene>(value).is_err());
            let mut built = scene(shape());
            built.schema_version = version;
            assert!(built.validate().is_err());
        }
        assert_eq!(
            schema_json_for_version(3).unwrap(),
            serde_json::from_str::<Value>(include_str!("../../../schema/scene-v3.schema.json"))
                .unwrap()
        );
        assert_eq!(
            schema_json_for_version(3).unwrap()["$defs"]["Content"]["oneOf"]
                .as_array()
                .unwrap()
                .len(),
            6
        );
    }
    #[test]
    fn all_vector_objects_are_strict_and_v4_migration_preserves_legacy_state() {
        let original = serde_json::to_value(scene(shape())).unwrap();
        for pointer in [
            "/layers/0/content",
            "/layers/0/content/shape",
            "/layers/0/content/shape/source",
            "/layers/0/content/shape/source/path",
            "/layers/0/content/shape/source/path/commands/0",
            "/layers/0/content/shape/stroke",
            "/layers/0/content/shape/reveal",
            "/layers/0/content/shape/reveal/keyframes/0",
            "/layers/0/content/shape/reveal/keyframes/0/range",
            "/layers/0/content/shape/morph",
            "/layers/0/content/shape/morph/target",
            "/layers/0/content/shape/morph/keyframes/0",
        ] {
            let mut value = original.clone();
            value
                .pointer_mut(pointer)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert("unknown".into(), json!(1));
            assert!(serde_json::from_value::<Scene>(value).is_err(), "{pointer}");
        }
        for version in 1..=3 {
            let mut legacy = scene(shape());
            legacy.schema_version = version;
            legacy.layers[0].content = crate::Content::Circle { radius: 3.0 };
            let migrated = migrate_to_v4(&legacy).unwrap();
            let mut restored = migrated.clone();
            restored.schema_version = version;
            assert_eq!(legacy, restored);
            assert_eq!(migrate_to_v4(&migrated).unwrap(), migrated);
            assert!(migrate_to_v3(&migrated).is_err());
        }
    }
    #[test]
    fn vector_keys_topology_references_and_aggregate_budgets_validate() {
        let valid = scene(shape());
        assert!(valid.validate().is_ok());
        for (pointer, value) in [
            ("/reveal/keyframes/1/frame", json!(0)),
            ("/reveal/keyframes/1/range/end", json!(2)),
            ("/morph/keyframes/1/progress", json!(-0.1)),
            ("/morph/keyframes/1/frame", json!(16)),
            ("/stroke/width", json!(0)),
            ("/morph/target/path/commands/1/type", json!("move")),
        ] {
            let mut changed = shape();
            *changed
                .pointer_mut(pointer)
                .unwrap_or_else(|| panic!("{pointer}")) = value;
            assert!(scene(changed).validate().is_err(), "{pointer}");
        }
        let mut changed = shape();
        changed["source"] = json!({"type":"svg_path","asset":"missing","path_id":"path"});
        assert!(scene(changed).validate().is_err());
        let limits = ResourceLimits {
            max_total_vector_commands: 3,
            ..ResourceLimits::default()
        };
        assert!(valid.validate_with_limits(&limits).is_err());
        let limits = ResourceLimits {
            max_keyframes: 3,
            ..ResourceLimits::default()
        };
        assert!(valid.validate_with_limits(&limits).is_err());
        let limits = ResourceLimits {
            vector: VectorLimits {
                max_commands: 1,
                ..VectorLimits::default()
            },
            ..ResourceLimits::default()
        };
        assert!(valid.validate_with_limits(&limits).is_err());
    }
    #[test]
    fn reveal_morph_easing_clamps_and_large_frame_random_access_preserve_order() {
        let mut shape: VectorShape = serde_json::from_value(shape()).unwrap();
        let base = u64::MAX - 9;
        for key in &mut shape.reveal.as_mut().unwrap().keyframes {
            key.frame += base;
            key.easing = Easing::Elastic;
        }
        for key in &mut shape.morph.as_mut().unwrap().keyframes {
            key.frame += base;
            key.easing = Easing::Elastic;
        }
        for frame in [base + 4, u64::MAX, base, base + 1, base + 4] {
            let range = shape.reveal_at(frame);
            range.validate().unwrap();
            assert!((0.0..=1.0).contains(&shape.morph_at(frame)));
        }
        assert_eq!(
            shape.reveal_at(base),
            RevealRange {
                start: 0.0,
                end: 0.0
            }
        );
        assert_eq!(shape.reveal_at(base + 8), RevealRange::default());
    }
}
