//! Scene11 geometry modifiers validate semantic point identities before vector preparation.

use crate::vector::{PathCommand, VectorPath};
use crate::{Content, FrameRate, Layer, ResourceLimits, Scene, ValidationError, VectorSource};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_BOIL_CONTROL_VISITS: u64 = 1_048_576;
const MAX_SOURCE_COMMANDS: usize = 16_384;
const MAX_SOURCE_BYTES: u64 = 16 * 1_048_576;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeometryModifiers {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional animated variation of source vector geometry.
    pub source_boil: Option<LineBoil>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional animated variation of mask vector geometry.
    pub mask_boil: Option<LineBoil>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LineBoil {
    /// ID of the vector path whose points move.
    pub path_id: String,
    /// Rational drawings per second, independently of the output FPS.
    pub drawing_rate_hz: FrameRate,
    /// Maximum absolute X/Y offsets in path-local units; both zero is exact identity.
    #[schemars(schema_with = "amplitude_schema")]
    pub amplitude: [f64; 2],
    #[serde(default)]
    /// Seed for deterministic drawing variation.
    pub seed: u64,
    /// Move/Line contribute to; Cubic contributes control1/control2/to; Close adds no slot.
    #[schemars(length(min = 1, max = 49152))]
    pub point_ids: Vec<String>,
}

fn amplitude_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::Schema::try_from(serde_json::json!({
        "type":"array", "minItems":2, "maxItems":2,
        "items":{"type":"number","minimum":0}
    }))
    .expect("fixed amplitude schema is an object")
}

pub fn control_point_count(path: &VectorPath) -> Result<usize, String> {
    path.commands.iter().try_fold(0usize, |count, command| {
        count
            .checked_add(match command {
                PathCommand::Move { .. } | PathCommand::Line { .. } => 1,
                PathCommand::Cubic { .. } => 3,
                PathCommand::Close {} => 0,
            })
            .ok_or_else(|| "vector control-point count overflow".into())
    })
}

impl LineBoil {
    pub fn is_active(&self) -> bool {
        self.amplitude.iter().any(|value| *value != 0.0)
    }

    pub fn validate_parameters(&self, limits: &ResourceLimits) -> Result<(), String> {
        if !crate::valid_id(&self.path_id) {
            return Err(
                "path_id requires 1–128 ASCII letters, digits, underscores, dots or hyphens".into(),
            );
        }
        self.drawing_rate_hz
            .validate()
            .map_err(|error| error.to_string())?;
        if !limits.max_abs_coordinate.is_finite() || limits.max_abs_coordinate <= 0.0 {
            return Err("coordinate budget must be finite and positive".into());
        }
        if self
            .amplitude
            .iter()
            .any(|value| !value.is_finite() || *value < 0.0 || *value > limits.max_abs_coordinate)
        {
            return Err(
                "amplitude must be finite, nonnegative and within the coordinate budget".into(),
            );
        }
        // Count and total ID bytes are bounded before aliases maps or copied plans are allocated.
        let maximum = limits
            .vector
            .max_commands
            .min(MAX_SOURCE_COMMANDS)
            .saturating_mul(3);
        if self.point_ids.is_empty()
            || self.point_ids.len() > maximum
            || self.point_ids.len() as u128
                > u128::from(
                    limits
                        .max_declared_boil_control_slots
                        .min(MAX_BOIL_CONTROL_VISITS),
                )
        {
            return Err("point ID count exceeds the bounded source control-slot budget".into());
        }
        let mut bytes = 0u64;
        for id in &self.point_ids {
            if !crate::valid_id(id) {
                return Err(
                    "point IDs require 1–128 ASCII letters, digits, underscores, dots or hyphens"
                        .into(),
                );
            }
            bytes = bytes.saturating_add(id.len() as u64);
            if bytes > limits.max_scene_bytes.min(MAX_SOURCE_BYTES) {
                return Err("point ID bytes exceed the source byte budget".into());
            }
        }
        Ok(())
    }

    /// Validate resolved inline or immutable SVG paths without compiling/flattening or cloning them.
    pub fn validate_resolved(
        &self,
        source: &VectorPath,
        target: Option<&VectorPath>,
        limits: &ResourceLimits,
    ) -> Result<(), String> {
        self.validate_parameters(limits)?;
        for path in std::iter::once(source).chain(target) {
            if path.commands.len() > limits.vector.max_commands.min(MAX_SOURCE_COMMANDS) {
                return Err("resolved path command count exceeds source budget".into());
            }
            path.validate(&limits.vector)
                .map_err(|error| error.to_string())?;
            if control_point_count(path)? != self.point_ids.len() {
                return Err("point ID count does not match resolved control slots".into());
            }
        }
        if let Some(target) = target
            && (source.fill_rule != target.fill_rule
                || source.commands.len() != target.commands.len()
                || source
                    .commands
                    .iter()
                    .zip(&target.commands)
                    .any(|(a, b)| std::mem::discriminant(a) != std::mem::discriminant(b)))
        {
            return Err("source/target vector topology differs".into());
        }
        self.validate_path(source, limits)?;
        if let Some(target) = target {
            self.validate_path(target, limits)?;
        }
        Ok(())
    }

    fn validate_path(&self, path: &VectorPath, limits: &ResourceLimits) -> Result<(), String> {
        let mut aliases = BTreeMap::new();
        let mut slot = 0usize;
        let mut first = None;
        let mut last = None;
        for command in &path.commands {
            let endpoint = match command {
                PathCommand::Move { to } => {
                    first = Some((*to, self.point_ids[slot].as_str()));
                    Some(to)
                }
                PathCommand::Line { to } => Some(to),
                PathCommand::Cubic {
                    control1,
                    control2,
                    to,
                } => {
                    self.validate_slot(slot, *control1, &mut aliases, limits)?;
                    slot += 1;
                    self.validate_slot(slot, *control2, &mut aliases, limits)?;
                    slot += 1;
                    Some(to)
                }
                PathCommand::Close {} => {
                    // An explicit duplicate closing anchor is the same topological point, not new RNG.
                    if let (Some((start, start_id)), Some((end, end_id))) = (first, last)
                        && start == end
                        && start_id != end_id
                    {
                        return Err(
                            "explicit closing endpoint must share its Move anchor ID".into()
                        );
                    }
                    first = None;
                    last = None;
                    None
                }
            };
            if let Some(point) = endpoint {
                self.validate_slot(slot, *point, &mut aliases, limits)?;
                last = Some((*point, self.point_ids[slot].as_str()));
                slot += 1;
            }
        }
        Ok(())
    }

    fn validate_slot<'a>(
        &'a self,
        slot: usize,
        point: [f64; 2],
        aliases: &mut BTreeMap<&'a str, [f64; 2]>,
        limits: &ResourceLimits,
    ) -> Result<(), String> {
        for (coordinate, amplitude) in point.into_iter().zip(self.amplitude) {
            let expanded = coordinate.abs() + amplitude;
            if !expanded.is_finite() || expanded > limits.max_abs_coordinate {
                return Err("amplitude-expanded control hull exceeds coordinate budget".into());
            }
        }
        let id = self.point_ids[slot].as_str();
        if let Some(previous) = aliases.insert(id, point)
            && previous != point
        {
            return Err(format!(
                "aliased point ID {id} has different control coordinates"
            ));
        }
        Ok(())
    }
}

impl GeometryModifiers {
    pub fn active_control_visits(&self) -> usize {
        [&self.source_boil, &self.mask_boil]
            .into_iter()
            .flatten()
            .filter(|boil| boil.is_active())
            .fold(0usize, |count, boil| {
                count.saturating_add(boil.point_ids.len())
            })
    }

    pub(crate) fn validation_errors(
        &self,
        layer: &Layer,
        limits: &ResourceLimits,
        path: &str,
    ) -> Vec<ValidationError> {
        let mut errors = Vec::new();
        if self.source_boil.is_none() && self.mask_boil.is_none() {
            errors.push(ValidationError {
                path: path.into(),
                message: "geometry modifiers cannot be empty".into(),
            });
        }
        for (role, boil, content) in [
            (
                "source_boil",
                self.source_boil.as_ref(),
                Some(&layer.content),
            ),
            (
                "mask_boil",
                self.mask_boil.as_ref(),
                layer.mask.as_ref().map(|mask| &mask.content),
            ),
        ] {
            let Some(boil) = boil else {
                continue;
            };
            let fail = |message| ValidationError {
                path: format!("{path}.{role}"),
                message,
            };
            if let Err(message) = boil.validate_parameters(limits) {
                errors.push(fail(message));
                continue;
            }
            let Some(shape) = content.and_then(Content::path_geometry) else {
                errors.push(fail(
                    "line boil requires vector or brush stroke content for its corresponding source or mask".into(),
                ));
                continue;
            };
            let source = match shape.source {
                VectorSource::Inline { path } => Some(path),
                _ => None,
            };
            let target = shape.morph.as_ref().and_then(|morph| match &morph.target {
                VectorSource::Inline { path } => Some(path),
                _ => None,
            });
            // Named SVG slot/alias checks wait for immutable asset resolution in renderer admission.
            let result = match (source, target) {
                (Some(source), target) => boil.validate_resolved(source, target, limits),
                (None, Some(target)) => boil.validate_resolved(target, None, limits),
                (None, None) => Ok(()),
            };
            if let Err(message) = result {
                errors.push(fail(message));
            }
        }
        errors
    }
}

pub(crate) fn validate_declared_geometry_budget(
    scene: &Scene,
    limits: &ResourceLimits,
) -> Result<(), ValidationError> {
    let mut slots = 0u128;
    // First count Vec lengths in O(layers), without examining attacker-controlled ID strings.
    for boil in declared_boils(scene) {
        slots = slots.saturating_add(boil.point_ids.len() as u128);
        if slots
            > u128::from(
                limits
                    .max_declared_boil_control_slots
                    .min(MAX_BOIL_CONTROL_VISITS),
            )
        {
            return Err(ValidationError {
                path: "layers.geometry".into(),
                message: "aggregate declared control slots exceed resource budget".into(),
            });
        }
    }
    let mut bytes = 0u128;
    for boil in declared_boils(scene) {
        for id in &boil.point_ids {
            bytes = bytes.saturating_add(id.len() as u128);
            if bytes > u128::from(limits.max_scene_bytes.min(MAX_SOURCE_BYTES)) {
                return Err(ValidationError {
                    path: "layers.geometry".into(),
                    message: "aggregate point ID bytes exceed source budget".into(),
                });
            }
        }
    }
    Ok(())
}

fn declared_boils(scene: &Scene) -> impl Iterator<Item = &LineBoil> {
    scene
        .layers
        .iter()
        .chain(scene.compositions.iter().flat_map(|item| &item.layers))
        .filter_map(|layer| layer.geometry.as_ref())
        .flat_map(|geometry| [geometry.source_boil.as_ref(), geometry.mask_boil.as_ref()])
        .flatten()
}
