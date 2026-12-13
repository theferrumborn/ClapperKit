//! Pure-Rust Markdown script to `motion.json` compiler (`rve motion from-md`).
//!
//! Parses a structured Markdown script:
//! - `# Title` -> composition name
//! - `## Scene Heading` -> new scene with kinetic title
//! - `> quote` -> narration / subtitle card
//! - `- bullet` -> staggered bullet list
//! - ```` ``` ```` code block -> `terminal` block
//! - `[3d:stage]` -> procedural `stage_3d` showcase block

use clap::Args;
use serde_json::{Value, json};
use std::error::Error;
use std::fs;
use std::path::PathBuf;

#[derive(Args)]
pub(crate) struct FromMdArgs {
    /// Input Markdown script path.
    pub(crate) input: PathBuf,
    /// Output motion.json path.
    #[arg(long)]
    pub(crate) output: PathBuf,
    /// Composition width in pixels (default 1080).
    #[arg(long, default_value_t = 1080)]
    pub(crate) width: u32,
    /// Composition height in pixels (default 1920).
    #[arg(long, default_value_t = 1920)]
    pub(crate) height: u32,
    /// Composition frame rate numerator (default 30).
    #[arg(long, default_value_t = 30)]
    pub(crate) fps: u32,
    /// Optional project-relative font TTF path (omitted if not supplied).
    #[arg(long)]
    pub(crate) font: Option<String>,
}

struct MdScene {
    heading: String,
    bullets: Vec<String>,
    quotes: Vec<String>,
    code_lines: Vec<String>,
    has_stage3d: bool,
}

fn parse_markdown_scenes(md: &str) -> (String, Vec<MdScene>) {
    let mut title = String::from("md-video");
    let mut scenes: Vec<MdScene> = Vec::new();
    let mut in_code = false;

    for raw_line in md.lines() {
        let line = raw_line.trim_end();
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            if scenes.is_empty() {
                scenes.push(MdScene {
                    heading: title.clone(),
                    bullets: Vec::new(),
                    quotes: Vec::new(),
                    code_lines: Vec::new(),
                    has_stage3d: false,
                });
            }
            if let Some(sc) = scenes.last_mut() {
                sc.code_lines.push(line.to_owned());
            }
            continue;
        }
        if let Some(h1) = trimmed.strip_prefix("# ") {
            title = h1.trim().to_owned();
            continue;
        }
        if let Some(h2) = trimmed.strip_prefix("## ") {
            scenes.push(MdScene {
                heading: h2.trim().to_owned(),
                bullets: Vec::new(),
                quotes: Vec::new(),
                code_lines: Vec::new(),
                has_stage3d: false,
            });
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if scenes.is_empty() {
            scenes.push(MdScene {
                heading: title.clone(),
                bullets: Vec::new(),
                quotes: Vec::new(),
                code_lines: Vec::new(),
                has_stage3d: false,
            });
        }
        let sc = scenes.last_mut().expect("scene present");
        if trimmed.eq_ignore_ascii_case("[3d:stage]") {
            sc.has_stage3d = true;
        } else if let Some(q) = trimmed.strip_prefix("> ") {
            sc.quotes.push(q.trim().to_owned());
        } else if let Some(b) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            sc.bullets.push(b.trim().to_owned());
        } else {
            sc.quotes.push(trimmed.to_owned());
        }
    }
    if scenes.is_empty() {
        scenes.push(MdScene {
            heading: title.clone(),
            bullets: Vec::new(),
            quotes: Vec::new(),
            code_lines: Vec::new(),
            has_stage3d: false,
        });
    }
    (title, scenes)
}

pub(crate) fn markdown_to_motion(
    md: &str,
    width: u32,
    height: u32,
    fps: u32,
    font_path: Option<&str>,
) -> Value {
    let (title, md_scenes) = parse_markdown_scenes(md);
    let wf = f64::from(width);
    let hf = f64::from(height);
    let margin = (wf * 0.08).round();
    let content_w = (wf - 2.0 * margin).max(200.0);
    let dur = u64::from(fps.max(1)) * 3;

    let mut scenes_json = Vec::with_capacity(md_scenes.len());
    for (idx, sc) in md_scenes.iter().enumerate() {
        let mut elements = Vec::new();
        let mut cursor_y = (hf * 0.14).round();

        if sc.has_stage3d {
            elements.push(json!({
                "id": format!("s{idx}-stage"),
                "kind": "stage_3d",
                "x": 0.0,
                "y": 0.0,
                "width": width,
                "height": height,
                "environment": "studio",
                "tonemap": "agx",
                "camera_focus": { "target": "hero", "shot": "hero", "angle": "iso" },
                "objects": [
                    { "id": "base", "shape": "bevel_box", "size": [1.8, 0.25, 1.8], "bevel": 0.04, "material": "brushed_steel" },
                    { "id": "hero", "shape": "torus", "major_radius": 0.55, "minor_radius": 0.16, "on": { "target": "base", "face": "top" }, "material": "gold" }
                ]
            }));
        }

        if font_path.is_some() {
            elements.push(json!({
                "id": format!("s{idx}-title"),
                "kind": "text",
                "text": sc.heading,
                "x": margin,
                "y": cursor_y,
                "size": (wf * 0.058).clamp(28.0, 72.0).round(),
                "color": "#f8fafc",
                "animate": [
                    { "property": "opacity", "from": 0.0, "to": 1.0, "start_frame": 0, "end_frame": 12, "easing": "ease_out" }
                ]
            }));
            cursor_y += (wf * 0.10).round();

            for (bi, bullet) in sc.bullets.iter().take(5).enumerate() {
                let sf = (8 + (bi as u64) * 8).min(dur.saturating_sub(10));
                elements.push(json!({
                    "id": format!("s{idx}-b{bi}"),
                    "kind": "text",
                    "text": format!("• {bullet}"),
                    "x": margin + 12.0,
                    "y": cursor_y,
                    "size": (wf * 0.036).clamp(20.0, 44.0).round(),
                    "color": "#cbd5e1",
                    "animate": [
                        { "property": "opacity", "from": 0.0, "to": 1.0, "start_frame": sf, "end_frame": sf + 8 }
                    ]
                }));
                cursor_y += (wf * 0.065).round();
            }

            if !sc.code_lines.is_empty() {
                let term_h = ((sc.code_lines.len() as f64) * 34.0 + 72.0).clamp(160.0, hf * 0.42);
                elements.push(json!({
                    "id": format!("s{idx}-term"),
                    "kind": "terminal",
                    "x": margin,
                    "y": cursor_y,
                    "width": content_w,
                    "height": term_h,
                    "title": sc.heading,
                    "lines": sc.code_lines.iter().take(12).map(|l| json!({"text": l})).collect::<Vec<_>>()
                }));
            }

            if !sc.quotes.is_empty() {
                let caption = sc.quotes.join(" ");
                elements.push(json!({
                    "id": format!("s{idx}-caption-bg"),
                    "kind": "rect",
                    "x": margin,
                    "y": (hf * 0.78).round(),
                    "width": content_w,
                    "height": 110.0,
                    "radius": 16.0,
                    "color": [0.06, 0.09, 0.15, 0.86]
                }));
                elements.push(json!({
                    "id": format!("s{idx}-caption"),
                    "kind": "text",
                    "text": caption,
                    "x": margin + 24.0,
                    "y": (hf * 0.78 + 34.0).round(),
                    "size": (wf * 0.032).clamp(18.0, 36.0).round(),
                    "color": "#e2e8f0"
                }));
            }
        } else if !sc.has_stage3d {
            // Without an explicit font, emit a clean accent card so the composition still compiles.
            elements.push(json!({
                "id": format!("s{idx}-card"),
                "kind": "rect",
                "x": margin,
                "y": cursor_y,
                "width": content_w,
                "height": (hf * 0.28).round(),
                "radius": 24.0,
                "color": "#1e293b"
            }));
        }

        let mut scene_obj = json!({
            "id": format!("scene-{}", idx + 1),
            "duration_frames": dur,
            "elements": elements
        });
        if idx > 0 {
            scene_obj["transition"] = json!({ "kind": "fade", "duration_frames": 10 });
        }
        scenes_json.push(scene_obj);
    }

    let mut root = json!({
        "format_version": 1,
        "name": title,
        "width": width,
        "height": height,
        "fps": { "numerator": fps.max(1), "denominator": 1 },
        "background": "#0b101b",
        "theme": { "text": "#f8fafc", "accent": "#38bdf8", "muted": "#94a3b8" },
        "scenes": scenes_json
    });
    if let Some(fp) = font_path {
        root["font"] = json!({ "path": fp, "family": "Sans" });
    }
    root
}

pub(crate) fn run(args: FromMdArgs) -> Result<Value, Box<dyn Error>> {
    let md = fs::read_to_string(&args.input)?;
    let doc = markdown_to_motion(&md, args.width, args.height, args.fps, args.font.as_deref());
    if let Some(parent) = args.output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(&args.output, serde_json::to_vec_pretty(&doc)?)?;
    Ok(json!({
        "output": args.output.display().to_string(),
        "scenes": doc["scenes"].as_array().map_or(0, Vec::len),
        "width": args.width,
        "height": args.height,
        "fps": args.fps,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_script_converts_and_compiles_into_valid_scene35() {
        let dir = std::env::temp_dir().join(format!("rve-frommd-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let font_src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/caption-sequence/assets/fonts/NotoSans-Regular.ttf");
        fs::copy(&font_src, dir.join("NotoSans-Regular.ttf")).unwrap();

        let md = r#"# RustVideo Demo
## Hook
> Pure Rust motion engine
- Fast CPU & Metal GPU
- Zero Node runtime

## 3D Showcase
[3d:stage]
> Procedural PBR stage
"#;
        let md_path = dir.join("script.md");
        let motion_path = dir.join("motion.json");
        let scene_path = dir.join("scene.json");
        fs::write(&md_path, md).unwrap();
        run(FromMdArgs {
            input: md_path,
            output: motion_path.clone(),
            width: 720,
            height: 1280,
            fps: 30,
            font: Some("NotoSans-Regular.ttf".into()),
        })
        .unwrap();
        rve_motion::compile_file(&motion_path, &scene_path).unwrap();
        let scene = rve_scene::parse_scene_bytes(&fs::read(&scene_path).unwrap()).unwrap();
        scene.validate().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
