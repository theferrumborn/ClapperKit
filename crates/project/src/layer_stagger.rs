//! Bounded authoring of outer local clocks for an ordered group of layers.
use crate::{Project, ProjectError, validate};
use rve_animation::{TimelineChain, TimelineMapping, TimelineStage};
use rve_scene::Scene;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerStaggerScript {
    pub version: u32,
    pub composition: Option<String>,
    pub layers: Vec<String>,
    pub mapping: TimelineMapping,
}

#[derive(Debug, Serialize)]
pub struct LayerStaggerPlacement {
    pub layer: String,
    pub stagger_index: u64,
    pub onset_frame: u64,
}

pub struct PreparedLayerStagger {
    pub scene: Scene,
    pub placements: Vec<LayerStaggerPlacement>,
}

/// Prepend one owner-local clock stage while preserving each existing inner chain.
pub fn prepare_layer_stagger(
    project: &Project,
    script: &LayerStaggerScript,
) -> Result<PreparedLayerStagger, ProjectError> {
    let invalid = |message: &str| ProjectError::Invalid(message.into());
    if script.version != 1 || !(1..=128).contains(&script.layers.len()) {
        return Err(invalid(
            "layer stagger needs version 1 and 1..=128 ordered layers",
        ));
    }
    script
        .mapping
        .validate()
        .map_err(|error| invalid(&error.to_string()))?;
    if project.scene.authoring.is_some() || !project.scene.authoring_instances.is_empty() {
        return Err(invalid(
            "layer stagger requires a scene without recipe ownership",
        ));
    }
    let owner = match script.composition.as_deref() {
        Some(id) => project
            .scene
            .composition(id)
            .ok_or_else(|| invalid("layer stagger composition not found"))?,
        None => project.scene.visual(),
    };
    let mut selected = BTreeSet::new();
    let mut placements = Vec::with_capacity(script.layers.len());
    for (index, id) in script.layers.iter().enumerate() {
        if !selected.insert(id) || !owner.layers.iter().any(|layer| layer.id == *id) {
            return Err(invalid(
                "layer stagger needs unique layer ids in the selected owner",
            ));
        }
        // Wide arithmetic checks reachable authoring before narrowing to the scene clock.
        let onset = u128::from(script.mapping.start_frame)
            + u128::from(script.mapping.delay_frames)
            + u128::from(script.mapping.stagger_frames) * index as u128;
        if onset >= u128::from(owner.duration_frames) {
            return Err(invalid(
                "layer stagger onset falls outside the owning duration",
            ));
        }
        placements.push(LayerStaggerPlacement {
            layer: id.clone(),
            stagger_index: index as u64,
            onset_frame: onset as u64,
        });
    }
    let mut scene = project.scene.clone();
    let layers = match script.composition.as_deref() {
        Some(id) => {
            &mut scene
                .compositions
                .iter_mut()
                .find(|owner| owner.id == id)
                .ok_or_else(|| invalid("layer stagger composition not found"))?
                .layers
        }
        None => &mut scene.layers,
    };
    for placement in &placements {
        let layer = layers
            .iter_mut()
            .find(|layer| layer.id == placement.layer)
            .ok_or_else(|| invalid("layer stagger layer not found"))?;
        let chain = layer
            .timeline
            .get_or_insert_with(|| TimelineChain { stages: Vec::new() });
        // The new outer clock feeds the prior chain; no existing local knot is rewritten.
        chain.stages.insert(
            0,
            TimelineStage {
                mapping: script.mapping.clone(),
                stagger_index: placement.stagger_index,
            },
        );
    }
    validate(&scene)?;
    Ok(PreparedLayerStagger { scene, placements })
}
