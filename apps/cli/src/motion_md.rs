//! Pure-Rust OpenMotion `Motion.md` (Markdown + YAML frontmatter/fenced blocks) importer
//! and `rve measure-clip` recreate scaffolder producing editable `rve motion` v1 `motion.json`.

use std::collections::BTreeMap;
use std::error::Error;
use std::path::PathBuf;

use clap::Args;
use serde_json::{Map, Value, json};

const MAX_MOTION_MD_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Args)]
pub(crate) struct MotionMdImport {
    /// Input Motion.md file (or `rve measure-clip` JSON when `--from-clip-report` is set).
    pub(crate) input: PathBuf,
    /// New editable `motion.json` output path; existing files are never replaced.
    pub(crate) output: PathBuf,
    /// Optional project-relative brand kit JSON (`brand_file`) applied to the output document.
    #[arg(long)]
    pub(crate) brand_file: Option<String>,
    /// Project-relative font path for the emitted motion document.
    #[arg(long, default_value = "assets/fonts/NotoSans-Regular.ttf")]
    pub(crate) font_path: String,
    /// Font family name for the emitted motion document.
    #[arg(long, default_value = "Noto Sans")]
    pub(crate) font_family: String,
    /// Interpret INPUT as a `rve measure-clip` JSON report to scaffold a recreated `motion.json`.
    #[arg(long)]
    pub(crate) from_clip_report: bool,
    /// Validate and report imported shots without writing the output file.
    #[arg(long)]
    pub(crate) dry_run: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct MotionMdReport {
    pub(crate) document: Value,
    pub(crate) name: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) fps_num: u32,
    pub(crate) fps_den: u32,
    pub(crate) scenes: usize,
    pub(crate) total_frames: u64,
    pub(crate) warnings: Vec<String>,
}

pub(crate) fn run(args: MotionMdImport) -> Result<Value, Box<dyn Error>> {
    let bytes = rve_project::read_bounded_file(&args.input, MAX_MOTION_MD_BYTES)?;
    let report = if args.from_clip_report {
        import_clip_report_bytes(
            &bytes,
            args.brand_file.as_deref(),
            &args.font_path,
            &args.font_family,
        )?
    } else {
        let text = String::from_utf8(bytes)?;
        import_motion_md_str(
            &text,
            args.brand_file.as_deref(),
            &args.font_path,
            &args.font_family,
        )?
    };

    if args.dry_run {
        Ok(json!({
            "dry_run": true,
            "proposed_output": args.output,
            "name": report.name,
            "width": report.width,
            "height": report.height,
            "fps": {"numerator": report.fps_num, "denominator": report.fps_den},
            "scenes": report.scenes,
            "duration_frames": report.total_frames,
            "warnings": report.warnings,
        }))
    } else {
        let serialized = serde_json::to_vec_pretty(&report.document)?;
        if let Some(parent) = args.output.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        rve_project::atomic_write_new(&args.output, &serialized)?;
        Ok(json!({
            "output": args.output,
            "name": report.name,
            "width": report.width,
            "height": report.height,
            "fps": {"numerator": report.fps_num, "denominator": report.fps_den},
            "scenes": report.scenes,
            "duration_frames": report.total_frames,
            "warnings": report.warnings,
        }))
    }
}

#[derive(Default, Debug)]
struct ParsedShot {
    id: String,
    title: String,
    headline: Option<String>,
    subtitle: Option<String>,
    duration_frames: Option<u64>,
    duration_seconds: Option<f64>,
    transition_kind: Option<String>,
    transition_frames: Option<u64>,
    camera_cue: Option<String>,
    accent: Option<String>,
    mermaid: Option<String>,
    code: Option<String>,
    extra_elements: Vec<Value>,
}

pub(crate) fn import_motion_md_str(
    markdown: &str,
    brand_override: Option<&str>,
    font_path: &str,
    font_family: &str,
) -> Result<MotionMdReport, Box<dyn Error>> {
    let (frontmatter, body) = split_frontmatter(markdown);
    let meta = parse_simple_yaml_map(&frontmatter);

    let name = meta
        .get("name")
        .or_else(|| meta.get("title"))
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "motion-md-import".into());

    let (default_w, default_h) = match meta
        .get("aspect")
        .or_else(|| meta.get("ratio"))
        .or_else(|| meta.get("format"))
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("9:16" | "vertical" | "shorts" | "reels" | "tiktok") => (1080_u32, 1920_u32),
        Some("1:1" | "square") => (1080_u32, 1080_u32),
        Some("4:5" | "portrait") => (1080_u32, 1350_u32),
        _ => (1920_u32, 1080_u32),
    };
    let width = meta
        .get("width")
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|&v| (64..=8192).contains(&v))
        .unwrap_or(default_w);
    let height = meta
        .get("height")
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|&v| (64..=8192).contains(&v))
        .unwrap_or(default_h);
    let fps_val = meta
        .get("fps")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(30.0);
    let fps_num = fps_val.round().clamp(1.0, 240.0) as u32;
    let fps_den = 1_u32;

    let background = meta
        .get("background")
        .cloned()
        .unwrap_or_else(|| "#0f141c".into());
    let text_color = meta
        .get("text")
        .or_else(|| meta.get("text_color"))
        .cloned()
        .unwrap_or_else(|| "#f5f7fa".into());
    let accent_color = meta
        .get("accent")
        .or_else(|| meta.get("accent_color"))
        .cloned()
        .unwrap_or_else(|| "#efb93c".into());
    let muted_color = meta
        .get("muted")
        .or_else(|| meta.get("muted_color"))
        .cloned()
        .unwrap_or_else(|| "#8b98a8".into());
    let brand_file = brand_override
        .map(str::to_owned)
        .or_else(|| meta.get("brand_file").cloned());
    let effective_font_path = meta
        .get("font_path")
        .map(String::as_str)
        .unwrap_or(font_path);
    let effective_font_family = meta
        .get("font_family")
        .or_else(|| meta.get("font"))
        .map(String::as_str)
        .unwrap_or(font_family);

    let mut warnings = Vec::new();
    let mut shots = parse_shots_from_body(&body, &mut warnings);
    if shots.is_empty() {
        warnings.push(
            "no `## Shot` or `## Scene` sections found; synthesized a single title shot from document metadata"
                .into(),
        );
        shots.push(ParsedShot {
            id: "shot-1".into(),
            title: name.clone(),
            headline: Some(name.clone()),
            subtitle: meta
                .get("subtitle")
                .or_else(|| meta.get("description"))
                .cloned(),
            duration_seconds: meta
                .get("duration")
                .or_else(|| meta.get("duration_seconds"))
                .and_then(|s| parse_duration_seconds(s)),
            ..ParsedShot::default()
        });
    }

    let min_dim = f64::from(width.min(height));
    let headline_size = (min_dim * 0.068).round().clamp(32.0, 92.0);
    let sub_size = (min_dim * 0.032).round().clamp(18.0, 44.0);
    let max_text_w = (f64::from(width) * 0.82).round();

    let mut scenes_json = Vec::with_capacity(shots.len());
    let mut total_frames = 0_u64;

    for (idx, shot) in shots.into_iter().enumerate() {
        let dur = shot
            .duration_frames
            .or_else(|| {
                shot.duration_seconds
                    .map(|s| (s * f64::from(fps_num)).round().max(15.0) as u64)
            })
            .unwrap_or(u64::from(fps_num) * 3)
            .clamp(1, 300 * u64::from(fps_num));
        total_frames = total_frames.saturating_add(dur);

        let sid = if shot.id.is_empty() {
            format!("shot-{}", idx + 1)
        } else {
            sanitize_id(&shot.id)
        };
        let mut elements: Vec<Value> = Vec::new();
        let mut stack_ids: Vec<String> = Vec::new();

        if let Some(mmd) = shot.mermaid {
            let dw = (f64::from(width) * 0.84).round();
            let dh = (f64::from(height) * 0.56).round();
            elements.push(json!({
                "id": format!("{sid}-diagram"),
                "kind": "diagram",
                "x": ((f64::from(width) - dw) * 0.5).round(),
                "y": ((f64::from(height) - dh) * 0.52).round(),
                "width": dw,
                "height": dh,
                "mermaid": mmd,
                "color": shot.accent.clone().unwrap_or_else(|| "accent".into()),
            }));
        } else if let Some(code) = shot.code {
            let cw = (f64::from(width) * 0.84).round();
            let ch = (f64::from(height) * 0.52).round();
            elements.push(json!({
                "id": format!("{sid}-code"),
                "kind": "code",
                "x": ((f64::from(width) - cw) * 0.5).round(),
                "y": ((f64::from(height) - ch) * 0.52).round(),
                "text": code,
                "size": (sub_size * 0.85).clamp(16.0, 32.0),
                "max_width": cw,
                "color": "text",
                "enter": {"kind": "fade", "delay_frames": 4, "duration_frames": 12}
            }));
        }

        if let Some(headline) = shot.headline.or_else(|| {
            if elements.is_empty() && shot.extra_elements.is_empty() {
                Some(shot.title.clone())
            } else {
                None
            }
        }) {
            let hid = format!("{sid}-headline");
            elements.push(json!({
                "id": hid,
                "kind": "text",
                "x": 0.0,
                "y": 0.0,
                "text": headline,
                "size": headline_size,
                "max_width": max_text_w,
                "color": "text",
                "enter": {"kind": "slide_up", "delay_frames": 2, "duration_frames": 14, "distance": 28.0, "easing": "ease_out"}
            }));
            stack_ids.push(hid);
        }

        if let Some(sub) = shot.subtitle {
            let sub_id = format!("{sid}-subtitle");
            elements.push(json!({
                "id": sub_id,
                "kind": "text",
                "x": 0.0,
                "y": 0.0,
                "text": sub,
                "size": sub_size,
                "max_width": max_text_w,
                "color": "muted",
                "enter": {"kind": "fade", "delay_frames": 10, "duration_frames": 14, "easing": "ease_out"}
            }));
            stack_ids.push(sub_id);
        }

        elements.extend(shot.extra_elements);

        let mut scene_obj = Map::new();
        scene_obj.insert("id".into(), json!(sid));
        scene_obj.insert("duration_frames".into(), json!(dur));
        scene_obj.insert("elements".into(), Value::Array(elements));
        if !stack_ids.is_empty() {
            scene_obj.insert(
                "stacks".into(),
                json!([{
                    "direction": "column",
                    "gap": 20.0,
                    "align": "center",
                    "place": {"x": "center", "y": "center"},
                    "elements": stack_ids
                }]),
            );
        }
        if idx > 0
            && let Some(kind) = shot.transition_kind
        {
            let frames = shot
                .transition_frames
                .unwrap_or(12)
                .min(dur.saturating_sub(1));
            if frames > 0 {
                scene_obj.insert("transition_mode".into(), json!("preserve_duration"));
                scene_obj.insert("transition".into(), json!({"kind": kind, "frames": frames}));
            }
        }
        if let Some(drift) = camera_drift_from_cue(shot.camera_cue.as_deref()) {
            scene_obj.insert("camera_drift".into(), drift);
        }

        scenes_json.push(Value::Object(scene_obj));
    }

    let mut doc = json!({
        "format_version": 1,
        "name": name,
        "width": width,
        "height": height,
        "fps": {"numerator": fps_num, "denominator": fps_den},
        "background": background,
        "theme": {
            "text": text_color,
            "accent": accent_color,
            "muted": muted_color
        },
        "font": {
            "path": effective_font_path,
            "family": effective_font_family
        },
        "scenes": scenes_json
    });
    if let Some(bf) = brand_file
        && let Some(obj) = doc.as_object_mut()
    {
        obj.insert("brand_file".into(), json!(bf));
    }

    Ok(MotionMdReport {
        document: doc,
        name,
        width,
        height,
        fps_num,
        fps_den,
        scenes: scenes_json.len(),
        total_frames,
        warnings,
    })
}

/// Convert a `rve measure-clip` JSON report (shot boundaries + coarse palette) into a
/// recreateable `motion.json` scaffold with matching scene durations and sampled palette.
pub(crate) fn import_clip_report_bytes(
    bytes: &[u8],
    brand_override: Option<&str>,
    font_path: &str,
    font_family: &str,
) -> Result<MotionMdReport, Box<dyn Error>> {
    let val: Value = serde_json::from_slice(bytes)?;
    let obj = val
        .as_object()
        .ok_or("measure-clip report must be a JSON object")?;

    let width = obj
        .get("width")
        .and_then(Value::as_u64)
        .map(|v| v.clamp(64, 8192) as u32)
        .unwrap_or(1920);
    let height = obj
        .get("height")
        .and_then(Value::as_u64)
        .map(|v| v.clamp(64, 8192) as u32)
        .unwrap_or(1080);
    let fps_num = obj
        .get("fps")
        .and_then(|f| {
            f.get("numerator")
                .and_then(Value::as_u64)
                .or_else(|| f.as_u64())
        })
        .map(|v| v.clamp(1, 240) as u32)
        .unwrap_or(30);
    let fps_den = obj
        .get("fps")
        .and_then(|f| f.get("denominator").and_then(Value::as_u64))
        .map(|v| v.clamp(1, 1001) as u32)
        .unwrap_or(1);
    let total_frames_hint = obj
        .get("frames")
        .or_else(|| obj.get("duration_frames"))
        .or_else(|| obj.get("frame_count"))
        .and_then(Value::as_u64)
        .unwrap_or(u64::from(fps_num) * 5);

    // Extract coarse palette colors if reported.
    let palette_hexes: Vec<String> = obj
        .get("palette")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|entry| {
                    if let Some(s) = entry.as_str() {
                        Some(s.to_owned())
                    } else if let Some(s) = entry.get("hex").and_then(Value::as_str) {
                        Some(s.to_owned())
                    } else if let Some(rgb) = entry.get("rgb").and_then(Value::as_array)
                        && rgb.len() >= 3
                    {
                        let r = rgb[0].as_u64().unwrap_or(0).min(255);
                        let g = rgb[1].as_u64().unwrap_or(0).min(255);
                        let b = rgb[2].as_u64().unwrap_or(0).min(255);
                        Some(format!("#{r:02x}{g:02x}{b:02x}"))
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let background = palette_hexes
        .first()
        .cloned()
        .unwrap_or_else(|| "#101622".into());
    let accent = palette_hexes
        .get(1)
        .cloned()
        .unwrap_or_else(|| "#efb93c".into());
    let muted = palette_hexes
        .get(2)
        .cloned()
        .unwrap_or_else(|| "#8c9bb0".into());

    // Extract shot cut frame indices.
    let mut cuts: Vec<u64> = Vec::new();
    if let Some(arr) = obj
        .get("cuts")
        .or_else(|| obj.get("shot_boundaries"))
        .and_then(Value::as_array)
    {
        for item in arr {
            if let Some(f) = item
                .as_u64()
                .or_else(|| item.get("frame").and_then(Value::as_u64))
                .or_else(|| item.get("start_frame").and_then(Value::as_u64))
                && f > 0
                && f < total_frames_hint
            {
                cuts.push(f);
            }
        }
    }
    cuts.sort_unstable();
    cuts.dedup();

    let mut boundaries = vec![0_u64];
    boundaries.extend(cuts);
    boundaries.push(total_frames_hint.max(1));

    let min_dim = f64::from(width.min(height));
    let title_size = (min_dim * 0.064).round().clamp(32.0, 88.0);
    let mut scenes = Vec::new();
    for (idx, pair) in boundaries.windows(2).enumerate() {
        let dur = pair[1].saturating_sub(pair[0]).max(1);
        let sid = format!("shot-{}", idx + 1);
        let title_id = format!("{sid}-title");
        scenes.push(json!({
            "id": sid,
            "duration_frames": dur,
            "elements": [
                {
                    "id": title_id,
                    "kind": "text",
                    "x": 0.0,
                    "y": 0.0,
                    "text": format!("Shot {}", idx + 1),
                    "size": title_size,
                    "max_width": (f64::from(width) * 0.8).round(),
                    "color": "text",
                    "enter": {"kind": "fade", "delay_frames": 2, "duration_frames": 10}
                }
            ],
            "stacks": [{
                "direction": "column",
                "gap": 16.0,
                "align": "center",
                "place": {"x": "center", "y": "center"},
                "elements": [title_id]
            }]
        }));
    }

    let mut doc = json!({
        "format_version": 1,
        "name": "clip-recreate",
        "width": width,
        "height": height,
        "fps": {"numerator": fps_num, "denominator": fps_den},
        "background": background,
        "theme": {
            "text": "#f7f9fc",
            "accent": accent,
            "muted": muted
        },
        "font": {
            "path": font_path,
            "family": font_family
        },
        "scenes": scenes
    });
    if let Some(bf) = brand_override
        && let Some(m) = doc.as_object_mut()
    {
        m.insert("brand_file".into(), json!(bf));
    }

    Ok(MotionMdReport {
        document: doc,
        name: "clip-recreate".into(),
        width,
        height,
        fps_num,
        fps_den,
        scenes: scenes.len(),
        total_frames: total_frames_hint.max(1),
        warnings: vec![
            "recreate scaffold preserves measured shot durations and coarse palette; replace placeholder copy and assets before final render"
                .into(),
        ],
    })
}

fn split_frontmatter(input: &str) -> (String, String) {
    let trimmed = input.trim_start_matches('\u{feff}');
    if let Some(after_open) = trimmed
        .strip_prefix("---\n")
        .or_else(|| trimmed.strip_prefix("---\r\n"))
        && let Some(end_idx) = after_open.find("\n---")
    {
        let fm = after_open[..end_idx].to_owned();
        let rest_start = end_idx + 4;
        let body = after_open[rest_start..]
            .trim_start_matches(['\r', '\n'])
            .to_owned();
        return (fm, body);
    }
    (String::new(), trimmed.to_owned())
}

fn parse_simple_yaml_map(yaml: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for raw in yaml.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase().replace('-', "_");
            let val = v.trim().trim_matches(['"', '\'']).to_owned();
            if !key.is_empty() && !val.is_empty() {
                map.insert(key, val);
            }
        }
    }
    map
}

fn parse_shots_from_body(body: &str, warnings: &mut Vec<String>) -> Vec<ParsedShot> {
    let mut shots: Vec<ParsedShot> = Vec::new();
    let mut current: Option<ParsedShot> = None;
    let mut in_fence: Option<String> = None;
    let mut fence_buf = String::new();

    let flush_fence = |shot: &mut ParsedShot, lang: &str, buf: &str, warnings: &mut Vec<String>| {
        let lower = lang.trim().to_ascii_lowercase();
        match lower.as_str() {
            "mermaid" | "mmd" => {
                shot.mermaid = Some(buf.trim().to_owned());
            }
            "json" => {
                if let Ok(val) = serde_json::from_str::<Value>(buf) {
                    if let Some(arr) = val.as_array() {
                        shot.extra_elements.extend(arr.iter().cloned());
                    } else if let Some(obj) = val.as_object() {
                        if let Some(els) = obj.get("elements").and_then(Value::as_array) {
                            shot.extra_elements.extend(els.iter().cloned());
                        } else if obj.contains_key("kind") {
                            shot.extra_elements.push(val);
                        }
                    }
                } else {
                    warnings.push(format!(
                        "shot `{}` contained malformed JSON fence; skipped",
                        shot.id
                    ));
                }
            }
            "yaml" | "yml" => {
                let kv = parse_simple_yaml_map(buf);
                apply_shot_kv(shot, &kv);
            }
            _ => {
                if !buf.trim().is_empty() && shot.code.is_none() {
                    shot.code = Some(buf.trim().to_owned());
                }
            }
        }
    };

    for raw_line in body.lines() {
        let trimmed = raw_line.trim();
        if let Some(lang) = in_fence.as_ref() {
            if trimmed.starts_with("```") {
                if let Some(shot) = current.as_mut() {
                    flush_fence(shot, lang, &fence_buf, warnings);
                }
                in_fence = None;
                fence_buf.clear();
            } else {
                fence_buf.push_str(raw_line);
                fence_buf.push('\n');
            }
            continue;
        }
        if let Some(after_ticks) = trimmed.strip_prefix("```") {
            in_fence = Some(after_ticks.trim().to_owned());
            fence_buf.clear();
            continue;
        }

        if let Some(heading) = trimmed
            .strip_prefix("### ")
            .or_else(|| trimmed.strip_prefix("## "))
        {
            let h_lower = heading.to_ascii_lowercase();
            // Skip non-shot administrative headings unless they explicitly name a shot/scene/beat.
            let is_meta = matches!(
                h_lower.trim(),
                "audio"
                    | "brand"
                    | "brand kit"
                    | "design"
                    | "invariants"
                    | "notes"
                    | "assets"
                    | "global"
                    | "settings"
                    | "rules"
            );
            if is_meta {
                continue;
            }
            if let Some(prev) = current.take() {
                shots.push(prev);
            }
            let (clean_title, timing_sec, timing_frames) = parse_heading_timing(heading);
            let idx = shots.len() + 1;
            current = Some(ParsedShot {
                id: format!("shot-{idx}"),
                title: clean_title,
                duration_seconds: timing_sec,
                duration_frames: timing_frames,
                ..ParsedShot::default()
            });
            continue;
        }

        let Some(shot) = current.as_mut() else {
            continue;
        };

        if let Some(quoted) = trimmed.strip_prefix('>') {
            let text = quoted.trim().trim_matches('"');
            if !text.is_empty() {
                if shot.headline.is_none() {
                    shot.headline = Some(text.to_owned());
                } else if shot.subtitle.is_none() {
                    shot.subtitle = Some(text.to_owned());
                }
            }
            continue;
        }

        let bullet = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .unwrap_or(trimmed);
        if let Some((k, v)) = bullet.split_once(':') {
            let key = k
                .trim()
                .trim_matches('*')
                .to_ascii_lowercase()
                .replace(['-', ' '], "_");
            let val = v.trim().trim_matches(['"', '\'']).to_owned();
            if !key.is_empty() && !val.is_empty() {
                let mut single = BTreeMap::new();
                single.insert(key, val);
                apply_shot_kv(shot, &single);
            }
        }
    }

    if let Some(last) = current {
        shots.push(last);
    }
    shots
}

fn apply_shot_kv(shot: &mut ParsedShot, kv: &BTreeMap<String, String>) {
    for (k, v) in kv {
        match k.as_str() {
            "id" => shot.id = sanitize_id(v),
            "headline" | "title" | "text" | "copy" => shot.headline = Some(v.clone()),
            "subtitle" | "subtext" | "body" | "narration" | "caption" => {
                shot.subtitle = Some(v.clone());
            }
            "duration_frames" | "frames" => {
                if let Ok(f) = v.parse::<u64>() {
                    shot.duration_frames = Some(f);
                }
            }
            "duration" | "duration_seconds" | "time" => {
                if let Some(f) = v
                    .strip_suffix('f')
                    .and_then(|n| n.trim().parse::<u64>().ok())
                {
                    shot.duration_frames = Some(f);
                } else if let Some(s) = parse_duration_seconds(v) {
                    shot.duration_seconds = Some(s);
                }
            }
            "transition" => {
                let mut parts = v.split_whitespace();
                if let Some(kind) = parts.next() {
                    let norm = normalize_transition_kind(kind);
                    if let Some(k) = norm {
                        shot.transition_kind = Some(k.to_owned());
                    }
                }
                if let Some(frames_tok) = parts.next()
                    && let Ok(f) = frames_tok.trim_end_matches('f').parse::<u64>()
                {
                    shot.transition_frames = Some(f);
                }
            }
            "transition_frames" => {
                if let Ok(f) = v.parse::<u64>() {
                    shot.transition_frames = Some(f);
                }
            }
            "camera" | "camera_move" | "motion" => {
                shot.camera_cue = Some(v.to_ascii_lowercase());
            }
            "accent" | "color" => shot.accent = Some(v.clone()),
            _ => {}
        }
    }
}

fn normalize_transition_kind(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fade" | "crossfade" | "dissolve" => Some("fade"),
        "slide_left" | "slide-left" => Some("slide_left"),
        "slide_right" | "slide-right" => Some("slide_right"),
        "slide_up" | "slide-up" => Some("slide_up"),
        "slide_down" | "slide-down" => Some("slide_down"),
        "zoom" | "zoom_in" | "zoom-in" => Some("zoom"),
        "zoom_out" | "zoom-out" => Some("zoom_out"),
        "wipe" | "wipe_left" | "wipe-left" => Some("wipe_left"),
        "wipe_right" | "wipe-right" => Some("wipe_right"),
        "wipe_up" | "wipe-up" => Some("wipe_up"),
        "wipe_down" | "wipe-down" => Some("wipe_down"),
        "iris" => Some("iris"),
        _ => None,
    }
}

fn camera_drift_from_cue(cue: Option<&str>) -> Option<Value> {
    let c = cue?;
    if c.contains("zoom_in") || c.contains("push") {
        Some(json!({"zoom_from": 1.0, "zoom_to": 1.12}))
    } else if c.contains("zoom_out") || c.contains("pull") {
        Some(json!({"zoom_from": 1.12, "zoom_to": 1.0}))
    } else if c.contains("pan_left") {
        Some(json!({"pan_from_x": 36.0, "pan_x": -36.0, "zoom_from": 1.06, "zoom_to": 1.06}))
    } else if c.contains("pan_right") {
        Some(json!({"pan_from_x": -36.0, "pan_x": 36.0, "zoom_from": 1.06, "zoom_to": 1.06}))
    } else {
        None
    }
}

fn parse_heading_timing(heading: &str) -> (String, Option<f64>, Option<u64>) {
    if let Some(open) = heading.rfind('(')
        && let Some(close) = heading[open..].find(')')
    {
        let inside = heading[open + 1..open + close].trim();
        let title = heading[..open].trim().to_owned();
        if let Some(f) = inside
            .strip_suffix('f')
            .and_then(|s| s.trim().parse::<u64>().ok())
        {
            return (title, None, Some(f));
        }
        if let Some((a, b)) = inside.split_once('-').or_else(|| inside.split_once(".."))
            && let (Some(t0), Some(t1)) = (parse_timestamp_seconds(a), parse_timestamp_seconds(b))
            && t1 > t0
        {
            return (title, Some(t1 - t0), None);
        }
        if let Some(sec) = parse_duration_seconds(inside) {
            return (title, Some(sec), None);
        }
    }
    (heading.trim().to_owned(), None, None)
}

fn parse_timestamp_seconds(raw: &str) -> Option<f64> {
    let s = raw.trim().to_ascii_lowercase();
    if let Some(ms) = s.strip_suffix("ms") {
        return ms
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| v / 1000.0);
    }
    let stripped = s.strip_suffix('s').unwrap_or(&s).trim();
    stripped
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn parse_duration_seconds(raw: &str) -> Option<f64> {
    parse_timestamp_seconds(raw).filter(|&v| v > 0.0)
}

fn sanitize_id(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .take(48)
        .collect();
    if out.is_empty() {
        out.push_str("shot");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_motion_md_frontmatter_shots_mermaid_and_transitions() {
        let md = r##"---
name: product-launch
aspect: 16:9
fps: 30
background: "#0d1117"
accent: "#38bdf8"
---

## Shot 1: Hook (0s - 2.5s)
- headline: Build Videos as Code
- subtitle: Deterministic Rust rendering
- camera: push_in

## Shot 2: Architecture (2.5s - 6.0s)
- headline: Pipeline
- transition: slide_left 12
```mermaid
flowchart LR
  A[Motion.md] --> B[RustVideo]
  B --> C[MP4]
```
"##;
        let report = import_motion_md_str(
            md,
            Some("brand.json"),
            "assets/fonts/NotoSans-Regular.ttf",
            "Noto Sans",
        )
        .unwrap();
        assert_eq!(report.width, 1920);
        assert_eq!(report.height, 1080);
        assert_eq!(report.scenes, 2);
        assert_eq!(report.total_frames, 75 + 105);
        assert_eq!(report.document["brand_file"], "brand.json");
        let s2 = &report.document["scenes"][1];
        assert_eq!(s2["transition"]["kind"], "slide_left");
        assert_eq!(s2["elements"][0]["kind"], "diagram");
    }

    #[test]
    fn scaffolds_recreate_motion_json_from_measure_clip_report() {
        let clip = json!({
            "width": 1080,
            "height": 1920,
            "fps": {"numerator": 30, "denominator": 1},
            "duration_frames": 180,
            "cuts": [60, 120],
            "palette": ["#111827", "#f59e0b", "#9ca3af"]
        });
        let report = import_clip_report_bytes(
            &serde_json::to_vec(&clip).unwrap(),
            None,
            "assets/fonts/NotoSans-Regular.ttf",
            "Noto Sans",
        )
        .unwrap();
        assert_eq!(report.scenes, 3);
        assert_eq!(report.document["scenes"][0]["duration_frames"], 60);
        assert_eq!(report.document["theme"]["accent"], "#f59e0b");
    }
}
