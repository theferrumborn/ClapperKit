//! Scene14 sampled glyph-distance geometry with f64 animation before renderer rebasing.

use crate::sample::SceneTime;
use crate::{LiquidBlob, ValidationError, Validator};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GlyphField {
    /// Text source from which glyph distances are constructed.
    pub glyph: GlyphFieldSource,
    #[schemars(length(max = 32))]
    /// Animated blobs combined with the glyph field.
    pub blobs: Vec<LiquidBlob>,
    /// Union or intersection used to combine field shapes.
    pub operation: GlyphFieldOperation,
    #[schemars(range(min = 0, max = 128))]
    /// Smooth-combination radius in layer-local pixels.
    pub smoothness: f64,
    #[schemars(range(min = 0, max = 64))]
    /// Coverage transition width in layer-local pixels.
    pub soft_edge: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GlyphFieldSource {
    /// Text used to construct the glyph field.
    pub text: String,
    /// ID of the font used to shape the text.
    pub font: String,
    #[schemars(schema_with = "positive_length_schema")]
    /// Font size in layer-local pixels.
    pub size: f64,
    #[schemars(schema_with = "positive_length_schema")]
    /// Maximum text layout width in layer-local pixels.
    pub max_width: f64,
    #[schemars(range(min = 1, max = 255))]
    /// Glyph mask alpha threshold from 1 to 255.
    pub alpha_threshold: u8,
    #[schemars(range(min = 0.5, max = 4))]
    /// Distance field texel size in layer-local pixels.
    pub texel_size: f64,
    #[schemars(range(min = 2, max = 128))]
    /// Maximum stored distance in layer-local pixels.
    pub distance_range: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GlyphFieldOperation {
    Union,
    Intersection,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EvaluatedGlyphField {
    pub blobs: Vec<EvaluatedGlyphBlob>,
    pub operation: GlyphFieldOperation,
    pub smoothness: f64,
    pub soft_edge: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct EvaluatedGlyphBlob {
    // Preserve local translation detail until the renderer chooses a common rebased origin.
    pub center: [f64; 2],
    pub radius: f64,
}

fn positive_length_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    // The schema agrees with runtime positivity while allowing positive fractional lengths.
    schemars::json_schema!({"type":"number","exclusiveMinimum":0.0})
}

impl GlyphField {
    pub fn evaluate(&self, frame: u64, path: &str) -> Result<EvaluatedGlyphField, ValidationError> {
        self.evaluate_at(frame, path)
    }

    pub fn evaluate_sample(
        &self,
        frame: crate::FrameSample,
        path: &str,
    ) -> Result<EvaluatedGlyphField, ValidationError> {
        self.evaluate_at(frame, path)
    }

    pub(crate) fn evaluate_at<T: SceneTime>(
        &self,
        frame: T,
        path: &str,
    ) -> Result<EvaluatedGlyphField, ValidationError> {
        if self.blobs.len() > 32 {
            return Err(ValidationError {
                path: format!("{path}.blobs"),
                message: "glyph field allows at most 32 blobs".into(),
            });
        }
        let scalar = |value: f64, path: String, positive: bool| {
            if !value.is_finite() || (positive && value <= 0.0) {
                Err(ValidationError {
                    path,
                    message: format!(
                        "glyph field sample at frame {frame} must be finite f64{}",
                        if positive { " and positive" } else { "" }
                    ),
                })
            } else {
                // As with existing liquid metadata, signed zero has one evaluated identity.
                Ok(if value == 0.0 { 0.0 } else { value })
            }
        };
        let mut blobs = Vec::with_capacity(self.blobs.len());
        for (index, blob) in self.blobs.iter().enumerate() {
            let (center, radius) = blob.values_at(frame);
            let blob_path = format!("{path}.blobs[{index}]");
            blobs.push(EvaluatedGlyphBlob {
                center: [
                    scalar(center[0], format!("{blob_path}.center[0]"), false)?,
                    scalar(center[1], format!("{blob_path}.center[1]"), false)?,
                ],
                radius: scalar(radius, format!("{blob_path}.radius"), true)?,
            });
        }
        Ok(EvaluatedGlyphField {
            blobs,
            operation: self.operation,
            smoothness: scalar(self.smoothness, format!("{path}.smoothness"), false)?,
            soft_edge: scalar(self.soft_edge, format!("{path}.soft_edge"), false)?,
        })
    }
}

impl Validator<'_> {
    pub(crate) fn glyph_field(&mut self, field: &GlyphField, duration: u64, path: &str) {
        let source = &field.glyph;
        self.text_source(
            &source.text,
            &source.font,
            source.size,
            source.max_width,
            &format!("{path}.glyph"),
        );
        if source.alpha_threshold == 0 {
            self.fail(
                format!("{path}.glyph.alpha_threshold"),
                "glyph alpha threshold must be in [1,255]",
            );
        }
        for (name, value, minimum, maximum) in [
            ("glyph.texel_size", source.texel_size, 0.5, 4.0),
            ("glyph.distance_range", source.distance_range, 2.0, 128.0),
            ("smoothness", field.smoothness, 0.0, 128.0),
            ("soft_edge", field.soft_edge, 0.0, 64.0),
        ] {
            if !value.is_finite() || !(minimum..=maximum).contains(&value) {
                self.fail(
                    format!("{path}.{name}"),
                    format!("value must be finite and in [{minimum},{maximum}]"),
                );
            }
        }
        // Truncation must remain beyond the glyph/circle smoothing and coverage band.
        let required = field.smoothness + field.soft_edge * 0.5 + 2.0 * source.texel_size;
        if required.is_finite()
            && source.distance_range.is_finite()
            && source.distance_range < required
        {
            self.fail(
                format!("{path}.glyph.distance_range"),
                "glyph distance range must cover smoothness + soft_edge/2 + 2*texel_size",
            );
        }
        if field.blobs.len() > 32 {
            self.fail(
                format!("{path}.blobs"),
                "glyph field allows at most 32 blobs",
            );
            // Rejected oversized input cannot force per-blob track traversal.
            return;
        }
        // The zero-blob case is deliberately glyph-only; ordinary liquid still requires one blob.
        self.liquid_blobs(&field.blobs, duration, path);
    }
}
