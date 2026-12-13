//! Scene13 ordered procedural dabs; immutable path geometry is shared with vectors.

use crate::vector::{PathGeometryRef, RevealRange};
use crate::{
    AssetKind, FrameSample, ResourceLimits, ValidationError, VectorMorph, VectorReveal,
    VectorSource,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// Keep material parameters explicit: only absent reveal/morph have an implicit identity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrushStroke {
    /// Vector path supplying the brush trajectory.
    pub source: VectorSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional time-varying visible path range.
    pub reveal: Option<VectorReveal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional path morph toward a matching target.
    pub morph: Option<VectorMorph>,
    #[schemars(schema_with = "positive_length_schema")]
    /// Brush dab diameter in local units.
    pub width: f64,
    #[schemars(schema_with = "positive_length_schema")]
    /// Distance between dabs along the path in local units.
    pub spacing: f64,
    /// Brush tip shape and hardness.
    pub tip: BrushTip,
    #[schemars(range(min = 0, max = 1))]
    /// Brush opacity from zero to one.
    pub opacity: f64,
    #[schemars(range(min = 0, max = 1))]
    /// Amount of per-dab pigment variation.
    pub pigment_variation: f64,
    #[schemars(range(min = 0, max = 1))]
    /// Amount of per-dab placement jitter.
    pub jitter: f64,
    /// Brush pigment grain settings.
    pub grain: BrushGrain,
    /// Seed for deterministic dab variation.
    pub seed: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrushTip {
    #[schemars(range(min = 0.25, max = 4))]
    /// Tip width-to-height aspect ratio.
    pub aspect: f64,
    #[schemars(range(min = -360, max = 360))]
    /// Tip rotation in degrees.
    pub angle_deg: f64,
    #[schemars(range(min = 0, max = 1))]
    /// Tip edge hardness from zero to one.
    pub hardness: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrushGrain {
    #[schemars(range(min = 0, max = 1))]
    /// Grain strength from zero to one.
    pub amount: f64,
    #[schemars(schema_with = "positive_length_schema")]
    /// Grain cell size in local units.
    pub cell_size: f64,
}

fn positive_length_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    // Zero is invalid in both the wire schema and runtime, including an inactive grain field.
    schemars::json_schema!({"type":"number","exclusiveMinimum":0.0})
}

impl BrushStroke {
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
    pub fn reveal_at_sample(&self, frame: FrameSample) -> RevealRange {
        self.path_geometry().reveal_at_sample(frame)
    }
    pub fn morph_at(&self, frame: u64) -> f64 {
        self.path_geometry().morph_at(frame)
    }
    pub fn morph_at_sample(&self, frame: FrameSample) -> f64 {
        self.path_geometry().morph_at_sample(frame)
    }

    pub(crate) fn validation_errors(
        &self,
        limits: &ResourceLimits,
        assets: &BTreeMap<&str, AssetKind>,
        duration: u64,
        path: &str,
    ) -> Vec<ValidationError> {
        let mut errors = self
            .path_geometry()
            .validation_errors(limits, assets, duration, path);
        let mut fail = |field: &str, message: &str| {
            errors.push(ValidationError {
                path: format!("{path}.{field}"),
                message: message.into(),
            })
        };
        for (field, value) in [
            ("width", self.width),
            ("spacing", self.spacing),
            ("grain.cell_size", self.grain.cell_size),
        ] {
            if !value.is_finite() || value <= 0.0 || value > limits.max_abs_coordinate {
                fail(
                    field,
                    "brush length must be positive, finite and within coordinate budget",
                );
            }
        }
        for (field, value) in [
            ("opacity", self.opacity),
            ("pigment_variation", self.pigment_variation),
            ("jitter", self.jitter),
            ("tip.hardness", self.tip.hardness),
            ("grain.amount", self.grain.amount),
        ] {
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                fail(field, "brush amount must be finite and in [0,1]");
            }
        }
        if !self.tip.aspect.is_finite() || !(0.25..=4.0).contains(&self.tip.aspect) {
            fail("tip.aspect", "brush aspect must be finite and in [0.25,4]");
        }
        if !self.tip.angle_deg.is_finite() || !(-360.0..=360.0).contains(&self.tip.angle_deg) {
            fail(
                "tip.angle_deg",
                "brush angle must be finite and in [-360,360]",
            );
        }
        // SVG paths and full morph/boil arc lengths are resolved by immutable renderer admission.
        // Its count pass bounds every potential dab and tile reference before reveal or allocation.
        errors
    }
}
