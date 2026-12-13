//! Prepare static owner-local text edits using captured-font layout bounds.
use crate::{Project, ProjectError, validate};
use rve_render::{Backend, Renderer, TextLayoutFit};
use rve_scene::{Content, Property, Scene};

/// Placement of the complete shaped block, including blank lines and glyph overhangs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextBoxAlign {
    #[default]
    Start,
    Center,
    End,
}

impl TextBoxAlign {
    fn offset(self, available: f64) -> f64 {
        // Fitting can leave fractional space; never grow the authored rectangle.
        available.max(0.0)
            * match self {
                Self::Start => 0.0,
                Self::Center => 0.5,
                Self::End => 1.0,
            }
    }
}

pub struct PreparedTextBox {
    pub scene: Scene,
    pub fit: TextLayoutFit,
}

/// One static owner-local text fit in an atomic, bounded authoring batch.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaticTextBoxEdit {
    pub composition: Option<String>,
    pub layer_id: String,
    pub rectangle: [f64; 4],
    pub min_size: f64,
    pub max_size: f64,
    pub steps: u8,
    pub alignment: [TextBoxAlign; 2],
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaticTextBoxBatch {
    pub version: u32,
    pub edits: Vec<StaticTextBoxEdit>,
}

pub struct PreparedTextBoxes {
    pub scene: Scene,
    pub fits: Vec<TextLayoutFit>,
}

/// Fit up to sixteen distinct text layers without publishing partial edits.
pub fn prepare_static_text_boxes(
    project: &Project,
    edits: &[StaticTextBoxEdit],
) -> Result<PreparedTextBoxes, ProjectError> {
    if edits.is_empty() || edits.len() > 16 {
        return Err(ProjectError::Invalid(
            "text box batch requires 1–16 edits".into(),
        ));
    }
    let mut targets = std::collections::BTreeSet::new();
    let mut scene = project.scene.clone();
    let mut fits = Vec::with_capacity(edits.len());
    for edit in edits {
        if !targets.insert((&edit.composition, &edit.layer_id)) {
            return Err(ProjectError::Invalid(
                "duplicate text box batch target".into(),
            ));
        }
        // Fonts and assets remain pinned to the captured project while each
        // successful local fit feeds the next private scene revision.
        let prepared = prepare_aligned_for_scene(
            project,
            &scene,
            edit.composition.as_deref(),
            &edit.layer_id,
            edit.rectangle,
            edit.min_size,
            edit.max_size,
            edit.steps,
            edit.alignment,
        )?;
        scene = prepared.scene;
        fits.push(prepared.fit);
    }
    Ok(PreparedTextBoxes { scene, fits })
}

/// Fit one unowned static root text layer into a canvas-space rectangle.
#[allow(clippy::too_many_arguments)]
pub fn prepare_static_text_box(
    project: &Project,
    layer_id: &str,
    rectangle: [f64; 4],
    min_size: f64,
    max_size: f64,
    steps: u8,
) -> Result<PreparedTextBox, ProjectError> {
    prepare_static_text_box_for_owner(
        project, None, layer_id, rectangle, min_size, max_size, steps,
    )
}

/// Fit text in the root or a shared composition definition's local canvas.
#[allow(clippy::too_many_arguments)]
pub fn prepare_static_text_box_for_owner(
    project: &Project,
    composition: Option<&str>,
    layer_id: &str,
    rectangle: [f64; 4],
    min_size: f64,
    max_size: f64,
    steps: u8,
) -> Result<PreparedTextBox, ProjectError> {
    prepare_aligned_static_text_box_for_owner(
        project,
        composition,
        layer_id,
        rectangle,
        min_size,
        max_size,
        steps,
        [TextBoxAlign::Start; 2],
    )
}

/// Fit and place a shaped text block within its owning canvas rectangle.
#[allow(clippy::too_many_arguments)]
pub fn prepare_aligned_static_text_box_for_owner(
    project: &Project,
    composition: Option<&str>,
    layer_id: &str,
    rectangle: [f64; 4],
    min_size: f64,
    max_size: f64,
    steps: u8,
    alignment: [TextBoxAlign; 2],
) -> Result<PreparedTextBox, ProjectError> {
    prepare_aligned_for_scene(
        project,
        &project.scene,
        composition,
        layer_id,
        rectangle,
        min_size,
        max_size,
        steps,
        alignment,
    )
}

#[allow(clippy::too_many_arguments)]
fn prepare_aligned_for_scene(
    project: &Project,
    scene: &Scene,
    composition: Option<&str>,
    layer_id: &str,
    rectangle: [f64; 4],
    min_size: f64,
    max_size: f64,
    steps: u8,
    alignment: [TextBoxAlign; 2],
) -> Result<PreparedTextBox, ProjectError> {
    let visual = match composition {
        Some(id) => scene
            .composition(id)
            .ok_or_else(|| ProjectError::Invalid("text box composition not found".into()))?,
        None => scene.visual(),
    };
    let [x, y, width, height] = rectangle;
    if !rectangle.into_iter().all(f64::is_finite)
        || x < 0.0
        || y < 0.0
        || width <= 0.0
        || height <= 0.0
        || x + width > f64::from(visual.width)
        || y + height > f64::from(visual.height)
    {
        return Err(ProjectError::Invalid(
            "text box must be finite, positive and inside its owning canvas".into(),
        ));
    }
    if scene.authoring.is_some() || !scene.authoring_instances.is_empty() {
        return Err(ProjectError::Invalid(
            "text box edit requires a scene without recipe ownership; detach ownership first"
                .into(),
        ));
    }
    if visual.camera.is_some() {
        return Err(ProjectError::Invalid(
            "text box edit requires an unprojected owning canvas".into(),
        ));
    }
    let mut next = scene.clone();
    // Editing a definition intentionally updates every instance of that definition.
    let layers = match composition {
        Some(id) => {
            &mut next
                .compositions
                .iter_mut()
                .find(|owner| owner.id == id)
                .ok_or_else(|| ProjectError::Invalid("text box composition not found".into()))?
                .layers
        }
        None => &mut next.layers,
    };
    let layer = layers
        .iter_mut()
        .find(|layer| layer.id == layer_id)
        .ok_or_else(|| ProjectError::Invalid("text layer not found in selected owner".into()))?;
    // Opacity cannot move glyphs; all geometric animation remains outside this bound.
    if layer
        .animations
        .iter()
        .any(|track| track.property != Property::Opacity)
        || layer.transform.scale_x != 1.0
        || layer.transform.scale_y != 1.0
        || layer.transform.rotation_degrees != 0.0
        || layer.mask.is_some()
        || !layer.effects.is_empty()
        || layer.timeline.is_some()
        || layer.motion_path.is_some()
        || layer.depth.is_some()
        || layer.text_motion.is_some()
        || layer.rig_attachment.is_some()
        || layer.rig_playback.is_some()
        || layer.backdrop.is_some()
        || layer.geometry.is_some()
        || layer.sampling.is_some()
        || layer.audio_driver.is_some()
    {
        return Err(ProjectError::Invalid(
            "text box edit requires unscaled, geometrically static text without paint modifiers"
                .into(),
        ));
    }
    let Content::Text { max_width, .. } = &mut layer.content else {
        return Err(ProjectError::Invalid(
            "text box edit requires text content".into(),
        ));
    };
    *max_width = width;
    let mut renderer =
        Renderer::new_with_inputs(scene, project.render_inputs.clone(), Backend::Cpu)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
    let fit = renderer
        .fit_text_layout_for_owner(scene, composition, layer, height, min_size, max_size, steps)
        .map_err(|error| ProjectError::Invalid(error.to_string()))?
        .ok_or_else(|| ProjectError::Invalid("no tested font size fits the text box".into()))?;
    if let Content::Text { size, .. } = &mut layer.content {
        *size = fit.font_size;
    }
    // Align the measured block, rather than its baseline or visible ink alone.
    let bounds = fit.layout.bounds;
    layer.transform.x =
        x + fit.align_offset[0] + alignment[0].offset(width - (bounds.right - bounds.left));
    layer.transform.y =
        y + fit.align_offset[1] + alignment[1].offset(height - (bounds.bottom - bounds.top));
    validate(&next)?;
    if next.layers.iter().any(|layer| layer.karaoke.is_some())
        || next
            .compositions
            .iter()
            .any(|owner| owner.layers.iter().any(|layer| layer.karaoke.is_some()))
    {
        // Size and wrapping can alter shaped cluster boundaries. Re-admit
        // karaoke bindings with the captured fonts before returning the edit.
        Renderer::new_with_inputs(&next, project.render_inputs.clone(), Backend::Cpu)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
    }
    Ok(PreparedTextBox { scene: next, fit })
}
