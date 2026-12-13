//! Cache state follows the scene evaluator's exact nested clocks and active dependency walk.

use crate::{Project, ProjectError, record_content_dependencies};
use rve_render::PreparedFrame;
use rve_scene::{Content, Effect, EvaluatedVisual, FrameSample};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[cfg(test)]
#[path = "pixel_cache_tests.rs"]
mod pixel_cache_tests;

#[cfg(test)]
#[path = "brush_cache_tests.rs"]
mod brush_cache_tests;

#[cfg(test)]
#[path = "glyph_cache_tests.rs"]
mod glyph_cache_tests;

#[cfg(test)]
#[path = "native3d_cache_tests.rs"]
mod native3d_cache_tests;

// Exercise PNG dependencies through native textured layers, masks and compositions.
#[cfg(test)]
#[path = "native_texture_cache_tests.rs"]
mod native_texture_cache_tests;

pub(super) struct VisualState {
    pub value: Value,
    pub assets: BTreeSet<String>,
    pub needs_fonts: bool,
    pub font_scopes: BTreeSet<Vec<String>>,
}

pub(super) fn for_prepared(
    project: &Project,
    prepared: &PreparedFrame<'_>,
) -> Result<VisualState, ProjectError> {
    if prepared.trees().is_empty() || prepared.trees().len() != prepared.samples().len() {
        return Err(ProjectError::Invalid(
            "prepared exposure has an invalid sample count".into(),
        ));
    }
    let mut result = VisualState {
        value: Value::Null,
        assets: BTreeSet::new(),
        needs_fonts: false,
        font_scopes: BTreeSet::new(),
    };
    let mut states = Vec::with_capacity(prepared.trees().len());
    for (index, (tree, root_sample)) in prepared.trees().iter().zip(prepared.samples()).enumerate()
    {
        if tree.frame != *root_sample {
            return Err(ProjectError::Invalid(
                "prepared root sample/tree clock mismatch".into(),
            ));
        }
        states.push(visit(
            project,
            prepared,
            index,
            tree,
            "root",
            &mut result.assets,
            &mut result.needs_fonts,
            &mut result.font_scopes,
        )?);
    }
    // Fixed ordered equal weights retain clamped duplicate samples; no averaged-pose shortcut.
    let weight_denominator = states.len();
    result.value = if prepared.is_temporal() {
        json!({"samples":states,"weight":{"numerator":1,"denominator":weight_denominator}})
    } else {
        states
            .pop()
            .ok_or_else(|| ProjectError::Invalid("empty prepared exposure".into()))?
    };
    Ok(result)
}

// The recursive walk accumulates three independent dependency sets alongside its sampled owner.
#[allow(clippy::too_many_arguments)]
fn visit(
    project: &Project,
    prepared: &PreparedFrame<'_>,
    sample_index: usize,
    tree: &EvaluatedVisual<'_, FrameSample>,
    path: &str,
    assets: &mut BTreeSet<String>,
    needs_fonts: &mut bool,
    font_scopes: &mut BTreeSet<Vec<String>>,
) -> Result<Value, ProjectError> {
    // Definitions without an explicit scope resolve to the root, never to their caller.
    let root_scope = || {
        project.scene.font_scope.clone().unwrap_or_else(|| {
            project
                .scene
                .fonts
                .iter()
                .map(|font| font.id.clone())
                .collect()
        })
    };
    let scope = tree
        .scope
        .and_then(|id| project.scene.compositions.iter().find(|item| item.id == id))
        .and_then(|item| item.font_scope.clone())
        .unwrap_or_else(root_scope);
    let mut layers = Vec::with_capacity(tree.layers.len());
    for evaluated in &tree.layers {
        let layer = evaluated.layer;
        let key = rve_render::scoped_layer_key(path, &layer.id);
        if prepared.layer_is_empty(sample_index, &key) {
            // This exact admitted placement has no pixels, descendants or unread input dependencies.
            continue;
        }
        // A deliberately collapsed rig part has no source, descendants or mask dependency.
        if evaluated
            .rig
            .as_ref()
            .is_some_and(|rig| rig.source.intentional_singular)
        {
            continue;
        }
        let content = if matches!(layer.content, Content::Composition { .. }) {
            // An ended child contributes transparent pixels; its future definition cannot affect this frame.
            let Some(child) = evaluated.child.as_deref() else {
                continue;
            };
            json!({"type":"composition","state":visit(project,prepared,sample_index,child,&key,assets,needs_fonts,font_scopes)?})
        } else {
            record_content_dependencies(&layer.content, assets, needs_fonts);
            if matches!(
                layer.content,
                Content::Text { .. } | Content::GlyphField { .. }
            ) {
                font_scopes.insert(scope.clone());
            }
            if matches!(layer.content, Content::LiquidField { .. }) {
                // The evaluator canonicalizes animated geometry to exactly the f32 raster state.
                json!({"type":"liquid_field","state":evaluated.liquid})
            } else if matches!(
                layer.content,
                Content::Vector { .. } | Content::Particles { .. }
            ) {
                let digest = prepared
                    .geometry_digest(sample_index, &key)
                    .ok_or_else(|| {
                        ProjectError::Invalid(format!("missing prepared geometry for {key}"))
                    })?;
                // Vectors/particles key the geometry actually prepared for this sample, not future curves.
                json!({"type":"prepared_geometry","digest":digest})
            } else if matches!(
                layer.content,
                Content::Scene3d { .. }
                    | Content::Scene3dTextured { .. }
                    | Content::Scene3dAsset(_)
            ) {
                // Cache the sampled native scene, including its prepared geometry and lighting.
                let digest = prepared
                    .native3d_digest(sample_index, &key)
                    .ok_or_else(|| {
                        ProjectError::Invalid(format!("missing prepared native 3D scene for {key}"))
                    })?;
                json!({"type":"prepared_scene3d","digest":digest})
            } else if matches!(layer.content, Content::BrushStroke { .. }) {
                let digest = prepared.brush_digest(sample_index, &key).ok_or_else(|| {
                    ProjectError::Invalid(format!("missing prepared brush for {key}"))
                })?;
                // Ordered dabs and grain identify the rendered state without a raw frame clock.
                json!({"type":"prepared_brush","digest":digest})
            } else if matches!(layer.content, Content::GlyphField { .. }) {
                let digest = prepared
                    .glyph_field_digest(sample_index, &key)
                    .ok_or_else(|| {
                        ProjectError::Invalid(format!("missing prepared glyph field for {key}"))
                    })?;
                // Actual native distance samples and evaluated circles replace raw future tracks.
                json!({"type":"prepared_glyph_field","digest":digest})
            } else if let Content::IndexedImage {
                asset,
                width,
                height,
                palette: _palette,
            } = &layer.content
            {
                // Raw cycle declarations are not pixel state; the prepared raster below owns lookup identity.
                if prepared.pixel_raster_digest(sample_index, &key).is_none() {
                    return Err(ProjectError::Invalid(format!(
                        "missing prepared indexed raster for {key}"
                    )));
                }
                json!({"type":"indexed_image","asset":asset,"width":width,"height":height})
            } else {
                json!(layer.content)
            }
        };
        let text_state = if layer.text_motion.is_some()
            || layer.karaoke.is_some()
            || layer.text_layout.is_some()
        {
            // Preparation already admitted this exact local/root cue plan; cache lookup never reshapes.
            Some(prepared.text_digest(sample_index, &key).ok_or_else(|| {
                ProjectError::Invalid(format!("missing prepared text plan for {key}"))
            })?)
        } else {
            None
        };
        let mask = layer
            .mask
            .as_ref()
            .map(|mask| -> Result<Value, ProjectError> {
                let mask_key = rve_render::scoped_mask_key(&key);
                if prepared.layer_is_empty(sample_index, &mask_key) {
                    // Empty mask coverage depends on inversion, not its unread image bytes or placement.
                    return Ok(json!({"collapsed":true,"invert":mask.invert}));
                }
                record_content_dependencies(&mask.content, assets, needs_fonts);
                if matches!(
                    mask.content,
                    Content::Text { .. } | Content::GlyphField { .. }
                ) {
                    font_scopes.insert(scope.clone());
                }
                let content = if matches!(mask.content, Content::LiquidField { .. }) {
                    json!({"type":"liquid_field","state":evaluated.mask_liquid})
                } else if matches!(
                    mask.content,
                    Content::Vector { .. } | Content::Particles { .. }
                ) {
                    let digest = prepared
                        .geometry_digest(sample_index, &mask_key)
                        .ok_or_else(|| {
                            ProjectError::Invalid(format!(
                                "missing prepared mask geometry for {mask_key}"
                            ))
                        })?;
                    json!({"type":"prepared_geometry","digest":digest})
                } else if matches!(
                    mask.content,
                    Content::Scene3d { .. }
                        | Content::Scene3dTextured { .. }
                        | Content::Scene3dAsset(_)
                ) {
                    // A native mask has its own sampled state and independent cache identity.
                    let digest = prepared
                        .native3d_digest(sample_index, &mask_key)
                        .ok_or_else(|| {
                            ProjectError::Invalid(format!(
                                "missing prepared native 3D mask for {mask_key}"
                            ))
                        })?;
                    json!({"type":"prepared_scene3d","digest":digest})
                } else if matches!(mask.content, Content::BrushStroke { .. }) {
                    let digest =
                        prepared
                            .brush_digest(sample_index, &mask_key)
                            .ok_or_else(|| {
                                ProjectError::Invalid(format!(
                                    "missing prepared mask brush for {mask_key}"
                                ))
                            })?;
                    // Mask deposition has its own role and prepared ordered coverage state.
                    json!({"type":"prepared_brush","digest":digest})
                } else if matches!(mask.content, Content::GlyphField { .. }) {
                    let digest = prepared
                        .glyph_field_digest(sample_index, &mask_key)
                        .ok_or_else(|| {
                            ProjectError::Invalid(format!(
                                "missing prepared mask glyph field for {mask_key}"
                            ))
                        })?;
                    // Source and mask retain their independently prepared fields and local clocks.
                    json!({"type":"prepared_glyph_field","digest":digest})
                } else if let Content::IndexedImage {
                    asset,
                    width,
                    height,
                    palette: _palette,
                } = &mask.content
                {
                    if prepared
                        .pixel_raster_digest(sample_index, &mask_key)
                        .is_none()
                    {
                        return Err(ProjectError::Invalid(format!(
                            "missing prepared indexed mask raster for {mask_key}"
                        )));
                    }
                    json!({"type":"indexed_image","asset":asset,"width":width,"height":height})
                } else {
                    json!(mask.content)
                };
                let mut state = json!({"content":content,"invert":mask.invert});
                if project.scene.schema_version >= 19
                    && matches!(
                        mask.content,
                        Content::Text { .. } | Content::GlyphField { .. }
                    )
                {
                    // Font fallback depends on this mask owner's ordered scope.
                    state["font_scope"] = json!(scope);
                }
                if let Some(digest) = prepared.pixel_raster_digest(sample_index, &mask_key) {
                    state["raster"] = json!(digest);
                }
                Ok(state)
            })
            .transpose()?;
        let local_frame = layer.local_sample(tree.frame).unwrap_or(tree.frame);
        let mut effects = Vec::with_capacity(layer.effects.len());
        for (index, effect) in layer.effects.iter().enumerate() {
            let palette = prepared.pixel_effect_palette_digest(sample_index, &key, index);
            if let Some(state) = effect_state(project, effect, tree.frame, local_frame, palette)? {
                effects.push(state);
            }
        }
        let backdrop = layer.backdrop.as_ref().map(|backdrop| {
            let refraction = backdrop
                .refraction
                .as_ref()
                .filter(|refraction| refraction.amplitude_px != [0.0, 0.0])
                .map(|refraction| {
                    json!({"amplitude_px":refraction.amplitude_px,
                    "cell_size_px":refraction.cell_size_px,"seed":refraction.seed,
                    "tick":refraction.clock.tick_sample(tree.frame,local_frame,refraction.hold_frames),
                    "edge":refraction.edge})
                });
            json!({"sigma":backdrop.sigma,"tint":backdrop.tint,"refraction":refraction})
        });
        let placement = prepared
            .placement_digest(sample_index, &key)
            .ok_or_else(|| {
                ProjectError::Invalid(format!("missing prepared placement for {key}"))
            })?;
        let mut state = json!({"id":layer.id,"content":content,"color":layer.color,
            // This digest includes the final source/mask affine, opacity and intentional emptiness.
            "placement":placement,"gradient":layer.gradient,"text_state":text_state,
            "effects":effects,"backdrop":backdrop,"mask":mask});
        if project.scene.schema_version >= 19
            && matches!(
                layer.content,
                Content::Text { .. } | Content::GlyphField { .. }
            )
        {
            // Bind each visible text source to its owner, not just the set of scopes.
            state["font_scope"] = json!(scope);
        }
        // Absent and explicit legacy bilinear sampling preserve the old state object byte shape.
        if let Some(digest) = prepared.pixel_raster_digest(sample_index, &key) {
            state["raster"] = json!(digest);
        }
        layers.push(state);
    }
    // Frame number itself is absent: equal effective visual states may reuse a verified frame.
    let mut state = json!({"scope":tree.scope,"width":tree.visual.width,"height":tree.visual.height,
        "background":tree.visual.background,"seed":tree.visual.seed,"layers":layers});
    if let Some(canvas) = tree.visual.pixel_canvas {
        let palette = prepared
            .pixel_owner_palette_digest(sample_index, path)
            .ok_or_else(|| {
                ProjectError::Invalid(format!("missing prepared owner palette for {path}"))
            })?;
        // The owner finalizer affects even an owner with no active layers; cycles use its prepared table.
        state["pixel_canvas"] = json!({"cell_px":canvas.cell_px,
            "alpha_threshold":canvas.alpha_threshold,"palette":palette});
    }
    Ok(state)
}

fn effect_state(
    project: &Project,
    effect: &Effect,
    owner: FrameSample,
    local: FrameSample,
    palette: Option<String>,
) -> Result<Option<Value>, ProjectError> {
    // Identity effects must not introduce clock dependencies or prevent reuse of equal pixels.
    Ok(match effect {
        Effect::PixelGrid { cell_px, .. } if *cell_px == [1, 1] => None,
        Effect::PixelGrid {
            cell_px,
            origin_px,
            edge,
        } => {
            let mut origin = [0_i32; 2];
            for axis in 0..2 {
                origin[axis] = origin_px[axis]
                    .checked_rem_euclid(i32::from(cell_px[axis]))
                    .ok_or_else(|| {
                        ProjectError::Invalid("invalid prepared pixel-grid cell".into())
                    })?;
            }
            // Congruent signed origins select the same source pixels, including partial border cells.
            Some(json!({"type":"pixel_grid","cell_px":cell_px,"origin_px":origin,"edge":edge}))
        }
        Effect::PaletteQuantize {
            palette: _palette,
            alpha,
        } => {
            let palette = palette.ok_or_else(|| {
                ProjectError::Invalid("missing prepared palette_quantize state".into())
            })?;
            Some(json!({"type":"palette_quantize","palette":palette,"alpha":alpha}))
        }
        Effect::AlphaOutline {
            radius_px, color, ..
        } if *radius_px == 0 || color[3] == 0.0 => None,
        Effect::Blur { sigma } if *sigma == 0.0 => None,
        Effect::Glow {
            sigma,
            color,
            intensity,
        } if *sigma == 0.0 || color[3] == 0.0 || *intensity == 0.0 => None,
        Effect::DropShadow { color, .. } if color[3] == 0.0 => None,
        Effect::Bloom { intensity, .. } if *intensity == 0.0 => None,
        Effect::Grain { amount, .. } if *amount == 0.0 => None,
        Effect::Displacement { amplitude_px, .. } if *amplitude_px == [0.0, 0.0] => None,
        Effect::Grain {
            amount,
            seed,
            chromatic,
            ..
        } => Some(json!({"type":"grain",
            "amount":amount,"seed":seed,"chromatic":chromatic,"tick":effect.tick_sample(owner,local)})),
        Effect::Displacement {
            amplitude_px,
            cell_size_px,
            seed,
            edge,
            ..
        } => Some(json!({"type":"displacement",
            "amplitude_px":amplitude_px,"cell_size_px":cell_size_px,"seed":seed,"edge":edge,
            "tick":effect.tick_sample(owner,local)})),
        Effect::Kernel {
            kernel,
            parameters,
            seed,
            ..
        } => {
            // Registry admission has already rejected unknown IDs and invalid parameter ranges.
            let dynamic = project
                .render_inputs
                .kernels
                .get(kernel)
                .is_some_and(|kernel| kernel.spec().time_dependent);
            Some(
                json!({"type":"kernel","kernel":kernel,"parameters":parameters,"seed":seed,
                "tick":dynamic.then(||effect.tick_sample(owner,local)).flatten()}),
            )
        }
        _ => Some(json!(effect)),
    })
}
