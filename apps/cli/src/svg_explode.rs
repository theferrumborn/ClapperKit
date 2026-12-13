//! Publish an editable reconstruction using the admitted SVG snapshot, without rendering.

use rve_project::Project;
use rve_scene::Content;
use serde_json::{Value, json};
use std::{error::Error, path::Path};

pub(super) fn run(
    scene_path: &Path,
    layer_id: &str,
    composition: Option<&str>,
    prefix: &str,
    requested_output: &Path,
    expected_svg_hash: Option<&str>,
    dry_run: bool,
) -> Result<Value, Box<dyn Error>> {
    let project = Project::open(scene_path)?;
    let output = crate::media_import::output_path(&project, requested_output)?;
    let layers = match composition {
        None => &project.scene.layers,
        Some(id) => {
            &project
                .scene
                .compositions
                .iter()
                .find(|owner| owner.id == id)
                .ok_or("SVG owner composition not found")?
                .layers
        }
    };
    let layer = layers
        .iter()
        .find(|layer| layer.id == layer_id)
        .ok_or("SVG layer not found")?;
    let Content::Svg { asset, .. } = &layer.content else {
        return Err("selected layer content is not a linked SVG".into());
    };
    // Read the exact admitted asset, rather than reopening the linked file mid-edit.
    let source = project
        .render_inputs
        .asset_bytes
        .get(asset)
        .ok_or("captured SVG bytes are missing")?;
    let svg_hash = blake3::hash(source).to_hex().to_string();
    if let Some(expected) = expected_svg_hash
        && expected != svg_hash
    {
        return Err("captured SVG does not match --expected-svg-hash".into());
    }
    let prepared = rve_project::svg_layer_edit::prepare(
        &project.scene,
        composition,
        layer_id,
        prefix,
        source,
    )?;
    let candidate =
        rve_project::scene_edit::apply_edit_operations(&project.scene, &prepared.request)?;
    let updated = project.snapshot_with_scene(candidate)?;
    let bytes = crate::media_import::bounded_pretty_scene(
        &updated.scene,
        rve_scene::ResourceLimits::default().max_scene_bytes,
    )?;
    // Typed edits must still survive the version-aware exact wire parser before publication.
    if rve_scene::parse_scene_bytes(&bytes)? != updated.scene {
        return Err(
            "SVG reconstruction did not survive a strict scene serialization round trip".into(),
        );
    }
    if !dry_run {
        rve_project::atomic_write_new(&output, &bytes)?;
    }
    Ok(json!({
        "output": output, "published": !dry_run,
        "source_content_hash": project.content_hash, "content_hash": updated.content_hash,
        "svg_asset": asset, "svg_hash": svg_hash,
        "owner": composition, "layer": layer_id, "composition": prepared.composition_id,
        "compositions": prepared.composition_ids,
        "source_viewport": prepared.source_viewport,
        "native_layers": prepared.origins.iter().map(|origin| json!({
            "id":origin.layer_id, "svg_element_id":origin.source_id, "paint":origin.paint,
            "composition":origin.composition.as_deref().unwrap_or(&prepared.composition_id),
        })).collect::<Vec<_>>(),
        "warnings": [
            "Editable reconstruction: native linear-light compositing and vector antialiasing can differ from the encoded-sRGB SVG raster.",
            "Only visible supported draws are reconstructed; the original SVG asset and declaration remain unchanged.",
            "Fill and stroke are independent layers; source reimport does not update the reconstructed geometry.",
            "The sibling scene retains linked inputs; it is not a self-contained project archive."
        ]
    }))
}
