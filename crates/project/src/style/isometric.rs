//! Bounded geometry preparation for original isometric extrusion recipes.

use super::RecipeDefinition;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// One orthogonally projected block. Input order is the painter order.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IsometricBlock {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub depth: f64,
    pub height: f64,
    pub lift: f64,
}

/// A whole extrusion starts above its final position and moves into place.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IsometricEntrance {
    pub distance: f64,
    pub start_event: String,
    pub end_event: String,
}

/// Versioned bounded source geometry; colors and event timing remain request data.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IsometricLayout {
    pub version: u32,
    pub blocks: Vec<IsometricBlock>,
}

/// Version-2 block data, kept separate to preserve version-1 Rust struct literals.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IsometricBlockV2 {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub depth: f64,
    pub height: f64,
    pub lift: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entrance: Option<IsometricEntrance>,
}

/// Version-2 source with independently timed whole-block entrances.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IsometricLayoutV2 {
    pub version: u32,
    pub blocks: Vec<IsometricBlockV2>,
}

/// A target rectangle in scene coordinates, with an inset on every edge.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IsometricFit {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub padding: f64,
}

/// Version 3 uniformly fits the complete linear entrance/lift envelope.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IsometricLayoutV3 {
    pub version: u32,
    pub blocks: Vec<IsometricBlockV2>,
    pub fit: IsometricFit,
}

/// Optional request-event interval for a label's linear opacity entrance.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IsometricLabelFade {
    pub start_event: String,
    pub end_event: String,
}

/// Explicit scene-space label; text, font assets and colors remain request data.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IsometricLabel {
    pub slot: String,
    pub font: String,
    pub color: String,
    pub x: f64,
    pub y: f64,
    pub size: f64,
    pub max_width: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade: Option<IsometricLabelFade>,
}

/// Version 4 adds editable, independently positioned text to the fitted blocks.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IsometricLayoutV4 {
    pub version: u32,
    pub blocks: Vec<IsometricBlockV2>,
    pub fit: IsometricFit,
    pub labels: Vec<IsometricLabel>,
}

/// Build an ordinary Compiler1 recipe without changing earlier layout versions.
pub fn prepare_isometric_recipe_v4(layout: &IsometricLayoutV4) -> Result<RecipeDefinition, String> {
    if layout.version != 4 || layout.labels.is_empty() || layout.labels.len() > 8 {
        return Err("isometric version 4 requires one to eight labels".into());
    }
    let fitted = IsometricLayoutV3 {
        version: 3,
        blocks: layout.blocks.clone(),
        fit: layout.fit.clone(),
    };
    let mut definition =
        serde_json::to_value(prepare_isometric_recipe_v3(&fitted)?).map_err(|e| e.to_string())?;
    definition["revision"] = json!(4);
    definition["description"] =
        json!("Original fitted isometric blocks with editable event-timed labels.");
    let capabilities = definition["required_capabilities"]
        .as_array_mut()
        .ok_or("invalid generated capabilities")?;
    capabilities.push(json!("text"));
    capabilities.push(json!("content_substitution"));
    let nodes = definition["nodes"]
        .as_array_mut()
        .ok_or("invalid generated nodes")?;
    let valid_name = |value: &str| {
        !value.is_empty()
            && value.len() <= 128
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    };
    for (index, label) in layout.labels.iter().enumerate() {
        if !valid_name(&label.slot)
            || !valid_name(&label.font)
            || !valid_name(&label.color)
            || ![label.x, label.y, label.size, label.max_width]
                .into_iter()
                .all(f64::is_finite)
            || label.x.abs() > 4096.0
            || label.y.abs() > 4096.0
            || !(1.0..=512.0).contains(&label.size)
            || !(1.0..=4096.0).contains(&label.max_width)
        {
            return Err(format!("invalid isometric label {index}"));
        }
        let animations = if let Some(fade) = &label.fade {
            if !valid_name(&fade.start_event)
                || !valid_name(&fade.end_event)
                || fade.start_event == fade.end_event
            {
                return Err(format!("invalid isometric label fade {index}"));
            }
            // Compiler1 checks that both named events exist and are strictly ordered.
            vec![json!({"property":"opacity","keyframes":[
                {"at":{"type":"event","name":fade.start_event},"value":{"type":"literal","value":0},"easing":{"type":"linear"}},
                {"at":{"type":"event","name":fade.end_event},"value":{"type":"literal","value":1},"easing":{"type":"linear"}}
            ]})]
        } else {
            vec![]
        };
        nodes.push(json!({"type":"layer","layer":{
            "role":format!("label-{index}"),
            "content":{"type":"text","text":{"type":"slot","name":label.slot},"font":label.font,
                "size":{"type":"literal","value":label.size},"max_width":{"type":"literal","value":label.max_width}},
            "color":{"type":"token","name":label.color},
            "transform":{"x":{"type":"literal","value":label.x},"y":{"type":"literal","value":label.y}},
            "animations":animations
        }}));
    }
    serde_json::from_value(definition).map_err(|e| e.to_string())
}

/// Fit validated source geometry without changing the original v1/v2 contracts.
pub fn prepare_isometric_recipe_v3(layout: &IsometricLayoutV3) -> Result<RecipeDefinition, String> {
    if layout.version != 3 {
        return Err("isometric version 3 is required".into());
    }
    let original = IsometricLayoutV2 {
        version: 2,
        blocks: layout.blocks.clone(),
    };
    // Validate source dimensions and event names before calculating any bounds.
    prepare_isometric_recipe_v2(&original)?;
    let f = &layout.fit;
    if ![f.x, f.y, f.width, f.height, f.padding]
        .into_iter()
        .all(f64::is_finite)
        || f.x.abs() > 4096.0
        || f.y.abs() > 4096.0
        || !(1.0..=4096.0).contains(&f.width)
        || !(1.0..=4096.0).contains(&f.height)
        || f.padding < 0.0
        || f.padding * 2.0 >= f.width
        || f.padding * 2.0 >= f.height
    {
        return Err("invalid isometric fit rectangle".into());
    }
    let mut bounds = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for b in &layout.blocks {
        let travel = b.entrance.as_ref().map_or(b.lift, |e| e.distance);
        bounds[0] = bounds[0].min(b.x - b.depth);
        bounds[1] = bounds[1].min(b.y - travel);
        bounds[2] = bounds[2].max(b.x + b.width);
        bounds[3] = bounds[3].max(b.y + (b.width + b.depth) * 0.5 + b.height);
    }
    let source_width = bounds[2] - bounds[0];
    let source_height = bounds[3] - bounds[1];
    let scale = ((f.width - 2.0 * f.padding) / source_width)
        .min((f.height - 2.0 * f.padding) / source_height);
    let offset = [
        f.x + (f.width - source_width * scale) * 0.5 - bounds[0] * scale,
        f.y + (f.height - source_height * scale) * 0.5 - bounds[1] * scale,
    ];
    let blocks: Vec<_> = layout
        .blocks
        .iter()
        .map(|b| {
            (
                IsometricBlock {
                    x: b.x,
                    y: b.y,
                    width: b.width,
                    depth: b.depth,
                    height: b.height,
                    lift: b.lift,
                },
                b.entrance.clone(),
            )
        })
        .collect();
    prepare_blocks_fitted(3, &blocks, scale, offset)
}

/// Build ordinary Compiler1 vector sources using a 2:1 isometric projection.
pub fn prepare_isometric_recipe(layout: &IsometricLayout) -> Result<RecipeDefinition, String> {
    if layout.version != 1 || layout.blocks.is_empty() || layout.blocks.len() > 8 {
        return Err("isometric version 1 requires one to eight blocks".into());
    }
    let blocks: Vec<_> = layout
        .blocks
        .iter()
        .map(|block| (block.clone(), None))
        .collect();
    prepare_blocks(1, &blocks)
}

/// Compile version-2 geometry without changing the version-1 Rust API.
pub fn prepare_isometric_recipe_v2(layout: &IsometricLayoutV2) -> Result<RecipeDefinition, String> {
    if layout.version != 2 || layout.blocks.is_empty() || layout.blocks.len() > 8 {
        return Err("isometric version 2 requires one to eight blocks".into());
    }
    let blocks: Vec<_> = layout
        .blocks
        .iter()
        .map(|block| {
            (
                IsometricBlock {
                    x: block.x,
                    y: block.y,
                    width: block.width,
                    depth: block.depth,
                    height: block.height,
                    lift: block.lift,
                },
                block.entrance.clone(),
            )
        })
        .collect();
    prepare_blocks(2, &blocks)
}

fn prepare_blocks(
    version: u32,
    blocks: &[(IsometricBlock, Option<IsometricEntrance>)],
) -> Result<RecipeDefinition, String> {
    prepare_blocks_fitted(version, blocks, 1.0, [0.0, 0.0])
}

fn prepare_blocks_fitted(
    version: u32,
    blocks: &[(IsometricBlock, Option<IsometricEntrance>)],
    scale: f64,
    offset: [f64; 2],
) -> Result<RecipeDefinition, String> {
    let mut nodes = Vec::new();
    for (index, (b, entrance)) in blocks.iter().enumerate() {
        if ![b.x, b.y, b.width, b.depth, b.height, b.lift]
            .into_iter()
            .all(f64::is_finite)
            || ![b.width, b.depth, b.height]
                .into_iter()
                .all(|v| (1.0..=512.0).contains(&v))
            || !(0.0..=512.0).contains(&b.lift)
            || b.x.abs() > 2048.0
            || b.y.abs() > 2048.0
        {
            return Err(format!("invalid isometric block {index}"));
        }
        if let Some(entrance) = entrance {
            let valid_event = |event: &str| {
                !event.is_empty()
                    && event.len() <= 128
                    && event
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
            };
            // The legacy top-only lift also drives y, so reject ambiguous simultaneous tracks.
            if version == 1
                || b.lift != 0.0
                || !entrance.distance.is_finite()
                || !(1.0..=512.0).contains(&entrance.distance)
                || !valid_event(&entrance.start_event)
                || !valid_event(&entrance.end_event)
                || entrance.start_event == entrance.end_event
            {
                return Err(format!("invalid isometric entrance {index}"));
            }
        }
        // The four corners use equal 2:1 slopes; height is a separate vertical extrusion.
        let n = [b.x, b.y];
        let e = [b.x + b.width, b.y + b.width * 0.5];
        let s = [b.x + b.width - b.depth, b.y + (b.width + b.depth) * 0.5];
        let w = [b.x - b.depth, b.y + b.depth * 0.5];
        let down = |p: [f64; 2]| [p[0], p[1] + b.height];
        for (role, token, points, lifted) in [
            ("left", "left", [w, s, down(s), down(w)], false),
            ("right", "right", [s, e, down(e), down(s)], false),
            ("top", "top", [n, e, s, w], true),
        ] {
            // A shared uniform mapping retains the 2:1 slopes and all face seams.
            let points = if version == 3 {
                points.map(|p| [p[0] * scale + offset[0], p[1] * scale + offset[1]])
            } else {
                points
            };
            let commands = vec![
                json!({"type":"move","to":points[0]}),
                json!({"type":"line","to":points[1]}),
                json!({"type":"line","to":points[2]}),
                json!({"type":"line","to":points[3]}),
                json!({"type":"close"}),
            ];
            // Only the top translates; the visible separation is an exploded assembly.
            let animations: Vec<Value> = if let Some(entrance) = entrance {
                // All three independently drawn faces receive the identical transform track.
                vec![json!({"property":"y","keyframes":[
                    {"at":{"type":"event","name":entrance.start_event},"value":{"type":"literal","value":-entrance.distance * scale},"easing":{"type":"linear"}},
                    {"at":{"type":"event","name":entrance.end_event},"value":{"type":"literal","value":0},"easing":{"type":"linear"}}
                ]})]
            } else if lifted && b.lift > 0.0 {
                vec![
                    json!({"property":"y","keyframes":[{"at":{"type":"frame","frame":0},"value":{"type":"literal","value":-b.lift * scale},"easing":{"type":"linear"}},{"at":{"type":"event","name":"settle","offset":0},"value":{"type":"literal","value":0},"easing":{"type":"linear"}}]}),
                ]
            } else {
                vec![]
            };
            nodes.push(json!({"type":"layer","layer":{"role":format!("block-{index}-{role}"),"content":{"type":"vector","shape":{"source":{"type":"inline","path":{"commands":commands,"fill_rule":"non_zero"}},"fill":true}},"color":{"type":"token","name":token},"transform":{},"animations":animations}}));
        }
    }
    let description = if version == 1 {
        "Original bounded three-face isometric blocks with a timed lifted top."
    } else if version == 2 {
        "Original bounded three-face isometric blocks with individually timed entrances."
    } else {
        "Original isometric blocks uniformly fitted using the complete linear motion envelope."
    };
    serde_json::from_value(json!({"authoring_version":1,"id":"isometric-extrusion","revision":version,"name":"Isometric Extrusion","description":description,"parameters":{},"required_capabilities":["vectors","color_tokens","transform_tracks"],"background":{"type":"token","name":"paper"},"nodes":nodes})).map_err(|e| e.to_string())
}
