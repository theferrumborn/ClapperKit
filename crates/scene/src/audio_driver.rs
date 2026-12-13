//! Bounded declarations for driving one layer transform property from mixed root audio.
use crate::{Property, ResourceLimits, Scene, ValidationError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AudioEnvelopeMeasure {
    Rms,
    Peak,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioEnvelopeDriver {
    /// Transform property controlled by the envelope.
    pub property: Property,
    /// RMS or peak level measured in the sample window.
    pub measure: AudioEnvelopeMeasure,
    #[schemars(range(min = 1, max = 3840000))]
    /// Length of the analysis window in output sample frames.
    pub window_samples: u32,
    /// Multiplier applied to the measured level.
    pub gain: f64,
    /// Offset added to the scaled level.
    pub bias: f64,
    /// Minimum allowed output property value.
    pub min: f64,
    /// Maximum allowed output property value.
    pub max: f64,
}

impl Scene {
    /// A validated scene has one shared mixed-root analysis configuration.
    pub fn audio_envelope_spec(&self) -> Option<(u32, AudioEnvelopeMeasure)> {
        self.layers
            .iter()
            .chain(
                self.compositions
                    .iter()
                    .flat_map(|definition| definition.layers.iter()),
            )
            .find_map(|layer| {
                layer
                    .audio_driver
                    .map(|driver| (driver.window_samples, driver.measure))
            })
    }
}

pub(crate) fn validation_errors(scene: &Scene, limits: &ResourceLimits) -> Vec<ValidationError> {
    let mut errors = Vec::new();
    let mut configuration = None;
    for (scope, layers) in std::iter::once((None, scene.layers.as_slice())).chain(
        scene
            .compositions
            .iter()
            .enumerate()
            .map(|(index, definition)| (Some(index), definition.layers.as_slice())),
    ) {
        for (index, layer) in layers.iter().enumerate() {
            let Some(driver) = layer.audio_driver else {
                continue;
            };
            let path = scope.map_or_else(
                || format!("layers[{index}].audio_driver"),
                |scope| format!("compositions[{scope}].layers[{index}].audio_driver"),
            );
            let mut fail = |field: &str, message: &str| {
                errors.push(ValidationError {
                    path: if field.is_empty() {
                        path.clone()
                    } else {
                        format!("{path}.{field}")
                    },
                    message: message.into(),
                })
            };
            // Dormant definitions are admitted too, before any sampled frame or cache lookup.
            if scene.schema_version < 16 {
                fail("", "audio drivers require schema v16");
            }
            if scene.audio.is_none() {
                fail("", "audio drivers require a root audio timeline");
            }
            if !(1..=3_840_000).contains(&driver.window_samples) {
                fail("window_samples", "window_samples must be in 1..=3840000");
            }
            for (field, value) in [
                ("gain", driver.gain),
                ("bias", driver.bias),
                ("min", driver.min),
                ("max", driver.max),
            ] {
                if !value.is_finite() || value.abs() > limits.max_abs_coordinate {
                    fail(
                        field,
                        "audio driver values must be finite and within the coordinate budget",
                    );
                }
            }
            if driver.min > driver.max {
                fail("min", "audio driver min must not exceed max");
            }
            if driver.property == Property::Opacity && (driver.min < 0.0 || driver.max > 1.0) {
                fail("", "opacity driver bounds must remain within 0..=1");
            }
            if layer
                .animations
                .iter()
                .any(|track| track.property == driver.property)
            {
                fail(
                    "property",
                    "audio driver conflicts with an authored track for the same property",
                );
            }
            if layer.rig_attachment.is_some()
                || layer.rig_playback.is_some()
                || layer.motion_path.is_some()
            {
                fail(
                    "",
                    "audio drivers do not support rig attachment/playback or motion paths",
                );
            }
            let current = (driver.window_samples, driver.measure);
            if configuration.is_some_and(|configuration| configuration != current) {
                fail(
                    "",
                    "all audio drivers must share one measure and window_samples configuration",
                );
            } else {
                configuration = Some(current);
            }
        }
    }
    errors
}
