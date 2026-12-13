use crate::MiracleError;
use crate::manifest::{
    LayerPath, MIRACLE_SCHEMA_VERSION, MiracleLayer, MiracleManifest, MiracleSource, MiracleWorld,
    MiracleWorldLabel,
};
use rve_project::Project;
use rve_scene::{Content, EvaluatedVisual};

#[derive(Clone, Debug)]
pub struct MiracleOccurrence {
    pub layer_path: LayerPath,
    pub parent_path: Option<String>,
    /// Layer-plane depth accumulated through composition instances. This is a
    /// deterministic scene depth, not monocular estimation.
    pub depth: f64,
    pub paint_index: usize,
}

#[derive(Debug)]
pub struct MiracleAnalysis {
    pub manifest: MiracleManifest,
    pub occurrences: Vec<MiracleOccurrence>,
}

pub fn analyze(project: &Project, frame: u64) -> Result<MiracleAnalysis, MiracleError> {
    let scene = &project.scene;
    if frame >= scene.duration_frames {
        return Err(MiracleError::FrameOutsideScene {
            frame,
            duration: scene.duration_frames,
        });
    }
    let evaluated = scene.evaluate_tree(frame).map_err(|errors| {
        let detail = errors
            .into_iter()
            .map(|error| format!("{}: {}", error.path, error.message))
            .collect::<Vec<_>>()
            .join("; ");
        MiracleError::Scene(detail)
    })?;
    let mut occurrences = Vec::new();
    walk_evaluated(&evaluated, None, 0.0, &mut occurrences);

    let mut layers = Vec::new();
    let mut labels = Vec::new();
    let mut texts = Vec::new();
    for (scope, authored) in std::iter::once((None, &scene.layers)).chain(
        scene
            .compositions
            .iter()
            .map(|definition| (Some(definition.id.as_str()), &definition.layers)),
    ) {
        for (index, layer) in authored.iter().enumerate() {
            let path = LayerPath {
                scope: scope.map(str::to_owned),
                index,
            };
            let path_string = path.path();
            let matching: Vec<&MiracleOccurrence> = occurrences
                .iter()
                .filter(|occurrence| occurrence.layer_path == path)
                .collect();
            let active = !matching.is_empty();
            let depth = matching.first().map(|occurrence| occurrence.depth);
            let depth_occurrences = matching.iter().map(|occurrence| occurrence.depth).collect();
            let parent_path = matching
                .first()
                .and_then(|occurrence| occurrence.parent_path.clone());
            let (kind, text, asset, composition) = content_record(&layer.content);
            let label = match text.as_deref() {
                Some(text) => format!("{kind} · {text}"),
                None => format!("{kind} · {}", layer.id),
            };
            if let Some(text) = &text
                && !text.is_empty()
            {
                texts.push(text.clone());
            }
            labels.push(MiracleWorldLabel {
                path: path_string.clone(),
                label: label.clone(),
                kind: kind.to_owned(),
                depth,
            });
            layers.push(MiracleLayer {
                id: layer.id.clone(),
                path: path_string,
                scope: path.scope.clone(),
                index,
                parent_path,
                content_kind: kind.to_owned(),
                label,
                text,
                asset,
                composition,
                active_at_frame: active,
                depth,
                depth_occurrences,
                opacity_base: layer.transform.opacity,
                start_frame: layer.start_frame,
                end_frame: layer.end_frame,
                capture_index: None,
                bounds: None,
                coverage: 0.0,
                alpha_path: None,
            });
        }
    }

    let mut camera_scopes = Vec::new();
    if scene.camera.is_some() {
        camera_scopes.push("root".to_owned());
    }
    for definition in &scene.compositions {
        if definition.camera.is_some() {
            camera_scopes.push(definition.id.clone());
        }
    }
    let compositions = scene
        .compositions
        .iter()
        .map(|definition| definition.id.clone())
        .collect::<Vec<_>>();
    texts.sort();
    texts.dedup();
    let active_layer_count = layers.iter().filter(|layer| layer.active_at_frame).count();
    let layer_count = layers.len();
    let world = MiracleWorld {
        scene_name: scene.name.clone(),
        schema_version: scene.schema_version,
        frame,
        width: scene.width,
        height: scene.height,
        fps: scene.fps,
        duration_frames: scene.duration_frames,
        layer_count,
        active_layer_count,
        compositions,
        camera_scopes,
        audio: scene.audio.is_some(),
        texts,
        labels,
    };
    let manifest = MiracleManifest {
        schema_version: MIRACLE_SCHEMA_VERSION,
        source: MiracleSource {
            scene_path: relative_scene_path(project),
            scene_name: scene.name.clone(),
            content_hash: project.content_hash.clone(),
            schema_version: scene.schema_version,
        },
        frame,
        width: scene.width,
        height: scene.height,
        fps: scene.fps,
        duration_frames: scene.duration_frames,
        background: scene.background,
        composite: None,
        depth: None,
        layers,
        world,
    };
    Ok(MiracleAnalysis {
        manifest,
        occurrences,
    })
}

fn walk_evaluated(
    evaluated: &EvaluatedVisual<'_>,
    parent_path: Option<&str>,
    ancestor_depth: f64,
    out: &mut Vec<MiracleOccurrence>,
) {
    for layer in &evaluated.layers {
        let layer_path = LayerPath {
            scope: evaluated.scope.map(str::to_owned),
            index: layer.index,
        };
        let depth = ancestor_depth + layer.depth;
        let paint_index = out.len();
        out.push(MiracleOccurrence {
            layer_path: layer_path.clone(),
            parent_path: parent_path.map(str::to_owned),
            depth,
            paint_index,
        });
        if let Some(child) = layer.child.as_deref() {
            walk_evaluated(child, Some(&layer_path.path()), depth, out);
        }
    }
}

fn relative_scene_path(project: &Project) -> String {
    project
        .scene_path
        .strip_prefix(&project.root)
        .ok()
        .map(|path| {
            path.components()
                .map(|component| component.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        })
        .filter(|path| !path.is_empty())
        .or_else(|| {
            project
                .scene_path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "scene.json".to_owned())
}

fn content_record(
    content: &Content,
) -> (&'static str, Option<String>, Option<String>, Option<String>) {
    match content {
        // Keep the captured model identity visible to the inspection manifest.
        Content::Scene3dAsset(model) => ("scene3d_asset", None, Some(model.asset.clone()), None),
        Content::Scene3d { .. } => ("scene3d", None, None, None),
        Content::Scene3dTextured { .. } => ("scene3d_textured", None, None, None),
        Content::VideoClip { asset, .. } => ("video_clip", None, Some(asset.clone()), None),
        Content::GlyphField { .. } => ("glyph_field", None, None, None),
        Content::BrushStroke { .. } => ("brush_stroke", None, None, None),
        Content::LiquidField { .. } => ("liquid_field", None, None, None),
        Content::Composition { composition } => {
            ("composition", None, None, Some(composition.clone()))
        }
        Content::Vector { .. } => ("vector", None, None, None),
        Content::Rect { .. } => ("rect", None, None, None),
        Content::Circle { .. } => ("circle", None, None, None),
        Content::Text { text, .. } => ("text", Some(text.clone()), None, None),
        Content::Svg { asset, .. } => ("svg", None, Some(asset.clone()), None),
        Content::Image { asset, .. } => ("image", None, Some(asset.clone()), None),
        Content::ImageRegion { asset, .. } => ("image_region", None, Some(asset.clone()), None),
        Content::IndexedImage { asset, .. } => ("indexed_image", None, Some(asset.clone()), None),
        Content::Particles { .. } => ("particles", None, None, None),
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod compact_model_tests {
    use super::*;

    #[test]
    fn compact_model_record_carries_the_captured_asset_id() {
        let content = Content::Scene3dAsset(rve_scene::scene3d::Scene3dAsset {
            asset: "horse".into(),
            width: 8,
            height: 8,
            clear_rgba: [0.0; 4],
            pbr: false,
            scene_lights: false,
            animation: None,
        });
        assert_eq!(
            content_record(&content),
            ("scene3d_asset", None, Some("horse".into()), None)
        );
    }
}

/// Return all composition-instance paths that can lead to `target_scope`, so a
/// definition instanced more than once is isolated in every occurrence.
pub(crate) fn instance_paths(
    scene: &rve_scene::Scene,
    target_scope: Option<&str>,
) -> Vec<Vec<LayerPath>> {
    let Some(target_scope) = target_scope else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    let mut visited = std::collections::BTreeSet::new();
    search_scope(
        scene,
        None,
        target_scope,
        Vec::new(),
        &mut visited,
        &mut paths,
        0,
    );
    paths
}

fn search_scope(
    scene: &rve_scene::Scene,
    scope: Option<&str>,
    target_scope: &str,
    chain: Vec<LayerPath>,
    visited: &mut std::collections::BTreeSet<String>,
    out: &mut Vec<Vec<LayerPath>>,
    depth: usize,
) {
    if depth > 64 {
        return;
    }
    let layers = match scope {
        Some(id) => match scene
            .compositions
            .iter()
            .find(|definition| definition.id == id)
        {
            Some(definition) => definition.layers.as_slice(),
            None => return,
        },
        None => scene.layers.as_slice(),
    };
    for (index, layer) in layers.iter().enumerate() {
        let Content::Composition { composition } = &layer.content else {
            continue;
        };
        let instance = LayerPath {
            scope: scope.map(str::to_owned),
            index,
        };
        let mut next = chain.clone();
        next.push(instance);
        if composition == target_scope {
            out.push(next);
            if out.len() >= 256 {
                return;
            }
            continue;
        }
        if visited.insert(composition.clone()) {
            search_scope(
                scene,
                Some(composition),
                target_scope,
                next,
                visited,
                out,
                depth + 1,
            );
            // A sibling path may legitimately re-use the same definition; keep
            // the cycle guard scoped to the current path, not the whole search.
            visited.remove(composition);
        }
    }
}

/// Keep only the target layer (and the composition instances that lead to it)
/// visible by mutating opacity. Returns `false` if the target is unreachable.
pub(crate) fn isolate_layer(scene: &mut rve_scene::Scene, target: &LayerPath) -> bool {
    let anchors: std::collections::BTreeSet<LayerPath> =
        instance_paths(scene, target.scope.as_deref())
            .into_iter()
            .flatten()
            .collect();
    let root_background = scene.background;
    let backgrounds: std::collections::BTreeMap<String, [f32; 4]> = scene
        .compositions
        .iter()
        .map(|definition| (definition.id.clone(), definition.background))
        .collect();

    let target_layer = match target.scope.as_deref() {
        Some(scope) => scene
            .compositions
            .iter()
            .find(|definition| definition.id == scope)
            .and_then(|definition| definition.layers.get(target.index)),
        None => scene.layers.get(target.index),
    };
    let selected_composition = target_layer.and_then(|layer| match &layer.content {
        Content::Composition { composition } => Some(composition.clone()),
        _ => None,
    });

    scene.background = [0.0, 0.0, 0.0, 0.0];
    for definition in &mut scene.compositions {
        definition.background = [0.0, 0.0, 0.0, 0.0];
    }
    if let Some(composition) = &selected_composition
        && let Some(background) = backgrounds.get(composition)
        && let Some(definition) = scene
            .compositions
            .iter_mut()
            .find(|definition| definition.id == *composition)
    {
        definition.background = *background;
    }

    let mut keep_scopes = std::collections::BTreeSet::new();
    if let Some(composition) = &selected_composition {
        collect_scope_subtree(scene, composition, &mut keep_scopes);
        for scope in &keep_scopes {
            if let Some(background) = backgrounds.get(scope)
                && let Some(definition) = scene
                    .compositions
                    .iter_mut()
                    .find(|definition| definition.id == *scope)
            {
                definition.background = *background;
            }
        }
    }

    let mut found = false;
    let root_keep = |path: &LayerPath| {
        (target.scope.is_none() && path.scope.is_none() && path.index == target.index)
            || anchors.contains(path)
    };
    for (index, layer) in scene.layers.iter_mut().enumerate() {
        let path = LayerPath::root(index);
        if path == *target {
            found = true;
        }
        if !root_keep(&path) {
            hide_layer(layer);
        }
    }
    for definition_index in 0..scene.compositions.len() {
        let scope = scene.compositions[definition_index].id.clone();
        if keep_scopes.contains(&scope) {
            continue;
        }
        for (index, layer) in scene.compositions[definition_index]
            .layers
            .iter_mut()
            .enumerate()
        {
            let path = LayerPath {
                scope: Some(scope.clone()),
                index,
            };
            if path == *target {
                found = true;
            }
            let keep = path == *target || anchors.contains(&path);
            if !keep {
                hide_layer(layer);
            }
        }
    }
    // The root background is never part of an isolated layer.
    let _ = root_background;
    found
}

fn hide_layer(layer: &mut rve_scene::Layer) {
    layer.transform.opacity = 0.0;
    layer
        .animations
        .retain(|track| track.property != rve_scene::Property::Opacity);
}

fn collect_scope_subtree(
    scene: &rve_scene::Scene,
    scope: &str,
    keep: &mut std::collections::BTreeSet<String>,
) {
    if !keep.insert(scope.to_owned()) {
        return;
    }
    if let Some(definition) = scene
        .compositions
        .iter()
        .find(|definition| definition.id == scope)
    {
        for layer in &definition.layers {
            if let Content::Composition { composition } = &layer.content {
                collect_scope_subtree(scene, composition, keep);
            }
        }
    }
}
