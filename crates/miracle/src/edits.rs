use crate::manifest::LayerPath;
use crate::{MIRACLE_SCHEMA_VERSION, MiracleError};
use rve_scene::{Content, Effect, Layer, LayerDepth, Property, Scene, Transform};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MiracleEditPlan {
    #[serde(default = "schema_version")]
    pub schema_version: u32,
    pub edits: Vec<MiracleEdit>,
}

fn schema_version() -> u32 {
    MIRACLE_SCHEMA_VERSION
}

impl Default for MiracleEditPlan {
    fn default() -> Self {
        Self {
            schema_version: MIRACLE_SCHEMA_VERSION,
            edits: Vec::new(),
        }
    }
}

/// Local, deterministic post-production edits applied directly to the authored
/// layer. No raster guessing is involved: every selector is an exact layer path.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum MiracleEdit {
    SetOpacity { layer: LayerPath, value: f64 },
    SetVisible { layer: LayerPath, visible: bool },
    SetColor { layer: LayerPath, color: [f32; 4] },
    Offset { layer: LayerPath, x: f64, y: f64 },
    Scale { layer: LayerPath, x: f64, y: f64 },
    Rotate { layer: LayerPath, degrees: f64 },
    SetDepth { layer: LayerPath, z: f64 },
    AddEffect { layer: LayerPath, effect: Effect },
}

pub fn apply_edits(scene: &Scene, plan: &MiracleEditPlan) -> Result<Scene, MiracleError> {
    if plan.schema_version != MIRACLE_SCHEMA_VERSION {
        return Err(MiracleError::Scene(format!(
            "unsupported miracle edit schema {} (expected {})",
            plan.schema_version, MIRACLE_SCHEMA_VERSION
        )));
    }
    let mut edited = scene.clone();
    for edit in &plan.edits {
        apply_one(&mut edited, edit)?;
    }
    edited.validate().map_err(|errors| {
        MiracleError::Scene(
            errors
                .into_iter()
                .map(|error| format!("{}: {}", error.path, error.message))
                .collect::<Vec<_>>()
                .join("; "),
        )
    })?;
    Ok(edited)
}

fn apply_one(scene: &mut Scene, edit: &MiracleEdit) -> Result<(), MiracleError> {
    match edit {
        MiracleEdit::SetOpacity { layer, value } => {
            if !value.is_finite() || !(0.0..=1.0).contains(value) {
                return Err(MiracleError::Scene(
                    "opacity must be finite and inside 0..=1".into(),
                ));
            }
            let target = layer_mut(scene, layer)?;
            target.transform.opacity = *value;
            clear_tracks(target, Property::Opacity);
        }
        MiracleEdit::SetVisible { layer, visible } => {
            let target = layer_mut(scene, layer)?;
            target.transform.opacity = if *visible { 1.0 } else { 0.0 };
            clear_tracks(target, Property::Opacity);
        }
        MiracleEdit::SetColor { layer, color } => {
            if color.iter().any(|value| !value.is_finite()) {
                return Err(MiracleError::Scene("color channels must be finite".into()));
            }
            let target = layer_mut(scene, layer)?;
            target.color = *color;
        }
        MiracleEdit::Offset { layer, x, y } => {
            if !x.is_finite() || !y.is_finite() {
                return Err(MiracleError::Scene("offset must be finite".into()));
            }
            let target = layer_mut(scene, layer)?;
            target.transform.x = *x;
            target.transform.y = *y;
            clear_tracks(target, Property::X);
            clear_tracks(target, Property::Y);
        }
        MiracleEdit::Scale { layer, x, y } => {
            if !x.is_finite() || !y.is_finite() {
                return Err(MiracleError::Scene("scale must be finite".into()));
            }
            let target = layer_mut(scene, layer)?;
            target.transform.scale_x = *x;
            target.transform.scale_y = *y;
            clear_tracks(target, Property::ScaleX);
            clear_tracks(target, Property::ScaleY);
        }
        MiracleEdit::Rotate { layer, degrees } => {
            if !degrees.is_finite() {
                return Err(MiracleError::Scene("rotation must be finite".into()));
            }
            let target = layer_mut(scene, layer)?;
            target.transform.rotation_degrees = *degrees;
            clear_tracks(target, Property::RotationDegrees);
        }
        MiracleEdit::SetDepth { layer, z } => {
            if !z.is_finite() {
                return Err(MiracleError::Scene("depth must be finite".into()));
            }
            if !scope_has_camera(scene, layer.scope.as_deref()) {
                return Err(MiracleError::LayerHasNoCamera(layer.label()));
            }
            let target = layer_mut(scene, layer)?;
            target.depth = Some(LayerDepth {
                z: *z,
                screen_space: false,
                keyframes: Vec::new(),
            });
        }
        MiracleEdit::AddEffect { layer, effect } => {
            let target = layer_mut(scene, layer)?;
            target.effects.push(effect.clone());
        }
    }
    Ok(())
}

fn layer_mut<'a>(scene: &'a mut Scene, path: &LayerPath) -> Result<&'a mut Layer, MiracleError> {
    match path.scope.as_deref() {
        Some(scope) => scene
            .compositions
            .iter_mut()
            .find(|definition| definition.id == scope)
            .and_then(|definition| definition.layers.get_mut(path.index))
            .ok_or_else(|| MiracleError::LayerNotFound(path.path())),
        None => scene
            .layers
            .get_mut(path.index)
            .ok_or_else(|| MiracleError::LayerNotFound(path.path())),
    }
}

fn scope_has_camera(scene: &Scene, scope: Option<&str>) -> bool {
    match scope {
        Some(scope) => scene
            .compositions
            .iter()
            .find(|definition| definition.id == scope)
            .is_some_and(|definition| definition.camera.is_some()),
        None => scene.camera.is_some(),
    }
}

fn clear_tracks(layer: &mut Layer, property: Property) {
    layer.animations.retain(|track| track.property != property);
}

/// Convenience used by tests and editors: the effective base transform after a
/// plan has been applied.
pub fn layer_transform(scene: &Scene, path: &LayerPath) -> Option<Transform> {
    match path.scope.as_deref() {
        Some(scope) => scene
            .compositions
            .iter()
            .find(|definition| definition.id == scope)
            .and_then(|definition| definition.layers.get(path.index))
            .map(|layer| layer.transform),
        None => scene.layers.get(path.index).map(|layer| layer.transform),
    }
}

/// Convenience used by tests and editors: the content kind of an addressed
/// layer without deserialising the entire scene again.
pub fn layer_content_kind(scene: &Scene, path: &LayerPath) -> Option<&'static str> {
    let content: &Content = match path.scope.as_deref() {
        Some(scope) => scene
            .compositions
            .iter()
            .find(|definition| definition.id == scope)
            .and_then(|definition| definition.layers.get(path.index))
            .map(|layer| &layer.content)?,
        None => scene.layers.get(path.index).map(|layer| &layer.content)?,
    };
    Some(match content {
        Content::Rect { .. } => "rect",
        Content::Text { .. } => "text",
        Content::Svg { .. } => "svg",
        Content::Image { .. } => "image",
        // Keep cropped PNGs distinguishable from whole-image editing targets.
        Content::ImageRegion { .. } => "image_region",
        Content::Composition { .. } => "composition",
        _ => "other",
    })
}
