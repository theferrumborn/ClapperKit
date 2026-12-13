//! Resolve separate audio assets against the exact compiled root clip window and clock.
use crate::{Composition, Element};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedAudioTrack {
    pub clip: String,
    /// Root-to-leaf component instance IDs; empty identifies a root clip.
    #[serde(default)]
    pub instance_path: Vec<String>,
    pub id: String,
    pub asset: String,
    // The matching sample is authored explicitly; separate assets cannot prove their own alignment.
    pub source_start_sample: u64,
    pub source_end_sample: Option<u64>,
    /// Opt into linear audio fades over the root scene's transition overlaps.
    #[serde(default)]
    pub scene_crossfade: bool,
    #[serde(default = "unit_gain")]
    pub gain: f32,
    #[serde(default)]
    pub fade_in_samples: u64,
    #[serde(default)]
    pub fade_out_samples: u64,
    pub channel_map: Vec<Vec<f32>>,
}

fn unit_gain() -> f32 {
    1.0
}

pub(crate) fn resolve(
    composition: &Composition,
    layers: &[Value],
    duration_frames: u32,
    starts: &[(u32, u32)],
) -> Result<Option<rve_scene::AudioTimeline>, String> {
    let Some(links) = composition
        .linked_audio_tracks
        .as_ref()
        .filter(|links| !links.is_empty())
    else {
        return Ok(None);
    };
    let existing = composition
        .audio_timeline
        .as_ref()
        .ok_or("linked audio requires an audio_timeline with declared assets")?;
    let total = existing
        .tracks
        .len()
        .checked_add(links.len())
        .ok_or("audio track count overflow")?;
    if total > rve_scene::ResourceLimits::default().max_audio_tracks {
        return Err("linked audio exceeds the scene audio track budget".into());
    }
    let mut audio = existing.clone();
    for link in links {
        if !link.instance_path.is_empty() {
            let (start_frame, end_frame, playback_rate) =
                nested_clip_window(composition, layers, duration_frames, link)?;
            let mut track = track_from_link(link, start_frame, end_frame, playback_rate);
            if link.scene_crossfade {
                track.transition =
                    scene_crossfade(composition, starts, audio.sample_rate, link, &track)?;
            }
            audio.tracks.push(track);
            continue;
        }
        let layer = layers
            .iter()
            .find(|layer| layer.get("id").and_then(Value::as_str) == Some(link.clip.as_str()))
            .ok_or_else(|| {
                format!(
                    "linked audio `{}` references unknown root clip `{}`",
                    link.id, link.clip
                )
            })?;
        if layer.pointer("/content/type").and_then(Value::as_str) != Some("video_clip") {
            return Err(format!(
                "linked audio `{}` target `{}` is not a root video clip",
                link.id, link.clip
            ));
        }
        let start_frame = layer["start_frame"]
            .as_u64()
            .ok_or("linked clip is missing a start frame")?;
        let end_frame = layer["end_frame"]
            .as_u64()
            .ok_or("linked clip is missing an end frame")?;
        let playback_rate = layer
            .get("clip_clock")
            .map(|rate| {
                serde_json::from_value::<rve_scene::FrameRate>(rate.clone())
                    .map_err(|e| format!("invalid compiled clip rate: {e}"))
            })
            .transpose()?
            .filter(|rate| rate.numerator != rate.denominator);
        let mut track = track_from_link(link, start_frame, end_frame, playback_rate);
        if link.scene_crossfade {
            track.transition =
                scene_crossfade(composition, starts, audio.sample_rate, link, &track)?;
        }
        audio.tracks.push(track);
    }
    Ok(Some(audio))
}

fn scene_crossfade(
    composition: &Composition,
    starts: &[(u32, u32)],
    sample_rate: u32,
    link: &LinkedAudioTrack,
    track: &rve_scene::AudioTrack,
) -> Result<Option<rve_scene::AudioTransition>, String> {
    // The outermost instance belongs to exactly one authored root scene.
    let root_id = link.instance_path.first().unwrap_or(&link.clip);
    let index = composition
        .scenes
        .iter()
        .position(|scene| scene.elements.iter().any(|element| element.id == *root_id))
        .ok_or("linked crossfade cannot locate its root scene")?;
    let (scene_start, scene_end) = starts[index];
    let incoming = if index > 0 {
        crate::transition_frames(&composition.scenes[index])
    } else {
        0
    };
    let outgoing = composition
        .scenes
        .get(index + 1)
        .map(crate::transition_frames)
        .unwrap_or(0);
    let fps = rve_scene::FrameRate {
        numerator: composition.fps.numerator,
        denominator: composition.fps.denominator,
    };
    let range = |start: u32, end: u32| -> Result<Option<rve_scene::AudioSampleRange>, String> {
        // A transition outside this clip's active frame window has no effect.
        if start == end
            || u64::from(end) <= track.start_frame
            || u64::from(start) >= track.end_frame
        {
            return Ok(None);
        }
        let start = fps
            .frame_ticks_floor(u64::from(start), sample_rate)
            .map_err(|error| error.to_string())?;
        let end = fps
            .frame_ticks_floor(u64::from(end), sample_rate)
            .map_err(|error| error.to_string())?;
        Ok((start < end).then_some(rve_scene::AudioSampleRange { start, end }))
    };
    let fade_in = range(
        scene_start,
        scene_start
            .checked_add(incoming)
            .ok_or("incoming transition overflow")?,
    )?;
    let fade_out = range(
        scene_end
            .checked_sub(outgoing)
            .ok_or("outgoing transition underflow")?,
        scene_end,
    )?;
    Ok((fade_in.is_some() || fade_out.is_some())
        .then_some(rve_scene::AudioTransition { fade_in, fade_out }))
}

fn track_from_link(
    link: &LinkedAudioTrack,
    start_frame: u64,
    end_frame: u64,
    playback_rate: Option<rve_scene::FrameRate>,
) -> rve_scene::AudioTrack {
    rve_scene::AudioTrack {
        id: link.id.clone(),
        asset: link.asset.clone(),
        start_frame,
        end_frame,
        source_start_sample: link.source_start_sample,
        source_end_sample: link.source_end_sample,
        playback_rate,
        transition: None,
        gain: link.gain,
        fade_in_samples: link.fade_in_samples,
        fade_out_samples: link.fade_out_samples,
        looped: false,
        channel_map: link.channel_map.clone(),
    }
}

fn nested_clip_window(
    composition: &Composition,
    root_layers: &[Value],
    duration_frames: u32,
    link: &LinkedAudioTrack,
) -> Result<(u64, u64, Option<rve_scene::FrameRate>), String> {
    if link.instance_path.len() > rve_scene::ResourceLimits::default().max_composition_depth {
        return Err("linked audio instance path exceeds composition depth budget".into());
    }
    // In each visual clock, local frame = root frame + shift. Signed arithmetic
    // permits playback offsets larger than the instance's root start.
    let mut shift = 0i128;
    let mut lo = 0i128;
    let mut hi = i128::from(duration_frames);
    let mut elements: Option<&[Element]> = None;
    let mut owner_duration = u64::from(duration_frames);
    for (depth, id) in link.instance_path.iter().enumerate() {
        let element = if let Some(elements) = elements {
            elements.iter().find(|element| element.id == *id)
        } else {
            composition
                .scenes
                .iter()
                .flat_map(|scene| &scene.elements)
                .find(|element| element.id == *id)
        }
        .ok_or_else(|| {
            format!(
                "linked audio `{}` has unknown instance `{id}` at depth {depth}",
                link.id
            )
        })?;
        if element.kind != "component" {
            return Err(format!(
                "linked audio `{}` path element `{id}` is not a component instance",
                link.id
            ));
        }
        let definition = element
            .component
            .as_ref()
            .and_then(|name| composition.components.iter().find(|item| item.id == *name))
            .ok_or_else(|| {
                format!(
                    "linked audio `{}` references missing component for `{id}`",
                    link.id
                )
            })?;
        let (start, end) = if depth == 0 {
            let layer = root_layers
                .iter()
                .find(|layer| layer.get("id").and_then(Value::as_str) == Some(id.as_str()))
                .ok_or("linked audio root instance was not compiled")?;
            (
                layer["start_frame"]
                    .as_u64()
                    .ok_or("root instance missing start")?,
                layer["end_frame"]
                    .as_u64()
                    .ok_or("root instance missing end")?,
            )
        } else {
            (
                u64::from(element.start_frame.unwrap_or(0)),
                element.end_frame.map(u64::from).unwrap_or(owner_duration),
            )
        };
        lo = lo.max(i128::from(start) - shift);
        hi = hi.min(i128::from(end) - shift);
        shift = shift
            .checked_sub(i128::from(start))
            .and_then(|value| {
                value.checked_add(i128::from(element.playback_start_frame.unwrap_or(0)))
            })
            .ok_or("linked audio component clock overflow")?;
        owner_duration = u64::from(definition.duration_frames);
        // Expired child compositions are transparent even if their parent remains active.
        lo = lo.max(-shift);
        hi = hi.min(i128::from(owner_duration) - shift);
        elements = Some(&definition.elements);
    }
    let clip = elements
        .and_then(|elements| elements.iter().find(|element| element.id == link.clip))
        .ok_or_else(|| {
            format!(
                "linked audio `{}` has unknown clip `{}` in its instance path",
                link.id, link.clip
            )
        })?;
    if clip.kind != "video_clip" {
        return Err(format!(
            "linked audio `{}` target `{}` is not a video clip",
            link.id, link.clip
        ));
    }
    let timing = clip
        .clip
        .as_ref()
        .ok_or("linked video clip has no timing")?;
    lo = lo.max(i128::from(clip.start_frame.unwrap_or(0)) - shift);
    hi = hi.min(i128::from(clip.end_frame.map(u64::from).unwrap_or(owner_duration)) - shift);
    if lo >= hi {
        return Err(format!(
            "linked audio `{}` clip is never active in the instance window",
            link.id
        ));
    }
    let playback_rate = timing
        .playback_rate
        .map(|rate| rve_scene::FrameRate {
            numerator: rate.numerator,
            denominator: rate.denominator,
        })
        .filter(|rate| rate.numerator != rate.denominator);
    Ok((
        u64::try_from(lo).map_err(|_| "linked audio start outside scene")?,
        u64::try_from(hi).map_err(|_| "linked audio end outside scene")?,
        playback_rate,
    ))
}
