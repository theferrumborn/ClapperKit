//! Structural cleanup of font declarations excluded from every static font scope.

use crate::ProjectError;
use rve_scene::{Content, Layer, Scene};
use std::collections::BTreeSet;

/// A prepared scene edit; no source or font file is read or deleted.
pub struct PrunedFonts {
    pub scene: Scene,
    /// Removed declaration IDs in their original declaration order.
    pub removed_ids: Vec<String>,
}

/// Remove only declarations outside all root and definition fallback scopes.
/// Dormant definitions and detached content retain their complete ordered scopes.
pub fn prune_unused_fonts(scene: &Scene) -> Result<PrunedFonts, ProjectError> {
    // Canvas text retains the existing Text font reference and fallback scopes.
    if !matches!(scene.schema_version, 19..=35) {
        return Err(ProjectError::Invalid(
            "font declaration cleanup requires Scene19 through Scene35".into(),
        ));
    }
    if scene.authoring.is_some() {
        return Err(ProjectError::Invalid(
            "font declaration cleanup requires a scene without whole-scene ownership".into(),
        ));
    }
    validate(scene)?;
    // An implicit root scope includes every declaration, including fallback-only fonts.
    let Some(root) = scene.font_scope.as_ref() else {
        return Ok(PrunedFonts {
            scene: scene.clone(),
            removed_ids: Vec::new(),
        });
    };
    let mut retained: BTreeSet<&str> = root.iter().map(String::as_str).collect();
    for composition in &scene.compositions {
        // An unspecified definition scope inherits the root, never its caller.
        retained.extend(
            composition
                .font_scope
                .as_ref()
                .unwrap_or(root)
                .iter()
                .map(String::as_str),
        );
        retain_layer_references(&composition.layers, &mut retained);
    }
    retain_layer_references(&scene.layers, &mut retained);
    let mut next = scene.clone();
    let mut removed_ids = Vec::new();
    // Retain preserves declaration order and never interprets an ID prefix as ownership.
    next.fonts.retain(|font| {
        if retained.contains(font.id.as_str()) {
            true
        } else {
            removed_ids.push(font.id.clone());
            false
        }
    });
    validate(&next)?;
    Ok(PrunedFonts {
        scene: next,
        removed_ids,
    })
}

fn retain_layer_references<'a>(layers: &'a [Layer], retained: &mut BTreeSet<&'a str>) {
    for layer in layers {
        for content in
            std::iter::once(&layer.content).chain(layer.mask.iter().map(|mask| &mask.content))
        {
            match content {
                Content::Text { font, .. } => {
                    retained.insert(font);
                }
                Content::GlyphField { field } => {
                    retained.insert(&field.glyph.font);
                }
                _ => {}
            }
        }
    }
}

fn validate(scene: &Scene) -> Result<(), ProjectError> {
    scene.validate().map_err(|errors| {
        ProjectError::Invalid(
            errors
                .into_iter()
                .map(|error| format!("{}: {}", error.path, error.message))
                .collect::<Vec<_>>()
                .join("; "),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{self, RecipeBuild, RecipeSourceEnvelope};
    use serde_json::json;

    fn scene() -> Scene {
        serde_json::from_value(json!({
            "schema_version":19,"name":"structural font cleanup","width":16,"height":16,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,"background":[0,0,0,0],
            "fonts":[
                {"id":"unused-first","path":"does-not-exist/a.ttf","family":"A"},
                {"id":"root","path":"does-not-exist/b.ttf","family":"B"},
                {"id":"dormant","path":"does-not-exist/c.ttf","family":"C"},
                {"id":"unused-last","path":"does-not-exist/d.ttf","family":"D"}],
            "font_scope":["root"],"layers":[],"compositions":[
                {"id":"hidden","width":16,"height":16,"duration_frames":1,
                 "background":[0,0,0,0],"font_scope":["dormant"],"layers":[]}]
        }))
        .unwrap()
    }
    fn encoded(scene: &Scene) -> Vec<u8> {
        serde_json::to_vec(scene).unwrap()
    }

    #[test]
    fn implicit_root_fallback_preserves_every_font_and_is_an_exact_noop() {
        let mut input = scene();
        input.font_scope = None;
        let output = prune_unused_fonts(&input).unwrap();
        assert!(output.removed_ids.is_empty());
        assert_eq!(encoded(&input), encoded(&output.scene));
    }

    #[test]
    fn cleanup_supports_scene34() {
        let mut input = scene();
        input.schema_version = 34;
        // The new transform feature leaves font reachability unchanged.
        let output = prune_unused_fonts(&input).unwrap();
        assert_eq!(output.removed_ids, ["unused-first", "unused-last"]);
        assert_eq!(output.scene.schema_version, 34);
    }

    #[test]
    fn dormant_scopes_and_fallback_only_fonts_survive_in_original_order() {
        let input = scene();
        let before = encoded(&input);
        let output = prune_unused_fonts(&input).unwrap();
        assert_eq!(output.removed_ids, ["unused-first", "unused-last"]);
        assert_eq!(
            output
                .scene
                .fonts
                .iter()
                .map(|font| font.id.as_str())
                .collect::<Vec<_>>(),
            ["root", "dormant"]
        );
        assert_eq!(encoded(&input), before);
        assert_eq!(input.compositions, output.scene.compositions);
        assert_eq!(input.font_scope, output.scene.font_scope);
        assert!(
            prune_unused_fonts(&output.scene)
                .unwrap()
                .removed_ids
                .is_empty()
        );
    }

    #[test]
    fn explicit_empty_scopes_allow_removing_all_declarations_without_loading_files() {
        let mut input = scene();
        input.font_scope = Some(Vec::new());
        input.compositions[0].font_scope = None;
        let output = prune_unused_fonts(&input).unwrap();
        assert_eq!(output.removed_ids.len(), 4);
        assert!(output.scene.fonts.is_empty());
        output.scene.validate().unwrap();
    }

    #[test]
    fn dormant_text_masks_and_glyph_fields_preserve_their_owner_scope() {
        let mut input = scene();
        let text = json!({"type":"text","text":"A","font":"dormant","size":8,"max_width":16});
        let glyph = json!({"type":"glyph_field","field":{"glyph":{"text":"B","font":"dormant","size":8,
            "max_width":16,"alpha_threshold":128,"texel_size":1,"distance_range":8},
            "blobs":[],"operation":"union","smoothness":0,"soft_edge":1}});
        input.compositions[0].layers.push(
            serde_json::from_value(json!({
                "id":"masked","content":text,"color":[1,1,1,1],
                "mask":{"content":glyph,"invert":false}
            }))
            .unwrap(),
        );
        let output = prune_unused_fonts(&input).unwrap();
        assert_eq!(output.scene.compositions, input.compositions);
        assert!(output.scene.fonts.iter().any(|font| font.id == "dormant"));
    }

    fn source() -> RecipeSourceEnvelope {
        RecipeSourceEnvelope::compiler1(RecipeBuild {
            definition: serde_json::from_str(include_str!(
                "../../../presets/recipes/held-ink-v1.json"
            ))
            .unwrap(),
            request: serde_json::from_str(include_str!(
                "../../../examples/held-ink-recipes/harbor.request.json"
            ))
            .unwrap(),
            timing: None,
            liquid_timing: None,
            liquid_timing_v2: None,
            boil: None,
        })
    }
    fn hash(source: &RecipeSourceEnvelope) -> String {
        blake3::hash(&serde_json::to_vec(source).unwrap())
            .to_hex()
            .to_string()
    }
    fn host(source: &RecipeSourceEnvelope) -> Scene {
        let mut host = style::compile_managed_scene(source, &hash(source)).unwrap();
        host.schema_version = 19;
        host.authoring = None;
        host.layers.clear();
        host.compositions.clear();
        host
    }

    #[test]
    fn rejects_prior_versions_invalid_references_and_whole_scene_receipts() {
        let mut input = scene();
        input.schema_version = 18;
        assert!(prune_unused_fonts(&input).is_err());
        input = scene();
        input.font_scope = Some(vec!["missing".into()]);
        assert!(prune_unused_fonts(&input).is_err());
        let source = source();
        let mut owned = style::compile_managed_scene(&source, &hash(&source)).unwrap();
        owned.schema_version = 19;
        assert!(prune_unused_fonts(&owned).is_err());
    }

    #[test]
    fn cleanup_preserves_active_receipts_detached_content_and_manual_alias_reuse() {
        let original = source();
        let old_hash = hash(&original);
        let input = host(&original);
        let attached = style::attach_managed_instance(&input, &original, &old_hash).unwrap();
        let alias = attached.compositions[0].font_scope.as_ref().unwrap()[0].clone();
        let mut replacement = original.clone();
        replacement.recipe.request.fonts[0].path = "does-not-exist/replacement.ttf".into();
        let new_hash = hash(&replacement);
        let recomposed = style::recompose_managed_instance(
            &attached,
            &original.recipe.request.instance_id,
            &original,
            &old_hash,
            &replacement,
            &new_hash,
        )
        .unwrap();
        let output = prune_unused_fonts(&recomposed).unwrap();
        assert!(output.removed_ids.contains(&alias));
        assert_eq!(
            output.scene.authoring_instances,
            recomposed.authoring_instances
        );
        style::verify_managed_instance(
            &output.scene,
            &original.recipe.request.instance_id,
            &replacement,
            &new_hash,
        )
        .unwrap();
        let detached =
            style::detach_managed_instance(&output.scene, &original.recipe.request.instance_id)
                .unwrap();
        assert!(
            prune_unused_fonts(&detached)
                .unwrap()
                .removed_ids
                .is_empty()
        );
        // A user can retain an old imported alias as a root fallback; cleanup must honor it.
        let mut reused = recomposed;
        reused.font_scope.as_mut().unwrap().push(alias.clone());
        assert!(
            !prune_unused_fonts(&reused)
                .unwrap()
                .removed_ids
                .contains(&alias)
        );
    }

    #[test]
    fn repeated_recompose_and_cleanup_runs_beyond_the_declaration_limit() {
        let mut previous = source();
        let mut previous_hash = hash(&previous);
        let mut current =
            style::attach_managed_instance(&host(&previous), &previous, &previous_hash).unwrap();
        for revision in 0..70 {
            let mut replacement = previous.clone();
            replacement.recipe.request.fonts[0].path =
                format!("does-not-exist/revision-{revision}.ttf");
            let replacement_hash = hash(&replacement);
            current = style::recompose_managed_instance(
                &current,
                &previous.recipe.request.instance_id,
                &previous,
                &previous_hash,
                &replacement,
                &replacement_hash,
            )
            .unwrap();
            let output = prune_unused_fonts(&current).unwrap();
            assert_eq!(output.removed_ids.len(), 1);
            current = output.scene;
            assert_eq!(current.fonts.len(), 2);
            style::verify_managed_instance(
                &current,
                &replacement.recipe.request.instance_id,
                &replacement,
                &replacement_hash,
            )
            .unwrap();
            previous = replacement;
            previous_hash = replacement_hash;
        }
    }
}
