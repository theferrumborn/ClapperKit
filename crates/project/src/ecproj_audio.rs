//! Conservative EffectCraft audio-timeline conversion, independent of video export.
//!
//! Based on EffectCraft d6c9ad664342c19e1ed473b4356292647117be62's audio mixer.
//! This module returns source hashes: callers must capture the same bytes again
//! before rendering and compare those hashes, not reopen unverified paths.

use std::{collections::BTreeMap, path::Path};

use rve_scene::{AudioAsset, AudioTimeline, AudioTrack, FrameRate};
use serde_json::Value;

const TICKS: i128 = 254_016_000_000;
const MAX_BYTES: u64 = 16 * 1024 * 1024;

/// The exact WAV identities checked while creating this timeline.
pub struct ImportedAudio {
    pub timeline: AudioTimeline,
    pub source_hashes: BTreeMap<String, String>,
}

fn number(v: &Value, name: &str) -> Result<i64, String> {
    v.get(name)
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("invalid EffectCraft {name}"))
}

fn exact_units(ticks: i128, scale: i128, denominator: i128) -> Result<u64, String> {
    let numerator = ticks.checked_mul(scale).ok_or("audio time overflow")?;
    if denominator <= 0 || numerator < 0 || numerator % denominator != 0 {
        return Err("audio time is not exactly aligned to the required clock".into());
    }
    u64::try_from(numerator / denominator).map_err(|_| "audio time exceeds supported range".into())
}

fn group<'a>(layer: &'a Value, id: &str) -> Result<Option<&'a Value>, String> {
    let children = layer
        .get("props")
        .and_then(|v| v.get("children"))
        .and_then(Value::as_array)
        .ok_or("EffectCraft layer properties missing")?;
    let mut found = children
        .iter()
        .filter(|v| v.get("match").and_then(Value::as_str) == Some(id));
    let first = found.next();
    if found.next().is_some() {
        return Err(format!("duplicate {id} group"));
    }
    Ok(first)
}

fn levels(layer: &Value) -> Result<[f32; 2], String> {
    let Some(audio) = group(layer, "audio")? else {
        return Ok([1.0, 1.0]);
    };
    let children = audio
        .get("children")
        .and_then(Value::as_array)
        .ok_or("invalid audio group")?;
    let mut props = children
        .iter()
        .filter(|v| v.get("match").and_then(Value::as_str) == Some("levels"));
    let Some(prop) = props.next() else {
        return if children.is_empty() {
            Ok([1.0, 1.0])
        } else {
            Err("unsupported audio properties".into())
        };
    };
    if props.next().is_some() || children.len() != 1 {
        return Err("unsupported audio properties".into());
    }
    if prop
        .get("keys")
        .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
        || prop.get("expr").is_some_and(|v| !v.is_null())
    {
        return Err("animated or expression-driven audio levels are unsupported".into());
    }
    let value = prop.get("value").ok_or("audio levels missing")?;
    if value.get("t").and_then(Value::as_str) != Some("Vec2") {
        return Err("audio levels must be Vec2".into());
    }
    let values = value
        .get("v")
        .and_then(Value::as_array)
        .ok_or("audio level values missing")?;
    if values.len() != 2 {
        return Err("audio levels must have two channels".into());
    }
    let convert = |v: &Value| -> Result<f32, String> {
        let db = v
            .as_f64()
            .filter(|v| v.is_finite())
            .ok_or("invalid audio level")?;
        // EffectCraft treats -96 dB and below as silence.
        let gain = if db <= -96.0 {
            0.0
        } else {
            10_f64.powf(db / 20.0) as f32
        };
        if !gain.is_finite() || gain > 16.0 {
            return Err("audio level exceeds RVE channel-map limits".into());
        }
        Ok(gain)
    };
    Ok([convert(&values[0])?, convert(&values[1])?])
}

/// Convert every audible layer of one composition to a stereo native audio timeline.
///
/// Only project-relative mono/stereo integer PCM or float32 WAVs at `output_rate`, unit playback
/// speed, static levels, no effects/solo/precompositions and exact frame/sample
/// boundaries are admitted. The caller must attach the returned timeline to a
/// compatible scene, recapture the same WAV bytes and compare every hash, and
/// validate the complete scene before publishing or rendering. This function
/// does not mux audio or claim sample-for-sample decoder parity.
pub fn import_ecproj_audio(
    input: &[u8],
    composition_id: u64,
    root: &Path,
    output_rate: u32,
) -> Result<Option<ImportedAudio>, String> {
    if input.len() as u64 > MAX_BYTES || !(1..=384_000).contains(&output_rate) {
        return Err("EffectCraft audio input or output rate exceeds limits".into());
    }
    let project: Value =
        rve_scene::parse_exact_typed_json(input, MAX_BYTES).map_err(|e| e.to_string())?;
    if project.get("schema").and_then(Value::as_u64) != Some(2) {
        return Err("only EffectCraft schema 2 is supported".into());
    }
    let items = project
        .get("items")
        .and_then(Value::as_object)
        .ok_or("EffectCraft items missing")?;
    let item = items
        .get(&composition_id.to_string())
        .ok_or("composition not found")?;
    if item.get("id").and_then(Value::as_u64) != Some(composition_id) {
        return Err("composition id mismatch".into());
    }
    let comp = item.get("kind").ok_or("composition kind missing")?;
    if comp.get("type").and_then(Value::as_str) != Some("Comp") {
        return Err("selected item is not a composition".into());
    }
    let rate = comp.get("frame_rate").ok_or("frame rate missing")?;
    let numerator = u32::try_from(number(rate, "num")?).map_err(|_| "invalid frame numerator")?;
    let denominator =
        u32::try_from(number(rate, "den")?).map_err(|_| "invalid frame denominator")?;
    let fps = FrameRate {
        numerator,
        denominator,
    };
    fps.validate().map_err(|e| e.to_string())?;
    let duration_ticks = i128::from(number(comp, "duration")?);
    let duration_frames = exact_units(
        duration_ticks,
        i128::from(numerator),
        TICKS * i128::from(denominator),
    )?;
    // RVE rounds video endpoints down and EffectCraft rounds audio gates up.
    exact_units(duration_ticks, i128::from(output_rate), TICKS)?;
    let layers = comp
        .get("layers")
        .and_then(Value::as_array)
        .ok_or("composition layers missing")?;
    if layers.len() > 4096 {
        return Err("too many EffectCraft layers".into());
    }
    if layers.iter().any(|layer| {
        layer
            .get("switches")
            .and_then(|v| v.get("solo"))
            .and_then(Value::as_bool)
            != Some(false)
    }) {
        return Err("solo or invalid layer switches are unsupported for audio import".into());
    }
    let mut assets = BTreeMap::<String, (AudioAsset, u16, u64, String)>::new();
    let mut tracks = Vec::new();
    for layer in layers {
        let switches = layer.get("switches").ok_or("layer switches missing")?;
        let audio = switches
            .get("audio")
            .and_then(Value::as_bool)
            .ok_or("invalid audio switch")?;
        if !audio {
            continue;
        }
        let effects_enabled = switches
            .get("effects")
            .and_then(Value::as_bool)
            .ok_or("invalid effects switch")?;
        if effects_enabled
            && let Some(effects) = group(layer, "effects")?
            && !effects
                .get("children")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
        {
            return Err("EffectCraft layer effects are unsupported for audio import".into());
        }
        let source = layer.get("source").ok_or("layer source missing")?;
        let source_type = source
            .get("type")
            .and_then(Value::as_str)
            .ok_or("invalid source type")?;
        if source_type == "Comp" {
            return Err("nested composition audio is unsupported".into());
        }
        if source_type != "Footage" {
            if matches!(
                source_type,
                "Solid" | "Shape" | "Text" | "Camera" | "Light" | "Null"
            ) {
                continue;
            }
            return Err(format!("unsupported audio layer source {source_type}"));
        }
        let source_id = source
            .get("item")
            .and_then(Value::as_u64)
            .ok_or("invalid footage id")?;
        let entry = items
            .get(&source_id.to_string())
            .ok_or("audio footage item missing")?;
        if entry.get("id").and_then(Value::as_u64) != Some(source_id)
            || entry.get("proxy").is_some_and(|v| !v.is_null())
        {
            return Err("unsupported audio footage proxy or id".into());
        }
        let footage = entry.get("kind").ok_or("audio footage kind missing")?;
        if footage.get("type").and_then(Value::as_str) != Some("Footage") {
            return Err("invalid footage item".into());
        }
        let has_audio = footage
            .get("has_audio")
            .and_then(Value::as_bool)
            .ok_or("invalid footage audio flag")?;
        if !has_audio {
            continue;
        }
        if footage.get("kind").and_then(Value::as_str) != Some("Audio")
            || footage.get("has_video").and_then(Value::as_bool) != Some(false)
            || footage
                .get("missing")
                .is_some_and(|v| v.as_bool() != Some(false))
            || footage
                .get("loop_count")
                .is_some_and(|v| v.as_u64() != Some(1))
        {
            return Err("only present, unlooped, audio-only WAV footage is supported".into());
        }
        let path = footage
            .get("path")
            .and_then(Value::as_str)
            .ok_or("audio footage path missing")?;
        if !rve_scene::safe_relative_path(path)
            || path.trim() != path
            || path
                .chars()
                .any(|c| c.is_control() || matches!(c, '?' | '#' | '%'))
            || !path.to_ascii_lowercase().ends_with(".wav")
        {
            return Err("EffectCraft audio must use a plain project-relative WAV path".into());
        }
        if layer.get("stretch").and_then(Value::as_f64) != Some(100.0) {
            return Err("stretched or reversed audio is unsupported".into());
        }
        let id = format!("ec_audio_{source_id}");
        if !assets.contains_key(&id) {
            if assets.len() >= 32 {
                return Err("audio asset limit exceeded".into());
            }
            // Probe reads a bounded immutable snapshot; its hash must be checked again by the caller.
            let (format, samples, hash) =
                crate::audio_inputs::probe_import_wav(root, path).map_err(|e| e.to_string())?;
            if format.sample_rate != output_rate || !(1..=2).contains(&format.channels) {
                return Err(
                    "audio import requires mono/stereo WAV at the output sample rate".into(),
                );
            }
            assets.insert(
                id.clone(),
                (
                    AudioAsset {
                        id: id.clone(),
                        path: path.into(),
                    },
                    format.channels,
                    samples,
                    hash,
                ),
            );
        }
        let (_, channels, sample_count, _) = assets.get(&id).ok_or("audio asset disappeared")?;
        let layer_id = layer
            .get("id")
            .and_then(Value::as_u64)
            .ok_or("invalid layer id")?;
        let start_ticks = i128::from(number(layer, "start_time")?);
        let in_ticks = i128::from(number(layer, "in_point")?);
        let out_ticks = i128::from(number(layer, "out_point")?);
        let start = exact_units(
            in_ticks,
            i128::from(numerator),
            TICKS * i128::from(denominator),
        )?;
        let end = exact_units(
            out_ticks,
            i128::from(numerator),
            TICKS * i128::from(denominator),
        )?;
        if start >= end || end > duration_frames {
            return Err("audio layer lies outside the composition".into());
        }
        exact_units(in_ticks, i128::from(output_rate), TICKS)?;
        exact_units(out_ticks, i128::from(output_rate), TICKS)?;
        let source_start = exact_units(in_ticks - start_ticks, i128::from(output_rate), TICKS)?;
        if source_start >= *sample_count {
            return Err("audio starts beyond WAV data".into());
        }
        let [left, right] = levels(layer)?;
        let channel_map = if *channels == 1 {
            vec![vec![left], vec![right]]
        } else {
            vec![vec![left, 0.0], vec![0.0, right]]
        };
        if tracks.len() >= 64 {
            return Err("audio track limit exceeded".into());
        }
        tracks.push(AudioTrack {
            id: format!("ec_audio_layer_{layer_id}"),
            asset: id,
            start_frame: start,
            end_frame: end,
            source_start_sample: source_start,
            source_end_sample: None,
            playback_rate: None,
            transition: None,
            gain: 1.0,
            fade_in_samples: 0,
            fade_out_samples: 0,
            looped: false,
            channel_map,
        });
    }
    if tracks.is_empty() {
        return Ok(None);
    }
    let mut source_hashes = BTreeMap::new();
    let assets = assets
        .into_values()
        .map(|(asset, _, _, hash)| {
            source_hashes.insert(asset.id.clone(), hash);
            asset
        })
        .collect();
    Ok(Some(ImportedAudio {
        timeline: AudioTimeline {
            sample_rate: output_rate,
            channels: 2,
            assets,
            tracks,
            word_cues: Vec::new(),
        },
        source_hashes,
    }))
}
