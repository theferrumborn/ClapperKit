//! Full-scene NLE timeline interchange exporter (`OTIO` and `FCPXML v1.10`) for RustVideo.
//!
//! Maps any validated native `rve-scene` JSON (root visual layers, linked media assets, nested
//! compositions, audio tracks, and word cues) into multi-track OpenTimelineIO (`.otio`) or
//! Final Cut Pro XML (`.fcpxml`) suitable for DaVinci Resolve, Final Cut Pro, Premiere Pro,
//! and Kdenlive.

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::path::PathBuf;

use clap::{Args, ValueEnum};
use rve_scene::{Content, FrameRate, Scene};
use serde_json::{Value, json};

const MAX_SCENE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum NleFormat {
    /// OpenTimelineIO JSON (`Timeline.1` `.otio`).
    Otio,
    /// Final Cut Pro XML v1.10 (`.fcpxml`, compatible with Resolve, FCP, Premiere, Kdenlive).
    Fcpxml,
}

#[derive(Args)]
pub(crate) struct NleExport {
    /// Input native scene JSON path.
    pub(crate) scene: PathBuf,
    /// New OTIO or FCPXML output path; existing files are never replaced.
    pub(crate) output: PathBuf,
    /// Target interchange format (`otio` or `fcpxml`).
    #[arg(long, value_enum, default_value_t = NleFormat::Otio)]
    pub(crate) format: NleFormat,
    /// Optional base directory prefix prepended to relative media URLs in the exported timeline.
    #[arg(long)]
    pub(crate) media_base: Option<String>,
}

#[derive(Clone, Debug)]
struct VideoItem {
    id: String,
    start: u64,
    end: u64,
    kind: &'static str,
    media_path: Option<String>,
    text_note: Option<String>,
}

#[derive(Clone, Debug)]
struct AudioItem {
    id: String,
    start: u64,
    end: u64,
    media_path: String,
    source_start_sample: u64,
    sample_rate: u32,
    gain: f32,
}

pub(crate) struct NleExportOutput {
    pub(crate) payload: Vec<u8>,
    pub(crate) video_tracks: usize,
    pub(crate) audio_tracks: usize,
    pub(crate) clips: usize,
    pub(crate) markers: usize,
}

pub(crate) fn run(args: NleExport) -> Result<Value, Box<dyn Error>> {
    let bytes = rve_project::read_bounded_file(&args.scene, MAX_SCENE_BYTES)?;
    let scene = rve_scene::parse_scene_bytes(&bytes)?;
    scene
        .validate()
        .map_err(|errors| format!("scene failed validation before NLE export: {errors:?}"))?;

    let exported = export_scene_to_nle(&scene, args.format, args.media_base.as_deref())?;

    if let Some(parent) = args.output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    rve_project::atomic_write_new(&args.output, &exported.payload)?;

    Ok(json!({
        "output": args.output,
        "format": match args.format {
            NleFormat::Otio => "otio",
            NleFormat::Fcpxml => "fcpxml",
        },
        "scene": scene.name,
        "duration_frames": scene.duration_frames,
        "fps": {"numerator": scene.fps.numerator, "denominator": scene.fps.denominator},
        "video_tracks": exported.video_tracks,
        "audio_tracks": exported.audio_tracks,
        "clips": exported.clips,
        "markers": exported.markers,
    }))
}

pub(crate) fn export_scene_to_nle(
    scene: &Scene,
    format: NleFormat,
    media_base: Option<&str>,
) -> Result<NleExportOutput, Box<dyn Error>> {
    let asset_paths: HashMap<&str, &str> = scene
        .assets
        .iter()
        .map(|a| (a.id.as_str(), a.path.as_str()))
        .collect();

    let mut video_items = Vec::with_capacity(scene.layers.len());
    for layer in &scene.layers {
        let start = layer.start_frame.min(scene.duration_frames);
        let end = layer
            .end_frame
            .unwrap_or(scene.duration_frames)
            .min(scene.duration_frames);
        if end <= start {
            continue;
        }
        let (kind, media_path, text_note) = match &layer.content {
            Content::Image { asset, .. }
            | Content::ImageRegion { asset, .. }
            | Content::IndexedImage { asset, .. } => (
                "image",
                asset_paths.get(asset.as_str()).map(|s| (*s).to_owned()),
                None,
            ),
            Content::Svg { asset, .. } => (
                "svg",
                asset_paths.get(asset.as_str()).map(|s| (*s).to_owned()),
                None,
            ),
            Content::VideoClip { asset, .. } => (
                "video_clip",
                asset_paths.get(asset.as_str()).map(|s| (*s).to_owned()),
                None,
            ),
            Content::Text { text, .. } => ("text", None, Some(text.clone())),
            Content::Composition { composition } => {
                ("composition", None, Some(composition.clone()))
            }
            Content::Vector { .. } => ("vector", None, None),
            Content::Rect { .. } => ("rect", None, None),
            Content::Circle { .. } => ("circle", None, None),
            Content::BrushStroke { .. } => ("brush_stroke", None, None),
            Content::LiquidField { .. } => ("liquid_field", None, None),
            Content::GlyphField { .. } => ("glyph_field", None, None),
            Content::Particles { .. } => ("particles", None, None),
            Content::Scene3d { .. }
            | Content::Scene3dAsset(_)
            | Content::Scene3dTextured { .. } => ("scene3d", None, None),
        };
        video_items.push(VideoItem {
            id: layer.id.clone(),
            start,
            end,
            kind,
            media_path,
            text_note,
        });
    }

    let mut audio_items = Vec::new();
    let mut markers: Vec<(u64, u64, String)> = Vec::new();
    if let Some(audio) = &scene.audio {
        let audio_assets: HashMap<&str, &str> = audio
            .assets
            .iter()
            .map(|a| (a.id.as_str(), a.path.as_str()))
            .collect();
        for track in &audio.tracks {
            let start = track.start_frame.min(scene.duration_frames);
            let end = track.end_frame.min(scene.duration_frames);
            if end <= start {
                continue;
            }
            let Some(&path) = audio_assets.get(track.asset.as_str()) else {
                continue;
            };
            audio_items.push(AudioItem {
                id: track.id.clone(),
                start,
                end,
                media_path: path.to_owned(),
                source_start_sample: track.source_start_sample,
                sample_rate: audio.sample_rate,
                gain: track.gain,
            });
        }
        let fps_f = f64::from(scene.fps.numerator) / f64::from(scene.fps.denominator).max(1.0);
        let sr = f64::from(audio.sample_rate).max(1.0);
        for cue in &audio.word_cues {
            let f0 = ((cue.start_sample as f64 / sr) * fps_f).round().max(0.0) as u64;
            let f1 = ((cue.end_sample as f64 / sr) * fps_f)
                .round()
                .max((f0 + 1) as f64) as u64;
            markers.push((
                f0.min(scene.duration_frames),
                f1.saturating_sub(f0).max(1),
                cue.text.clone(),
            ));
        }
    }

    let video_lanes = pack_video_lanes(&video_items);
    let audio_lanes = pack_audio_lanes(&audio_items);
    let clip_count = video_items.len() + audio_items.len();
    let marker_count = markers.len();

    let payload = match format {
        NleFormat::Otio => build_otio(scene, &video_lanes, &audio_lanes, &markers, media_base)?,
        NleFormat::Fcpxml => build_fcpxml(scene, &video_lanes, &audio_lanes, &markers, media_base)?,
    };

    Ok(NleExportOutput {
        payload,
        video_tracks: video_lanes.len(),
        audio_tracks: audio_lanes.len(),
        clips: clip_count,
        markers: marker_count,
    })
}

/// Pack visual layers into ordered non-overlapping NLE tracks while preserving painter z-order
/// for every overlapping frame interval.
fn pack_video_lanes<'a>(items: &'a [VideoItem]) -> Vec<Vec<&'a VideoItem>> {
    let mut lanes: Vec<Vec<&'a VideoItem>> = Vec::new();
    for item in items {
        // Place on the highest-index lane that stays strictly non-overlapping so higher z-order
        // layers never drop beneath an earlier overlapping layer.
        let mut target_lane: Option<usize> = None;
        for (lane_idx, lane) in lanes.iter().enumerate().rev() {
            let overlaps = lane
                .iter()
                .any(|other| other.start < item.end && other.end > item.start);
            if overlaps {
                break;
            }
            target_lane = Some(lane_idx);
        }
        if let Some(idx) = target_lane {
            lanes[idx].push(item);
        } else {
            lanes.push(vec![item]);
        }
    }
    for lane in &mut lanes {
        lane.sort_by_key(|item| item.start);
    }
    lanes
}

fn pack_audio_lanes<'a>(items: &'a [AudioItem]) -> Vec<Vec<&'a AudioItem>> {
    let mut lanes: Vec<Vec<&'a AudioItem>> = Vec::new();
    for item in items {
        if let Some(lane) = lanes.iter_mut().find(|lane| {
            !lane
                .iter()
                .any(|o| o.start < item.end && o.end > item.start)
        }) {
            lane.push(item);
        } else {
            lanes.push(vec![item]);
        }
    }
    for lane in &mut lanes {
        lane.sort_by_key(|item| item.start);
    }
    lanes
}

fn format_media_url(rel: &str, media_base: Option<&str>) -> String {
    let combined = match media_base {
        Some(base) if !base.is_empty() => {
            format!(
                "{}/{}",
                base.trim_end_matches('/'),
                rel.trim_start_matches('/')
            )
        }
        _ => rel.to_owned(),
    };
    let mut encoded = String::with_capacity(combined.len());
    for byte in combined.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/' | b':') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn build_otio(
    scene: &Scene,
    video_lanes: &[Vec<&VideoItem>],
    audio_lanes: &[Vec<&AudioItem>],
    markers: &[(u64, u64, String)],
    media_base: Option<&str>,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let FrameRate {
        numerator,
        denominator,
    } = scene.fps;
    const EXACT_F64_INTEGER: u128 = 1_u128 << 53;
    let ticks = |frames: u64| -> Result<u64, Box<dyn Error>> {
        let v = u128::from(frames) * u128::from(denominator);
        if v > EXACT_F64_INTEGER {
            return Err("OTIO RationalTime tick exceeds exact f64 integer range".into());
        }
        Ok(v as u64)
    };
    let rtime = |frames: u64| -> Result<Value, Box<dyn Error>> {
        Ok(json!({
            "OTIO_SCHEMA": "RationalTime.1",
            "value": ticks(frames)?,
            "rate": numerator,
        }))
    };
    let trange = |start: u64, dur: u64| -> Result<Value, Box<dyn Error>> {
        Ok(json!({
            "OTIO_SCHEMA": "TimeRange.1",
            "start_time": rtime(start)?,
            "duration": rtime(dur)?,
        }))
    };

    let mut tracks: Vec<Value> = Vec::with_capacity(video_lanes.len() + audio_lanes.len());

    for (lane_idx, lane) in video_lanes.iter().enumerate() {
        let mut children: Vec<Value> = Vec::new();
        let mut cursor = 0_u64;
        for item in lane {
            if item.start > cursor {
                children.push(json!({
                    "OTIO_SCHEMA": "Gap.1",
                    "name": "",
                    "source_range": trange(0, item.start - cursor)?,
                }));
            }
            let dur = item.end - item.start;
            let media_ref = if let Some(path) = &item.media_path {
                json!({
                    "OTIO_SCHEMA": "ExternalReference.1",
                    "target_url": format_media_url(path, media_base),
                    "available_range": trange(0, dur)?,
                })
            } else {
                let mut params = json!({
                    "rve_layer_id": item.id,
                    "rve_content_kind": item.kind,
                });
                if let Some(note) = &item.text_note {
                    params["text"] = json!(note);
                }
                json!({
                    "OTIO_SCHEMA": "GeneratorReference.1",
                    "name": item.id,
                    "generator_kind": format!("rve.{}", item.kind),
                    "parameters": params,
                    "available_range": trange(0, dur)?,
                })
            };
            children.push(json!({
                "OTIO_SCHEMA": "Clip.2",
                "name": item.id,
                "media_reference": media_ref,
                "source_range": trange(0, dur)?,
                "metadata": {
                    "rve": {
                        "layer_id": item.id,
                        "kind": item.kind,
                        "start_frame": item.start,
                        "end_frame": item.end,
                    }
                }
            }));
            cursor = item.end;
        }
        tracks.push(json!({
            "OTIO_SCHEMA": "Track.1",
            "name": format!("V{}", lane_idx + 1),
            "kind": "Video",
            "children": children,
        }));
    }

    for (lane_idx, lane) in audio_lanes.iter().enumerate() {
        let mut children: Vec<Value> = Vec::new();
        let mut cursor = 0_u64;
        for item in lane {
            if item.start > cursor {
                children.push(json!({
                    "OTIO_SCHEMA": "Gap.1",
                    "name": "",
                    "source_range": trange(0, item.start - cursor)?,
                }));
            }
            let dur = item.end - item.start;
            let src_start_frames = ((item.source_start_sample as f64
                / f64::from(item.sample_rate).max(1.0))
                * (f64::from(numerator) / f64::from(denominator).max(1.0)))
            .round()
            .max(0.0) as u64;
            children.push(json!({
                "OTIO_SCHEMA": "Clip.2",
                "name": item.id,
                "media_reference": {
                    "OTIO_SCHEMA": "ExternalReference.1",
                    "target_url": format_media_url(&item.media_path, media_base),
                    "available_range": trange(0, src_start_frames + dur)?,
                },
                "source_range": trange(src_start_frames, dur)?,
                "metadata": {
                    "rve": {
                        "track_id": item.id,
                        "gain": item.gain,
                        "source_start_sample": item.source_start_sample,
                        "sample_rate": item.sample_rate,
                    }
                }
            }));
            cursor = item.end;
        }
        tracks.push(json!({
            "OTIO_SCHEMA": "Track.1",
            "name": format!("A{}", lane_idx + 1),
            "kind": "Audio",
            "children": children,
        }));
    }

    let mut otio_markers = Vec::with_capacity(markers.len());
    for (start, dur, label) in markers {
        otio_markers.push(json!({
            "OTIO_SCHEMA": "Marker.2",
            "name": label,
            "color": "CYAN",
            "marked_range": trange(*start, *dur)?,
        }));
    }

    let doc = json!({
        "OTIO_SCHEMA": "Timeline.1",
        "name": scene.name,
        "global_start_time": rtime(0)?,
        "metadata": {
            "rve": {
                "schema_version": scene.schema_version,
                "width": scene.width,
                "height": scene.height,
                "duration_frames": scene.duration_frames,
                "fps": {"numerator": numerator, "denominator": denominator},
            }
        },
        "tracks": {
            "OTIO_SCHEMA": "Stack.1",
            "name": "tracks",
            "markers": otio_markers,
            "children": tracks,
        }
    });

    Ok(serde_json::to_vec_pretty(&doc)?)
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

fn fcp_time(frames: u64, fps: FrameRate) -> String {
    if frames == 0 {
        return "0s".into();
    }
    let num = u128::from(frames) * u128::from(fps.denominator);
    let den = u128::from(fps.numerator);
    format!("{num}/{den}s")
}

fn build_fcpxml(
    scene: &Scene,
    video_lanes: &[Vec<&VideoItem>],
    audio_lanes: &[Vec<&AudioItem>],
    markers: &[(u64, u64, String)],
    media_base: Option<&str>,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let fps = scene.fps;
    let total_dur = fcp_time(scene.duration_frames, fps);
    let frame_dur = fcp_time(1, fps);

    // Deduplicate external media assets in `<resources>`.
    let mut asset_ids: BTreeMap<String, String> = BTreeMap::new();
    let mut register_asset = |path: &str| -> String {
        if let Some(existing) = asset_ids.get(path) {
            return existing.clone();
        }
        let id = format!("r{}", asset_ids.len() + 2);
        asset_ids.insert(path.to_owned(), id.clone());
        id
    };
    for lane in video_lanes {
        for item in lane {
            if let Some(p) = &item.media_path {
                register_asset(p);
            }
        }
    }
    for lane in audio_lanes {
        for item in lane {
            register_asset(&item.media_path);
        }
    }

    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<!DOCTYPE fcpxml>\n");
    xml.push_str("<fcpxml version=\"1.10\">\n");
    xml.push_str("  <resources>\n");
    xml.push_str(&format!(
        "    <format id=\"r1\" name=\"FFVideoFormat{}x{}p{}\" frameDuration=\"{}\" width=\"{}\" height=\"{}\"/>\n",
        scene.width,
        scene.height,
        (f64::from(fps.numerator) / f64::from(fps.denominator).max(1.0)).round() as u32,
        frame_dur,
        scene.width,
        scene.height
    ));
    for (path, rid) in &asset_ids {
        let url = format_media_url(path, media_base);
        let name = xml_escape(path);
        xml.push_str(&format!(
            "    <asset id=\"{rid}\" name=\"{name}\" src=\"{}\" duration=\"{total_dur}\" hasVideo=\"1\" hasAudio=\"1\">\n",
            xml_escape(&url)
        ));
        xml.push_str(&format!(
            "      <media-rep kind=\"original-media\" src=\"{}\"/>\n",
            xml_escape(&url)
        ));
        xml.push_str("    </asset>\n");
    }
    xml.push_str("  </resources>\n");
    xml.push_str("  <library>\n");
    xml.push_str(&format!(
        "    <event name=\"{}\">\n",
        xml_escape(&scene.name)
    ));
    xml.push_str(&format!(
        "      <project name=\"{}\">\n",
        xml_escape(&scene.name)
    ));
    xml.push_str(&format!(
        "        <sequence format=\"r1\" duration=\"{total_dur}\" tcStart=\"0s\" tcFormat=\"NDF\">\n"
    ));
    xml.push_str("          <spine>\n");
    // Root primary storyline gap carries all connected video (+1..+N) and audio (-1..-M) lanes cleanly.
    xml.push_str(&format!(
        "            <gap name=\"timeline-base\" offset=\"0s\" duration=\"{total_dur}\" start=\"0s\">\n"
    ));

    for (start, dur, text) in markers {
        xml.push_str(&format!(
            "              <marker start=\"{}\" duration=\"{}\" value=\"{}\"/>\n",
            fcp_time(*start, fps),
            fcp_time(*dur, fps),
            xml_escape(text)
        ));
    }

    for (lane_idx, lane) in video_lanes.iter().enumerate() {
        let lane_num = lane_idx + 1;
        for item in lane {
            let offset = fcp_time(item.start, fps);
            let dur = fcp_time(item.end - item.start, fps);
            let name = xml_escape(&item.id);
            if let Some(path) = &item.media_path
                && let Some(rid) = asset_ids.get(path)
            {
                xml.push_str(&format!(
                    "              <asset-clip ref=\"{rid}\" lane=\"{lane_num}\" name=\"{name}\" offset=\"{offset}\" start=\"0s\" duration=\"{dur}\"/>\n"
                ));
            } else {
                let note = item
                    .text_note
                    .as_deref()
                    .map(|t| format!(" note=\"{}\"", xml_escape(t)))
                    .unwrap_or_default();
                xml.push_str(&format!(
                    "              <gap lane=\"{lane_num}\" name=\"{name} ({})\" offset=\"{offset}\" start=\"0s\" duration=\"{dur}\"{note}/>\n",
                    item.kind
                ));
            }
        }
    }

    for (lane_idx, lane) in audio_lanes.iter().enumerate() {
        let lane_num = -((lane_idx + 1) as i64);
        for item in lane {
            let offset = fcp_time(item.start, fps);
            let dur = fcp_time(item.end - item.start, fps);
            let src_start_frames = ((item.source_start_sample as f64
                / f64::from(item.sample_rate).max(1.0))
                * (f64::from(fps.numerator) / f64::from(fps.denominator).max(1.0)))
            .round()
            .max(0.0) as u64;
            let start_attr = fcp_time(src_start_frames, fps);
            let name = xml_escape(&item.id);
            if let Some(rid) = asset_ids.get(&item.media_path) {
                xml.push_str(&format!(
                    "              <asset-clip ref=\"{rid}\" lane=\"{lane_num}\" name=\"{name}\" offset=\"{offset}\" start=\"{start_attr}\" duration=\"{dur}\" role=\"dialogue\"/>\n"
                ));
            }
        }
    }

    xml.push_str("            </gap>\n");
    xml.push_str("          </spine>\n");
    xml.push_str("        </sequence>\n");
    xml.push_str("      </project>\n");
    xml.push_str("    </event>\n");
    xml.push_str("  </library>\n");
    xml.push_str("</fcpxml>\n");

    Ok(xml.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_scene() -> Scene {
        let raw = json!({
            "schema_version": rve_scene::SCHEMA_VERSION,
            "name": "nle-demo",
            "width": 1920,
            "height": 1080,
            "fps": {"numerator": 30, "denominator": 1},
            "duration_frames": 120,
            "background": [0.05, 0.05, 0.08, 1.0],
            "fonts": [],
            "assets": [
                {"id": "bg_img", "path": "assets/bg.png", "kind": "png"}
            ],
            "audio": {
                "sample_rate": 48000,
                "channels": 1,
                "assets": [{"id": "vo", "path": "assets/vo.wav"}],
                "tracks": [{
                    "id": "voice",
                    "asset": "vo",
                    "start_frame": 0,
                    "end_frame": 120,
                    "gain": 1.0,
                    "channel_map": [[1.0]]
                }],
                "word_cues": [
                    {"text": "Hello", "start_sample": 0, "end_sample": 24000}
                ]
            },
            "layers": [
                {
                    "id": "bg",
                    "content": {"type": "image", "asset": "bg_img", "width": 1920, "height": 1080},
                    "color": [1, 1, 1, 1],
                    "start_frame": 0,
                    "end_frame": 120
                },
                {
                    "id": "card1",
                    "content": {"type": "rect", "width": 400, "height": 200, "radius": 12},
                    "color": [1, 0.8, 0.2, 1],
                    "start_frame": 0,
                    "end_frame": 60
                },
                {
                    "id": "card2",
                    "content": {"type": "rect", "width": 400, "height": 200, "radius": 12},
                    "color": [0.2, 0.8, 1, 1],
                    "start_frame": 60,
                    "end_frame": 120
                }
            ]
        });
        let bytes = serde_json::to_vec(&raw).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap()
    }

    #[test]
    fn exports_multi_track_otio_and_fcpxml_with_lane_packing_and_markers() {
        let scene = sample_scene();

        let otio_out = export_scene_to_nle(&scene, NleFormat::Otio, Some("file:///proj")).unwrap();
        // card1 (0..60) and card2 (60..120) share V2 cleanly while bg occupies V1.
        assert_eq!(otio_out.video_tracks, 2);
        assert_eq!(otio_out.audio_tracks, 1);
        assert_eq!(otio_out.clips, 4);
        assert_eq!(otio_out.markers, 1);
        let otio: Value = serde_json::from_slice(&otio_out.payload).unwrap();
        assert_eq!(otio["OTIO_SCHEMA"], "Timeline.1");
        assert_eq!(otio["tracks"]["markers"][0]["name"], "Hello");

        let fcp_out = export_scene_to_nle(&scene, NleFormat::Fcpxml, None).unwrap();
        let xml = String::from_utf8(fcp_out.payload).unwrap();
        assert!(xml.contains("<fcpxml version=\"1.10\">"));
        assert!(xml.contains("lane=\"1\""));
        assert!(xml.contains("lane=\"2\""));
        assert!(xml.contains("lane=\"-1\""));
        assert!(xml.contains("<marker "));
    }
}
