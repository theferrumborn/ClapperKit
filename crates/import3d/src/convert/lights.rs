//! Convert reachable glTF punctual lights without silently dropping animation or transforms.
use super::{Mat4, Res, bad, decompose, over, unsup};
use gltf::khr_lights_punctual::Kind;
use rve_scene::scene3d::{DirectionalLight3d, PunctualEmitter3d, Shadow3d, SourceLimits3d};

pub(super) struct SourceLight {
    node_index: usize,
    pub(super) light: DirectionalLight3d,
}

pub(super) fn convert(
    doc: &gltf::Document,
    nodes: &[gltf::Node<'_>],
    worlds: &[Mat4],
    visited: &[bool],
    limits: &SourceLimits3d,
) -> Res<Vec<SourceLight>> {
    let root = doc.as_json();
    let sources = root
        .extensions
        .as_ref()
        .and_then(|extensions| extensions.khr_lights_punctual.as_ref())
        .map(|extension| &extension.lights);
    let mut lights = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        if !visited[index] {
            continue;
        }
        let light_ref = root.nodes[index]
            .extensions
            .as_ref()
            .and_then(|extensions| extensions.khr_lights_punctual.as_ref());
        let Some(light_ref) = light_ref else { continue };
        // Check the index before calling gltf's node.light(), whose implementation unwraps it.
        let count = sources.map_or(0, Vec::len);
        if light_ref.light.value() >= count {
            return Err(bad(format!(
                "node {index} references a missing punctual light"
            )));
        }
        if lights.len() >= limits.max_lights {
            return Err(over(format!("scene lights exceed {}", limits.max_lights)));
        }
        let source = node
            .light()
            .ok_or_else(|| bad("punctual light is missing"))?;
        let intensity = f64::from(source.intensity());
        let linear_rgb = source.color();
        if !intensity.is_finite()
            || !(0.0..=64.0).contains(&intensity)
            || linear_rgb
                .iter()
                .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
        {
            return Err(unsup(format!(
                "punctual light {index} color or intensity exceeds native limits"
            )));
        }
        let transform = decompose(&worlds[index]).map_err(|error| {
            unsup(format!(
                "punctual light node {index} world transform {error}"
            ))
        })?;
        let range = source.range().map(f64::from);
        if range.is_some_and(|value| {
            !value.is_finite()
                || value <= 0.0
                || value > 1.0e12
                || !(value as f32).is_finite()
                || (value as f32) == 0.0
        }) {
            return Err(unsup(format!(
                "punctual light {index} range exceeds native limits"
            )));
        }
        if transform
            .translation
            .iter()
            .any(|value| value.abs() > 1.0e12)
        {
            return Err(unsup(format!(
                "punctual light {index} position exceeds native limits"
            )));
        }
        let emitter = match source.kind() {
            Kind::Directional => {
                if range.is_some() {
                    return Err(unsup(format!(
                        "directional light {index} cannot specify range"
                    )));
                }
                None
            }
            Kind::Point => Some(PunctualEmitter3d::Point {
                position: transform.translation,
                range,
            }),
            Kind::Spot {
                inner_cone_angle,
                outer_cone_angle,
            } => {
                let inner = f64::from(inner_cone_angle);
                // glTF stores angles as f32, whose rounded PI/2 is slightly above f64 PI/2.
                let outer = if outer_cone_angle == std::f32::consts::FRAC_PI_2 {
                    std::f64::consts::FRAC_PI_2
                } else {
                    f64::from(outer_cone_angle)
                };
                if !inner.is_finite()
                    || !outer.is_finite()
                    || inner < 0.0
                    || inner >= outer
                    || outer > std::f64::consts::FRAC_PI_2
                    || (inner.cos() as f32) <= (outer.cos() as f32)
                {
                    return Err(unsup(format!(
                        "spot light {index} cone exceeds native limits"
                    )));
                }
                Some(PunctualEmitter3d::Spot {
                    position: transform.translation,
                    range,
                    inner_cone_radians: inner,
                    outer_cone_radians: outer,
                })
            }
        };
        if emitter
            .as_ref()
            .is_none_or(|emitter| matches!(emitter, PunctualEmitter3d::Spot { .. }))
            && transform.scale.iter().any(|scale| *scale < 0.0)
        {
            // Reflections make the directional frame ambiguous in a TRS decomposition.
            return Err(unsup(format!(
                "punctual light node {index} uses a mirrored transform"
            )));
        }
        lights.push(SourceLight {
            node_index: index,
            light: DirectionalLight3d {
                id: format!("gltf_light_node_{index}"),
                rotation_xyzw: transform.rotation_xyzw,
                rotation_keys: Vec::new(),
                position_tracks: Vec::new(),
                linear_rgb,
                intensity,
                intensity_keys: Vec::new(),
                shadow: Shadow3d::None {},
                emitter,
            },
        });
    }
    if lights.is_empty() {
        return Err(unsup("selected scene has no punctual lights"));
    }
    Ok(lights)
}

// Sample authored node hierarchies on the same rational clock as imported meshes.
pub(super) fn animate(
    hierarchy: &mut super::WorldAnimation<'_, '_>,
    lights: &mut [SourceLight],
    key_count: &mut u64,
    max_keys: u64,
) -> Res<()> {
    for SourceLight { node_index, light } in lights {
        let Some((samples, step_only)) = hierarchy.sample_node(*node_index)? else {
            continue;
        };
        let orientation_required = light
            .emitter
            .as_ref()
            .is_none_or(|emitter| matches!(emitter, PunctualEmitter3d::Spot { .. }));
        for value in &samples {
            if orientation_required && value.scale.iter().any(|scale| *scale < 0.0) {
                return Err(unsup(format!(
                    "animated punctual light node {node_index} uses a mirrored transform"
                )));
            }
            if light.emitter.is_some()
                && value
                    .translation
                    .iter()
                    .any(|component| !component.is_finite() || component.abs() > 1.0e12)
            {
                return Err(unsup(format!(
                    "animated punctual light node {node_index} position exceeds native limits"
                )));
            }
        }
        // Point orientation has no effect; directional-light position has no effect.
        let tracks = super::sample_tracks(
            &samples,
            [light.emitter.is_some(), orientation_required, false],
            [step_only; 3],
            samples[0],
            key_count,
            max_keys,
        )?;
        light.rotation_xyzw = samples[0].rotation_xyzw;
        light.rotation_keys = tracks.rotation;
        light.position_tracks = tracks.translation;
        if let Some(emitter) = &mut light.emitter {
            match emitter {
                PunctualEmitter3d::Point { position, .. }
                | PunctualEmitter3d::Spot { position, .. } => *position = samples[0].translation,
            }
        }
    }
    Ok(())
}
