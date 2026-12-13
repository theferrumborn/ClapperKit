//! Bounded animated smooth-union geometry shared by the renderer and cache evaluator.
use crate::sample::SceneTime;
use crate::{Keyframe, ValidationError, Validator};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiquidField {
    #[schemars(length(min = 1, max = 32))]
    /// Animated blobs combined into the liquid shape.
    pub blobs: Vec<LiquidBlob>,
    #[schemars(range(min = 0, max = 4096))]
    /// Smooth-union radius in layer-local pixels.
    pub smoothness: f64,
    #[schemars(range(min = 0, max = 64))]
    /// Coverage transition width in layer-local pixels.
    pub soft_edge: f64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiquidBlob {
    /// Blob centre in layer-local pixels.
    pub center: [f64; 2],
    /// Blob radius in local pixels.
    pub radius: f64,
    #[serde(default)]
    /// Tracks that animate the centre or radius.
    pub animations: Vec<LiquidTrack>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiquidTrack {
    /// Blob coordinate or radius controlled by this track.
    pub property: LiquidProperty,
    /// Ordered keys on the source layer clock or the mask owner clock.
    pub keyframes: Vec<Keyframe>,
}
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LiquidProperty {
    X,
    Y,
    Radius,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EvaluatedLiquidField {
    pub blobs: Vec<EvaluatedLiquidBlob>,
    pub smoothness: f32,
    pub soft_edge: f32,
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct EvaluatedLiquidBlob {
    pub center: [f32; 2],
    pub radius: f32,
}

impl LiquidBlob {
    pub(crate) fn values_at<T: SceneTime>(&self, frame: T) -> ([f64; 2], f64) {
        // Share exact rational sampling without moving legacy liquid's f32 rounding boundary.
        let mut center = self.center;
        let mut radius = self.radius;
        for track in &self.animations {
            let value = frame.keyframes(&track.keyframes);
            match track.property {
                LiquidProperty::X => center[0] = value,
                LiquidProperty::Y => center[1] = value,
                LiquidProperty::Radius => radius = value,
            }
        }
        (center, radius)
    }
}

impl LiquidField {
    pub fn work(&self, width: u32, height: u32) -> Result<u64, ValidationError> {
        u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(4)?.checked_mul(self.blobs.len() as u64))
            .filter(|_| width > 0 && height > 0)
            .ok_or_else(|| ValidationError {
                path: "liquid".into(),
                message: "invalid or overflowing liquid work".into(),
            })
    }
    pub fn evaluate(
        &self,
        frame: u64,
        path: &str,
    ) -> Result<EvaluatedLiquidField, ValidationError> {
        self.evaluate_at(frame, path)
    }
    pub fn evaluate_sample(
        &self,
        frame: crate::FrameSample,
        path: &str,
    ) -> Result<EvaluatedLiquidField, ValidationError> {
        self.evaluate_at(frame, path)
    }
    pub(crate) fn evaluate_at<T: SceneTime>(
        &self,
        frame: T,
        path: &str,
    ) -> Result<EvaluatedLiquidField, ValidationError> {
        let scalar = |value: f64, path: String, positive: bool| {
            let rounded = value as f32;
            if !value.is_finite() || !rounded.is_finite() || (positive && rounded <= 0.0) {
                Err(ValidationError {
                    path,
                    message: format!(
                        "liquid sample at frame {frame} must be finite f32{}",
                        if positive { " and positive" } else { "" }
                    ),
                })
            } else {
                // Normalize signed zero so equal evaluated geometry has one cache representation.
                Ok(if rounded == 0.0 { 0.0 } else { rounded })
            }
        };
        let mut blobs = Vec::with_capacity(self.blobs.len());
        for (index, blob) in self.blobs.iter().enumerate() {
            let (center, radius) = blob.values_at(frame);
            let blob_path = format!("{path}.blobs[{index}]");
            blobs.push(EvaluatedLiquidBlob {
                center: [
                    scalar(center[0], format!("{blob_path}.center[0]"), false)?,
                    scalar(center[1], format!("{blob_path}.center[1]"), false)?,
                ],
                radius: scalar(radius, format!("{blob_path}.radius"), true)?,
            });
        }
        Ok(EvaluatedLiquidField {
            blobs,
            smoothness: scalar(self.smoothness, format!("{path}.smoothness"), false)?,
            soft_edge: scalar(self.soft_edge, format!("{path}.soft_edge"), false)?,
        })
    }
}
impl Validator<'_> {
    pub(crate) fn liquid(&mut self, field: &LiquidField, duration: u64, path: &str) {
        if !(1..=32).contains(&field.blobs.len()) {
            self.fail(format!("{path}.blobs"), "liquid field requires 1–32 blobs");
        }
        for (name, value, maximum) in [
            ("smoothness", field.smoothness, 4096.0),
            ("soft_edge", field.soft_edge, 64.0),
        ] {
            if !value.is_finite() || !(0.0..=maximum).contains(&value) {
                self.fail(
                    format!("{path}.{name}"),
                    format!("value must be finite and in [0,{maximum}]"),
                );
            }
        }
        self.liquid_blobs(&field.blobs, duration, path);
    }

    pub(crate) fn liquid_blobs(&mut self, blobs: &[LiquidBlob], duration: u64, path: &str) {
        // Both primitives admit every authored track, including dormant source and mask content.
        for (index, blob) in blobs.iter().enumerate() {
            let blob_path = format!("{path}.blobs[{index}]");
            if !blob.center.iter().all(|value| self.coordinate(*value)) {
                self.fail(
                    format!("{blob_path}.center"),
                    "center must be finite and within coordinate budget",
                );
            }
            if !self.positive(blob.radius) {
                self.fail(
                    format!("{blob_path}.radius"),
                    "radius must be positive, finite and within coordinate budget",
                );
            }
            let mut properties = BTreeSet::new();
            for (track_index, track) in blob.animations.iter().enumerate() {
                let track_path = format!("{blob_path}.animations[{track_index}]");
                self.keyframes = self.keyframes.saturating_add(track.keyframes.len());
                if !properties.insert(track.property) {
                    self.fail(
                        format!("{track_path}.property"),
                        "duplicate liquid animation property",
                    );
                }
                if track.keyframes.is_empty() {
                    self.fail(
                        format!("{track_path}.keyframes"),
                        "track requires at least one keyframe",
                    );
                }
                let mut previous = None;
                for (key_index, key) in track.keyframes.iter().enumerate() {
                    let key_path = format!("{track_path}.keyframes[{key_index}]");
                    if previous.is_some_and(|frame| key.frame <= frame) {
                        self.fail(
                            format!("{key_path}.frame"),
                            "keyframe positions must be strictly increasing",
                        );
                    }
                    previous = Some(key.frame);
                    if key.frame > duration {
                        self.fail(
                            format!("{key_path}.frame"),
                            "keyframe lies beyond project duration",
                        );
                    }
                    if !self.coordinate(key.value)
                        || (track.property == LiquidProperty::Radius && key.value <= 0.0)
                    {
                        self.fail(
                            format!("{key_path}.value"),
                            "liquid key value must be bounded and finite; radius must be positive",
                        );
                    }
                    if let Err(error) = key.easing.validate() {
                        self.fail(format!("{key_path}.easing"), error);
                    }
                }
            }
        }
    }
}
