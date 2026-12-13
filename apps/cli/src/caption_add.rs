use clap::Args;
use rve_project::{Project, scene_edit::EditOperation, subtitle_cues::parse_srt_cues};
use rve_render::{Backend, Renderer};
use rve_scene::Layer;
use serde_json::{Value, json};
use std::{error::Error, path::PathBuf};

/// Import timed SRT lines as centered, editable root text layers.
#[derive(Args)]
pub(crate) struct CaptionAdd {
    /// Input scene JSON path.
    pub scene: PathBuf,
    /// Input SRT subtitle file.
    #[arg(long)]
    pub srt: PathBuf,
    /// New scene file in the source project directory.
    #[arg(long)]
    pub output: PathBuf,
    /// Font ID declared in the source scene.
    #[arg(long)]
    pub font: String,
    /// Text size in scene pixels.
    #[arg(long)]
    pub size: f64,
    /// Caption lane width in scene pixels.
    #[arg(long)]
    pub width: f64,
    /// Baseline of the final line, in scene pixels.
    #[arg(long)]
    pub baseline: f64,
    /// Line spacing in scene pixels.
    #[arg(long)]
    pub leading: f64,
    /// Fill color.
    #[arg(long, default_value = "ffffff")]
    pub fill: String,
    /// Unique ID prefix for the generated layers.
    #[arg(long, default_value = "caption")]
    pub prefix: String,
}

pub(crate) fn run(args: CaptionAdd) -> Result<Value, Box<dyn Error>> {
    let project = Project::open(&args.scene)?;
    let output = crate::caption_common::output_path(&project, &args.output)?;
    if !args.size.is_finite()
        || args.size <= 0.0
        || !args.width.is_finite()
        || args.width <= 0.0
        || args.width > f64::from(project.scene.width)
        || !args.baseline.is_finite()
        || !args.leading.is_finite()
        || args.leading <= 0.0
    {
        return Err("invalid font size, caption width, baseline or leading".into());
    }
    if args.prefix.is_empty() {
        return Err("prefix cannot be empty".into());
    }
    let fill = crate::caption_common::parse_color(&args.fill)?;
    let bytes = crate::read_bounded_file(&args.srt, 1024 * 1024)?;
    let cues = parse_srt_cues(&bytes, 1000)?;
    if cues.len() > 1000 {
        return Err("at most 1000 caption cues can be imported".into());
    }
    let fps = project.scene.fps;
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)?;
    let mut operations = Vec::new();
    let mut previous_end = 0;
    for (index, cue) in cues.iter().enumerate() {
        // Use ceiling for both endpoints so adjacent half-open cues never overlap.
        let frame = |ms: u64| -> Result<u64, Box<dyn Error>> {
            Ok(u64::try_from(
                (u128::from(ms) * u128::from(fps.numerator))
                    .div_ceil(1000 * u128::from(fps.denominator)),
            )?)
        };
        let start = frame(cue.start_sample)?;
        let end = frame(cue.end_sample)?;
        if start < previous_end || start >= end || end > project.scene.duration_frames {
            return Err(format!(
                "caption {} falls outside the timeline or collapses at the scene frame rate",
                index + 1
            )
            .into());
        }
        previous_end = end;
        let lines: Vec<_> = cue.text.lines().collect();
        if lines.is_empty() || lines.len() > 2 || lines.iter().any(|line| line.trim().is_empty()) {
            return Err(
                format!("caption {} must have one or two non-empty lines", index + 1).into(),
            );
        }
        for (row, line) in lines.iter().enumerate() {
            let id = format!("{}-{}-{}", args.prefix, index + 1, row + 1);
            let mut layer: Layer = serde_json::from_value(json!({
                "id": id, "content":{"type":"text","text":line,"font":args.font,"size":args.size,"max_width":args.width},
                "color":fill,"start_frame":start,"end_frame":end
            }))?;
            // Shape with the renderer's real font and reject hidden wrapping.
            let (layout, baseline) = renderer.measure_text_layout_with_baseline(&layer)?;
            if layout.visual_lines != 1 || layout.bounds.right - layout.bounds.left > args.width {
                return Err(
                    format!("caption {} line {} exceeds lane width", index + 1, row + 1).into(),
                );
            }
            let baseline = baseline.ok_or("caption line has no font baseline")?;
            layer.transform.x =
                (f64::from(project.scene.width) - (layout.bounds.right - layout.bounds.left)) / 2.0
                    - layout.bounds.left;
            layer.transform.y =
                args.baseline - (lines.len() - 1 - row) as f64 * args.leading - baseline;
            // Shaped bounds include ink and advances, making clipping a cue-specific error.
            if layer.transform.x + layout.bounds.left < 0.0
                || layer.transform.x + layout.bounds.right > f64::from(project.scene.width)
                || layer.transform.y + layout.bounds.top < 0.0
                || layer.transform.y + layout.bounds.bottom > f64::from(project.scene.height)
            {
                return Err(format!(
                    "caption {} line {} falls outside the canvas",
                    index + 1,
                    row + 1
                )
                .into());
            }
            operations.push(EditOperation::AddLayer {
                layer: Box::new(layer),
                index: None,
            });
        }
    }
    let content_hash = crate::caption_common::publish(&project, &output, &operations)?;
    Ok(
        json!({"output":output,"cues":cues.len(),"layers":operations.len(),"content_hash":content_hash,"source_content_hash":project.content_hash}),
    )
}
