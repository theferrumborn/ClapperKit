//! Bounded caption sequences compile to ordinary independently timed compositions.
use super::{RecipeDefinition, RecipeRequest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptionCueBinding {
    pub role: String,
    pub first_cue: usize,
    pub last_cue: usize,
    pub entrance_frames: u64,
    pub exit_frames: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptionCueScript {
    pub version: u32,
    pub bindings: Vec<CaptionCueBinding>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CaptionCuePlacement {
    pub role: String,
    pub start_frame: u64,
    pub end_frame: u64,
}

pub struct PreparedCaptionCues {
    pub request: RecipeRequest,
    pub placements: Vec<CaptionCuePlacement>,
}

/// An authored full-opacity hold, not a guarantee of unobstructed readability.
#[derive(Debug, Clone, Serialize)]
pub struct CaptionReadingEstimate {
    pub role: String,
    pub unicode_scalars: usize,
    pub hold_start_frame: u64,
    pub hold_end_frame: u64,
    pub hold_frames: u64,
    pub exceeds_max_scalars_per_second: bool,
}

/// Compare caption scalar counts against an explicit rate over each full-opacity hold.
pub fn inspect_caption_reading(
    layout: &CaptionSequenceLayout,
    request: &RecipeRequest,
    max_scalars_per_second: u32,
) -> Result<Vec<CaptionReadingEstimate>, String> {
    if !(1..=1000).contains(&max_scalars_per_second) {
        return Err("caption reading limit must be between 1 and 1000 scalars per second".into());
    }
    let definition = prepare_caption_sequence(layout)?;
    // Validate the actual recipe/request before treating authored event names as panel holds.
    super::compile(&definition, request).map_err(|error| error.to_string())?;
    let mut estimates = Vec::with_capacity(layout.captions.len());
    for caption in &layout.captions {
        let event = |name: &str| {
            request
                .timeline
                .events
                .get(name)
                .copied()
                .ok_or_else(|| format!("missing caption event {name}"))
        };
        let (start, settle, out, end) = (
            event(&caption.start_event)?,
            event(&caption.settle_event)?,
            event(&caption.out_event)?,
            event(&caption.end_event)?,
        );
        if !(start < settle && settle < out && out < end && end <= request.timeline.duration_frames)
        {
            return Err(
                "caption reading inspection requires ordered positive entrance, hold and exit"
                    .into(),
            );
        }
        let text = request
            .content
            .text
            .get(&caption.slot)
            .ok_or_else(|| format!("missing caption text slot {}", caption.slot))?;
        let unicode_scalars = text.chars().count();
        let hold_frames = out - settle;
        // Compare the two rational sides exactly, without rounding the frame rate or duration.
        let demand = (unicode_scalars as u128) * u128::from(request.canvas.fps.numerator);
        let budget = u128::from(max_scalars_per_second)
            * u128::from(hold_frames)
            * u128::from(request.canvas.fps.denominator);
        estimates.push(CaptionReadingEstimate {
            role: caption.role.clone(),
            unicode_scalars,
            hold_start_frame: settle,
            hold_end_frame: out,
            hold_frames,
            exceeds_max_scalars_per_second: demand > budget,
        });
    }
    Ok(estimates)
}

/// Scalar report plus an opt-in extended-grapheme reading estimate.
#[derive(Debug, Clone, Serialize)]
pub struct CaptionGraphemeReadingEstimate {
    #[serde(flatten)]
    pub scalar: CaptionReadingEstimate,
    pub grapheme_clusters: usize,
    pub exceeds_max_graphemes_per_second: bool,
}

/// Grapheme clusters are not necessarily glyphs, words, or units of reading effort.
pub fn inspect_caption_reading_with_graphemes(
    layout: &CaptionSequenceLayout,
    request: &RecipeRequest,
    max_scalars_per_second: u32,
    max_graphemes_per_second: u32,
) -> Result<Vec<CaptionGraphemeReadingEstimate>, String> {
    if !(1..=1000).contains(&max_graphemes_per_second) {
        return Err("caption grapheme limit must be between 1 and 1000 per second".into());
    }
    let scalar = inspect_caption_reading(layout, request, max_scalars_per_second)?;
    let mut reports = Vec::with_capacity(scalar.len());
    for (caption, scalar) in layout.captions.iter().zip(scalar) {
        let text = request
            .content
            .text
            .get(&caption.slot)
            .ok_or_else(|| format!("missing caption text slot {}", caption.slot))?;
        let grapheme_clusters = text.graphemes(true).count();
        // Compare rational frame time without rounding the reported threshold.
        let demand = (grapheme_clusters as u128) * u128::from(request.canvas.fps.numerator);
        let budget = u128::from(max_graphemes_per_second)
            * u128::from(scalar.hold_frames)
            * u128::from(request.canvas.fps.denominator);
        reports.push(CaptionGraphemeReadingEstimate {
            scalar,
            grapheme_clusters,
            exceeds_max_graphemes_per_second: demand > budget,
        });
    }
    Ok(reports)
}

/// Bind explicitly authored root word cues to caption content and timing events.
pub fn prepare_caption_cues(
    layout: &CaptionSequenceLayout,
    request: &RecipeRequest,
    script: &CaptionCueScript,
) -> Result<PreparedCaptionCues, String> {
    prepare_caption_cues_with_mode(layout, request, script, CaptionCueMode::Standard)
}

/// Version 2 reaches full opacity at the first frame at or after cue start.
pub fn prepare_caption_cues_preroll(
    layout: &CaptionSequenceLayout,
    request: &RecipeRequest,
    script: &CaptionCueScript,
) -> Result<PreparedCaptionCues, String> {
    prepare_caption_cues_with_mode(layout, request, script, CaptionCueMode::CeilingPreroll)
}

/// Version 3 begins its full-opacity hold at or before the cue's first sample.
/// This assumes point-sampled opacity and each displayed frame held to the next
/// timestamp; temporal exposure, compositing and player sync need separate checks.
pub fn prepare_caption_cues_full_hold(
    layout: &CaptionSequenceLayout,
    request: &RecipeRequest,
    script: &CaptionCueScript,
) -> Result<PreparedCaptionCues, String> {
    prepare_caption_cues_with_mode(layout, request, script, CaptionCueMode::FullHold)
}

/// Append explicit SRT blocks and bind them using the requested v2 or v3 clock.
pub fn prepare_caption_srt(
    layout: &CaptionSequenceLayout,
    request: &RecipeRequest,
    script: &CaptionCueScript,
    srt: &[u8],
) -> Result<PreparedCaptionCues, String> {
    if !matches!(script.version, 2 | 3) {
        return Err("caption SRT binding requires version 2 or 3".into());
    }
    let mut next = request.clone();
    let audio = next
        .audio
        .as_mut()
        .ok_or("caption SRT requires root audio")?;
    let cues = crate::subtitle_cues::parse_srt_cues(srt, audio.sample_rate)
        .map_err(|error| error.to_string())?;
    // Preserve all existing indices used by authored content; insertion or
    // reordering could silently retarget another binding.
    if audio
        .word_cues
        .last()
        .is_some_and(|last| last.end_sample > cues[0].start_sample)
    {
        return Err("SRT cues must follow existing root audio cues without overlap".into());
    }
    audio.word_cues.extend(cues);
    // The existing cue preparer validates the complete timeline, checks frame
    // windows and compiles the resulting request before returning it.
    if script.version == 3 {
        prepare_caption_cues_full_hold(layout, &next, script)
    } else {
        prepare_caption_cues_preroll(layout, &next, script)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptionCueMode {
    Standard,
    CeilingPreroll,
    FullHold,
}

fn prepare_caption_cues_with_mode(
    layout: &CaptionSequenceLayout,
    request: &RecipeRequest,
    script: &CaptionCueScript,
    mode: CaptionCueMode,
) -> Result<PreparedCaptionCues, String> {
    let definition = prepare_caption_sequence(layout)?;
    let expected = match mode {
        CaptionCueMode::Standard => 1,
        CaptionCueMode::CeilingPreroll => 2,
        CaptionCueMode::FullHold => 3,
    };
    if script.version != expected || script.bindings.len() != layout.captions.len() {
        return Err(format!(
            "caption cue script needs version {expected} and one binding per caption"
        ));
    }
    let preroll = mode != CaptionCueMode::Standard;
    let audio = request
        .audio
        .as_ref()
        .ok_or("caption cues require root audio")?;
    let total = audio.total_samples(request.canvas.fps, request.timeline.duration_frames)?;
    let mut previous_end = 0;
    let mut text_bytes = 0usize;
    if audio.word_cues.len() > 100_000 {
        return Err("caption cue collection exceeds budget".into());
    }
    for cue in &audio.word_cues {
        text_bytes = text_bytes
            .checked_add(cue.text.len())
            .ok_or("caption cue text overflow")?;
        if cue.text.trim().is_empty()
            || cue.text.len() > 1024
            || text_bytes > 1_048_576
            || cue.start_sample < previous_end
            || cue.start_sample >= cue.end_sample
            || cue.end_sample > total
        {
            return Err("caption cues require ordered, nonoverlapping, bounded UTF-8 intervals within audio".into());
        }
        previous_end = cue.end_sample;
    }
    let bindings: BTreeMap<_, _> = script
        .bindings
        .iter()
        .map(|binding| (binding.role.as_str(), binding))
        .collect();
    if bindings.len() != script.bindings.len() {
        return Err("duplicate caption cue role".into());
    }
    let mut next = request.clone();
    let mut events = BTreeMap::new();
    let mut text = BTreeMap::new();
    let mut placements = Vec::with_capacity(layout.captions.len());
    let mut last_cue = None;
    let mut previous_window_end = None;
    for caption in &layout.captions {
        let binding = bindings
            .get(caption.role.as_str())
            .ok_or("caption cue role not found")?;
        if binding.first_cue > binding.last_cue
            || last_cue.is_some_and(|last| binding.first_cue <= last)
            || binding.entrance_frames == 0
            || binding.exit_frames == 0
        {
            return Err(
                "caption cue ranges must be ordered, disjoint and have positive motion durations"
                    .into(),
            );
        }
        let cues = audio
            .word_cues
            .get(binding.first_cue..=binding.last_cue)
            .ok_or("caption cue range out of bounds")?;
        let frame = |sample| {
            crate::rig_cues::cue_frame_ceil(sample, audio.sample_rate, request.canvas.fps)
                .map_err(|error| error.to_string())
        };
        let cue_start = if mode == CaptionCueMode::FullHold {
            // Floor gives the frame already displayed when the cue starts.
            rve_audio::SampleClock::new(audio.sample_rate)
                .and_then(|clock| {
                    clock.sample_to_frame(
                        request.canvas.fps,
                        cues[0].start_sample,
                        rve_audio::Rounding::Floor,
                    )
                })
                .map_err(|error| error.to_string())?
        } else {
            frame(cues[0].start_sample)?
        };
        let cue_end = frame(cues[cues.len() - 1].end_sample)?;
        let (start, settle, out, end) = if preroll {
            // Version 2 uses a non-anticipating ceiling; version 3 uses the
            // frame already on screen to cover the continuous cue start.
            (
                cue_start
                    .checked_sub(binding.entrance_frames)
                    .ok_or("caption entrance precedes frame zero")?,
                cue_start,
                cue_end,
                cue_end
                    .checked_add(binding.exit_frames)
                    .ok_or("caption exit overflow")?,
            )
        } else {
            (
                cue_start,
                cue_start
                    .checked_add(binding.entrance_frames)
                    .ok_or("caption entrance overflow")?,
                cue_end
                    .checked_sub(binding.exit_frames)
                    .ok_or("caption exit precedes frame zero")?,
                cue_end,
            )
        };
        // The end boundary uses ceiling; the final end remains exclusive, never clamped.
        if start >= settle || settle >= out || out >= end || end > request.timeline.duration_frames
        {
            return Err(
                "caption cue interval has no positive hold or exceeds the video duration".into(),
            );
        }
        if preroll && previous_window_end.is_some_and(|previous| start < previous) {
            return Err("caption preroll windows overlap".into());
        }
        for (event, value) in [
            (&caption.start_event, start),
            (&caption.settle_event, settle),
            (&caption.out_event, out),
            (&caption.end_event, end),
        ] {
            if events
                .insert(event.clone(), value)
                .is_some_and(|old| old != value)
            {
                return Err("caption cue event has conflicting placements".into());
            }
        }
        let content = cues
            .iter()
            .map(|cue| cue.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if text
            .insert(caption.slot.clone(), content.clone())
            .is_some_and(|old| old != content)
        {
            return Err("caption cue text slot has conflicting content".into());
        }
        placements.push(CaptionCuePlacement {
            role: caption.role.clone(),
            start_frame: start,
            end_frame: end,
        });
        last_cue = Some(binding.last_cue);
        previous_window_end = Some(end);
    }
    next.timeline.events.extend(events);
    next.content.text.extend(text);
    // Validate the complete generated request before the caller can publish it.
    super::compile(&definition, &next).map_err(|error| error.to_string())?;
    Ok(PreparedCaptionCues {
        request: next,
        placements,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptionWindow {
    pub role: String,
    pub slot: String,
    pub start_event: String,
    pub settle_event: String,
    pub out_event: String,
    pub end_event: String,
}

/// Coordinates are fractions of the corresponding canvas axis, except font_size
/// and radius, which use canvas width. Text shaping is checked after compilation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptionSequenceLayout {
    pub version: u32,
    pub captions: Vec<CaptionWindow>,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub padding_x: f64,
    pub padding_y: f64,
    pub font_size: f64,
    pub radius: f64,
    pub entrance_distance: f64,
    pub exit_distance: f64,
}

/// Map a caption layout into an explicit normalized canvas safe rectangle.
///
/// The returned layout remains editable and can be supplied to all existing
/// caption commands. Only the panel's geometric motion envelope is contained;
/// text shaping and actual visibility still require fitting and inspection.
pub fn caption_layout_in_safe_area(
    layout: &CaptionSequenceLayout,
    rectangle: [f64; 4],
) -> Result<CaptionSequenceLayout, String> {
    // Validate the original as well as the transformed layout; adaptation must
    // not make a previously invalid source appear valid.
    prepare_caption_sequence(layout)?;
    let [x, y, width, height] = rectangle;
    if !rectangle.into_iter().all(f64::is_finite)
        || x < 0.0
        || y < 0.0
        || width <= 0.0
        || height <= 0.0
        || x + width > 1.0
        || y + height > 1.0
    {
        return Err(
            "safe area must be a finite positive normalized rectangle inside the canvas".into(),
        );
    }
    let mut next = layout.clone();
    // Coordinates, horizontal padding and width-sized text/radius share the
    // horizontal scale; vertical geometry follows the vertical scale.
    next.x = x + layout.x * width;
    next.y = y + layout.y * height;
    next.width *= width;
    next.height *= height;
    next.padding_x *= width;
    next.padding_y *= height;
    next.font_size *= width;
    next.radius *= width;
    next.entrance_distance *= height;
    next.exit_distance *= height;
    prepare_caption_sequence(&next)?;
    Ok(next)
}

pub fn prepare_caption_sequence(
    layout: &CaptionSequenceLayout,
) -> Result<RecipeDefinition, String> {
    let l = layout;
    let numbers = [
        l.x,
        l.y,
        l.width,
        l.height,
        l.padding_x,
        l.padding_y,
        l.font_size,
        l.radius,
        l.entrance_distance,
        l.exit_distance,
    ];
    if l.version != 1
        || l.captions.is_empty()
        || l.captions.len() > 16
        || !numbers
            .into_iter()
            .all(|n| n.is_finite() && (0.0..=1.0).contains(&n))
        || l.width == 0.0
        || l.height == 0.0
        || l.font_size == 0.0
        || l.padding_x * 2.0 >= l.width
        || l.padding_y * 2.0 >= l.height
        || l.x + l.width > 1.0
        || l.y + l.height + l.entrance_distance > 1.0
        || l.y < l.exit_distance
    {
        return Err("invalid caption layout or linear panel motion envelope".into());
    }
    let valid = |name: &str| {
        !name.is_empty()
            && name.len() <= 64
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    let mut roles = BTreeSet::new();
    let mut nodes = Vec::with_capacity(l.captions.len());
    for c in &l.captions {
        if ![
            &c.role,
            &c.slot,
            &c.start_event,
            &c.settle_event,
            &c.out_event,
            &c.end_event,
        ]
        .into_iter()
        .all(|name| valid(name))
            || !roles.insert(c.role.clone())
        {
            return Err("caption identifiers must be bounded ASCII names and roles unique".into());
        }
        let events = [&c.start_event, &c.settle_event, &c.out_event, &c.end_event];
        if events.iter().collect::<BTreeSet<_>>().len() != 4 {
            return Err("each caption needs four distinct timing events".into());
        }
        // Linear motion has no overshoot: the validated rectangle envelope covers
        // the entire panel animation. Actual text ink can still exceed the panel.
        let y = [l.y + l.entrance_distance, l.y, l.y, l.y - l.exit_distance];
        let opacity = [0.0, 1.0, 1.0, 0.0];
        let track = |property: &str, values: &[f64; 4], canvas: bool| -> Value {
            json!({"property":property,"keyframes":events.iter().zip(values).map(|(event,value)| {
                json!({"at":{"type":"event","name":event},"value":if canvas {
                    json!({"type":"canvas","axis":"height","fraction":value})
                } else { json!({"type":"literal","value":value}) },"easing":{"type":"linear"}})
            }).collect::<Vec<_>>()})
        };
        nodes.push(json!({"type":"group","role":c.role,
            "window":{"start":{"type":"event","name":c.start_event},"end":{"type":"event","name":c.end_event}},
            "animations":[track("y", &y, true),track("opacity", &opacity, false)],
            "nodes":[
                {"type":"layer","layer":{"role":"panel","content":{"type":"rect",
                    "width":{"type":"canvas","axis":"width","fraction":l.width},
                    "height":{"type":"canvas","axis":"height","fraction":l.height},
                    "radius":{"type":"canvas","axis":"width","fraction":l.radius}},
                    "color":{"type":"token","name":"panel"},"transform":{"x":{"type":"canvas","axis":"width","fraction":l.x}},"animations":[]}},
                {"type":"layer","layer":{"role":"caption","content":{"type":"text","text":{"type":"slot","name":c.slot},
                    "font":"sans","size":{"type":"canvas","axis":"width","fraction":l.font_size},
                    "max_width":{"type":"canvas","axis":"width","fraction":l.width-2.0*l.padding_x}},
                    "color":{"type":"token","name":"ink"},"transform":{
                        "x":{"type":"canvas","axis":"width","fraction":l.x+l.padding_x},
                        "y":{"type":"canvas","axis":"height","fraction":l.padding_y}},"animations":[]}}
            ]}));
    }
    serde_json::from_value(json!({"authoring_version":1,"id":"caption-windows","revision":1,
        "name":"Caption Windows","description":"Bounded independently timed caption panels with linear entrances and exits.",
        "parameters":{},"required_capabilities":["shapes","text","nested_composition","color_tokens","content_substitution","transform_tracks"],
        "background":{"type":"token","name":"background"},"nodes":nodes})).map_err(|e|e.to_string())
}
