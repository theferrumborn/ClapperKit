use clap::Args;
use rve_project::Project;
use rve_project::scene_edit::EditOperation;
use rve_scene::{Content, Effect};
use serde_json::{Value, json};
use std::{collections::BTreeSet, error::Error, path::PathBuf};

/// Style selected text layers in an editable direct RVE scene.
#[derive(Args)]
pub(crate) struct CaptionLook {
    /// Input scene JSON path.
    pub scene: PathBuf,
    /// New output scene path.
    #[arg(long)]
    pub output: PathBuf,
    /// Repeat to select exact text layer IDs.
    #[arg(long, conflicts_with = "prefix", required_unless_present = "prefix")]
    pub layer: Vec<String>,
    /// Select root or composition text layers whose IDs start with this string.
    #[arg(long, conflicts_with = "layer")]
    pub prefix: Option<String>,
    /// Restrict a prefix selection to IDs ending with this suffix.
    #[arg(long, requires = "prefix")]
    pub suffix: Option<String>,
    /// Composition identifier.
    #[arg(long)]
    pub composition: Option<String>,
    /// Use an existing caption preset: plain, outline, shadow, glow or highlight.
    #[arg(long, value_parser = ["plain", "outline", "shadow", "glow", "highlight"])]
    pub preset: Option<String>,
    /// Override the text colour after applying any preset (#RRGGBB or #RRGGBBAA).
    #[arg(long)]
    pub fill: Option<String>,
    /// Use a font ID already declared in the scene.
    #[arg(long)]
    pub font: Option<String>,
    /// Text size in scene pixels.
    #[arg(long)]
    pub size: Option<f64>,
    /// Maximum permitted width.
    #[arg(long)]
    pub max_width: Option<f64>,
    /// Replace the selected layers' effect chain with a configurable drop shadow.
    #[arg(long, conflicts_with = "preset")]
    pub shadow: bool,
    /// Horizontal shadow offset.
    #[arg(long, requires = "shadow", default_value_t = 0.0)]
    pub shadow_x: f64,
    /// Vertical shadow offset.
    #[arg(long, requires = "shadow", default_value_t = 4.0)]
    pub shadow_y: f64,
    /// Shadow blur radius.
    #[arg(long, requires = "shadow", default_value_t = 4.0)]
    pub shadow_blur: f64,
    /// Shadow color.
    #[arg(long, requires = "shadow", default_value = "#000000cc")]
    pub shadow_color: String,
}

pub(crate) fn run(args: CaptionLook) -> Result<Value, Box<dyn Error>> {
    if args.preset.is_none()
        && args.fill.is_none()
        && args.font.is_none()
        && args.size.is_none()
        && args.max_width.is_none()
        && !args.shadow
    {
        return Err("specify at least one caption style option".into());
    }
    if args.prefix.as_deref() == Some("") {
        return Err("caption prefix cannot be empty".into());
    }
    if args.size.is_some_and(|v| !v.is_finite() || v <= 0.0)
        || args.max_width.is_some_and(|v| !v.is_finite() || v <= 0.0)
    {
        return Err("font size and maximum width must be positive finite values".into());
    }
    let fill = args
        .fill
        .as_deref()
        .map(crate::caption_common::parse_color)
        .transpose()?;
    if args.shadow
        && (!args.shadow_x.is_finite()
            || !args.shadow_y.is_finite()
            || !args.shadow_blur.is_finite()
            || !(0.0..=64.0).contains(&args.shadow_blur))
    {
        return Err("shadow offsets must be finite and blur must be between 0 and 64".into());
    }
    let shadow_color = if args.shadow {
        Some(crate::caption_common::parse_color(&args.shadow_color)?)
    } else {
        None
    };
    let project = Project::open(&args.scene)?;
    let output = crate::caption_common::output_path(&project, &args.output)?;
    let layers = if let Some(composition) = &args.composition {
        &project
            .scene
            .compositions
            .iter()
            .find(|entry| &entry.id == composition)
            .ok_or("composition not found")?
            .layers
    } else {
        &project.scene.layers
    };
    let selected: BTreeSet<_> = args.layer.iter().cloned().collect();
    if selected.len() != args.layer.len() {
        return Err("duplicate layer ID".into());
    }
    let mut found = BTreeSet::new();
    let mut operations = Vec::new();
    for layer in layers {
        if !selected.contains(&layer.id)
            && !args
                .prefix
                .as_ref()
                .is_some_and(|prefix| layer.id.starts_with(prefix))
        {
            continue;
        }
        if args
            .suffix
            .as_ref()
            .is_some_and(|suffix| !layer.id.ends_with(suffix))
        {
            continue;
        }
        let Content::Text {
            text,
            font,
            size,
            max_width,
        } = &layer.content
        else {
            return Err(format!("selected layer {:?} is not text", layer.id).into());
        };
        found.insert(layer.id.clone());
        let id = layer.id.clone();
        let composition = args.composition.clone();
        if let Some(preset) = &args.preset {
            operations.push(EditOperation::ApplyCaptionStyle {
                id: id.clone(),
                composition: composition.clone(),
                preset: preset.clone(),
            });
        }
        if let Some(color) = shadow_color {
            operations.push(EditOperation::SetScopedLayerEffects {
                id: id.clone(),
                composition: composition.clone(),
                effects: vec![Effect::DropShadow {
                    offset: [args.shadow_x, args.shadow_y],
                    sigma: args.shadow_blur,
                    color,
                }],
            });
        }
        if let Some(color) = fill {
            operations.push(EditOperation::SetScopedLayerColor {
                id: id.clone(),
                composition: composition.clone(),
                color,
            });
        }
        if args.font.is_some() || args.size.is_some() || args.max_width.is_some() {
            operations.push(EditOperation::ReplaceScopedLayerContent {
                id,
                composition,
                mask: false,
                content: Box::new(Content::Text {
                    text: text.clone(),
                    font: args.font.clone().unwrap_or_else(|| font.clone()),
                    size: args.size.unwrap_or(*size),
                    max_width: args.max_width.unwrap_or(*max_width),
                }),
            });
        }
    }
    if found.is_empty() || (!selected.is_empty() && selected != found) {
        return Err("one or more selected caption layers were not found".into());
    }
    let content_hash = crate::caption_common::publish(&project, &output, &operations)?;
    Ok(
        json!({"output": output, "layers": found.len(), "operations": operations.len(),
        "source_content_hash": project.content_hash, "content_hash": content_hash}),
    )
}
