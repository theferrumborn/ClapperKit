//! Apply bounded spectral suggestions to an existing root-clock recipe request.
use rve_project::style::RecipeRequest;
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt,
    path::Path,
};

#[derive(Deserialize)]
struct Clock {
    kind: String,
    fps: rve_scene::FrameRate,
    duration_frames: u64,
}

#[derive(Deserialize)]
struct Suggestion {
    frame: u64,
    within_scene: bool,
}

#[derive(Deserialize)]
struct Peaks {
    analysis_complete: bool,
    input_truncated: bool,
    events: Vec<Suggestion>,
}

#[derive(Deserialize)]
struct Report {
    content_hash: String,
    analysis_version: u32,
    method: String,
    complete: bool,
    truncated: bool,
    recipe_event_clock: Clock,
    #[serde(default)]
    recipe_event_source: Option<String>,
    #[serde(deserialize_with = "unique_events")]
    recipe_events: BTreeMap<String, u64>,
    events: Vec<Suggestion>,
    #[serde(default)]
    spectral_peaks: Option<Peaks>,
}

fn unique_events<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, u64>, D::Error> {
    struct Unique;
    impl<'de> Visitor<'de> for Unique {
        type Value = BTreeMap<String, u64>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object with unique spectral event names")
        }
        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut values = BTreeMap::new();
            while let Some((name, frame)) = map.next_entry::<String, u64>()? {
                // Reject duplicate names instead of silently accepting the last JSON key.
                if values.insert(name, frame).is_some() {
                    return Err(serde::de::Error::custom("duplicate spectral event name"));
                }
                if values.len() > 64 {
                    return Err(serde::de::Error::custom("too many spectral event names"));
                }
            }
            Ok(values)
        }
    }
    deserializer.deserialize_map(Unique)
}

pub(crate) struct Binding {
    pub request: RecipeRequest,
    pub events: BTreeMap<String, u64>,
    pub content_hash: String,
}

pub(crate) fn apply(mut request: RecipeRequest, bytes: &[u8]) -> Result<Binding, Box<dyn Error>> {
    let report: Report = serde_json::from_slice(bytes)?;
    if report.analysis_version != rve_audio::SPECTRAL_ONSET_VERSION
        || report.method != "overlapping_channel_max_spectral_flux"
        || !report.complete
        || report.truncated
        || report.recipe_event_clock.kind != "root_frames"
        || report.recipe_events.is_empty()
    {
        return Err("spectral report must be complete, untruncated and root-clock bound".into());
    }
    let fps = report.recipe_event_clock.fps;
    let expected = request.canvas.fps;
    if fps.numerator == 0
        || fps.denominator == 0
        || expected.numerator == 0
        || expected.denominator == 0
        || u64::from(fps.numerator) * u64::from(expected.denominator)
            != u64::from(expected.numerator) * u64::from(fps.denominator)
        || report.recipe_event_clock.duration_frames != request.timeline.duration_frames
    {
        return Err("spectral report clock does not match request".into());
    }
    let selected = match report.recipe_event_source.as_deref() {
        None => &report.events,
        Some("spectral_local_peaks") => {
            let peaks = report
                .spectral_peaks
                .as_ref()
                .ok_or("spectral peaks missing")?;
            if !peaks.analysis_complete || peaks.input_truncated {
                return Err("spectral peaks are incomplete or truncated".into());
            }
            &peaks.events
        }
        Some(_) => return Err("unsupported spectral event source".into()),
    };
    let n = report.recipe_events.len();
    if selected.len() < n
        || selected[..n]
            .iter()
            .any(|event| !event.within_scene || event.frame >= request.timeline.duration_frames)
        || selected[..n]
            .windows(2)
            .any(|pair| pair[0].frame >= pair[1].frame)
    {
        return Err("spectral selected frames are invalid or collide".into());
    }
    // The report maps names to the first selected frames; names may sort differently from time.
    let expected_frames: BTreeSet<_> = selected[..n].iter().map(|event| event.frame).collect();
    let proposed_frames: BTreeSet<_> = report.recipe_events.values().copied().collect();
    if expected_frames != proposed_frames
        || proposed_frames.len() != n
        || report.recipe_events.keys().any(|name| {
            name.is_empty()
                || name.len() > 128
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                || !request.timeline.events.contains_key(name)
        })
    {
        return Err("event names or selected frame values do not match the request/report".into());
    }
    for (name, frame) in &report.recipe_events {
        request.timeline.events.insert(name.clone(), *frame);
    }
    Ok(Binding {
        request,
        events: report.recipe_events,
        content_hash: report.content_hash,
    })
}

pub(crate) fn verify_audio_identity(
    request: &RecipeRequest,
    report_hash: &str,
    scene_path: &Path,
    request_root: &Path,
) -> Result<(), Box<dyn Error>> {
    // Capture the analysis scene again and compare its current project identity to the report.
    let source = rve_project::Project::open(scene_path)?;
    if source.content_hash != report_hash {
        return Err("source scene no longer matches the analysis content hash".into());
    }
    let mut candidate = source.scene.clone();
    candidate.audio = request.audio.clone();
    candidate.fps = request.canvas.fps;
    candidate.duration_frames = request.timeline.duration_frames;
    // The engine's audio signature includes mix settings, root clock and asset declarations, excluding cues.
    if rve_render::audio_scene_signature(&source.scene)?
        != rve_render::audio_scene_signature(&candidate)?
    {
        return Err("request and source audio mix declarations differ".into());
    }
    let request_root = std::fs::canonicalize(request_root)?;
    let inputs = rve_project::AudioInputs::load(
        &candidate,
        &request_root,
        &rve_scene::ResourceLimits::default(),
    )?;
    if source.audio_inputs.hashes() != inputs.hashes() {
        return Err("request and source audio asset bytes differ".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn request() -> RecipeRequest {
        rve_project::style::parse_request(include_bytes!(
            "../../../examples/bauhaus-recipes/primary.request.json"
        ))
        .unwrap()
    }
    fn report() -> Value {
        serde_json::from_slice(include_bytes!(
            "../../../fixtures/bauhaus-auto-onset-v1/shifted-analysis.json"
        ))
        .unwrap()
    }
    fn apply_json(value: &Value) -> Result<RecipeRequest, Box<dyn Error>> {
        apply(request(), &serde_json::to_vec(value)?).map(|result| result.request)
    }

    #[test]
    fn shifted_audio_suggestions_update_only_existing_events() {
        let mut expected = request();
        expected.timeline.events = [
            ("beat1", 40),
            ("beat2", 100),
            ("beat3", 160),
            ("beat4", 220),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect();
        assert_eq!(apply_json(&report()).unwrap(), expected);
    }

    #[test]
    fn crossings_accept_equivalent_rate_and_preserve_unselected_events() {
        let mut value = report();
        value.as_object_mut().unwrap().remove("recipe_event_source");
        value.as_object_mut().unwrap().remove("spectral_peaks");
        value["recipe_event_clock"]["fps"] = json!({"numerator": 60, "denominator": 2});
        let mut input = request();
        input.timeline.events.insert("other".into(), 123);
        let result = apply(input, &serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(result.events.len(), 4);
        assert_eq!(result.request.timeline.events["other"], 123);
    }

    #[test]
    fn rejects_incomplete_mismatched_or_inconsistent_reports() {
        let reference = report();
        let cases = [
            ("complete", json!(false)),
            ("truncated", json!(true)),
            ("analysis_version", json!(2)),
            ("method", json!("unknown")),
            ("recipe_event_source", json!("unknown")),
        ];
        for (key, value) in cases {
            let mut changed = reference.clone();
            changed[key] = value;
            assert!(apply_json(&changed).is_err(), "{key}");
        }
        for (pointer, value) in [
            ("/recipe_event_clock/duration_frames", json!(301)),
            ("/recipe_event_clock/fps/numerator", json!(60)),
            ("/spectral_peaks/input_truncated", json!(true)),
            ("/spectral_peaks/analysis_complete", json!(false)),
            ("/spectral_peaks/events/0/frame", json!(41)),
            ("/spectral_peaks/events/0/within_scene", json!(false)),
            ("/recipe_events/beat1", json!(300)),
            ("/recipe_events/beat2", json!(40)),
        ] {
            let mut changed = reference.clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            assert!(apply_json(&changed).is_err(), "{pointer}");
        }
        let mut changed = reference.clone();
        changed["recipe_events"]["unknown"] = json!(240);
        assert!(apply_json(&changed).is_err());
        // JSON duplicate keys must not be collapsed into a plausible valid map.
        let raw = String::from_utf8(serde_json::to_vec(&reference).unwrap()).unwrap();
        let duplicate = raw.replace("\"beat1\":40", "\"beat1\":40,\"beat1\":40");
        assert_ne!(raw, duplicate);
        assert!(apply(request(), duplicate.as_bytes()).is_err());
    }
}
