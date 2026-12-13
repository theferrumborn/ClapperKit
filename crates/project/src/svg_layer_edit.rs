//! Prepare an undoable SVG-to-native-vector conversion from already captured bytes.
//!
//! Native vectors composite in linear light; SVG rasterization composites in
//! encoded sRGB. This is an editable reconstruction, not a pixel-identical import.

use crate::ProjectError;
use crate::scene_edit::{EDIT_REQUEST_VERSION, EditOperation, EditRequest};
use crate::svg_editable::{SvgImportContext, SvgLayerOrigin, import_svg};
use rve_graphics::SvgLimits;
use rve_scene::{Composition, Content, Gradient, Scene};

pub struct SvgLayerEdit {
    pub request: EditRequest,
    pub composition_id: String,
    pub composition_ids: Vec<String>,
    pub origins: Vec<SvgLayerOrigin>,
    pub source_viewport: [f64; 2],
}

/// Preserve the selected layer's wrapper, replacing only its static SVG content.
/// The caller must supply the bytes captured for that layer's SVG asset and apply
/// the returned request against this same scene, using ordinary edit validation.
pub fn prepare(
    scene: &Scene,
    composition: Option<&str>,
    layer_id: &str,
    prefix: &str,
    data: &[u8],
) -> Result<SvgLayerEdit, ProjectError> {
    let invalid = |message: &str| ProjectError::Invalid(message.to_owned());
    // Generic edits cannot rewrite a compiler-owned scene or its ownership receipts.
    if scene.authoring.is_some() || !scene.authoring_instances.is_empty() {
        return Err(invalid(
            "SVG conversion requires an unmanaged scene; edit managed content at its source",
        ));
    }
    if scene.schema_version < 5 {
        return Err(invalid(
            "SVG conversion needs compositions (scene schema 5 or newer)",
        ));
    }
    crate::validate(scene)?;
    let (layers, duration) = match composition {
        None => (&scene.layers, scene.duration_frames),
        Some(id) => {
            let mut owners = scene.compositions.iter().filter(|owner| owner.id == id);
            let owner = owners
                .next()
                .ok_or_else(|| invalid("SVG owner composition is missing"))?;
            if owners.next().is_some() {
                return Err(invalid("SVG owner composition is ambiguous"));
            }
            (&owner.layers, owner.duration_frames)
        }
    };
    let mut targets = layers.iter().filter(|layer| layer.id == layer_id);
    let target = targets
        .next()
        .ok_or_else(|| invalid("SVG layer is missing in the selected owner"))?;
    if targets.next().is_some() {
        return Err(invalid("SVG layer ID is ambiguous"));
    }
    let Content::Svg { width, height, .. } = &target.content else {
        return Err(invalid("selected content is not a linked SVG layer"));
    };
    // An explicit reverse/loop clock may map a short owner into a much larger
    // local frame. Static SVG content must not disappear after reconstruction.
    let duration = target
        .timeline
        .as_ref()
        .and_then(|chain| chain.stages.last())
        .map_or(duration, |stage| {
            duration.max(stage.mapping.duration_frames)
        });
    // Composition extents are integer pixels. Do not alter authored scale tracks
    // or pivot semantics to approximate a fractional content extent.
    if *width != width.round() || *height != height.round() {
        return Err(invalid(
            "SVG conversion currently requires integer content width and height",
        ));
    }
    let id = format!("{prefix}-svg");
    if scene.compositions.iter().any(|owner| owner.id == id) {
        return Err(invalid(
            "SVG composition ID already exists; choose another prefix",
        ));
    }
    let imported = import_svg(
        data,
        prefix,
        &SvgLimits::default(),
        SvgImportContext {
            width: *width as u32,
            height: *height as u32,
            duration_frames: duration,
        },
    )
    .map_err(ProjectError::Invalid)?;
    if imported
        .layers
        .iter()
        .chain(
            imported
                .compositions
                .iter()
                .flat_map(|owner| owner.layers.iter()),
        )
        .any(|layer| matches!(layer.gradient, Some(Gradient::LinearSrgb { .. })))
        && scene.schema_version < 33
    {
        return Err(invalid(
            "editable SVG sRGB gradients require scene schema 33; no automatic upgrade was applied",
        ));
    }
    let viewport = imported.viewport;
    let child = Composition {
        id: id.clone(),
        width: *width as u32,
        height: *height as u32,
        duration_frames: duration,
        seed: 0,
        background: [0.0; 4],
        font_scope: None,
        layers: imported.layers,
        camera: None,
        rig: None,
        pixel_canvas: None,
    };
    // Imported paths already use target coordinates. Keep every group instance
    // at identity so contain-fit and ancestor transforms are never applied twice.
    let mut compositions = imported.compositions;
    compositions.push(child);
    let mut ids = scene
        .compositions
        .iter()
        .map(|owner| owner.id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    for child in &compositions {
        if !ids.insert(&child.id) {
            return Err(invalid(
                "an imported composition ID already exists; choose another prefix",
            ));
        }
    }
    let composition_ids = compositions.iter().map(|owner| owner.id.clone()).collect();
    let request = EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations: vec![
            EditOperation::AddCompositions { compositions },
            EditOperation::ReplaceScopedLayerContent {
                id: layer_id.to_owned(),
                composition: composition.map(str::to_owned),
                mask: false,
                content: Box::new(Content::Composition {
                    composition: id.clone(),
                }),
            },
        ],
    };
    // This also bounds the canonical request before a caller clones a scene.
    crate::scene_edit::preflight_edit_request(scene, &request)?;
    Ok(SvgLayerEdit {
        request,
        composition_id: id,
        composition_ids,
        origins: imported.origins,
        source_viewport: viewport,
    })
}
