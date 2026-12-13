//! Held cutout rotations compile to ordinary step tracks with fixed local pivots.
use super::RecipeDefinition;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CutoutPose {
    pub event: String,
    pub rotation_degrees: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeldCutout {
    pub role: String,
    pub asset: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub pivot_x: f64,
    pub pivot_y: f64,
    pub poses: Vec<CutoutPose>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CutoutLayout {
    pub version: u32,
    pub cutouts: Vec<HeldCutout>,
}

pub fn prepare_cutout_recipe(layout: &CutoutLayout) -> Result<RecipeDefinition, String> {
    let valid_name = |s: &str| {
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    if layout.version != 1 || layout.cutouts.is_empty() || layout.cutouts.len() > 8 {
        return Err("cutouts version 1 requires one to eight cutouts".into());
    }
    let mut roles = BTreeSet::new();
    let mut nodes = Vec::new();
    for cut in &layout.cutouts {
        if !valid_name(&cut.role)
            || !valid_name(&cut.asset)
            || !roles.insert(&cut.role)
            || ![cut.x, cut.y]
                .into_iter()
                .all(|v| v.is_finite() && v.abs() <= 4096.0)
            || ![cut.width, cut.height]
                .into_iter()
                .all(|v| v.is_finite() && (1.0..=4096.0).contains(&v))
            || !cut.pivot_x.is_finite()
            || !cut.pivot_y.is_finite()
            || !(0.0..=cut.width).contains(&cut.pivot_x)
            || !(0.0..=cut.height).contains(&cut.pivot_y)
            || cut.poses.is_empty()
            || cut.poses.len() > 32
        {
            return Err("invalid cutout geometry, pivot, role or pose count".into());
        }
        let mut events = BTreeSet::new();
        let mut positions = Vec::new();
        for pose in &cut.poses {
            if !valid_name(&pose.event)
                || !events.insert(&pose.event)
                || !pose.rotation_degrees.is_finite()
                || pose.rotation_degrees.abs() > 3600.0
            {
                return Err(
                    "poses require distinct events and finite angles within +/-3600 degrees".into(),
                );
            }
            let (sin, cos) = pose.rotation_degrees.to_radians().sin_cos();
            // Translate by p-Rp so the requested local pivot retains its world position.
            // All three tracks are held; interpolating these translations would not
            // preserve the pivot while the angle changes continuously.
            positions.push([
                cut.x + cut.pivot_x - cos * cut.pivot_x + sin * cut.pivot_y,
                cut.y + cut.pivot_y - sin * cut.pivot_x - cos * cut.pivot_y,
                pose.rotation_degrees,
            ]);
        }
        let track = |property: &str, axis: usize| -> Value {
            json!({"property":property,"keyframes":cut.poses.iter().zip(&positions).map(|(pose,values)|
                json!({"at":{"type":"event","name":pose.event},"value":{"type":"literal","value":values[axis]},"easing":{"type":"step"}})
            ).collect::<Vec<_>>()})
        };
        // Animate the image directly so an intermediate canvas cannot clip its
        // unrotated source before the owner transform is applied.
        nodes.push(json!({"type":"layer","layer":{"role":cut.role,"content":{"type":"image","asset":cut.asset,
                "width":{"type":"literal","value":cut.width},"height":{"type":"literal","value":cut.height}},
                "color":{"type":"token","name":"image"},"transform":{},
                "animations":[track("x",0),track("y",1),track("rotation_degrees",2)]}}));
    }
    let mut definition: RecipeDefinition = serde_json::from_value(json!({"authoring_version":1,"id":"held-cutouts","revision":1,
        "name":"Held Cutouts","description":"Independently timed arbitrary held rotations around fixed local image pivots.",
        "parameters":{},"required_capabilities":["images","color_tokens","transform_tracks"],
        "background":{"type":"token","name":"background"},"nodes":nodes})).map_err(|e|e.to_string())?;
    // Trigonometric coefficients may shift by an ULP with the current JSON
    // reader. Stabilize the generated source before handing it to the frozen
    // compiler, whose exact canonical readback guard remains in force.
    for _ in 0..8 {
        let bytes = serde_json::to_vec(&definition).map_err(|e| e.to_string())?;
        let restored = super::parse_definition(&bytes).map_err(|e| e.to_string())?;
        if restored == definition {
            return Ok(definition);
        }
        definition = restored;
    }
    Err("cutout coefficients did not stabilize in canonical JSON".into())
}
