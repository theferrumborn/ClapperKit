//! Append a bounded, independently configurable native perspective grid to an existing scene.
use crate::{Project, ProjectError, validate};
use rve_scene::{Layer, Scene};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerspectiveGridConfig {
    pub version: u32,
    pub layer_id: String,
    pub half_columns: u32,
    pub rows: u32,
    pub spacing: f64,
    pub line_width: f64,
    pub color: [f32; 4],
    pub camera_start: [f64; 3],
    pub camera_end: [f64; 3],
    pub fov_degrees: f64,
    pub grid_travel: f64,
    pub insert_index: usize,
}

fn quad(
    vertices: &mut Vec<Value>,
    triangles: &mut Vec<[u32; 3]>,
    x0: f64,
    x1: f64,
    z0: f64,
    z1: f64,
) {
    // Each strip is a real XZ-plane mesh, not a screen-space approximation.
    let base = vertices.len() as u32;
    for position in [[x0, 0.0, z0], [x1, 0.0, z0], [x1, 0.0, z1], [x0, 0.0, z1]] {
        vertices.push(json!({"position": position, "normal": [0, 1, 0], "color": [1, 1, 1, 1]}));
    }
    triangles.extend([[base, base + 1, base + 2], [base, base + 2, base + 3]]);
}

fn track(axis: &str, start: f64, end: f64, last: u64) -> Vec<Value> {
    // A one-frame scene has no temporal interval and therefore needs no animation keys.
    if last == 0 || start == end {
        return vec![];
    }
    vec![json!({"axis":axis,"keyframes":[{"frame":0,"value":start},{"frame":last,"value":end}]})]
}

/// Preserve all original fields and append one native 3D layer without upgrading the schema.
pub fn prepare_perspective_grid(
    project: &Project,
    config: &PerspectiveGridConfig,
) -> Result<Scene, ProjectError> {
    let fail = |message: &str| ProjectError::Invalid(message.into());
    let scene = &project.scene;
    if scene.schema_version < 15 {
        return Err(fail("perspective grid requires scene schema 15 or newer"));
    }
    if scene.authoring.is_some() || !scene.authoring_instances.is_empty() {
        return Err(fail(
            "perspective grid requires a scene without recipe ownership",
        ));
    }
    if config.version != 1
        || !(1..=32).contains(&config.half_columns)
        || !(2..=64).contains(&config.rows)
        || !config.spacing.is_finite()
        || !(0.1..=100.0).contains(&config.spacing)
        || !config.line_width.is_finite()
        || config.line_width <= 0.0
        || config.line_width >= config.spacing / 2.0
        || !config.fov_degrees.is_finite()
        || !(10.0..=150.0).contains(&config.fov_degrees)
        || !config.grid_travel.is_finite()
        || config.grid_travel.abs() > config.spacing * f64::from(config.rows)
        || config
            .color
            .iter()
            .any(|x| !x.is_finite() || !(0.0..=1.0).contains(x))
        || config.color[3] != 1.0
        || config
            .camera_start
            .iter()
            .chain(config.camera_end.iter())
            .any(|x| !x.is_finite() || x.abs() > 10000.0)
        || config.camera_start[1] <= 0.0
        || config.camera_end[1] <= 0.0
        || config.insert_index > scene.layers.len()
    {
        return Err(fail(
            "invalid perspective grid configuration or insert index",
        ));
    }
    let mut rail_vertices = vec![];
    let mut rail_triangles = vec![];
    let mut bar_vertices = vec![];
    let mut bar_triangles = vec![];
    let half = f64::from(config.half_columns) * config.spacing;
    let end_z = -f64::from(config.rows + 1) * config.spacing;
    for column in -(config.half_columns as i32)..=(config.half_columns as i32) {
        let x = f64::from(column) * config.spacing;
        quad(
            &mut rail_vertices,
            &mut rail_triangles,
            x - config.line_width / 2.0,
            x + config.line_width / 2.0,
            end_z,
            -0.1,
        );
    }
    for row in 1..=config.rows {
        let z = -f64::from(row) * config.spacing;
        quad(
            &mut bar_vertices,
            &mut bar_triangles,
            -half,
            half,
            z - config.line_width / 2.0,
            z + config.line_width / 2.0,
        );
    }
    let last = scene.duration_frames - 1;
    let mut camera_tracks = vec![];
    for (i, axis) in ["x", "y", "z"].iter().enumerate() {
        camera_tracks.extend(track(
            axis,
            config.camera_start[i],
            config.camera_end[i],
            last,
        ));
    }
    let transform = json!({"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]});
    let layer: Layer = serde_json::from_value(json!({"id":config.layer_id,"color":[1,1,1,1],
      "content":{"type":"scene3d","scene":{"width":scene.width,"height":scene.height,"clear_rgba":[0,0,0,0],"samples":"center",
      "meshes":[{"id":"rails","source":{"type":"indexed","vertices":rail_vertices,"triangles":rail_triangles}}, {"id":"bars","source":{"type":"indexed","vertices":bar_vertices,"triangles":bar_triangles}}],
      "materials":[{"id":"grid","base_rgba":config.color,"alpha":{"type":"opaque"},"diffuse":0,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"}],
      "objects":[{"id":"rails","mesh":"rails","material":"grid","transform":transform,"animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false},
        {"id":"bars","mesh":"bars","material":"grid","transform":transform,"animations":{"translation":track("z",0.0,config.grid_travel,last),"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false}],
      "camera":{"pose":{"translation":config.camera_start,"rotation_xyzw":[0,0,0,1]},"animations":{"translation":camera_tracks,"rotation":[]},"projection":{"type":"perspective","vertical_fov_degrees":config.fov_degrees},"near":0.01,"far":30000},"ambient_rgb":[1,1,1],"lights":[]}}}))?;
    let mut prepared = scene.clone();
    prepared.layers.insert(config.insert_index, layer);
    // The same admission rules apply to generated content and user-authored scenes.
    validate(&prepared)?;
    Ok(prepared)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn example_grid_round_trips_and_rejects_invalid_configuration() {
        // Exercise the checked-in scene through the same admission used by the CLI.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/perspective-grid");
        let project = Project::open(&root.join("scene.json")).unwrap();
        let mut config: PerspectiveGridConfig =
            serde_json::from_slice(&std::fs::read(root.join("config.json")).unwrap()).unwrap();
        let scene = prepare_perspective_grid(&project, &config).unwrap();
        assert_eq!(scene.layers.len(), project.scene.layers.len() + 1);
        assert_eq!(scene.layers[0].id, config.layer_id);
        let serialized = serde_json::to_vec(&scene).unwrap();
        assert_eq!(rve_scene::parse_scene_bytes(&serialized).unwrap(), scene);
        validate(&scene).unwrap();
        config.line_width = config.spacing;
        assert!(prepare_perspective_grid(&project, &config).is_err());
    }
}
