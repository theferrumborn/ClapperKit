//! High-level declarative authoring helpers for `rve motion` compositions:
//! - `kind: "ellipse"` (centered analytic cubic ellipse with optional `outline`)
//! - `vector.outline` (`{ color, width }`: expands a single vector into ink backing + fill)
//! - `kind: "captions"` (reads `rve align-words` JSON into non-overlapping styled captions)
//! - `rig_playback.lip_sync` / `auto_blink` (synthesizes step-eased talk & blink expressions)
//! - `rig.poses[*].ik_targets` (compile-time 2-bone analytical IK compiled to standard FK deltas)
//! - `audio_timeline.tracks[*]` declarative FX chain (`fade_in_ms`, `fade_out_ms`, `filter`, `duck_by`)
//! - `check_component_rig_bounds` & `check_nested_visibility` diagnostics

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Cursor;
use std::path::Path;

use rve_audio::fx::{VoiceFilterMode, apply_sidechain_ducking, apply_voice_filter, read_mono_wav};
use serde_json::{Map, Value, json};

use crate::{Composition, Diagnostic};

const MAX_WORDS_JSON_BYTES: u64 = 2 * 1_048_576;
const MAX_AUDIO_FX_WAV_BYTES: u64 = 64 * 1_048_576;

#[derive(Clone, Debug)]
struct AlignedWord {
    word: String,
    speaker: String,
    start: f64,
    end: f64,
}

fn load_aligned_words(
    source_rel: &str,
    root: &Path,
    cache: &mut HashMap<String, Vec<AlignedWord>>,
) -> Result<Vec<AlignedWord>, String> {
    if let Some(existing) = cache.get(source_rel) {
        return Ok(existing.clone());
    }
    if !rve_scene::safe_relative_path(source_rel) {
        return Err(format!(
            "word alignment path `{source_rel}` must be a safe project-relative path"
        ));
    }
    let bytes = rve_graphics::read_project_asset(root, Path::new(source_rel), MAX_WORDS_JSON_BYTES)
        .map_err(|e| format!("cannot read word alignment file `{source_rel}`: {e}"))?;
    let val: Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("invalid word alignment JSON `{source_rel}`: {e}"))?;
    let arr = val
        .get("words")
        .and_then(Value::as_array)
        .or_else(|| val.as_array())
        .ok_or_else(|| {
            format!("word alignment file `{source_rel}` must contain a `words` array")
        })?;
    let mut words = Vec::with_capacity(arr.len());
    for entry in arr {
        let word = entry
            .get("word")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("word entry in `{source_rel}` missing string `word`"))?
            .to_owned();
        let speaker = entry
            .get("speaker")
            .and_then(Value::as_str)
            .unwrap_or("speaker")
            .to_owned();
        let start = entry
            .get("start")
            .and_then(Value::as_f64)
            .ok_or_else(|| format!("word `{word}` in `{source_rel}` missing numeric `start`"))?;
        let end = entry
            .get("end")
            .and_then(Value::as_f64)
            .ok_or_else(|| format!("word `{word}` in `{source_rel}` missing numeric `end`"))?;
        if !start.is_finite() || !end.is_finite() || end < start {
            return Err(format!(
                "word `{word}` in `{source_rel}` has invalid timing"
            ));
        }
        words.push(AlignedWord {
            word,
            speaker,
            start,
            end,
        });
    }
    cache.insert(source_rel.to_owned(), words.clone());
    Ok(words)
}

fn cubic_ellipse_commands(cx: f64, cy: f64, rx: f64, ry: f64) -> Vec<Value> {
    let kx = 0.552_284_749_8 * rx;
    let ky = 0.552_284_749_8 * ry;
    vec![
        json!({"type": "move", "to": [cx, cy - ry]}),
        json!({"type": "cubic", "control1": [cx + kx, cy - ry], "control2": [cx + rx, cy - ky], "to": [cx + rx, cy]}),
        json!({"type": "cubic", "control1": [cx + rx, cy + ky], "control2": [cx + kx, cy + ry], "to": [cx, cy + ry]}),
        json!({"type": "cubic", "control1": [cx - kx, cy + ry], "control2": [cx - rx, cy + ky], "to": [cx - rx, cy]}),
        json!({"type": "cubic", "control1": [cx - rx, cy - ky], "control2": [cx - kx, cy - ry], "to": [cx, cy - ry]}),
        json!({"type": "close"}),
    ]
}

fn inflate_closed_subpath(cmds: &[Value], pad: f64) -> Vec<Value> {
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for cmd in cmds {
        for key in ["to", "control1", "control2"] {
            if let Some(arr) = cmd.get(key).and_then(Value::as_array)
                && arr.len() == 2
                && let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64())
            {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    if !min_x.is_finite() {
        return cmds.to_vec();
    }
    let cx = 0.5 * (min_x + max_x);
    let cy = 0.5 * (min_y + max_y);
    let rx = (0.5 * (max_x - min_x)).max(1.0);
    let ry = (0.5 * (max_y - min_y)).max(1.0);
    let sx = (rx + pad) / rx;
    let sy = (ry + pad) / ry;

    cmds.iter()
        .map(|cmd| {
            let mut next = cmd.clone();
            if let Some(obj) = next.as_object_mut() {
                for key in ["to", "control1", "control2"] {
                    if let Some(arr) = obj.get(key).and_then(Value::as_array)
                        && arr.len() == 2
                        && let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64())
                    {
                        obj.insert(
                            key.to_owned(),
                            json!([cx + (x - cx) * sx, cy + (y - cy) * sy]),
                        );
                    }
                }
            }
            next
        })
        .collect()
}

fn inflate_inline_commands(cmds: &[Value], pad: f64) -> Vec<Value> {
    let mut out = Vec::with_capacity(cmds.len());
    let mut current: Vec<Value> = Vec::new();
    for cmd in cmds {
        current.push(cmd.clone());
        if cmd.get("type").and_then(Value::as_str) == Some("close") {
            out.extend(inflate_closed_subpath(&current, pad));
            current.clear();
        }
    }
    if !current.is_empty() {
        out.extend(inflate_closed_subpath(&current, pad));
    }
    out
}

fn expand_ellipse_and_outline_in_elements(
    elements: &mut Vec<Value>,
) -> Result<HashMap<String, Vec<String>>, String> {
    let mut expanded = Vec::with_capacity(elements.len());
    let mut mirrored_siblings: HashMap<String, Vec<String>> = HashMap::new();
    for mut elem in std::mem::take(elements) {
        let Some(obj) = elem.as_object_mut() else {
            expanded.push(elem);
            continue;
        };

        // 0. Declarative Rough.js-style `sketch` mode on rect / circle / ellipse / vector.
        if let Some(expanded_sketch) = crate::sketch::expand_sketch_element(obj)? {
            if let Some(sibling_id) = expanded_sketch.fill_sibling
                && let Some(base_id) = obj.get("id").and_then(Value::as_str)
            {
                mirrored_siblings
                    .entry(base_id.to_owned())
                    .or_default()
                    .push(sibling_id);
            }
            expanded.extend(expanded_sketch.elements);
            continue;
        }

        let kind = obj
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();

        // 1. `kind: "ellipse"` -> canonical 4-cubic `vector`
        if kind == "ellipse" {
            let rx = obj
                .remove("rx")
                .and_then(|v| v.as_f64())
                .or_else(|| {
                    obj.remove("width")
                        .and_then(|v| v.as_f64())
                        .map(|w| w * 0.5)
                })
                .ok_or("ellipse element requires positive `rx` (or `width`)")?;
            let ry = obj
                .remove("ry")
                .and_then(|v| v.as_f64())
                .or_else(|| {
                    obj.remove("height")
                        .and_then(|v| v.as_f64())
                        .map(|h| h * 0.5)
                })
                .ok_or("ellipse element requires positive `ry` (or `height`)")?;
            if !rx.is_finite() || !ry.is_finite() || rx <= 0.0 || ry <= 0.0 {
                return Err("ellipse `rx` and `ry` must be finite and positive".into());
            }
            obj.insert("kind".into(), json!("vector"));
            obj.insert(
                "shape".into(),
                json!({
                    "source": {
                        "type": "inline",
                        "path": {
                            "commands": cubic_ellipse_commands(0.0, 0.0, rx, ry),
                            "fill_rule": "non_zero"
                        }
                    },
                    "fill": true
                }),
            );
        }

        // 2. Optional `outline: { color, width }` on `vector` (including newly lowered `ellipse`)
        let is_vector = obj.get("kind").and_then(Value::as_str) == Some("vector");
        if is_vector && let Some(outline_val) = obj.remove("outline") {
            let om = outline_val
                .as_object()
                .ok_or("vector `outline` must be an object with `color` and `width`")?;
            let outline_color = om
                .get("color")
                .cloned()
                .ok_or("vector `outline` requires `color`")?;
            let outline_w = om.get("width").and_then(Value::as_f64).unwrap_or(6.0);
            if !outline_w.is_finite() || outline_w <= 0.0 {
                return Err("vector `outline.width` must be finite and positive".into());
            }
            let base_id = obj
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("vector")
                .to_owned();

            let mut backing = obj.clone();
            backing.insert("id".into(), json!(format!("{base_id}-outline")));
            backing.insert("color".into(), outline_color);
            backing.remove("gradient");

            // Prefer fast inflated ink silhouette for closed inline paths; fall back to a
            // background stroke for open or SVG-referenced paths.
            let mut inflated = false;
            if let Some(shape) = backing.get_mut("shape").and_then(Value::as_object_mut)
                && let Some(src) = shape.get_mut("source").and_then(Value::as_object_mut)
                && src.get("type").and_then(Value::as_str) == Some("inline")
                && let Some(path) = src.get_mut("path").and_then(Value::as_object_mut)
                && let Some(cmds) = path.get("commands").and_then(Value::as_array)
            {
                let has_close = cmds
                    .iter()
                    .any(|c| c.get("type").and_then(Value::as_str) == Some("close"));
                if has_close {
                    let next_cmds = inflate_inline_commands(cmds, outline_w * 0.72);
                    path.insert("commands".into(), Value::Array(next_cmds));
                    shape.insert("fill".into(), json!(true));
                    shape.remove("stroke");
                    inflated = true;
                }
            }
            if !inflated
                && let Some(shape) = backing.get_mut("shape").and_then(Value::as_object_mut)
            {
                shape.insert("fill".into(), json!(false));
                shape.insert(
                    "stroke".into(),
                    json!({
                        "width": outline_w,
                        "line_cap": "round",
                        "line_join": "round",
                        "miter_limit": 4.0,
                        "dash_array": [],
                        "dash_offset": 0.0
                    }),
                );
            }

            let outline_id = format!("{base_id}-outline");
            mirrored_siblings
                .entry(base_id)
                .or_default()
                .push(outline_id);
            expanded.push(Value::Object(backing));
        }

        expanded.push(elem);
    }
    *elements = expanded;
    Ok(mirrored_siblings)
}

/// Mirror rig expression deltas onto compiler-generated sibling layers (`{id}-outline`,
/// `{id}-sketch-fill`) so hiding or animating a styled rig part never leaves stale backing behind.
fn mirror_outlined_layers_in_rig_expressions(
    rig: &mut Map<String, Value>,
    mirrored_siblings: &HashMap<String, Vec<String>>,
) {
    if mirrored_siblings.is_empty() {
        return;
    }
    let Some(exprs) = rig.get_mut("expressions").and_then(Value::as_array_mut) else {
        return;
    };
    for expr in exprs.iter_mut() {
        let Some(parts) = expr.get_mut("parts").and_then(Value::as_array_mut) else {
            continue;
        };
        let explicit_layers: HashSet<String> = parts
            .iter()
            .filter_map(|p| p.get("layer").and_then(Value::as_str).map(str::to_owned))
            .collect();
        let mut additions = Vec::new();
        for part in parts.iter() {
            let Some(layer) = part.get("layer").and_then(Value::as_str) else {
                continue;
            };
            let Some(siblings) = mirrored_siblings.get(layer) else {
                continue;
            };
            for sibling_id in siblings {
                if explicit_layers.contains(sibling_id) {
                    continue;
                }
                let mut mirrored = part.clone();
                if let Some(mobj) = mirrored.as_object_mut() {
                    mobj.insert("layer".into(), json!(sibling_id));
                }
                additions.push(mirrored);
            }
        }
        parts.extend(additions);
    }
}

fn expand_captions_in_scene(
    elements: &mut Vec<Value>,
    scene_start: u64,
    scene_dur: u64,
    fps: f64,
    root: &Path,
    words_cache: &mut HashMap<String, Vec<AlignedWord>>,
) -> Result<(), String> {
    let mut expanded = Vec::with_capacity(elements.len());
    for elem in std::mem::take(elements) {
        let Some(obj) = elem.as_object() else {
            expanded.push(elem);
            continue;
        };
        if obj.get("kind").and_then(Value::as_str) != Some("captions") {
            expanded.push(elem);
            continue;
        }
        let cid = obj
            .get("id")
            .and_then(Value::as_str)
            .ok_or("captions element requires `id`")?;
        let source = obj
            .get("source")
            .and_then(Value::as_str)
            .ok_or("captions element requires `source` path to an align-words JSON file")?;
        let x = obj.get("x").and_then(Value::as_f64).unwrap_or(64.0);
        let y = obj.get("y").and_then(Value::as_f64).unwrap_or(1418.0);
        let width = obj.get("width").and_then(Value::as_f64).unwrap_or(952.0);
        let height = obj.get("height").and_then(Value::as_f64).unwrap_or(260.0);
        let radius = obj.get("radius").and_then(Value::as_f64).unwrap_or(24.0);
        let max_words = obj
            .get("max_words")
            .and_then(Value::as_u64)
            .unwrap_or(4)
            .clamp(1, 12) as usize;
        let pause_gap_sec = obj
            .get("pause_gap_sec")
            .and_then(Value::as_f64)
            .unwrap_or(0.45);
        let text_size = obj.get("size").and_then(Value::as_f64).unwrap_or(44.0);
        let speaker_size = obj
            .get("speaker_size")
            .and_then(Value::as_f64)
            .unwrap_or(24.0);
        let box_color = obj
            .get("box_color")
            .cloned()
            .unwrap_or_else(|| json!("#1a120e"));
        let box_opacity = obj
            .get("box_opacity")
            .and_then(Value::as_f64)
            .unwrap_or(0.92);
        let text_color = obj
            .get("text_color")
            .cloned()
            .unwrap_or_else(|| json!("#ffffff"));
        let accent_fallback = obj
            .get("accent_color")
            .cloned()
            .unwrap_or_else(|| json!("#efb93c"));
        let font_key = obj.get("font").and_then(Value::as_str).map(str::to_owned);
        let speaker_styles = obj.get("speaker_styles").and_then(Value::as_object);
        let hide_when_silent = obj
            .get("hide_when_silent")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let screen_space = obj
            .get("screen_space")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let all_words = load_aligned_words(source, root, words_cache)?;
        let scene_end = scene_start.saturating_add(scene_dur);
        let scene_words: Vec<&AlignedWord> = all_words
            .iter()
            .filter(|w| {
                let wf0 = (w.start * fps).round().max(0.0) as u64;
                let wf1 = (w.end * fps).round().max(0.0) as u64;
                wf1 > scene_start && wf0 < scene_end
            })
            .collect();

        // Group into crisp 1..=max_words chunks broken by speaker, punctuation, or pause gap.
        let mut chunks: Vec<Vec<&AlignedWord>> = Vec::new();
        let mut cur: Vec<&AlignedWord> = Vec::new();
        for w in scene_words {
            if let Some(prev) = cur.last()
                && (prev.speaker != w.speaker
                    || cur.len() >= max_words
                    || (w.start - prev.end) > pause_gap_sec)
            {
                chunks.push(std::mem::take(&mut cur));
            }
            cur.push(w);
            if w.word.ends_with('.')
                || w.word.ends_with('!')
                || w.word.ends_with('?')
                || w.word.ends_with("...")
            {
                chunks.push(std::mem::take(&mut cur));
            }
        }
        if !cur.is_empty() {
            chunks.push(cur);
        }

        // Compute non-overlapping local frame windows (strictly clamped to next chunk's start).
        let mut spans: Vec<(u64, u64)> = chunks
            .iter()
            .map(|ch| {
                let f0 = ((ch[0].start * fps).round().max(0.0) as u64).saturating_sub(scene_start);
                let raw_end = ((ch[ch.len() - 1].end * fps).round().max(0.0) as u64)
                    .saturating_sub(scene_start)
                    .saturating_add(4)
                    .min(scene_dur);
                let f1 = raw_end.max(f0.saturating_add(6)).min(scene_dur);
                (f0, f1)
            })
            .collect();
        for i in 0..spans.len().saturating_sub(1) {
            let next_start = spans[i + 1].0;
            if spans[i].1 > next_start {
                spans[i].1 = next_start.max(spans[i].0.saturating_add(1));
            }
        }

        // Emit caption backdrop box: by default (`hide_when_silent: true`) only during active
        // speech windows so silent beats, title cards, and inserts keep a clean frame.
        if hide_when_silent {
            let mut bg_windows: Vec<(u64, u64)> = Vec::new();
            for &(f0, f1) in &spans {
                if f1 <= f0 || f0 >= scene_dur {
                    continue;
                }
                if let Some(last) = bg_windows.last_mut()
                    && f0 <= last.1.saturating_add(2)
                {
                    last.1 = last.1.max(f1);
                } else {
                    bg_windows.push((f0, f1));
                }
            }
            for (widx, (w0, w1)) in bg_windows.iter().enumerate() {
                let bg_id = if bg_windows.len() == 1 {
                    format!("{cid}-bg")
                } else {
                    format!("{cid}-bg-{widx}")
                };
                let mut bg = json!({
                    "id": bg_id,
                    "kind": "rect",
                    "x": x,
                    "y": y,
                    "width": width,
                    "height": height,
                    "radius": radius,
                    "color": box_color,
                    "opacity": box_opacity,
                    "start_frame": *w0,
                    "end_frame": *w1
                });
                if screen_space && let Some(m) = bg.as_object_mut() {
                    m.insert("screen_space".into(), json!(true));
                }
                expanded.push(bg);
            }
        } else {
            let mut bg = json!({
                "id": format!("{cid}-bg"),
                "kind": "rect",
                "x": x,
                "y": y,
                "width": width,
                "height": height,
                "radius": radius,
                "color": box_color,
                "opacity": box_opacity
            });
            if screen_space && let Some(m) = bg.as_object_mut() {
                m.insert("screen_space".into(), json!(true));
            }
            expanded.push(bg);
        }

        let pad_x = 24.0;
        let pad_y = 26.0;
        let bar_w = 10.0;
        let text_x = x + pad_x + bar_w + 20.0;
        let text_max_w = (width - (pad_x * 2.0 + bar_w + 20.0)).max(120.0);

        for (idx, (ch, (f0, f1))) in chunks.iter().zip(spans.iter()).enumerate() {
            if *f1 <= *f0 || *f0 >= scene_dur {
                continue;
            }
            let spk = &ch[0].speaker;
            let (label, color) = speaker_styles
                .and_then(|map| map.get(spk))
                .and_then(Value::as_object)
                .map(|st| {
                    let lbl = st
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or(spk.as_str())
                        .to_owned();
                    let col = st
                        .get("color")
                        .cloned()
                        .unwrap_or_else(|| accent_fallback.clone());
                    (lbl, col)
                })
                .unwrap_or_else(|| (spk.to_uppercase(), accent_fallback.clone()));

            let line = ch
                .iter()
                .map(|w| w.word.as_str())
                .collect::<Vec<_>>()
                .join(" ");

            let mut bar_el = json!({
                "id": format!("{cid}-{idx}-bar"),
                "kind": "rect",
                "x": x + pad_x,
                "y": y + pad_y,
                "width": bar_w,
                "height": (height - pad_y * 2.0).max(20.0),
                "radius": bar_w * 0.5,
                "color": color,
                "start_frame": *f0,
                "end_frame": *f1
            });
            let mut spk_el = json!({
                "id": format!("{cid}-{idx}-spk"),
                "kind": "text",
                "x": text_x,
                "y": y + pad_y + 2.0,
                "text": label,
                "size": speaker_size,
                "color": color,
                "max_width": text_max_w,
                "start_frame": *f0,
                "end_frame": *f1
            });
            let mut txt_el = json!({
                "id": format!("{cid}-{idx}-txt"),
                "kind": "text",
                "x": text_x,
                "y": y + pad_y + speaker_size + 24.0,
                "text": line,
                "size": text_size,
                "color": text_color,
                "max_width": text_max_w,
                "start_frame": *f0,
                "end_frame": *f1
            });
            if screen_space {
                for el in [&mut bar_el, &mut spk_el, &mut txt_el] {
                    if let Some(m) = el.as_object_mut() {
                        m.insert("screen_space".into(), json!(true));
                    }
                }
            }
            expanded.push(bar_el);
            if let Some(fk) = &font_key {
                if let Some(m) = spk_el.as_object_mut() {
                    m.insert("font".into(), json!(fk));
                }
                if let Some(m) = txt_el.as_object_mut() {
                    m.insert("font".into(), json!(fk));
                }
            }
            expanded.push(spk_el);
            expanded.push(txt_el);
        }
    }
    *elements = expanded;
    Ok(())
}

fn expand_rig_lip_sync_in_scene(
    elements: &mut [Value],
    scene_start: u64,
    scene_dur: u64,
    fps: f64,
    root: &Path,
    words_cache: &mut HashMap<String, Vec<AlignedWord>>,
) -> Result<(), String> {
    for elem in elements.iter_mut() {
        let Some(obj) = elem.as_object_mut() else {
            continue;
        };
        let Some(rp) = obj.get_mut("rig_playback").and_then(Value::as_object_mut) else {
            continue;
        };
        let lip_sync = rp.remove("lip_sync");
        let auto_blink = rp.remove("auto_blink");
        if lip_sync.is_none() && auto_blink.is_none() {
            continue;
        }

        let mut expr_map: BTreeMap<u64, String> = BTreeMap::new();
        let mut active_speech_ranges: Vec<(u64, u64)> = Vec::new();

        if let Some(ls_val) = lip_sync {
            let ls = ls_val
                .as_object()
                .ok_or("rig_playback `lip_sync` must be an object")?;
            let source = ls
                .get("source")
                .and_then(Value::as_str)
                .ok_or("rig_playback `lip_sync` requires `source`")?;
            let speaker = ls
                .get("speaker")
                .and_then(Value::as_str)
                .ok_or("rig_playback `lip_sync` requires `speaker`")?;
            let idle = ls
                .get("idle")
                .and_then(Value::as_str)
                .ok_or("rig_playback `lip_sync` requires `idle` expression ID")?;
            let talk = ls
                .get("talk")
                .and_then(Value::as_str)
                .ok_or("rig_playback `lip_sync` requires `talk` expression ID")?;
            let blink = ls.get("blink").and_then(Value::as_str);
            let blink_interval = ls
                .get("blink_interval_frames")
                .and_then(Value::as_u64)
                .unwrap_or(95)
                .max(12);
            let blink_dur = ls
                .get("blink_duration_frames")
                .and_then(Value::as_u64)
                .unwrap_or(5)
                .clamp(1, 20);

            expr_map.insert(0, idle.to_owned());
            let words = load_aligned_words(source, root, words_cache)?;
            let max_frame = scene_dur.saturating_sub(1);

            for w in &words {
                if w.speaker != speaker {
                    continue;
                }
                let gf0 = (w.start * fps).round().max(0.0) as u64;
                let gf1 = (w.end * fps).round().max(0.0) as u64;
                if gf1 <= scene_start || gf0 >= scene_start.saturating_add(scene_dur) {
                    continue;
                }
                let f0 = gf0.saturating_sub(scene_start).max(1).min(max_frame);
                let f1 = gf1.saturating_sub(scene_start).min(max_frame).max(f0);
                if f1 <= f0 {
                    continue;
                }
                active_speech_ranges.push((f0, f1));
                expr_map.insert(f0, talk.to_owned());
                if f1.saturating_sub(f0) >= 10 {
                    let mid = (f0 + f1) / 2;
                    expr_map.insert(mid, idle.to_owned());
                    if mid + 4 < f1 {
                        expr_map.insert(mid + 4, talk.to_owned());
                    }
                }
                expr_map.insert(f1, idle.to_owned());
            }

            if let Some(blink_id) = blink {
                let mut bf = 55_u64;
                while bf + blink_dur < max_frame {
                    let collides = active_speech_ranges
                        .iter()
                        .any(|&(a, b)| bf + 6 >= a && bf <= b + 6);
                    if !collides {
                        expr_map.insert(bf, blink_id.to_owned());
                        expr_map.insert(bf + blink_dur, idle.to_owned());
                    }
                    bf = bf.saturating_add(blink_interval);
                }
            }
        }

        if let Some(ab_val) = auto_blink {
            let ab = ab_val
                .as_object()
                .ok_or("rig_playback `auto_blink` must be an object")?;
            let idle = ab
                .get("idle")
                .and_then(Value::as_str)
                .ok_or("rig_playback `auto_blink` requires `idle` expression ID")?;
            let blink_id = ab
                .get("blink")
                .and_then(Value::as_str)
                .ok_or("rig_playback `auto_blink` requires `blink` expression ID")?;
            let interval = ab
                .get("interval_frames")
                .and_then(Value::as_u64)
                .unwrap_or(95)
                .max(12);
            let dur = ab
                .get("duration_frames")
                .and_then(Value::as_u64)
                .unwrap_or(5)
                .clamp(1, 20);
            let max_frame = scene_dur.saturating_sub(1);
            expr_map.entry(0).or_insert_with(|| idle.to_owned());
            let mut bf = 55_u64;
            while bf + dur < max_frame {
                let collides = active_speech_ranges
                    .iter()
                    .any(|&(a, b)| bf + 6 >= a && bf <= b + 6);
                if !collides {
                    expr_map.insert(bf, blink_id.to_owned());
                    expr_map.insert(bf + dur, idle.to_owned());
                }
                bf = bf.saturating_add(interval);
            }
        }

        // Preserve & overlay any explicitly authored expression keys on top (manual wins on same frame).
        let mut merged_easing: BTreeMap<u64, Value> = BTreeMap::new();
        if let Some(existing) = rp.get("expressions").and_then(Value::as_array) {
            for key in existing {
                if let (Some(f), Some(v)) = (
                    key.get("frame").and_then(Value::as_u64),
                    key.get("value").and_then(Value::as_str),
                ) {
                    expr_map.insert(f, v.to_owned());
                    if let Some(e) = key.get("easing") {
                        merged_easing.insert(f, e.clone());
                    }
                }
            }
        }

        let keys: Vec<Value> = expr_map
            .into_iter()
            .map(|(frame, value)| {
                let easing = merged_easing
                    .remove(&frame)
                    .unwrap_or_else(|| json!({"type": "step"}));
                json!({"frame": frame, "value": value, "easing": easing})
            })
            .collect();
        rp.insert("expressions".into(), Value::Array(keys));
    }
    Ok(())
}

/// 2D affine helper for compile-time 2-bone analytical IK and rig bounds diagnostics.
#[derive(Clone, Copy, Debug)]
struct Affine2 {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    tx: f64,
    ty: f64,
}

impl Affine2 {
    fn identity() -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            tx: 0.0,
            ty: 0.0,
        }
    }

    fn from_trs(x: f64, y: f64, rot_deg: f64, sx: f64, sy: f64) -> Self {
        let rad = rot_deg.to_radians();
        let (sin, cos) = rad.sin_cos();
        Self {
            a: cos * sx,
            b: sin * sx,
            c: -sin * sy,
            d: cos * sy,
            tx: x,
            ty: y,
        }
    }

    fn mul(self, rhs: Self) -> Self {
        Self {
            a: self.a * rhs.a + self.c * rhs.b,
            b: self.b * rhs.a + self.d * rhs.b,
            c: self.a * rhs.c + self.c * rhs.d,
            d: self.b * rhs.c + self.d * rhs.d,
            tx: self.a * rhs.tx + self.c * rhs.ty + self.tx,
            ty: self.b * rhs.tx + self.d * rhs.ty + self.ty,
        }
    }

    fn apply(self, x: f64, y: f64) -> (f64, f64) {
        (
            self.a * x + self.c * y + self.tx,
            self.b * x + self.d * y + self.ty,
        )
    }

    fn inverse(self) -> Option<Self> {
        let det = self.a * self.d - self.b * self.c;
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let inv = 1.0 / det;
        let a = self.d * inv;
        let b = -self.b * inv;
        let c = -self.c * inv;
        let d = self.a * inv;
        let tx = -(a * self.tx + c * self.ty);
        let ty = -(b * self.tx + d * self.ty);
        Some(Self { a, b, c, d, tx, ty })
    }
}

#[derive(Clone)]
struct BoneSpec {
    parent: Option<String>,
    rx: f64,
    ry: f64,
    rrot: f64,
    rsx: f64,
    rsy: f64,
}

fn parse_bone_specs(rig: &Map<String, Value>) -> HashMap<String, BoneSpec> {
    let mut map = HashMap::new();
    if let Some(bones) = rig.get("bones").and_then(Value::as_array) {
        for b in bones {
            let Some(id) = b.get("id").and_then(Value::as_str) else {
                continue;
            };
            let parent = b.get("parent").and_then(Value::as_str).map(str::to_owned);
            let rest = b.get("rest").and_then(Value::as_object);
            let rx = rest
                .and_then(|r| r.get("x"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let ry = rest
                .and_then(|r| r.get("y"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let rrot = rest
                .and_then(|r| r.get("rotation_degrees"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let rsx = rest
                .and_then(|r| r.get("scale_x"))
                .and_then(Value::as_f64)
                .unwrap_or(1.0);
            let rsy = rest
                .and_then(|r| r.get("scale_y"))
                .and_then(Value::as_f64)
                .unwrap_or(1.0);
            map.insert(
                id.to_owned(),
                BoneSpec {
                    parent,
                    rx,
                    ry,
                    rrot,
                    rsx,
                    rsy,
                },
            );
        }
    }
    map
}

type BoneDelta = (f64, f64, f64, f64, f64);
type BoneDeltaMap = HashMap<String, BoneDelta>;

fn eval_bone_world(
    id: &str,
    bones: &HashMap<String, BoneSpec>,
    deltas: &BoneDeltaMap,
    depth: usize,
) -> Option<Affine2> {
    if depth > 64 {
        return None;
    }
    let spec = bones.get(id)?;
    let parent_world = match &spec.parent {
        Some(pid) => eval_bone_world(pid, bones, deltas, depth + 1)?,
        None => Affine2::identity(),
    };
    let rest = Affine2::from_trs(spec.rx, spec.ry, spec.rrot, spec.rsx, spec.rsy);
    let (dx, dy, drot, dsx, dsy) = deltas.get(id).copied().unwrap_or((0.0, 0.0, 0.0, 1.0, 1.0));
    let delta = Affine2::from_trs(dx, dy, drot, dsx, dsy);
    Some(parent_world.mul(rest).mul(delta))
}

fn expand_ik_targets_in_rig(rig: &mut Map<String, Value>) -> Result<(), String> {
    let bone_specs = parse_bone_specs(rig);
    let Some(poses) = rig.get_mut("poses").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for pose in poses.iter_mut() {
        let Some(pobj) = pose.as_object_mut() else {
            continue;
        };
        let Some(ik_val) = pobj.remove("ik_targets") else {
            continue;
        };
        let ik_list = ik_val
            .as_array()
            .ok_or("rig pose `ik_targets` must be an array")?;

        // Read any already-authored bone deltas in this pose so parent torso/root motion is honored.
        let mut deltas: BoneDeltaMap = HashMap::new();
        if let Some(p_bones) = pobj.get("bones").and_then(Value::as_array) {
            for entry in p_bones {
                if let Some(bid) = entry.get("bone").and_then(Value::as_str) {
                    let d = entry.get("delta").and_then(Value::as_object);
                    let dx = d
                        .and_then(|m| m.get("x"))
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    let dy = d
                        .and_then(|m| m.get("y"))
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    let dr = d
                        .and_then(|m| m.get("rotation_degrees"))
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    let sx = d
                        .and_then(|m| m.get("scale_x"))
                        .and_then(Value::as_f64)
                        .unwrap_or(1.0);
                    let sy = d
                        .and_then(|m| m.get("scale_y"))
                        .and_then(Value::as_f64)
                        .unwrap_or(1.0);
                    deltas.insert(bid.to_owned(), (dx, dy, dr, sx, sy));
                }
            }
        }

        let mut solved_entries: Vec<(String, f64)> = Vec::new();

        for ik in ik_list {
            let im = ik
                .as_object()
                .ok_or("each `ik_targets` entry must be an object")?;
            let upper_id = im
                .get("upper")
                .and_then(Value::as_str)
                .ok_or("ik_target requires `upper` bone ID")?;
            let lower_id = im
                .get("lower")
                .and_then(Value::as_str)
                .ok_or("ik_target requires `lower` bone ID")?;
            let target_arr = im
                .get("target")
                .and_then(Value::as_array)
                .filter(|a| a.len() == 2)
                .ok_or("ik_target requires `target: [x, y]` in owner coordinates")?;
            let tx = target_arr[0]
                .as_f64()
                .ok_or("ik_target.target[0] must be numeric")?;
            let ty = target_arr[1]
                .as_f64()
                .ok_or("ik_target.target[1] must be numeric")?;
            let eff_arr = im
                .get("effector_offset")
                .and_then(Value::as_array)
                .filter(|a| a.len() == 2)
                .ok_or("ik_target requires `effector_offset: [x, y]` relative to lower bone")?;
            let ex = eff_arr[0]
                .as_f64()
                .ok_or("ik_target.effector_offset[0] must be numeric")?;
            let ey = eff_arr[1]
                .as_f64()
                .ok_or("ik_target.effector_offset[1] must be numeric")?;
            let bend_sign = match im.get("bend").and_then(Value::as_str).unwrap_or("cw") {
                "cw" => 1.0,
                "ccw" => -1.0,
                other => {
                    return Err(format!(
                        "ik_target `bend` must be `cw` or `ccw`, got `{other}`"
                    ));
                }
            };

            let upper_spec = bone_specs
                .get(upper_id)
                .ok_or_else(|| format!("ik_target unknown upper bone `{upper_id}`"))?;
            let lower_spec = bone_specs
                .get(lower_id)
                .ok_or_else(|| format!("ik_target unknown lower bone `{lower_id}`"))?;
            if lower_spec.parent.as_deref() != Some(upper_id) {
                return Err(format!(
                    "ik_target lower bone `{lower_id}` must have parent `{upper_id}`"
                ));
            }

            // Transform target into upper bone's rest frame (before upper delta rotation).
            let parent_world = match &upper_spec.parent {
                Some(pid) => eval_bone_world(pid, &bone_specs, &deltas, 0)
                    .ok_or_else(|| format!("cannot resolve parent bone `{pid}` for IK"))?,
                None => Affine2::identity(),
            };
            let upper_rest_world = parent_world.mul(Affine2::from_trs(
                upper_spec.rx,
                upper_spec.ry,
                upper_spec.rrot,
                upper_spec.rsx,
                upper_spec.rsy,
            ));
            let inv = upper_rest_world
                .inverse()
                .ok_or("ik_target upper bone transform is singular")?;
            let (lx, ly) = inv.apply(tx, ty);

            // Segment lengths & rest directions in upper bone's local frame.
            let l1 = lower_spec.rx.hypot(lower_spec.ry);
            let l2 = ex.hypot(ey);
            if l1 < 1e-4 || l2 < 1e-4 {
                return Err("ik_target requires nonzero upper and lower limb lengths".into());
            }
            let d = lx.hypot(ly).clamp((l1 - l2).abs() + 1e-4, l1 + l2 - 1e-4);

            // Law of cosines for exact 2-bone analytical solution.
            let cos_alpha = ((l1 * l1 + d * d - l2 * l2) / (2.0 * l1 * d)).clamp(-1.0, 1.0);
            let cos_beta = ((l1 * l1 + l2 * l2 - d * d) / (2.0 * l1 * l2)).clamp(-1.0, 1.0);
            let alpha = cos_alpha.acos();
            let beta = cos_beta.acos();

            let target_ang = ly.atan2(lx);
            let rest_u_ang = lower_spec.ry.atan2(lower_spec.rx);
            let rest_l_ang = lower_spec.rrot.to_radians() + ey.atan2(ex);

            let desired_u_ang = target_ang - bend_sign * alpha;
            let upper_delta_rad = desired_u_ang - rest_u_ang;
            let interior_bend = bend_sign * (std::f64::consts::PI - beta);
            let lower_delta_rad = (rest_u_ang + interior_bend) - rest_l_ang;

            let mut u_deg = upper_delta_rad.to_degrees();
            let mut l_deg = lower_delta_rad.to_degrees();
            // Normalize into [-180, 180] for shortest natural arc.
            u_deg = ((u_deg + 180.0).rem_euclid(360.0)) - 180.0;
            l_deg = ((l_deg + 180.0).rem_euclid(360.0)) - 180.0;

            solved_entries.push((upper_id.to_owned(), (u_deg * 100.0).round() / 100.0));
            solved_entries.push((lower_id.to_owned(), (l_deg * 100.0).round() / 100.0));
        }

        let bones_arr = pobj
            .entry("bones".to_owned())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or("rig pose `bones` must be an array")?;
        for (bid, rot_deg) in solved_entries {
            if let Some(existing) = bones_arr
                .iter_mut()
                .find(|e| e.get("bone").and_then(Value::as_str) == Some(bid.as_str()))
            {
                if let Some(dm) = existing.get_mut("delta").and_then(Value::as_object_mut) {
                    dm.insert("rotation_degrees".into(), json!(rot_deg));
                }
            } else {
                bones_arr.push(json!({
                    "bone": bid,
                    "delta": { "rotation_degrees": rot_deg }
                }));
            }
        }
    }
    Ok(())
}

fn resample_linear_mono(samples: &[f32], from_sr: u32, to_sr: u32) -> Vec<f32> {
    if from_sr == to_sr || samples.is_empty() || from_sr == 0 || to_sr == 0 {
        return samples.to_vec();
    }
    let ratio = f64::from(from_sr) / f64::from(to_sr);
    let out_len = ((samples.len() as f64) / ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = (pos.floor() as usize).min(samples.len() - 1);
        let next = (idx + 1).min(samples.len() - 1);
        let frac = (pos - idx as f64) as f32;
        out.push(samples[idx] * (1.0 - frac) + samples[next] * frac);
    }
    out
}

fn align_guide_buffer(target_len: usize, guide: &[f32], delta_samples: i64) -> Vec<f32> {
    let mut out = vec![0.0_f32; target_len];
    for (i, slot) in out.iter_mut().enumerate() {
        let gi = i as i64 - delta_samples;
        if gi >= 0 && (gi as usize) < guide.len() {
            *slot = guide[gi as usize];
        }
    }
    out
}

fn fnv1a_64_samples(sample_rate: u32, samples: &[f32]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    mix(&mut hash, &sample_rate.to_le_bytes());
    mix(&mut hash, &(samples.len() as u64).to_le_bytes());
    for &s in samples {
        let q = (s.clamp(-1.0, 1.0) * 32_767.0).round() as i16;
        mix(&mut hash, &q.to_le_bytes());
    }
    hash
}

fn sanitize_fx_id(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    if out.is_empty() {
        out.push_str("track");
    }
    out
}

/// Expand declarative audio FX fields (`fade_in_ms`, `fade_out_ms`, `filter`, `filter_seed`,
/// `duck_by`) on `audio_timeline.tracks[*]` before strict `rve_scene::AudioTimeline` parsing.
fn expand_audio_fx_chain(document: &mut Value, root: &Path, fps: f64) -> Result<(), String> {
    let Some(timeline) = document
        .get_mut("audio_timeline")
        .and_then(Value::as_object_mut)
    else {
        return Ok(());
    };
    let timeline_sr = timeline
        .get("sample_rate")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(48_000);
    let timeline_channels = timeline
        .get("channels")
        .and_then(Value::as_u64)
        .unwrap_or(2)
        .clamp(1, 2);
    let mut asset_paths: HashMap<String, String> = HashMap::new();
    if let Some(assets) = timeline.get("assets").and_then(Value::as_array) {
        for asset in assets {
            if let (Some(id), Some(path)) = (
                asset.get("id").and_then(Value::as_str),
                asset.get("path").and_then(Value::as_str),
            ) {
                asset_paths.insert(id.to_owned(), path.to_owned());
            }
        }
    }

    let mut track_meta: HashMap<String, (String, u64)> = HashMap::new();
    if let Some(tracks) = timeline.get("tracks").and_then(Value::as_array) {
        for track in tracks {
            if let (Some(id), Some(asset)) = (
                track.get("id").and_then(Value::as_str),
                track.get("asset").and_then(Value::as_str),
            ) {
                let start = track
                    .get("start_frame")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                track_meta.insert(id.to_owned(), (asset.to_owned(), start));
            }
        }
    }

    let mut derived_assets: Vec<Value> = Vec::new();
    let mut derived_ids: HashSet<String> = asset_paths.keys().cloned().collect();
    let mut wav_cache: HashMap<String, (u32, Vec<f32>)> = HashMap::new();

    let load_wav = |rel_path: &str,
                    cache: &mut HashMap<String, (u32, Vec<f32>)>|
     -> Result<(u32, Vec<f32>), String> {
        if let Some(existing) = cache.get(rel_path) {
            return Ok(existing.clone());
        }
        if !rve_scene::safe_relative_path(rel_path) {
            return Err(format!(
                "audio_timeline FX asset `{rel_path}` must be a safe project-relative path"
            ));
        }
        let bytes =
            rve_graphics::read_project_asset(root, Path::new(rel_path), MAX_AUDIO_FX_WAV_BYTES)
                .map_err(|e| format!("cannot read audio_timeline FX WAV `{rel_path}`: {e}"))?;
        let decoded = read_mono_wav(Cursor::new(bytes))
            .map_err(|e| format!("cannot decode audio_timeline FX WAV `{rel_path}`: {e}"))?;
        cache.insert(rel_path.to_owned(), decoded.clone());
        Ok(decoded)
    };

    if let Some(tracks) = timeline.get_mut("tracks").and_then(Value::as_array_mut) {
        for track in tracks.iter_mut() {
            let Some(tobj) = track.as_object_mut() else {
                continue;
            };
            let track_id = tobj
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("track")
                .to_owned();

            // 0. Default identity channel_map when omitted (mono [[1.0]] or stereo [[1.0,0.0],[0.0,1.0]]).
            if !tobj.contains_key("channel_map") {
                let default_map = if timeline_channels == 1 {
                    json!([[1.0]])
                } else {
                    json!([[1.0, 0.0], [0.0, 1.0]])
                };
                tobj.insert("channel_map".into(), default_map);
            }

            // 1. Declarative frame/millisecond fades -> exact integer sample counts.
            if let Some(fade_in_f) = tobj.remove("fade_in_frames") {
                if tobj.contains_key("fade_in_samples") || tobj.contains_key("fade_in_ms") {
                    return Err(format!(
                        "audio track `{track_id}` cannot combine `fade_in_frames` with `fade_in_ms` or `fade_in_samples`"
                    ));
                }
                let frames = fade_in_f.as_f64().ok_or_else(|| {
                    format!(
                        "audio track `{track_id}` `fade_in_frames` must be a nonnegative number"
                    )
                })?;
                if !frames.is_finite() || frames < 0.0 || fps <= 0.0 {
                    return Err(format!(
                        "audio track `{track_id}` `fade_in_frames` must be finite and nonnegative"
                    ));
                }
                let samples = ((frames / fps) * f64::from(timeline_sr)).round() as u64;
                tobj.insert("fade_in_samples".into(), json!(samples));
            }
            if let Some(fade_out_f) = tobj.remove("fade_out_frames") {
                if tobj.contains_key("fade_out_samples") || tobj.contains_key("fade_out_ms") {
                    return Err(format!(
                        "audio track `{track_id}` cannot combine `fade_out_frames` with `fade_out_ms` or `fade_out_samples`"
                    ));
                }
                let frames = fade_out_f.as_f64().ok_or_else(|| {
                    format!(
                        "audio track `{track_id}` `fade_out_frames` must be a nonnegative number"
                    )
                })?;
                if !frames.is_finite() || frames < 0.0 || fps <= 0.0 {
                    return Err(format!(
                        "audio track `{track_id}` `fade_out_frames` must be finite and nonnegative"
                    ));
                }
                let samples = ((frames / fps) * f64::from(timeline_sr)).round() as u64;
                tobj.insert("fade_out_samples".into(), json!(samples));
            }
            if let Some(fade_in_val) = tobj.remove("fade_in_ms") {
                if tobj.contains_key("fade_in_samples") {
                    return Err(format!(
                        "audio track `{track_id}` cannot set both `fade_in_ms` and `fade_in_samples`"
                    ));
                }
                let ms = fade_in_val.as_f64().ok_or_else(|| {
                    format!("audio track `{track_id}` `fade_in_ms` must be a nonnegative number")
                })?;
                if !ms.is_finite() || ms < 0.0 {
                    return Err(format!(
                        "audio track `{track_id}` `fade_in_ms` must be finite and nonnegative"
                    ));
                }
                let samples = ((ms / 1000.0) * f64::from(timeline_sr)).round() as u64;
                tobj.insert("fade_in_samples".into(), json!(samples));
            }
            if let Some(fade_out_val) = tobj.remove("fade_out_ms") {
                if tobj.contains_key("fade_out_samples") {
                    return Err(format!(
                        "audio track `{track_id}` cannot set both `fade_out_ms` and `fade_out_samples`"
                    ));
                }
                let ms = fade_out_val.as_f64().ok_or_else(|| {
                    format!("audio track `{track_id}` `fade_out_ms` must be a nonnegative number")
                })?;
                if !ms.is_finite() || ms < 0.0 {
                    return Err(format!(
                        "audio track `{track_id}` `fade_out_ms` must be finite and nonnegative"
                    ));
                }
                let samples = ((ms / 1000.0) * f64::from(timeline_sr)).round() as u64;
                tobj.insert("fade_out_samples".into(), json!(samples));
            }

            // 2. Declarative pure-Rust voice filter and/or sidechain ducking.
            let filter_val = tobj.remove("filter");
            let filter_seed = tobj
                .remove("filter_seed")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let duck_val = tobj.remove("duck_by");

            let filter_mode = match filter_val {
                None => VoiceFilterMode::None,
                Some(v) => {
                    let name = v.as_str().ok_or_else(|| {
                        format!(
                            "audio track `{track_id}` `filter` must be a string (none|radio|telephone)"
                        )
                    })?;
                    VoiceFilterMode::parse(name)
                        .map_err(|e| format!("audio track `{track_id}` invalid `filter`: {e}"))?
                }
            };

            if filter_mode == VoiceFilterMode::None && duck_val.is_none() {
                continue;
            }

            let asset_id = tobj
                .get("asset")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("audio track `{track_id}` missing `asset` ID"))?
                .to_owned();
            let src_rel = asset_paths.get(&asset_id).cloned().ok_or_else(|| {
                format!("audio track `{track_id}` references unknown asset `{asset_id}`")
            })?;
            let track_start_frame = tobj.get("start_frame").and_then(Value::as_u64).unwrap_or(0);

            let (src_sr, mut samples) = load_wav(&src_rel, &mut wav_cache)?;
            if filter_mode != VoiceFilterMode::None {
                samples = apply_voice_filter(&samples, src_sr, filter_mode, filter_seed);
            }

            if let Some(dv) = duck_val {
                let dmap = dv.as_object().ok_or_else(|| {
                    format!(
                        "audio track `{track_id}` `duck_by` must be an object with `asset` or `track`"
                    )
                })?;
                let (guide_asset_id, guide_start_frame) = if let Some(tid) =
                    dmap.get("track").and_then(Value::as_str)
                {
                    track_meta.get(tid).cloned().ok_or_else(|| {
                            format!(
                                "audio track `{track_id}` `duck_by.track` references unknown track `{tid}`"
                            )
                        })?
                } else if let Some(aid) = dmap.get("asset").and_then(Value::as_str) {
                    (aid.to_owned(), track_start_frame)
                } else {
                    return Err(format!(
                        "audio track `{track_id}` `duck_by` requires `track` or `asset`"
                    ));
                };
                let guide_rel = asset_paths.get(&guide_asset_id).cloned().ok_or_else(|| {
                    format!(
                        "audio track `{track_id}` `duck_by` references unknown asset `{guide_asset_id}`"
                    )
                })?;
                let duck_db = dmap.get("duck_db").and_then(Value::as_f64).unwrap_or(-12.0) as f32;
                let attack_ms = dmap
                    .get("attack_ms")
                    .and_then(Value::as_f64)
                    .unwrap_or(25.0) as f32;
                let release_ms = dmap
                    .get("release_ms")
                    .and_then(Value::as_f64)
                    .unwrap_or(220.0) as f32;

                let (guide_sr, guide_raw) = load_wav(&guide_rel, &mut wav_cache)?;
                let guide_resampled = resample_linear_mono(&guide_raw, guide_sr, src_sr);
                let delta_frames = guide_start_frame as i64 - track_start_frame as i64;
                let delta_samples = if fps > 0.0 {
                    ((delta_frames as f64 / fps) * f64::from(src_sr)).round() as i64
                } else {
                    0
                };
                let aligned_guide =
                    align_guide_buffer(samples.len(), &guide_resampled, delta_samples);
                samples = apply_sidechain_ducking(
                    &samples,
                    &aligned_guide,
                    src_sr,
                    duck_db,
                    attack_ms,
                    release_ms,
                )
                .map_err(|e| format!("audio track `{track_id}` sidechain ducking failed: {e}"))?;
            }

            let hash = fnv1a_64_samples(src_sr, &samples);
            let hash_hex = format!("{hash:016x}");
            let safe_id = sanitize_fx_id(&track_id);
            let rel_out = format!(".rve-audio-fx/{safe_id}-{hash_hex}.wav");
            let dest = root.join(&rel_out);
            if !dest.exists() {
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent).map_err(|e| {
                        format!(
                            "cannot create audio FX cache directory {}: {e}",
                            parent.display()
                        )
                    })?;
                }
                let file = fs::File::create(&dest).map_err(|e| {
                    format!("cannot create derived audio FX WAV {}: {e}", dest.display())
                })?;
                rve_audio::sfx::write_mono_wav(file, src_sr, &samples).map_err(|e| {
                    format!("cannot write derived audio FX WAV {}: {e}", dest.display())
                })?;
            }

            let derived_id = format!("{safe_id}-fx-{}", &hash_hex[..8]);
            if derived_ids.insert(derived_id.clone()) {
                derived_assets.push(json!({
                    "id": derived_id,
                    "path": rel_out
                }));
            }
            tobj.insert("asset".into(), json!(derived_id));

            // Derived WAV is 1-channel mono; adapt multi-column channel_map to 1 source column.
            if let Some(cmap) = tobj.get_mut("channel_map").and_then(Value::as_array_mut) {
                for row in cmap.iter_mut() {
                    if let Some(gains) = row.as_array()
                        && gains.len() > 1
                    {
                        let collapsed = gains
                            .iter()
                            .filter_map(Value::as_f64)
                            .fold(0.0_f64, |acc, g| if g.abs() > acc.abs() { g } else { acc });
                        *row = json!([collapsed]);
                    }
                }
            }
        }
    }

    if !derived_assets.is_empty()
        && let Some(assets) = timeline.get_mut("assets").and_then(Value::as_array_mut)
    {
        assets.extend(derived_assets);
    }

    Ok(())
}

/// Emit `caption_split_cut` warnings when any scene cut boundary falls strictly inside a spoken
/// word from a `kind: "captions"` word-alignment file.
fn check_caption_split_cuts(
    caption_sources: &HashSet<String>,
    cut_boundaries: &[(String, String, u64)],
    fps: f64,
    words_cache: &HashMap<String, Vec<AlignedWord>>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if caption_sources.is_empty() || cut_boundaries.is_empty() {
        return;
    }
    let mut sources: Vec<&String> = caption_sources.iter().collect();
    sources.sort();
    for source in sources {
        let Some(words) = words_cache.get(source.as_str()) else {
            continue;
        };
        for (prev_scene, next_scene, cut_frame) in cut_boundaries {
            for w in words {
                let wf0 = (w.start * fps).round().max(0.0) as u64;
                let wf1 = (w.end * fps).round().max(0.0) as u64;
                if wf0 < *cut_frame && *cut_frame < wf1 {
                    diagnostics.push(Diagnostic {
                        severity: "warning".into(),
                        code: "caption_split_cut".into(),
                        message: format!(
                            "scene cut `{prev_scene}` -> `{next_scene}` at frame {cut_frame} splits spoken word `{}` ({wf0}..{wf1}) in `{source}`",
                            w.word
                        ),
                    });
                }
            }
        }
    }
}

/// Expand ergonomic element shorthands before strict typed deserialization:
/// - `text` `align: "left"|"center"|"right"` (adjusts `x` using estimated widest line width)
/// - `animate` / `keyframes` `property: "scale"` -> paired `scale_x` and `scale_y` tracks.
fn expand_element_ergonomics(elements: &mut [Value]) -> Result<(), String> {
    for el in elements.iter_mut() {
        let Some(obj) = el.as_object_mut() else {
            continue;
        };
        // 1. Uniform `scale` shorthand in `animate` and `keyframes`.
        for track_key in ["animate", "keyframes"] {
            if let Some(arr) = obj.get_mut(track_key).and_then(Value::as_array_mut) {
                let mut expanded = Vec::with_capacity(arr.len());
                for item in arr.drain(..) {
                    if item.get("property").and_then(Value::as_str) == Some("scale") {
                        let mut sx = item.clone();
                        let mut sy = item;
                        if let Some(m) = sx.as_object_mut() {
                            m.insert("property".into(), json!("scale_x"));
                        }
                        if let Some(m) = sy.as_object_mut() {
                            m.insert("property".into(), json!("scale_y"));
                        }
                        expanded.push(sx);
                        expanded.push(sy);
                    } else {
                        expanded.push(item);
                    }
                }
                *arr = expanded;
            }
        }
        // 2. Text `align: "left"|"center"|"right"`.
        if obj.get("kind").and_then(Value::as_str) == Some("text")
            && let Some(align_val) = obj.remove("align")
        {
            let align = align_val
                .as_str()
                .ok_or_else(|| "text `align` must be a string (left|center|right)".to_owned())?;
            let text = obj.get("text").and_then(Value::as_str).unwrap_or("");
            let size = obj.get("size").and_then(Value::as_f64).unwrap_or(40.0);
            let max_chars = text
                .lines()
                .map(|line| line.chars().count())
                .max()
                .unwrap_or(0) as f64;
            let raw_w = max_chars * size * 0.54;
            let max_w = obj.get("max_width").and_then(Value::as_f64);
            let est_w = match max_w {
                Some(mw) if mw > 0.0 => raw_w.min(mw),
                _ => raw_w,
            };
            let base_x = obj.get("x").and_then(Value::as_f64).unwrap_or(0.0);
            let new_x = match align.trim().to_ascii_lowercase().as_str() {
                "left" => base_x,
                "center" => match max_w {
                    Some(mw) if mw > 0.0 => base_x + ((mw - est_w) * 0.5).max(0.0),
                    _ => base_x - est_w * 0.5,
                },
                "right" => match max_w {
                    Some(mw) if mw > 0.0 => base_x + (mw - est_w).max(0.0),
                    _ => base_x - est_w,
                },
                other => {
                    return Err(format!(
                        "unsupported text `align` `{other}` (expected left, center, right)"
                    ));
                }
            };
            obj.insert("x".into(), json!((new_x * 100.0).round() / 100.0));
        }
    }
    Ok(())
}

/// Run all declarative authoring expansions (`ellipse`, `vector.outline`, `captions`,
/// `rig_playback.lip_sync`/`auto_blink`, `rig.poses[*].ik_targets`, and `audio_timeline` FX)
/// in place, returning pre-expansion lint diagnostics such as `caption_split_cut`.
pub(crate) fn expand_authoring_helpers(
    document: &mut Value,
    root: &Path,
) -> Result<Vec<Diagnostic>, String> {
    let fps = document
        .get("fps")
        .and_then(|v| {
            if let Some(n) = v.as_f64() {
                Some(n)
            } else {
                let num = v.get("numerator").and_then(Value::as_f64)?;
                let den = v.get("denominator").and_then(Value::as_f64)?;
                (den > 0.0).then_some(num / den)
            }
        })
        .unwrap_or(30.0);

    // 0. Declarative audio_timeline FX chain (fade_in_ms, fade_out_ms, filter, duck_by).
    expand_audio_fx_chain(document, root, fps)?;

    // 1. Root rig IK targets, if any.
    if let Some(rig) = document.get_mut("rig").and_then(Value::as_object_mut) {
        expand_ik_targets_in_rig(rig)?;
    }

    // 2. Component definitions: IK targets + ellipse/outline expansions + expression outline sync.
    if let Some(components) = document.get_mut("components").and_then(Value::as_array_mut) {
        for comp in components.iter_mut() {
            if let Some(rig) = comp.get_mut("rig").and_then(Value::as_object_mut) {
                expand_ik_targets_in_rig(rig)?;
            }
            let outlined_ids =
                if let Some(elements) = comp.get_mut("elements").and_then(Value::as_array_mut) {
                    expand_element_ergonomics(elements)?;
                    expand_ellipse_and_outline_in_elements(elements)?
                } else {
                    HashMap::new()
                };
            if let Some(rig) = comp.get_mut("rig").and_then(Value::as_object_mut) {
                mirror_outlined_layers_in_rig_expressions(rig, &outlined_ids);
            }
        }
    }

    // 3. Scenes: track global start frame, cut boundaries, expand ellipse/outline, captions, and rig lip_sync.
    let mut words_cache: HashMap<String, Vec<AlignedWord>> = HashMap::new();
    let mut caption_sources: HashSet<String> = HashSet::new();
    let mut cut_boundaries: Vec<(String, String, u64)> = Vec::new();
    let mut prev_scene_id: Option<String> = None;
    let mut root_outlined_ids: HashMap<String, Vec<String>> = HashMap::new();
    let mut cursor = 0_u64;
    if let Some(scenes) = document.get_mut("scenes").and_then(Value::as_array_mut) {
        for (idx, scene) in scenes.iter_mut().enumerate() {
            let scene_id = scene
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("scene")
                .to_owned();
            let dur = scene
                .get("duration_frames")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let overlap = if idx > 0
                && scene.get("transition_mode").and_then(Value::as_str) != Some("preserve_duration")
            {
                scene
                    .get("transition")
                    .and_then(|t| t.get("frames").and_then(Value::as_u64))
                    .or_else(|| scene.get("transition_frames").and_then(Value::as_u64))
                    .unwrap_or(0)
            } else {
                0
            };
            let scene_start = cursor.saturating_sub(overlap);
            if let Some(prev_id) = prev_scene_id.take() {
                cut_boundaries.push((prev_id, scene_id.clone(), scene_start));
            }
            prev_scene_id = Some(scene_id);
            cursor = scene_start.saturating_add(dur);

            if let Some(elements) = scene.get_mut("elements").and_then(Value::as_array_mut) {
                expand_element_ergonomics(elements)?;
                for el in elements.iter() {
                    if el.get("kind").and_then(Value::as_str) == Some("captions")
                        && let Some(src) = el.get("source").and_then(Value::as_str)
                    {
                        caption_sources.insert(src.to_owned());
                    }
                }
                root_outlined_ids.extend(expand_ellipse_and_outline_in_elements(elements)?);
                expand_captions_in_scene(elements, scene_start, dur, fps, root, &mut words_cache)?;
                expand_rig_lip_sync_in_scene(
                    elements,
                    scene_start,
                    dur,
                    fps,
                    root,
                    &mut words_cache,
                )?;
            }
        }
    }

    if let Some(rig) = document.get_mut("rig").and_then(Value::as_object_mut) {
        mirror_outlined_layers_in_rig_expressions(rig, &root_outlined_ids);
    }

    let mut pre_diagnostics = Vec::new();
    check_caption_split_cuts(
        &caption_sources,
        &cut_boundaries,
        fps,
        &words_cache,
        &mut pre_diagnostics,
    );

    Ok(pre_diagnostics)
}

/// Inspect nested component definitions and component instances for broken visibility windows
/// (empty components, out-of-range child windows, or `playback_start_frame` skipping past
/// component duration / all visible child elements).
pub(crate) fn check_nested_visibility(
    composition: &Composition,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut comp_map: HashMap<&str, &crate::MotionComponent> = HashMap::new();
    for comp in &composition.components {
        comp_map.insert(comp.id.as_str(), comp);
        if comp.elements.is_empty() {
            diagnostics.push(Diagnostic {
                severity: "warning".into(),
                code: "broken_nested_visibility".into(),
                message: format!("component `{}` has no elements and renders blank", comp.id),
            });
            continue;
        }
        for child in &comp.elements {
            let c_start = child.start_frame.unwrap_or(0);
            let c_end = child.end_frame.unwrap_or(comp.duration_frames);
            if c_start >= comp.duration_frames || c_end <= c_start {
                diagnostics.push(Diagnostic {
                    severity: "warning".into(),
                    code: "broken_nested_visibility".into(),
                    message: format!(
                        "element `{}` inside component `{}` has unreachable visibility window ({c_start}..{c_end} vs component duration {})",
                        child.id, comp.id, comp.duration_frames
                    ),
                });
            }
        }
    }

    for scene in &composition.scenes {
        for elem in &scene.elements {
            if elem.kind != "component" {
                continue;
            }
            let Some(comp_id) = elem.component.as_deref() else {
                continue;
            };
            let Some(comp) = comp_map.get(comp_id) else {
                continue;
            };
            let comp_dur = u64::from(comp.duration_frames);
            let play_start = elem.playback_start_frame.unwrap_or(0);
            if play_start >= comp_dur {
                diagnostics.push(Diagnostic {
                    severity: "warning".into(),
                    code: "broken_nested_visibility".into(),
                    message: format!(
                        "component instance `{}` in scene `{}` sets playback_start_frame ({play_start}) at or past component `{}` duration ({comp_dur})",
                        elem.id, scene.id, comp.id
                    ),
                });
                continue;
            }
            if comp.elements.is_empty() {
                continue;
            }
            let inst_start = elem.start_frame.unwrap_or(0);
            let inst_end = elem.end_frame.unwrap_or(scene.duration_frames);
            let inst_window = u64::from(inst_end.saturating_sub(inst_start));
            if inst_window == 0 {
                continue;
            }
            let play_end = play_start.saturating_add(inst_window).min(comp_dur);
            let any_visible = comp.elements.iter().any(|child| {
                let c_start = u64::from(child.start_frame.unwrap_or(0));
                let c_end = u64::from(child.end_frame.unwrap_or(comp.duration_frames));
                c_start < play_end && c_end > play_start
            });
            if !any_visible {
                diagnostics.push(Diagnostic {
                    severity: "warning".into(),
                    code: "broken_nested_visibility".into(),
                    message: format!(
                        "component instance `{}` in scene `{}` plays frames {play_start}..{play_end} of component `{}`, where no child element is visible",
                        elem.id, scene.id, comp.id
                    ),
                });
            }
        }
    }
}

/// Inspect every component with a `rig` and warn if any attached element's evaluated geometry
/// in `rest` or any named pose overflows the component's `[0..width, 0..height]` clipping box.
pub(crate) fn check_component_rig_bounds(
    composition: &Composition,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for comp in &composition.components {
        let Some(rig_json) = comp.rig.as_ref().and_then(|r| serde_json::to_value(r).ok()) else {
            continue;
        };
        let Some(rig_val) = rig_json.as_object() else {
            continue;
        };
        let cw = f64::from(comp.width);
        let ch = f64::from(comp.height);
        let bone_specs = parse_bone_specs(rig_val);
        if bone_specs.is_empty() {
            continue;
        }

        // Collect (pose_name, deltas_map) for rest + each named pose.
        let mut pose_states: Vec<(String, BoneDeltaMap)> = vec![("rest".into(), HashMap::new())];
        if let Some(poses) = rig_val.get("poses").and_then(Value::as_array) {
            for p in poses {
                let Some(pid) = p.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let mut deltas = HashMap::new();
                if let Some(pb) = p.get("bones").and_then(Value::as_array) {
                    for entry in pb {
                        if let Some(bid) = entry.get("bone").and_then(Value::as_str) {
                            let d = entry.get("delta").and_then(Value::as_object);
                            let dx = d
                                .and_then(|m| m.get("x"))
                                .and_then(Value::as_f64)
                                .unwrap_or(0.0);
                            let dy = d
                                .and_then(|m| m.get("y"))
                                .and_then(Value::as_f64)
                                .unwrap_or(0.0);
                            let dr = d
                                .and_then(|m| m.get("rotation_degrees"))
                                .and_then(Value::as_f64)
                                .unwrap_or(0.0);
                            let sx = d
                                .and_then(|m| m.get("scale_x"))
                                .and_then(Value::as_f64)
                                .unwrap_or(1.0);
                            let sy = d
                                .and_then(|m| m.get("scale_y"))
                                .and_then(Value::as_f64)
                                .unwrap_or(1.0);
                            deltas.insert(bid.to_owned(), (dx, dy, dr, sx, sy));
                        }
                    }
                }
                pose_states.push((pid.to_owned(), deltas));
            }
        }

        // For each attached element, sample its local bounding corners across poses.
        for el in &comp.elements {
            let Some(bone_id) = el.rig_attachment.as_ref().map(|a| a.bone.as_str()) else {
                continue;
            };
            let [ex, ey] = el.position();
            let local_pts = element_local_sample_points(el, ex, ey);
            if local_pts.is_empty() {
                continue;
            }

            let mut worst_overflow = 0.0_f64;
            let mut worst_pose = String::new();
            let mut worst_edge = "";

            for (pose_name, deltas) in &pose_states {
                let Some(world) = eval_bone_world(bone_id, &bone_specs, deltas, 0) else {
                    continue;
                };
                for &(lx, ly) in &local_pts {
                    let (wx, wy) = world.apply(lx, ly);
                    let checks = [
                        (-wx, "left"),
                        (wx - cw, "right"),
                        (-wy, "top"),
                        (wy - ch, "bottom"),
                    ];
                    for (ov, edge) in checks {
                        if ov > worst_overflow {
                            worst_overflow = ov;
                            worst_pose = pose_name.clone();
                            worst_edge = edge;
                        }
                    }
                }
            }

            // Allow a small 4 px antialiasing margin before flagging a real clip.
            if worst_overflow > 4.0 {
                diagnostics.push(Diagnostic {
                    severity: "warning".into(),
                    code: "component_clip_overflow".into(),
                    message: format!(
                        "component `{}` element `{}` (bone `{}`) overflows `{}` edge by {:.0} px in pose `{}` (component bounds {}x{})",
                        comp.id, el.id, bone_id, worst_edge, worst_overflow, worst_pose, comp.width, comp.height
                    ),
                });
            }
        }
    }
}

fn element_local_sample_points(el: &crate::Element, ex: f64, ey: f64) -> Vec<(f64, f64)> {
    match el.kind.as_str() {
        "circle" => {
            let r = f64::from(el.radius.unwrap_or(0.0));
            vec![(ex - r, ey), (ex + r, ey), (ex, ey - r), (ex, ey + r)]
        }
        "rect" => {
            let w = f64::from(el.width.unwrap_or(0.0));
            let h = f64::from(el.height.unwrap_or(0.0));
            vec![(ex, ey), (ex + w, ey), (ex, ey + h), (ex + w, ey + h)]
        }
        "vector" => {
            let mut pts = Vec::new();
            let shape_val = el.shape.as_ref().and_then(|s| serde_json::to_value(s).ok());
            if let Some(cmds) = shape_val
                .as_ref()
                .and_then(|s| s.get("source"))
                .and_then(|s| s.get("path"))
                .and_then(|p| p.get("commands"))
                .and_then(Value::as_array)
            {
                let mut min_x = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for cmd in cmds {
                    if let Some(arr) = cmd.get("to").and_then(Value::as_array)
                        && arr.len() == 2
                        && let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64())
                    {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
                if min_x.is_finite() {
                    pts.push((ex + min_x, ey + min_y));
                    pts.push((ex + max_x, ey + min_y));
                    pts.push((ex + min_x, ey + max_y));
                    pts.push((ex + max_x, ey + max_y));
                }
            }
            pts
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile_cli_document_with_variables;

    #[test]
    fn ellipse_and_vector_outline_expand_and_compile() {
        let doc = json!({
            "format_version": 1,
            "name": "outline-test",
            "width": 320,
            "height": 240,
            "fps": {"numerator": 30, "denominator": 1},
            "background": "#101820",
            "theme": {"text": "#ffffff", "accent": "#efb93c", "muted": "#666666"},
            "font": {"path": "assets/fonts/NotoSans-Regular.ttf", "family": "Noto Sans"},
            "scenes": [{
                "id": "s1",
                "duration_frames": 30,
                "camera_drift": {"focus": [140, 110], "zoom_from": 1.4, "zoom_to": 1.6, "pan_from_x": -10, "pan_x": 10},
                "elements": [
                    {
                        "id": "head",
                        "kind": "ellipse",
                        "x": 160,
                        "y": 120,
                        "rx": 50,
                        "ry": 40,
                        "color": "#f6c49e",
                        "outline": {"color": "#261812", "width": 8}
                    }
                ]
            }]
        });
        let bytes = serde_json::to_vec(&doc).unwrap();
        let (scene, summary) =
            compile_cli_document_with_variables(&bytes, Path::new("."), &serde_json::Map::new())
                .unwrap();
        assert_eq!(summary.duration_frames, 30);
        let layers = scene["layers"].as_array().unwrap();
        assert!(layers.iter().any(|l| l["id"] == "head-outline"));
        assert!(layers.iter().any(|l| l["id"] == "head"));
        // Verify camera_drift focus + pan_from_x produced root camera animations.
        let cam_anims = scene["camera"]["animations"].as_array().unwrap();
        assert!(!cam_anims.is_empty());
    }

    #[test]
    fn captions_and_lip_sync_from_words_json_never_overlap() {
        let dir =
            std::env::temp_dir().join(format!("rve_motion_authoring_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("audio")).unwrap();
        fs::write(
            dir.join("audio/words.json"),
            serde_json::to_string(&json!({
                "sample_rate": 24000,
                "words": [
                    {"word": "Merhaba", "speaker": "kerem", "start": 0.10, "end": 0.50},
                    {"word": "dunya!", "speaker": "kerem", "start": 0.52, "end": 0.90},
                    {"word": "Miyav!", "speaker": "pamuk", "start": 0.95, "end": 1.40}
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let motion = json!({
            "format_version": 1,
            "name": "cap-lip-test",
            "width": 320,
            "height": 480,
            "fps": {"numerator": 30, "denominator": 1},
            "background": "#101820",
            "theme": {"text": "#ffffff", "accent": "#efb93c", "muted": "#666666"},
            "font": {"path": "assets/fonts/NotoSans-Regular.ttf", "family": "Noto Sans"},
            "components": [{
                "id": "hero",
                "width": 200,
                "height": 200,
                "duration_frames": 90,
                "rig": {
                    "bones": [{"id": "root", "rest": {"x": 100, "y": 100}}],
                    "poses": [{"id": "idle", "bones": []}],
                    "expressions": [
                        {"id": "idle", "parts": [{"layer": "m-talk", "delta": {"opacity": 0}}]},
                        {"id": "talk", "parts": [{"layer": "m-talk", "delta": {}}]},
                        {"id": "blink", "parts": [{"layer": "m-talk", "delta": {"opacity": 0}}]}
                    ],
                    "playback": {"poses": [{"frame": 0, "value": "idle"}], "expressions": [{"frame": 0, "value": "idle"}]}
                },
                "elements": [
                    {"id": "m-talk", "kind": "circle", "x": 0, "y": 0, "radius": 10, "color": "#ff0000", "rig_attachment": {"bone": "root"}}
                ]
            }],
            "scenes": [{
                "id": "s1",
                "duration_frames": 90,
                "elements": [
                    {
                        "id": "h1",
                        "kind": "component",
                        "component": "hero",
                        "x": 60,
                        "y": 40,
                        "rig_playback": {
                            "poses": [{"frame": 0, "value": "idle"}],
                            "lip_sync": {
                                "source": "audio/words.json",
                                "speaker": "kerem",
                                "idle": "idle",
                                "talk": "talk",
                                "blink": "blink"
                            }
                        }
                    },
                    {
                        "id": "caps",
                        "kind": "captions",
                        "source": "audio/words.json",
                        "x": 16,
                        "y": 320,
                        "width": 288,
                        "height": 120,
                        "max_words": 2,
                        "speaker_styles": {
                            "kerem": {"label": "KEREM", "color": "#f0aa43"},
                            "pamuk": {"label": "PAMUK", "color": "#ef8533"}
                        }
                    }
                ]
            }]
        });
        let bytes = serde_json::to_vec(&motion).unwrap();
        let (scene, _summary) =
            compile_cli_document_with_variables(&bytes, &dir, &serde_json::Map::new()).unwrap();
        let layers = scene["layers"].as_array().unwrap();
        let cap0 = layers.iter().find(|l| l["id"] == "caps-0-txt").unwrap();
        let cap1 = layers.iter().find(|l| l["id"] == "caps-1-txt").unwrap();
        assert!(
            cap0["end_frame"].as_u64().unwrap() <= cap1["start_frame"].as_u64().unwrap(),
            "consecutive captions must never overlap"
        );
        let hero_layer = layers.iter().find(|l| l["id"] == "h1").unwrap();
        let expr_keys = hero_layer["rig_playback"]["expressions"]
            .as_array()
            .unwrap();
        assert!(expr_keys.iter().any(|k| k["value"] == "talk"));
        assert!(expr_keys.iter().any(|k| k["value"] == "blink"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn analytical_two_bone_ik_reaches_target_and_detects_clip_overflow() {
        let doc = json!({
            "format_version": 1,
            "name": "ik-and-clip",
            "width": 400,
            "height": 400,
            "fps": {"numerator": 30, "denominator": 1},
            "background": "#101820",
            "theme": {"text": "#ffffff", "accent": "#efb93c", "muted": "#666666"},
            "font": {"path": "assets/fonts/NotoSans-Regular.ttf", "family": "Noto Sans"},
            "components": [{
                "id": "arm-char",
                "width": 200,
                "height": 200,
                "duration_frames": 30,
                "rig": {
                    "bones": [
                        {"id": "shoulder", "rest": {"x": 100, "y": 100}},
                        {"id": "elbow", "parent": "shoulder", "rest": {"x": 0, "y": 60}}
                    ],
                    "poses": [
                        {"id": "rest", "bones": []},
                        {
                            "id": "reach",
                            "bones": [],
                            "ik_targets": [{
                                "upper": "shoulder",
                                "lower": "elbow",
                                "effector_offset": [0, 60],
                                "target": [195, 100],
                                "bend": "ccw"
                            }]
                        }
                    ],
                    "playback": {"poses": [{"frame": 0, "value": "reach"}]}
                },
                "elements": [
                    {"id": "hand", "kind": "circle", "x": 0, "y": 60, "radius": 20, "color": "#ffbf52", "rig_attachment": {"bone": "elbow"}}
                ]
            }],
            "scenes": [{
                "id": "s1",
                "duration_frames": 30,
                "elements": [{"id": "c1", "kind": "component", "component": "arm-char", "x": 50, "y": 50}]
            }]
        });
        let bytes = serde_json::to_vec(&doc).unwrap();
        let (scene, summary) =
            compile_cli_document_with_variables(&bytes, Path::new("."), &serde_json::Map::new())
                .unwrap();

        // Check IK pose compiled into real shoulder/elbow rotations that land the effector near (195, 100).
        let comp = scene["compositions"]
            .as_array()
            .and_then(|arr| arr.iter().find(|c| c.get("rig").is_some()))
            .or_else(|| {
                scene["compositions"]
                    .as_object()
                    .and_then(|m| m.values().find(|c| c.get("rig").is_some()))
            })
            .expect("compiled arm-char composition");
        let rig = comp["rig"].as_object().unwrap();
        let specs = parse_bone_specs(rig);
        let reach_pose = rig["poses"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == "reach")
            .unwrap();
        let mut deltas = HashMap::new();
        for b in reach_pose["bones"].as_array().unwrap() {
            let bid = b["bone"].as_str().unwrap().to_owned();
            let rot = b["delta"]["rotation_degrees"].as_f64().unwrap_or(0.0);
            deltas.insert(bid, (0.0, 0.0, rot, 1.0, 1.0));
        }
        let elbow_world = eval_bone_world("elbow", &specs, &deltas, 0).unwrap();
        let (hx, hy) = elbow_world.apply(0.0, 60.0);
        assert!(
            (hx - 195.0).abs() < 1.5 && (hy - 100.0).abs() < 1.5,
            "IK effector ({hx:.2}, {hy:.2}) should reach target (195, 100)"
        );

        // Hand center at x=195 with radius=20 extends to x=215 > width=200 -> component_clip_overflow!
        assert!(
            summary
                .diagnostics
                .iter()
                .any(|d| d.code == "component_clip_overflow"),
            "expected component_clip_overflow diagnostic, got {:?}",
            summary.diagnostics
        );
    }

    #[test]
    fn starter_character_kits_compile_with_zero_clip_warnings() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let doc = json!({
            "format_version": 1,
            "name": "character-kits-smoke",
            "width": 1080,
            "height": 1920,
            "fps": {"numerator": 30, "denominator": 1},
            "background": "#241914",
            "theme": {"text": "#ffffff", "accent": "#efb93c", "muted": "#888888"},
            "font": {"path": "fixtures/models/Inter-Regular.ttf", "family": "Inter"},
            "component_files": [
                "examples/character-kits/human-three-quarter.json",
                "examples/character-kits/cat-tabby.json"
            ],
            "scenes": [{
                "id": "s1",
                "duration_frames": 60,
                "camera_drift": {"focus": [540, 960], "zoom_from": 1.0, "zoom_to": 1.12},
                "elements": [
                    {
                        "id": "h",
                        "kind": "component",
                        "component": "human-3q-starter",
                        "x": 60,
                        "y": 540,
                        "rig_playback": {
                            "poses": [{"frame": 0, "value": "idle"}, {"frame": 30, "value": "reach_prop"}],
                            "auto_blink": {"idle": "happy", "blink": "blink", "interval_frames": 25}
                        }
                    },
                    {
                        "id": "c",
                        "kind": "component",
                        "component": "cat-tabby-starter",
                        "x": 500,
                        "y": 780,
                        "rig_playback": {
                            "poses": [{"frame": 0, "value": "idle"}, {"frame": 30, "value": "curious_reach"}],
                            "auto_blink": {"idle": "curious", "blink": "blink", "interval_frames": 25}
                        }
                    }
                ]
            }]
        });
        let bytes = serde_json::to_vec(&doc).unwrap();
        let (_scene, summary) =
            compile_cli_document_with_variables(&bytes, &repo_root, &serde_json::Map::new())
                .unwrap();
        assert_eq!(summary.duration_frames, 60);
        assert!(
            !summary
                .diagnostics
                .iter()
                .any(|d| d.code == "component_clip_overflow"),
            "starter kits should fit inside their component bounds, got {:?}",
            summary.diagnostics
        );
    }

    #[test]
    fn outline_mirrors_rig_expression_deltas_onto_backing_sibling() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let doc = json!({
            "format_version": 1,
            "name": "outline-expr-sync",
            "width": 320,
            "height": 240,
            "fps": {"numerator": 30, "denominator": 1},
            "background": "#101820",
            "theme": {"text": "#ffffff", "accent": "#ffbf52", "muted": "#63858f"},
            "font": {"path": "fixtures/models/Inter-Regular.ttf", "family": "Inter"},
            "components": [{
                "id": "face",
                "width": 240,
                "height": 240,
                "duration_frames": 60,
                "rig": {
                    "bones": [{"id": "head", "rest": {"x": 120, "y": 120}}],
                    "poses": [{"id": "idle", "bones": []}],
                    "expressions": [
                        {
                            "id": "closed",
                            "parts": [{"layer": "mouth-a", "delta": {"opacity": 0}}]
                        },
                        {
                            "id": "open",
                            "parts": [{"layer": "mouth-a", "delta": {}}]
                        }
                    ],
                    "playback": {
                        "poses": [{"frame": 0, "value": "idle"}],
                        "expressions": [
                            {"frame": 0, "value": "closed", "easing": {"type": "step"}},
                            {"frame": 30, "value": "open", "easing": {"type": "step"}}
                        ]
                    }
                },
                "elements": [
                    {
                        "id": "mouth-a",
                        "kind": "ellipse",
                        "x": 0,
                        "y": 20,
                        "rx": 14,
                        "ry": 10,
                        "color": "#8e3535",
                        "outline": {"color": "#111111", "width": 4},
                        "rig_attachment": {"bone": "head"}
                    }
                ]
            }],
            "scenes": [{
                "id": "s1",
                "duration_frames": 60,
                "elements": [
                    {"id": "f", "kind": "component", "component": "face", "x": 40, "y": 0}
                ]
            }]
        });
        let bytes = serde_json::to_vec(&doc).unwrap();
        let (scene, _summary) =
            compile_cli_document_with_variables(&bytes, &repo_root, &serde_json::Map::new())
                .unwrap();
        let comp = scene["compositions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "motion-component-face")
            .unwrap();
        let closed_parts = comp["rig"]["expressions"][0]["parts"].as_array().unwrap();
        assert!(
            closed_parts
                .iter()
                .any(|p| p["layer"] == "mouth-a-outline"
                    && p["delta"]["opacity"].as_f64() == Some(0.0)),
            "expected mouth-a-outline to inherit opacity=0 delta, got {closed_parts:?}"
        );
    }

    #[test]
    fn captions_hide_backdrop_when_silent_and_pin_to_screen_space_under_camera_drift() {
        let dir = std::env::temp_dir().join(format!("rve-cap-ss-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        std::fs::copy(
            repo_root.join("fixtures/models/Inter-Regular.ttf"),
            dir.join("assets/Inter-Regular.ttf"),
        )
        .unwrap();
        // Two speech bursts separated by a long silent gap (frames 30..45 and 120..140),
        // followed by a completely silent second scene (frames 180..240).
        let words = json!({
            "words": [
                {"word": "Merhaba", "speaker": "a", "start": 1.0, "end": 1.4},
                {"word": "dunya.", "speaker": "a", "start": 4.0, "end": 4.5}
            ]
        });
        std::fs::write(
            dir.join("assets/words.json"),
            serde_json::to_vec(&words).unwrap(),
        )
        .unwrap();

        let doc = json!({
            "format_version": 1,
            "name": "captions-ss-test",
            "width": 640,
            "height": 360,
            "fps": {"numerator": 30, "denominator": 1},
            "background": "#0b121c",
            "theme": {"text": "#ffffff", "accent": "#38d6f5", "muted": "#8fa6c2"},
            "font": {"path": "assets/Inter-Regular.ttf", "family": "Inter"},
            "scenes": [
                {
                    "id": "s1",
                    "duration_frames": 180,
                    "camera_drift": {"focus": [320, 180], "zoom_from": 1.0, "zoom_to": 1.8},
                    "elements": [
                        {"id": "box", "kind": "rect", "x": 260, "y": 120, "width": 120, "height": 120, "color": "#2ee6a6"},
                        {"id": "hud", "kind": "rect", "x": 16, "y": 16, "width": 120, "height": 28, "color": "#112233", "screen_space": true},
                        {"id": "cap", "kind": "captions", "source": "assets/words.json", "x": 24, "y": 270, "width": 592, "height": 70, "size": 18, "speaker_size": 12}
                    ]
                },
                {
                    "id": "s2_silent",
                    "duration_frames": 60,
                    "elements": [
                        {"id": "box2", "kind": "rect", "x": 200, "y": 100, "width": 240, "height": 160, "color": "#ffb703"},
                        {"id": "cap2", "kind": "captions", "source": "assets/words.json", "x": 24, "y": 270, "width": 592, "height": 70, "size": 18, "speaker_size": 12}
                    ]
                }
            ]
        });
        let bytes = serde_json::to_vec(&doc).unwrap();
        let (scene, _summary) =
            compile_cli_document_with_variables(&bytes, &dir, &serde_json::Map::new()).unwrap();

        // Root camera moved into nested `motion-camera-world` so HUD & captions stay screen-fixed.
        assert!(scene.get("camera").is_none());
        let world = scene["compositions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "motion-camera-world")
            .expect("expected motion-camera-world nested composition");
        assert!(world.get("camera").is_some());
        let world_ids: Vec<&str> = world["layers"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|l| l["id"].as_str())
            .collect();
        assert!(world_ids.contains(&"box"));
        assert!(world_ids.contains(&"box2"));
        assert!(!world_ids.contains(&"hud"));

        let root_layers = scene["layers"].as_array().unwrap();
        assert_eq!(root_layers[0]["id"], "motion-camera-world-instance");
        assert!(root_layers.iter().any(|l| l["id"] == "hud"));
        // Scene 1 had 2 separated speech windows -> 2 windowed caption backdrops, NOT 0..180.
        let cap_bgs: Vec<&Value> = root_layers
            .iter()
            .filter(|l| l["id"].as_str().is_some_and(|id| id.starts_with("cap-bg")))
            .collect();
        assert_eq!(
            cap_bgs.len(),
            2,
            "expected 2 windowed caption backdrops: {cap_bgs:?}"
        );
        assert_eq!(cap_bgs[0]["start_frame"], 30);
        assert_eq!(cap_bgs[1]["start_frame"], 120);
        // Scene 2 is completely silent -> ZERO backdrop boxes emitted for `cap2`.
        assert!(
            !root_layers
                .iter()
                .any(|l| { l["id"].as_str().is_some_and(|id| id.starts_with("cap2-bg")) }),
            "silent scene must not emit an empty caption backdrop"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_nested_visibility_and_caption_split_cut_diagnostics_trigger() {
        let dir = std::env::temp_dir().join(format!(
            "rve-motion-diag-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(dir.join("assets")).unwrap();
        // Word "splitword" spans 1.8s..2.2s (frames 54..66), straddling scene cut at frame 60.
        fs::write(
            dir.join("assets/words.json"),
            serde_json::to_vec(&json!({
                "words": [
                    {"word": "splitword", "speaker": "host", "start": 1.8, "end": 2.2}
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let doc = json!({
            "format_version": 1,
            "name": "diag-test",
            "width": 640,
            "height": 360,
            "fps": {"numerator": 30, "denominator": 1},
            "background": "#101820",
            "theme": {"text": "#ffffff", "accent": "#efb93c", "muted": "#666666"},
            "font": {"path": "assets/fonts/NotoSans-Regular.ttf", "family": "Noto Sans"},
            "components": [{
                "id": "card",
                "width": 200,
                "height": 120,
                "duration_frames": 60,
                "elements": [
                    {"id": "early", "kind": "rect", "x": 10, "y": 10, "width": 80, "height": 40, "color": "#ffffff", "start_frame": 0, "end_frame": 20}
                ]
            }],
            "scenes": [
                {
                    "id": "s1",
                    "duration_frames": 60,
                    "elements": [
                        {"id": "card_skip", "kind": "component", "component": "card", "x": 40, "y": 40, "playback_start_frame": 30},
                        {"id": "cap1", "kind": "captions", "source": "assets/words.json", "x": 20, "y": 260, "width": 600, "height": 70, "size": 18, "speaker_size": 12}
                    ]
                },
                {
                    "id": "s2",
                    "duration_frames": 60,
                    "elements": [
                        {"id": "cap2", "kind": "captions", "source": "assets/words.json", "x": 20, "y": 260, "width": 600, "height": 70, "size": 18, "speaker_size": 12}
                    ]
                }
            ]
        });
        let bytes = serde_json::to_vec(&doc).unwrap();
        let (_scene, summary) =
            compile_cli_document_with_variables(&bytes, &dir, &serde_json::Map::new()).unwrap();

        assert!(
            summary
                .diagnostics
                .iter()
                .any(|d| d.code == "broken_nested_visibility"),
            "expected broken_nested_visibility diagnostic, got {:?}",
            summary.diagnostics
        );
        assert!(
            summary
                .diagnostics
                .iter()
                .any(|d| d.code == "caption_split_cut" && d.message.contains("splitword")),
            "expected caption_split_cut diagnostic, got {:?}",
            summary.diagnostics
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn declarative_audio_fx_chain_fades_filters_and_ducks_tracks() {
        let dir = std::env::temp_dir().join(format!(
            "rve-motion-audiofx-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(dir.join("assets")).unwrap();
        let sr = 24_000_u32;
        let bed: Vec<f32> = (0..24_000)
            .map(|i| (std::f32::consts::TAU * 120.0 * i as f32 / sr as f32).sin() * 0.4)
            .collect();
        let voice: Vec<f32> = (0..24_000)
            .map(|i| {
                if (6_000..18_000).contains(&i) {
                    (std::f32::consts::TAU * 440.0 * i as f32 / sr as f32).sin() * 0.6
                } else {
                    0.0
                }
            })
            .collect();
        rve_audio::sfx::write_mono_wav(
            fs::File::create(dir.join("assets/bed.wav")).unwrap(),
            sr,
            &bed,
        )
        .unwrap();
        rve_audio::sfx::write_mono_wav(
            fs::File::create(dir.join("assets/voice.wav")).unwrap(),
            sr,
            &voice,
        )
        .unwrap();

        let doc = json!({
            "format_version": 1,
            "name": "audio-fx-chain",
            "width": 320,
            "height": 240,
            "fps": {"numerator": 30, "denominator": 1},
            "background": "#101820",
            "theme": {"text": "#ffffff", "accent": "#efb93c", "muted": "#666666"},
            "font": {"path": "assets/fonts/NotoSans-Regular.ttf", "family": "Noto Sans"},
            "audio_timeline": {
                "sample_rate": 24000,
                "channels": 1,
                "assets": [
                    {"id": "voice_wav", "path": "assets/voice.wav"},
                    {"id": "bed_wav", "path": "assets/bed.wav"}
                ],
                "tracks": [
                    {
                        "id": "voice",
                        "asset": "voice_wav",
                        "start_frame": 0,
                        "end_frame": 30,
                        "gain": 1.0,
                        "filter": "radio",
                        "filter_seed": 7,
                        "fade_in_ms": 50,
                        "fade_out_ms": 100,
                        "channel_map": [[1.0]]
                    },
                    {
                        "id": "bed",
                        "asset": "bed_wav",
                        "start_frame": 0,
                        "end_frame": 30,
                        "gain": 0.4,
                        "fade_in_ms": 100,
                        "duck_by": {"track": "voice", "duck_db": -12.0, "attack_ms": 20.0, "release_ms": 120.0},
                        "channel_map": [[1.0]]
                    }
                ]
            },
            "scenes": [{
                "id": "s1",
                "duration_frames": 30,
                "elements": [
                    {"id": "bg", "kind": "rect", "x": 0, "y": 0, "width": 320, "height": 240, "color": "#101820"}
                ]
            }]
        });
        let bytes = serde_json::to_vec(&doc).unwrap();
        let (scene, _summary) =
            compile_cli_document_with_variables(&bytes, &dir, &serde_json::Map::new()).unwrap();
        let tracks = scene["audio"]["tracks"].as_array().unwrap();
        assert_eq!(tracks[0]["fade_in_samples"], 1200);
        assert_eq!(tracks[0]["fade_out_samples"], 2400);
        assert!(
            tracks[0]["asset"]
                .as_str()
                .unwrap()
                .starts_with("voice-fx-")
        );
        assert!(tracks[1]["asset"].as_str().unwrap().starts_with("bed-fx-"));
        assert_eq!(tracks[1]["fade_in_samples"], 2400);
        let assets = scene["audio"]["assets"].as_array().unwrap();
        assert!(assets.len() >= 4);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sketch_mode_and_mermaid_diagram_compile_to_valid_native_scene() {
        let doc = json!({
            "format_version": 1,
            "name": "sketch-and-mermaid",
            "width": 1280,
            "height": 720,
            "fps": {"numerator": 30, "denominator": 1},
            "background": "#f8f4e8",
            "theme": {"text": "#1a1410", "accent": "#d97706", "muted": "#6b7280"},
            "font": {"path": "assets/fonts/NotoSans-Regular.ttf", "family": "Noto Sans"},
            "scenes": [{
                "id": "s1",
                "duration_frames": 60,
                "elements": [
                    {
                        "id": "note_card",
                        "kind": "rect",
                        "x": 40,
                        "y": 40,
                        "width": 260,
                        "height": 140,
                        "radius": 12,
                        "color": "#fde68a",
                        "sketch": {
                            "roughness": 1.4,
                            "bowing": 1.1,
                            "fill_style": "hachure",
                            "hachure_angle": -41,
                            "hachure_gap": 10,
                            "stroke_width": 3.0,
                            "stroke_color": "#1a1410",
                            "seed": 7
                        }
                    },
                    {
                        "id": "dot",
                        "kind": "circle",
                        "x": 420,
                        "y": 110,
                        "radius": 45,
                        "color": "#93c5fd",
                        "sketch": true
                    },
                    {
                        "id": "arch",
                        "kind": "diagram",
                        "x": 40,
                        "y": 240,
                        "width": 1200,
                        "height": 420,
                        "mermaid": "flowchart LR\n  A[Client] -->|HTTP| B(API)\n  B -->|SQL| C[(Postgres)]"
                    }
                ]
            }]
        });
        let bytes = serde_json::to_vec(&doc).unwrap();
        let (scene, summary) =
            compile_cli_document_with_variables(&bytes, Path::new("."), &serde_json::Map::new())
                .unwrap();
        assert_eq!(summary.duration_frames, 60);
        let layers = scene["layers"].as_array().unwrap();
        assert!(layers.iter().any(|l| l["id"] == "note_card-sketch-fill"));
        assert!(layers.iter().any(|l| l["id"] == "note_card"));
        assert!(layers.iter().any(|l| l["id"] == "dot-sketch-fill"));
        assert!(layers.iter().any(|l| l["id"] == "dot"));
    }

    #[test]
    fn element_and_audio_ergonomics_expand_cleanly() {
        let mut doc = json!({
            "format_version": 1,
            "name": "ergonomics-test",
            "width": 1080,
            "height": 1920,
            "fps": { "numerator": 30, "denominator": 1 },
            "audio_timeline": {
                "sample_rate": 48000,
                "channels": 2,
                "assets": [{ "id": "m", "path": "assets/m.wav" }],
                "tracks": [{
                    "id": "bed",
                    "asset": "m",
                    "start_frame": 0,
                    "end_frame": 60,
                    "gain": 0.5,
                    "fade_in_frames": 15,
                    "fade_out_frames": 30
                }]
            },
            "scenes": [{
                "id": "s1",
                "duration_frames": 60,
                "elements": [{
                    "id": "title",
                    "kind": "text",
                    "text": "MERHABA",
                    "x": 100,
                    "y": 200,
                    "max_width": 880,
                    "align": "center",
                    "size": 60,
                    "keyframes": [{
                        "property": "scale",
                        "points": [
                            { "frame": 0, "value": 0.9 },
                            { "frame": 30, "value": 1.1 }
                        ]
                    }]
                }]
            }]
        });
        expand_authoring_helpers(&mut doc, Path::new(".")).unwrap();
        let track = &doc["audio_timeline"]["tracks"][0];
        assert_eq!(track["channel_map"], json!([[1.0, 0.0], [0.0, 1.0]]));
        assert_eq!(track["fade_in_samples"], 24000);
        assert_eq!(track["fade_out_samples"], 48000);

        let title = &doc["scenes"][0]["elements"][0];
        assert!(title.get("align").is_none());
        let centered_x = title["x"].as_f64().unwrap();
        assert!(
            centered_x > 350.0 && centered_x < 500.0,
            "expected centered x inside [100, 980], got {centered_x}"
        );
        let kfs = title["keyframes"].as_array().unwrap();
        assert_eq!(kfs.len(), 2);
        assert_eq!(kfs[0]["property"], "scale_x");
        assert_eq!(kfs[1]["property"], "scale_y");
    }
}
