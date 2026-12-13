//! Derive owner-local caption fitting from the exact compiled source recipe.
use super::{CaptionSequenceLayout, RecipeRequest, compile, prepare_caption_sequence};
use crate::{
    Project, ProjectError,
    text_box::{StaticTextBoxEdit, TextBoxAlign, prepare_static_text_boxes},
};
use rve_scene::{Content, Scene};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct CaptionFitReport {
    pub role: String,
    pub composition: String,
    pub layer: String,
    pub rectangle: [f64; 4],
    pub font_size: f64,
    pub trials: u8,
}

pub struct PreparedCaptionFits {
    pub scene: Scene,
    pub source_hash: String,
    pub fits: Vec<CaptionFitReport>,
}

/// Fit each caption only when the scene exactly matches the supplied layout and request.
pub fn prepare_caption_fits(
    project: &Project,
    layout: &CaptionSequenceLayout,
    request: &RecipeRequest,
    min_size: f64,
    max_size: f64,
    steps: u8,
    alignment: [TextBoxAlign; 2],
) -> Result<PreparedCaptionFits, ProjectError> {
    let invalid = |message: String| ProjectError::Invalid(message);
    let definition = prepare_caption_sequence(layout).map_err(invalid)?;
    let compiled = compile(&definition, request).map_err(|error| invalid(error.to_string()))?;
    // Accept only deterministic representations of these exact recipe sources.
    // Legacy scene files may round a decimal differently when reopened before migration.
    let migrate = |source: &Scene| -> Result<Scene, ProjectError> {
        let migrated = match project.scene.schema_version {
            20 => rve_scene::migrate_to_v20(source),
            21 => rve_scene::migrate_to_v21(source),
            22 => rve_scene::migrate_to_v22(source),
            23 => rve_scene::migrate_to_v23(source),
            24 => rve_scene::migrate_to_v24(source),
            // These migrations preserve the compiled source while selecting its exact wire policy.
            25 => rve_scene::migrate_to_v25(source),
            26 => rve_scene::migrate_to_v26(source),
            27 => rve_scene::migrate_to_v27(source),
            28 => rve_scene::migrate_to_v28(source),
            29 => rve_scene::migrate_to_v29(source),
            30 => rve_scene::migrate_to_v30(source),
            31 => rve_scene::migrate_to_v31(source),
            32 => rve_scene::migrate_to_v32(source),
            33 => rve_scene::migrate_to_v33(source),
            34 => rve_scene::migrate_to_v34(source),
            35 => rve_scene::migrate_to_v35(source),
            _ => Ok(source.clone()),
        };
        migrated.map_err(|errors| invalid(format!("caption source migration: {errors:?}")))
    };
    let roundtrip = |source: &Scene| -> Result<Scene, ProjectError> {
        let bytes = serde_json::to_vec(source).map_err(|error| invalid(error.to_string()))?;
        rve_scene::parse_scene_bytes(&bytes).map_err(|error| invalid(error.to_string()))
    };
    let direct = roundtrip(&migrate(&compiled.scene)?)?;
    if project.scene != direct {
        // The CLI writes and reopens Scene10 before migration; reproduce that exact path.
        let reopened = roundtrip(&compiled.scene)?;
        let migrated_reopened = roundtrip(&migrate(&reopened)?)?;
        if project.scene != migrated_reopened {
            return Err(invalid(
                "caption scene does not exactly match the supplied layout and request".into(),
            ));
        }
    }
    let width = f64::from(request.canvas.width);
    let height = f64::from(request.canvas.height);
    let rectangle = [
        width * (layout.x + layout.padding_x),
        height * layout.padding_y,
        width * (layout.width - 2.0 * layout.padding_x),
        height * (layout.height - 2.0 * layout.padding_y),
    ];
    let mut edits = Vec::with_capacity(layout.captions.len());
    for caption in &layout.captions {
        let role = format!("r/{}/{}/caption", request.instance_id, caption.role);
        let member = compiled
            .receipt
            .bindings
            .iter()
            .find(|binding| binding.role == role)
            .ok_or_else(|| invalid("caption semantic binding missing".into()))?;
        // Resolve by semantic binding rather than guessing readable or hashed compiler IDs.
        let mut owners = project.scene.compositions.iter().filter(|owner| {
            owner.layers.iter().any(|layer| {
                layer.id == member.member_id && matches!(layer.content, Content::Text { .. })
            })
        });
        let owner = owners
            .next()
            .ok_or_else(|| invalid("caption text owner missing".into()))?;
        if owners.next().is_some() {
            return Err(invalid("caption text owner is ambiguous".into()));
        }
        edits.push(StaticTextBoxEdit {
            composition: Some(owner.id.clone()),
            layer_id: member.member_id.clone(),
            rectangle,
            min_size,
            max_size,
            steps,
            alignment,
        });
    }
    let fitted = prepare_static_text_boxes(project, &edits)?;
    let fits = layout
        .captions
        .iter()
        .zip(edits)
        .zip(fitted.fits)
        .map(|((caption, edit), fit)| CaptionFitReport {
            role: caption.role.clone(),
            composition: edit.composition.expect("caption owner is explicit"),
            layer: edit.layer_id,
            rectangle: edit.rectangle,
            font_size: fit.font_size,
            trials: fit.trials,
        })
        .collect();
    // Legacy scene parsers cannot guarantee exact round-tripping of fitted coordinates.
    let scene = if fitted.scene.schema_version < 20 {
        rve_scene::migrate_to_v20(&fitted.scene)
            .map_err(|errors| invalid(format!("caption output migration: {errors:?}")))?
    } else {
        fitted.scene
    };
    Ok(PreparedCaptionFits {
        scene,
        source_hash: compiled.receipt.source_hash,
        fits,
    })
}
