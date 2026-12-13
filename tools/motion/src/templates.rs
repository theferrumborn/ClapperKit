//! Motion field reference sections and starter template generation.

use super::*;

pub fn reference(topic: Option<&str>) -> Result<String, String> {
    let Some(topic) = topic
        .map(str::to_lowercase)
        .filter(|topic| !topic.is_empty())
    else {
        return Ok(REFERENCE.to_owned());
    };
    let mut headings = Vec::new();
    let mut section = String::new();
    let mut matched = false;
    for line in REFERENCE.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            if matched {
                break;
            }
            headings.push(heading);
            matched = heading.to_lowercase().contains(&topic);
        }
        if matched {
            section.push_str(line);
            section.push('\n');
        }
    }
    if matched || !section.is_empty() {
        Ok(section)
    } else {
        Err(format!(
            "no reference section matches `{topic}`; sections: {}",
            headings.join(", ")
        ))
    }
}

/// Named colour sets for `init`: (name, background, text, accent, muted).
pub const STYLES: [(&str, &str, &str, &str, &str); 20] = [
    ("ember", "#0b0b0f", "#f5f5f0", "#ffb76b", "#8a8f98"),
    ("paper", "#f6f3ec", "#15161a", "#c2410c", "#6b6f76"),
    ("ink", "#0a0f1c", "#e8eefc", "#5eead4", "#7c8aa5"),
    ("signal", "#111111", "#ffffff", "#f5e663", "#8c8c8c"),
    ("moss", "#10160f", "#eef2e6", "#a3d977", "#7f8a78"),
    ("noir", "#070709", "#f0efe9", "#f04838", "#9a9da6"),
    ("blueprint", "#0c2340", "#eaf4ff", "#4cc9f0", "#8fb3d6"),
    ("terminal", "#071009", "#b7ffbf", "#39ff14", "#68b572"),
    ("watercolor", "#f7f1e3", "#232931", "#1d4ed8", "#575046"),
    ("collage", "#f2e8cf", "#161616", "#b81d29", "#4f4a43"),
    ("documentary", "#16181a", "#f4f1ea", "#e2b05c", "#9da3a8"),
    ("risograph", "#faf5eb", "#1d2d44", "#c9184a", "#4a5b70"),
    ("bauhaus", "#f3ead3", "#141824", "#b81d1d", "#264470"),
    ("isometric", "#111827", "#f8fafc", "#38bdf8", "#94a3b8"),
    ("storybook", "#1b2432", "#fdf6e3", "#f4a261", "#a9b8cc"),
    ("archival", "#1f1b16", "#efe5d1", "#d99b66", "#a89882"),
    ("neon-grid", "#090418", "#f3e8ff", "#ff47a3", "#a292bf"),
    ("editorial", "#fcfbf8", "#111111", "#0f766e", "#595959"),
    ("cinema-warm", "#120f0d", "#f7ede2", "#eb866a", "#a6978b"),
    ("clay", "#efe6dd", "#2b2118", "#a63a24", "#5c4c3e"),
];

pub fn init_template(directory: &Path, template: &str) -> Result<PathBuf, String> {
    init_template_with_style(directory, template, "ember")
}

/// Write a starter project whose background and theme tokens come from a named style.
pub fn init_template_with_style(
    directory: &Path,
    template: &str,
    style: &str,
) -> Result<PathBuf, String> {
    let Some((_, background, text, accent, muted)) = STYLES.iter().find(|entry| entry.0 == style)
    else {
        let names = STYLES
            .iter()
            .map(|entry| entry.0)
            .collect::<Vec<_>>()
            .join("/");
        return Err(format!("unknown style `{style}` ({names})"));
    };
    if !TEMPLATES.contains(&template) {
        return Err(format!(
            "unknown template `{template}` ({})",
            TEMPLATES.join("/")
        ));
    }
    fs::create_dir_all(directory)
        .map_err(|error| format!("cannot create {}: {error}", directory.display()))?;
    let composition = directory.join("motion.json");
    if composition.exists() {
        return Err(format!("{} already exists", composition.display()));
    }
    let assets = directory.join("assets");
    fs::create_dir_all(&assets)
        .map_err(|error| format!("cannot create {}: {error}", assets.display()))?;
    fs::write(
        assets.join("NotoSans-Regular.ttf"),
        include_bytes!("../assets/NotoSans-Regular.ttf"),
    )
    .map_err(|error| format!("cannot write font: {error}"))?;
    fs::write(assets.join("OFL.txt"), include_bytes!("../assets/OFL.txt"))
        .map_err(|error| format!("cannot write font license: {error}"))?;
    let mut value = template_value(template);
    value["background"] = json!(background);
    value["theme"] = json!({"text": text, "accent": accent, "muted": muted});
    let bytes = serde_json::to_vec_pretty(&value).map_err(|error| error.to_string())?;
    fs::write(&composition, bytes)
        .map_err(|error| format!("cannot write {}: {error}", composition.display()))?;
    Ok(composition)
}

pub(super) fn template_value(template: &str) -> Value {
    let common = json!({
        "format_version": 1,
        "name": format!("{template} template"),
        "width": 640,
        "height": 360,
        "fps": {"numerator": 30, "denominator": 1},
        "background": "#0b0b0f",
        "theme": {"text": "#f5f5f0", "accent": "#ffb76b", "muted": "#8a8f98"},
        "font": {"path": "assets/NotoSans-Regular.ttf", "family": "Noto Sans"}
    });
    let scenes = match template {
        "statement" => json!([{
            "id": "statement", "duration_frames": 90,
            "elements": [
                {"id": "line-1", "kind": "text", "text": "NO BROWSER.", "x": 48.0, "y": 76.0, "size": 54.0, "max_width": 550.0, "color": "text", "enter": {"kind": "slide_left", "duration_frames": 16}},
                {"id": "line-2", "kind": "text", "text": "NO NODE.", "x": 48.0, "y": 145.0, "size": 54.0, "max_width": 550.0, "color": "text", "enter": {"kind": "slide_left", "delay_frames": 4, "duration_frames": 16}},
                {"id": "line-3", "kind": "text", "text": "JUST RUST.", "x": 48.0, "y": 214.0, "size": 54.0, "max_width": 550.0, "color": "accent", "enter": {"kind": "slide_left", "delay_frames": 8, "duration_frames": 16}}
            ]
        }]),
        "product" => json!([
            {
                "id": "product", "duration_frames": 75,
                "elements": [
                    {"id": "product-title", "kind": "text", "text": "PURE RUST", "x": 48.0, "y": 96.0, "size": 68.0, "max_width": 550.0, "color": "text", "enter": {"kind": "slide_up", "duration_frames": 18}},
                    {"id": "product-subtitle", "kind": "text", "text": "MOTION GRAPHICS", "x": 50.0, "y": 180.0, "size": 18.0, "max_width": 550.0, "color": "muted", "enter": {"kind": "fade", "delay_frames": 6, "duration_frames": 15}},
                    {"id": "product-rule", "kind": "rect", "x": 50.0, "y": 222.0, "width": 120.0, "height": 5.0, "radius": 2.5, "color": "accent", "animate": [{"property": "x", "from": 50.0, "to": 310.0, "start_frame": 12, "end_frame": 62, "easing": "ease_in_out"}]}
                ]
            },
            {
                "id": "product-outro", "duration_frames": 60, "transition_frames": 12,
                "elements": [
                    {"id": "product-native", "kind": "text", "text": "NATIVE.", "x": 48.0, "y": 158.0, "size": 72.0, "max_width": 550.0, "color": "accent", "enter": {"kind": "scale_in", "delay_frames": 4, "duration_frames": 16}}
                ]
            }
        ]),
        // Staggered entrances, a per-cluster reveal and a wipe into the second scene.
        "kinetic" => json!([
            {
                "id": "kinetic", "duration_frames": 90, "stagger_frames": 6,
                "elements": [
                    {"id": "kinetic-1", "kind": "text", "text": "MOVE", "x": 48.0, "y": 60.0, "size": 64.0, "max_width": 550.0, "color": "text", "enter": {"kind": "slide_up", "duration_frames": 14, "easing": "quint_out"}},
                    {"id": "kinetic-2", "kind": "text", "text": "EVERY", "x": 48.0, "y": 134.0, "size": 64.0, "max_width": 550.0, "color": "text", "enter": {"kind": "slide_up", "duration_frames": 14, "easing": "quint_out"}},
                    {"id": "kinetic-3", "kind": "text", "text": "WORD.", "x": 48.0, "y": 208.0, "size": 64.0, "max_width": 550.0, "color": "accent", "enter": {"kind": "slide_up", "duration_frames": 14, "easing": "quint_out"}},
                    {"id": "kinetic-note", "kind": "text", "text": "one cluster at a time", "x": 50.0, "y": 296.0, "size": 18.0, "max_width": 550.0, "color": "muted", "reveal": {"kind": "typewriter", "start_frame": 30, "stagger_frames": 2}}
                ]
            },
            {
                "id": "kinetic-outro", "duration_frames": 60, "transition": {"kind": "wipe_left", "frames": 14},
                "elements": [
                    {"id": "kinetic-end", "kind": "text", "text": "IN RUST.", "x": 48.0, "y": 140.0, "size": 72.0, "max_width": 550.0, "color": "accent", "reveal": {"kind": "fade", "start_frame": 10, "stagger_frames": 2, "duration_frames": 8}}
                ]
            }
        ]),
        // A centre-pivoted accent bar pops in, then the name and role follow as a chain; exits mirror it.
        "lower-third" => json!([{
            "id": "lower-third", "duration_frames": 120,
            "chains": [["lt-plate", "lt-name", "lt-role"]],
            "exit_chains": [["lt-role", "lt-name", "lt-plate"]],
            "elements": [
                {"id": "lt-plate", "kind": "rect", "x": 40.0, "y": 248.0, "width": 8.0, "height": 68.0, "radius": 4.0, "color": "accent", "pivot": "center", "enter": {"kind": "pop", "duration_frames": 12, "easing": "back_out"}, "exit": {"kind": "pop", "duration_frames": 10}},
                {"id": "lt-name", "kind": "text", "text": "ADA LOVELACE", "x": 58.0, "y": 254.0, "size": 28.0, "max_width": 520.0, "color": "text", "enter": {"kind": "slide_right", "duration_frames": 10}, "exit": {"kind": "fade", "duration_frames": 8}},
                {"id": "lt-role", "kind": "text", "text": "First programmer", "x": 58.0, "y": 290.0, "size": 16.0, "max_width": 520.0, "color": "muted", "enter": {"kind": "fade", "delay_frames": 2, "duration_frames": 10}, "exit": {"kind": "fade", "duration_frames": 8}}
            ]
        }]),
        // A column stack places the rows; the stagger brings them in one by one.
        "list" => json!([{
            "id": "list", "duration_frames": 120, "stagger_frames": 8,
            "stacks": [{"direction": "column", "x": 48.0, "y": 96.0, "gap": 14.0, "item_size": 40.0, "elements": ["list-1", "list-2", "list-3", "list-4"]}],
            "elements": [
                {"id": "list-title", "kind": "text", "text": "THREE STEPS", "x": 48.0, "y": 36.0, "size": 20.0, "max_width": 550.0, "color": "muted", "enter": {"kind": "fade", "duration_frames": 12}},
                {"id": "list-1", "kind": "text", "text": "1  Write JSON", "x": 0.0, "y": 0.0, "size": 34.0, "max_width": 550.0, "color": "text", "enter": {"kind": "slide_left", "duration_frames": 14}},
                {"id": "list-2", "kind": "text", "text": "2  Compile", "x": 0.0, "y": 0.0, "size": 34.0, "max_width": 550.0, "color": "text", "enter": {"kind": "slide_left", "duration_frames": 14}},
                {"id": "list-3", "kind": "text", "text": "3  Render", "x": 0.0, "y": 0.0, "size": 34.0, "max_width": 550.0, "color": "accent", "enter": {"kind": "slide_left", "duration_frames": 14}},
                {"id": "list-4", "kind": "rect", "x": 0.0, "y": 0.0, "width": 160.0, "height": 5.0, "radius": 2.5, "color": "accent", "enter": {"kind": "fade", "duration_frames": 12}}
            ]
        }]),
        // Continuous single-camera product reveal across three spatial beats on one world canvas.
        "onetake" => json!([{
            "id": "onetake", "duration_frames": 150,
            "elements": [
                {"id": "bg-grid-a", "kind": "rect", "x": 24.0, "y": 24.0, "width": 268.0, "height": 176.0, "radius": 16.0, "color": "muted", "opacity": 0.14, "depth": 90.0},
                {"id": "bg-grid-b", "kind": "rect", "x": 336.0, "y": 24.0, "width": 276.0, "height": 176.0, "radius": 16.0, "color": "accent", "opacity": 0.14, "depth": 110.0},
                {"id": "beat1-kicker", "kind": "text", "text": "BEAT 01 / ONE CAMERA", "x": 44.0, "y": 54.0, "size": 14.0, "max_width": 240.0, "color": "muted", "depth": 0.0, "enter": {"kind": "fade", "duration_frames": 10}},
                {"id": "beat1-title", "kind": "text", "text": "NO SLIDE CUTS.", "x": 44.0, "y": 82.0, "size": 28.0, "max_width": 240.0, "color": "text", "depth": 0.0, "enter": {"kind": "slide_up", "duration_frames": 12}},
                {"id": "beat2-card", "kind": "rect", "x": 348.0, "y": 44.0, "width": 252.0, "height": 136.0, "radius": 14.0, "color": "accent", "opacity": 0.2, "depth": 12.0},
                {"id": "beat2-title", "kind": "text", "text": "ONE WORLD.", "x": 368.0, "y": 68.0, "size": 28.0, "max_width": 212.0, "color": "accent", "depth": 0.0},
                {"id": "beat2-sub", "kind": "text", "text": "Every beat flows along one spatial path.", "x": 368.0, "y": 112.0, "size": 14.0, "max_width": 212.0, "color": "text", "depth": 0.0},
                {"id": "beat3-title", "kind": "text", "text": "READY TO SHIP.", "x": 150.0, "y": 244.0, "size": 40.0, "max_width": 360.0, "color": "text", "depth": -10.0}
            ]
        }]),
        // Editorial halftone paper-collage B-roll with stop-motion step snap assembly.
        "collage" => json!([{
            "id": "collage", "duration_frames": 120,
            "elements": [
                {"id": "paper-grain", "kind": "rect", "x": 0.0, "y": 0.0, "width": 360.0, "height": 640.0, "radius": 0.0, "color": "muted", "opacity": 0.08, "effects": [{"type": "grain", "amount": 0.06, "seed": 7, "hold_frames": 2}]},
                {"id": "halftone-plate", "kind": "rect", "x": 36.0, "y": 116.0, "width": 288.0, "height": 236.0, "radius": 8.0, "start_frame": 8, "color": "#ffffff", "gradient": {"type": "linear", "start": [0.0, 0.0], "end": [288.0, 236.0], "stops": [{"offset": 0.0, "color": "#f4f1ea"}, {"offset": 0.55, "color": "#7b7b7b"}, {"offset": 1.0, "color": "#141414"}]}, "effects": [{"type": "kernel", "kernel": "halftone-dots-v1", "parameters": [10.0, 35.0, 115.0, 0.0]}, {"type": "drop_shadow", "offset": [6.0, 8.0], "sigma": 2.0, "color": [0.0, 0.0, 0.0, 0.35]}], "keyframes": [{"property": "y", "points": [{"frame": 8, "value": 168.0, "easing": "step"}, {"frame": 12, "value": 132.0, "easing": "step"}, {"frame": 16, "value": 116.0, "easing": "step"}]}]},
                {"id": "accent-strip", "kind": "rect", "x": 28.0, "y": 382.0, "width": 304.0, "height": 108.0, "radius": 6.0, "start_frame": 24, "color": "accent", "effects": [{"type": "drop_shadow", "offset": [4.0, 6.0], "sigma": 2.0, "color": [0.0, 0.0, 0.0, 0.3]}], "keyframes": [{"property": "x", "points": [{"frame": 24, "value": -280.0, "easing": "step"}, {"frame": 28, "value": 0.0, "easing": "step"}, {"frame": 32, "value": 28.0, "easing": "step"}]}]},
                {"id": "collage-headline", "kind": "text", "text": "CUT. SNAP.\nASSEMBLE.", "x": 46.0, "y": 400.0, "size": 30.0, "max_width": 268.0, "start_frame": 36, "color": "text", "reveal": {"kind": "typewriter", "start_frame": 0, "stagger_frames": 2}}
            ]
        }]),
        // Hand-painted watercolor brush strokes with 12 Hz held boiling ink lines.
        "hand-drawn" => json!([{
            "id": "hand-drawn", "duration_frames": 120,
            "elements": [
                {"id": "wash-stroke", "kind": "brush", "x": 88.0, "y": 186.0, "color": "accent", "brush": {"source": {"type": "inline", "path": {"commands": [{"type": "move", "to": [0.0, 0.0]}, {"type": "cubic", "control1": [140.0, -48.0], "control2": [320.0, 48.0], "to": [460.0, -8.0]}]}}, "width": 44.0, "spacing": 10.0, "tip": {"aspect": 1.2, "angle_deg": 12.0, "hardness": 0.35}, "opacity": 0.42, "pigment_variation": 0.25, "jitter": 0.04, "grain": {"amount": 0.45, "cell_size": 2.5}, "seed": 42}},
                {"id": "ink-arc", "kind": "vector", "x": 88.0, "y": 186.0, "color": "text", "shape": {"source": {"type": "inline", "path": {"commands": [{"type": "move", "to": [0.0, 0.0]}, {"type": "cubic", "control1": [140.0, -48.0], "control2": [320.0, 48.0], "to": [460.0, -8.0]}]}}, "fill": false, "stroke": {"width": 5.0}}, "line_boil": {"path_id": "ink-arc", "drawing_rate_hz": {"numerator": 12, "denominator": 1}, "amplitude": [2.2, 2.2], "seed": 99, "point_ids": ["p0", "p1", "p2", "p3"]}},
                {"id": "hand-title", "kind": "text", "text": "HAND-PAINTED.", "x": 92.0, "y": 82.0, "size": 46.0, "max_width": 480.0, "color": "text", "enter": {"kind": "fade", "duration_frames": 14}},
                {"id": "hand-sub", "kind": "text", "text": "Procedural brush dabs and 12 Hz boiling ink.", "x": 94.0, "y": 248.0, "size": 18.0, "max_width": 480.0, "color": "muted", "enter": {"kind": "fade", "delay_frames": 8, "duration_frames": 14}}
            ]
        }]),
        // Vertical 9:16 illustrated story short with parallax depth, ink-outlined rig, and vignette.
        "story-short" => json!([{
            "id": "story-short", "duration_frames": 150,
            "elements": [
                {"id": "sky-backdrop", "kind": "rect", "x": 0.0, "y": 0.0, "width": 360.0, "height": 640.0, "radius": 0.0, "color": "muted", "opacity": 0.25, "depth": 220.0, "effects": [{"type": "kernel", "kernel": "vignette-linear-v1", "parameters": [55.0, 35.0, 120.0]}]},
                {"id": "distant-hill", "kind": "circle", "x": 180.0, "y": 540.0, "radius": 240.0, "color": "muted", "opacity": 0.45, "depth": 120.0},
                {"id": "hero-body", "kind": "rect", "x": 0.0, "y": 0.0, "width": 68.0, "height": 112.0, "radius": 24.0, "color": "accent", "rig_attachment": {"bone": "root"}},
                {"id": "hero-head", "kind": "circle", "x": 34.0, "y": 0.0, "radius": 34.0, "color": "text", "rig_attachment": {"bone": "head"}},
                {"id": "story-caption", "kind": "text", "text": "He stepped into the quiet hall.", "x": 36.0, "y": 488.0, "size": 24.0, "max_width": 288.0, "color": "text", "reveal": {"kind": "fade", "start_frame": 10, "stagger_frames": 2, "duration_frames": 8}}
            ]
        }]),
        // Manim-inspired mathematical explainer with live vector curve draw-on and equation heading.
        "math-explainer" => json!([{
            "id": "math-explainer", "duration_frames": 120,
            "elements": [
                {"id": "math-kicker", "kind": "text", "text": "HARMONIC SYNTHESIS", "x": 48.0, "y": 24.0, "size": 14.0, "max_width": 540.0, "color": "muted", "enter": {"kind": "fade", "duration_frames": 10}},
                {"id": "math-eq", "kind": "text", "text": "f(x) = sin(x) + 0.35 sin(3x)", "x": 48.0, "y": 48.0, "size": 28.0, "max_width": 544.0, "color": "text", "enter": {"kind": "slide_up", "duration_frames": 14}},
                {"id": "math-plot", "kind": "plot", "x": 48.0, "y": 100.0, "width": 544.0, "height": 224.0, "x_range": [-3.15, 3.15], "y_range": [-1.5, 1.5], "function": "sin(x) + 0.35 * sin(3 * x)", "samples": 128, "stroke_width": 4.0, "draw_frames": 72, "color": "accent"}
            ]
        }]),
        // Staggered animated horizontal bar chart for data storytelling.
        "data-viz" => json!([{
            "id": "data-viz", "duration_frames": 120,
            "elements": [
                {"id": "viz-kicker", "kind": "text", "text": "BENCHMARK THROUGHPUT (FPS)", "x": 48.0, "y": 26.0, "size": 14.0, "max_width": 540.0, "color": "muted", "enter": {"kind": "fade", "duration_frames": 10}},
                {"id": "viz-title", "kind": "text", "text": "7.3x Faster Export Pipeline", "x": 48.0, "y": 50.0, "size": 28.0, "max_width": 544.0, "color": "text", "enter": {"kind": "slide_up", "duration_frames": 12}},
                {"id": "viz-bars", "kind": "bar_chart", "x": 48.0, "y": 104.0, "width": 544.0, "height": 220.0, "max_value": 80.0, "suffix": " fps", "stagger_frames": 8, "duration_frames": 22, "bars": [
                    {"label": "Serial CPU", "value": 9.4, "color": "muted"},
                    {"label": "NEON ASM", "value": 21.0, "color": "muted"},
                    {"label": "Parallel 8x4", "value": 68.9, "color": "accent"},
                    {"label": "Draft 4x4", "value": 77.3, "color": "accent"}
                ]}
            ]
        }]),
        // Syntax-highlighted code explainer with spotlighted focus lines.
        "code-explainer" => json!([{
            "id": "code-explainer", "duration_frames": 120,
            "elements": [
                {"id": "code-kicker", "kind": "text", "text": "PURE RUST PIPELINE", "x": 44.0, "y": 24.0, "size": 14.0, "max_width": 552.0, "color": "muted", "enter": {"kind": "fade", "duration_frames": 10}},
                {"id": "code-title", "kind": "text", "text": "Zero-Cut Deterministic Render", "x": 44.0, "y": 48.0, "size": 26.0, "max_width": 552.0, "color": "text", "enter": {"kind": "slide_up", "duration_frames": 12}},
                {"id": "code-panel", "kind": "code", "x": 44.0, "y": 100.0, "size": 13.5, "language": "rust", "line_numbers": true, "padding": 12.0, "highlight_lines": [2, 3], "text": "let tuning = ExportTuning::default()\n    .with_render_workers(8)?\n    .with_encode_workers(4)?;\nexport_mp4(&scene, &tuning)?;", "enter": {"kind": "fade", "delay_frames": 6, "duration_frames": 12}}
            ]
        }]),
        // High-energy kinetic typography using spring and back_out principles.
        "kinetic-type" => json!([{
            "id": "kinetic-type", "duration_frames": 120,
            "stagger_frames": 7,
            "elements": [
                {"id": "kt-rule", "kind": "rect", "x": 48.0, "y": 64.0, "width": 72.0, "height": 6.0, "radius": 3.0, "color": "accent", "pivot": "center", "enter": {"kind": "pop", "duration_frames": 12, "easing": "back_out"}},
                {"id": "kt-1", "kind": "text", "text": "DESIGN", "x": 48.0, "y": 86.0, "size": 58.0, "max_width": 544.0, "color": "text", "enter": {"kind": "slide_up", "duration_frames": 14, "easing": "back_out"}},
                {"id": "kt-2", "kind": "text", "text": "WITH", "x": 48.0, "y": 152.0, "size": 58.0, "max_width": 544.0, "color": "muted", "enter": {"kind": "slide_right", "duration_frames": 12, "easing": "quint_out"}},
                {"id": "kt-3", "kind": "text", "text": "CODE.", "x": 48.0, "y": 218.0, "size": 66.0, "max_width": 544.0, "color": "accent", "enter": {"kind": "scale_in", "duration_frames": 16, "easing": "spring"}},
                {"id": "kt-sub", "kind": "text", "text": "anticipation / overshoot / rhythm", "x": 50.0, "y": 304.0, "size": 16.0, "max_width": 540.0, "color": "muted", "reveal": {"kind": "typewriter", "start_frame": 28, "stagger_frames": 1}}
            ]
        }]),
        // System architecture explainer with animated node/edge diagram and pointed callout.
        "architecture" => json!([{
            "id": "architecture", "duration_frames": 120,
            "elements": [
                {"id": "arch-kicker", "kind": "text", "text": "SYSTEM ARCHITECTURE", "x": 36.0, "y": 18.0, "size": 13.0, "max_width": 568.0, "color": "muted", "enter": {"kind": "fade", "duration_frames": 8}},
                {"id": "arch-title", "kind": "text", "text": "Pure-Rust Parallel Render Pipeline", "x": 36.0, "y": 38.0, "size": 24.0, "max_width": 568.0, "color": "text", "enter": {"kind": "slide_up", "duration_frames": 10}},
                {"id": "arch-diag", "kind": "diagram", "x": 36.0, "y": 84.0, "width": 568.0, "height": 152.0, "stagger_frames": 5, "draw_frames": 16, "nodes": [
                    {"id": "src", "label": "Motion IR", "sublabel": "JSON / CSV", "x": 8.0, "y": 34.0, "width": 148.0, "height": 74.0},
                    {"id": "ren", "label": "Render Pool", "sublabel": "8x CPU / Metal", "x": 210.0, "y": 34.0, "width": 154.0, "height": 74.0},
                    {"id": "enc", "label": "AV1 Mux", "sublabel": "4x Closed GOP", "x": 416.0, "y": 34.0, "width": 144.0, "height": 74.0}
                ], "edges": [
                    {"from": "src", "to": "ren", "label": "Scene35"},
                    {"from": "ren", "to": "enc", "label": "Frames"}
                ]},
                {"id": "arch-note", "kind": "callout", "x": 244.0, "y": 236.0, "width": 360.0, "height": 108.0, "target": [44.0, 14.0], "box_pos": [126.0, 26.0], "text": "Deterministic 68.9 fps", "subtext": "Zero external binaries or FFmpeg"}
            ]
        }]),
        // Release-notes / PR diff explainer using animated code_diff.
        "changelog" => json!([{
            "id": "changelog", "duration_frames": 120,
            "elements": [
                {"id": "chg-kicker", "kind": "text", "text": "RELEASE v2.4 — PR #412", "x": 36.0, "y": 18.0, "size": 13.0, "max_width": 568.0, "color": "muted", "enter": {"kind": "fade", "duration_frames": 8}},
                {"id": "chg-title", "kind": "text", "text": "Parallel AV1 GOP Encoding", "x": 36.0, "y": 38.0, "size": 24.0, "max_width": 568.0, "color": "text", "enter": {"kind": "slide_up", "duration_frames": 10}},
                {"id": "chg-diff", "kind": "code_diff", "x": 36.0, "y": 82.0, "width": 568.0, "height": 252.0, "title": "crates/media/src/av1_mp4.rs", "size": 12.5, "stagger_frames": 4, "lines": [
                    "@@ -142,4 +142,5 @@ pub fn encode_video(",
                    "   let gops = partition_closed_gops(frames);",
                    "-  encode_serial(gops)?;",
                    "+  encode_parallel_workers(gops, workers)?;",
                    "+  mux_fragmented_mp4(packets, output)?;",
                    "   Ok(stats)"
                ]}
            ]
        }]),
        // Live CLI / terminal walkthrough with typewriter command and staggered output.
        "terminal-demo" => json!([{
            "id": "terminal-demo", "duration_frames": 120,
            "elements": [
                {"id": "td-kicker", "kind": "text", "text": "CLI WORKFLOW", "x": 36.0, "y": 18.0, "size": 13.0, "max_width": 568.0, "color": "muted", "enter": {"kind": "fade", "duration_frames": 8}},
                {"id": "td-title", "kind": "text", "text": "Render Directly From Code", "x": 36.0, "y": 38.0, "size": 24.0, "max_width": 568.0, "color": "text", "enter": {"kind": "slide_up", "duration_frames": 10}},
                {"id": "td-term", "kind": "terminal", "x": 36.0, "y": 82.0, "width": 568.0, "height": 252.0, "title": "rustvideo — zsh", "prompt": "$ ", "command": "rve render scene.json -o out.mp4", "size": 13.5, "type_frames": 24, "line_stagger_frames": 10, "lines": [
                    "Validating Scene35 assets and budgets... ok",
                    "Rendering 180 frames across 8 workers...",
                    "Encoding AV1 (4 GOP workers, NEON ASM)...",
                    "Done in 2.61s (68.9 fps) -> out.mp4"
                ]}
            ]
        }]),
        // Vertical 9:16 podcast / quote audiogram with live waveform bars and subtitle highlight.
        "audiogram" => json!([{
            "id": "audiogram", "duration_frames": 120,
            "elements": [
                {"id": "ag-badge", "kind": "rect", "x": 32.0, "y": 54.0, "width": 146.0, "height": 30.0, "radius": 15.0, "color": "accent", "opacity": 0.25},
                {"id": "ag-tag", "kind": "text", "text": "EPISODE 14", "x": 46.0, "y": 60.0, "size": 14.0, "max_width": 120.0, "color": "accent"},
                {"id": "ag-quote", "kind": "text", "text": "Every frame is deterministic, inspectable, and built in pure Rust.", "x": 32.0, "y": 124.0, "size": 28.0, "max_width": 296.0, "color": "text", "reveal": {"kind": "fade", "start_frame": 4, "stagger_frames": 1, "duration_frames": 6}},
                {"id": "ag-wave", "kind": "waveform", "x": 32.0, "y": 370.0, "width": 296.0, "height": 116.0, "bars": 24, "style": "mirror", "gap": 4.0, "radius": 3.0, "seed": 19, "color": "accent"},
                {"id": "ag-speaker", "kind": "text", "text": "RUSTVIDEO ENGINEERING", "x": 32.0, "y": 532.0, "size": 14.0, "max_width": 296.0, "color": "muted"}
            ]
        }]),
        // Side-by-side comparison table, animated donut chart, and subtle atmospheric particles.
        "comparison" => json!([{
            "id": "comparison", "duration_frames": 120,
            "elements": [
                {"id": "cmp-bg-pt", "kind": "particles", "x": 0.0, "y": 0.0, "width": 640.0, "height": 360.0, "preset": "bokeh", "count": 10, "seed": 7},
                {"id": "cmp-kicker", "kind": "text", "text": "ENGINE COMPARISON", "x": 32.0, "y": 16.0, "size": 13.0, "max_width": 576.0, "color": "muted"},
                {"id": "cmp-title", "kind": "text", "text": "Runtime Share & Benchmark Matrix", "x": 32.0, "y": 36.0, "size": 22.0, "max_width": 576.0, "color": "text"},
                {"id": "cmp-tbl", "kind": "table", "x": 32.0, "y": 80.0, "width": 318.0, "height": 236.0, "size": 12.5, "stagger_frames": 6, "highlight_rows": [3], "headers": ["Mode", "Speed", "Deps"], "rows": [
                    ["Serial CPU", "9.4 fps", "Pure Rust"],
                    ["NEON ASM", "21.0 fps", "Pure Rust"],
                    ["Parallel", "68.9 fps", "Pure Rust"]
                ]},
                {"id": "cmp-donut", "kind": "donut_chart", "x": 364.0, "y": 88.0, "width": 248.0, "height": 220.0, "inner_radius": 0.56, "draw_frames": 36, "center_text": "100%", "legend": true, "slices": [
                    {"label": "Render", "value": 42.0},
                    {"label": "AV1", "value": 46.0},
                    {"label": "Mux", "value": 12.0}
                ]}
            ]
        }]),
        // Vertical 9:16 24fps multi-step Before/After split-screen breakdown with progress bar and pill badges.
        "breakdown" => json!([
            {
                "id": "hook-wipe", "duration_frames": 72,
                "elements": [
                    {"id": "bd-before-bg", "kind": "rect", "x": 0.0, "y": 0.0, "width": 360.0, "height": 640.0, "color": "muted", "opacity": 0.35},
                    {"id": "bd-after-bg", "kind": "rect", "x": 180.0, "y": 0.0, "width": 360.0, "height": 640.0, "color": "accent", "opacity": 0.28, "animate": [{"property": "x", "from": 280.0, "to": 60.0, "start_frame": 10, "end_frame": 58, "easing": "ease_in_out"}]},
                    {"id": "bd-wipe-line", "kind": "rect", "x": 180.0, "y": 0.0, "width": 3.0, "height": 640.0, "color": "text", "animate": [{"property": "x", "from": 280.0, "to": 60.0, "start_frame": 10, "end_frame": 58, "easing": "ease_in_out"}]},
                    {"id": "bd-top-pill", "kind": "rect", "x": 58.0, "y": 54.0, "width": 244.0, "height": 34.0, "radius": 17.0, "color": "accent", "opacity": 0.25},
                    {"id": "bd-top-label", "kind": "text", "text": "PURE RUST BREAKDOWN", "x": 76.0, "y": 62.0, "size": 14.0, "max_width": 208.0, "color": "accent"},
                    {"id": "bd-from", "kind": "text", "text": "FROM HERE", "x": 28.0, "y": 290.0, "size": 24.0, "max_width": 140.0, "color": "text"},
                    {"id": "bd-to", "kind": "text", "text": "TO HERE", "x": 200.0, "y": 290.0, "size": 24.0, "max_width": 140.0, "color": "accent"}
                ]
            },
            {
                "id": "step-1-model", "duration_frames": 48,
                "elements": [
                    {"id": "s1-bar-1", "kind": "rect", "x": 42.0, "y": 72.0, "width": 60.0, "height": 5.0, "radius": 2.5, "color": "accent"},
                    {"id": "s1-bar-2", "kind": "rect", "x": 112.0, "y": 72.0, "width": 60.0, "height": 5.0, "radius": 2.5, "color": "muted", "opacity": 0.4},
                    {"id": "s1-bar-3", "kind": "rect", "x": 182.0, "y": 72.0, "width": 60.0, "height": 5.0, "radius": 2.5, "color": "muted", "opacity": 0.4},
                    {"id": "s1-bar-4", "kind": "rect", "x": 252.0, "y": 72.0, "width": 60.0, "height": 5.0, "radius": 2.5, "color": "muted", "opacity": 0.4},
                    {"id": "s1-num", "kind": "text", "text": "1", "x": 164.0, "y": 98.0, "size": 34.0, "max_width": 40.0, "color": "accent"},
                    {"id": "s1-pill", "kind": "rect", "x": 96.0, "y": 420.0, "width": 168.0, "height": 38.0, "radius": 19.0, "color": "accent", "opacity": 0.25, "enter": {"kind": "scale_in", "duration_frames": 8}},
                    {"id": "s1-title", "kind": "text", "text": "geometry", "x": 124.0, "y": 428.0, "size": 20.0, "max_width": 120.0, "color": "accent"},
                    {"id": "s1-sub", "kind": "text", "text": "real 3D shapes & depth", "x": 64.0, "y": 470.0, "size": 15.0, "max_width": 232.0, "color": "text"}
                ]
            },
            {
                "id": "step-2-atmosphere", "duration_frames": 48,
                "elements": [
                    {"id": "s2-bar-1", "kind": "rect", "x": 42.0, "y": 72.0, "width": 60.0, "height": 5.0, "radius": 2.5, "color": "accent"},
                    {"id": "s2-bar-2", "kind": "rect", "x": 112.0, "y": 72.0, "width": 60.0, "height": 5.0, "radius": 2.5, "color": "accent"},
                    {"id": "s2-bar-3", "kind": "rect", "x": 182.0, "y": 72.0, "width": 60.0, "height": 5.0, "radius": 2.5, "color": "accent"},
                    {"id": "s2-bar-4", "kind": "rect", "x": 252.0, "y": 72.0, "width": 60.0, "height": 5.0, "radius": 2.5, "color": "accent"},
                    {"id": "s2-num", "kind": "text", "text": "4", "x": 164.0, "y": 98.0, "size": 34.0, "max_width": 40.0, "color": "accent"},
                    {"id": "s2-rain", "kind": "particles", "x": 0.0, "y": 0.0, "width": 360.0, "height": 640.0, "preset": "snow", "count": 24, "seed": 42},
                    {"id": "s2-pill", "kind": "rect", "x": 76.0, "y": 420.0, "width": 208.0, "height": 38.0, "radius": 19.0, "color": "accent", "opacity": 0.25, "enter": {"kind": "scale_in", "duration_frames": 8}},
                    {"id": "s2-title", "kind": "text", "text": "fog + wet shine", "x": 96.0, "y": 428.0, "size": 19.0, "max_width": 170.0, "color": "accent"},
                    {"id": "s2-sub", "kind": "text", "text": "depth fog, reflections, bloom & grain", "x": 40.0, "y": 470.0, "size": 14.0, "max_width": 280.0, "color": "text"}
                ]
            }
        ]),
        _ => json!([{
            "id": "title", "duration_frames": 90,
            "elements": [
                {"id": "title-main", "kind": "text", "text": "PURE RUST", "x": 48.0, "y": 96.0, "size": 68.0, "max_width": 550.0, "color": "text", "enter": {"kind": "slide_up", "duration_frames": 18}},
                {"id": "title-sub", "kind": "text", "text": "AGENT-NATIVE MOTION", "x": 50.0, "y": 180.0, "size": 18.0, "max_width": 550.0, "color": "muted", "enter": {"kind": "fade", "delay_frames": 6, "duration_frames": 15}},
                {"id": "title-rule", "kind": "rect", "x": 50.0, "y": 222.0, "width": 160.0, "height": 5.0, "radius": 2.5, "color": "accent", "animate": [{"property": "x", "from": 50.0, "to": 330.0, "start_frame": 12, "end_frame": 62, "easing": "ease_in_out"}]}
            ]
        }]),
    };
    let mut value = common;
    match template {
        "onetake" => {
            value["camera"] = json!({
                "x": 200.0,
                "y": 115.0,
                "zoom": 1.28,
                "keyframes": [
                    {"property": "x", "points": [
                        {"frame": 0, "value": 200.0},
                        {"frame": 25, "value": 210.0, "easing": "ease_in_out"},
                        {"frame": 65, "value": 450.0, "easing": "ease_in_out"},
                        {"frame": 110, "value": 320.0, "easing": "ease_in_out"},
                        {"frame": 149, "value": 320.0}
                    ]},
                    {"property": "y", "points": [
                        {"frame": 0, "value": 115.0},
                        {"frame": 65, "value": 115.0, "easing": "ease_in_out"},
                        {"frame": 110, "value": 180.0, "easing": "ease_in_out"},
                        {"frame": 149, "value": 180.0}
                    ]},
                    {"property": "zoom", "points": [
                        {"frame": 0, "value": 1.28},
                        {"frame": 25, "value": 1.32, "easing": "ease_in_out"},
                        {"frame": 65, "value": 1.30, "easing": "ease_in_out"},
                        {"frame": 110, "value": 1.0, "easing": "ease_in_out"},
                        {"frame": 149, "value": 1.04}
                    ]}
                ]
            });
        }
        "breakdown" => {
            value["width"] = json!(360);
            value["height"] = json!(640);
            value["fps"] = json!({"numerator": 24, "denominator": 1});
        }
        "collage" => {
            value["width"] = json!(360);
            value["height"] = json!(640);
            value["fps"] = json!({"numerator": 24, "denominator": 1});
        }
        "audiogram" => {
            value["width"] = json!(360);
            value["height"] = json!(640);
        }
        "story-short" => {
            value["width"] = json!(360);
            value["height"] = json!(640);
            value["camera"] = json!({
                "x": 180.0,
                "y": 320.0,
                "zoom": 1.0,
                "keyframes": [
                    {"property": "zoom", "points": [
                        {"frame": 0, "value": 1.0},
                        {"frame": 149, "value": 1.08, "easing": "ease_in_out"}
                    ]}
                ]
            });
            value["rig"] = json!({
                "bones": [
                    {"id": "root", "rest": {"x": 146.0, "y": 300.0}},
                    {"id": "head", "parent": "root", "rest": {"x": 0.0, "y": -34.0}}
                ],
                "poses": [
                    {"id": "neutral", "bones": []},
                    {"id": "lean", "bones": [{"bone": "head", "delta": {"rotation_degrees": 8.0}}]}
                ],
                "playback": {"poses": [
                    {"frame": 0, "value": "neutral"},
                    {"frame": 60, "value": "lean"},
                    {"frame": 120, "value": "neutral"}
                ]}
            });
        }
        _ => {}
    }
    value["scenes"] = scenes;
    value
}
