//! Inspect contiguous authored shot segments on the selected episode clock.
use clap::Args;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, error::Error, path::PathBuf};

#[derive(Args)]
pub struct StoryboardSegments {
    /// Validated, selected short plan.
    pub plan: PathBuf,
    /// Version-1 storyboard segment descriptions.
    pub board: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Board {
    version: u32,
    segments: Vec<Segment>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Segment {
    id: String,
    location: String,
    shots: Vec<Shot>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shot {
    id: String,
    purpose: Purpose,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Purpose {
    Action,
    Reaction,
    Detail,
    Establishing,
    Dialogue,
}

fn valid_text(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}

pub fn run(args: StoryboardSegments) -> Result<Value, Box<dyn Error>> {
    let (document, fps) = crate::short_plan::checked_sequence(&args.plan)?;
    let plan_shots = document["shots"].as_array().ok_or("plan has no shots")?;
    let board: Board =
        serde_json::from_slice(&crate::read_bounded_file(&args.board, 1024 * 1024)?)?;
    if board.version != 1 || board.segments.is_empty() || board.segments.len() > plan_shots.len() {
        return Err("board needs version 1 and one or more segments".into());
    }
    let mut ids = BTreeSet::new();
    let mut index = 0_usize;
    let mut frame = 0_u64;
    let mut segments = Vec::new();
    for segment in board.segments {
        if !valid_text(&segment.id)
            || !valid_text(&segment.location)
            || !ids.insert(segment.id.clone())
            || segment.shots.is_empty()
        {
            return Err("segment IDs must be unique and segments need a location and shots".into());
        }
        let start = frame;
        let count = segment.shots.len();
        let mut shots = Vec::new();
        for shot in segment.shots {
            let source = plan_shots
                .get(index)
                .ok_or("board has more shots than the plan")?;
            let expected = source["id"].as_str().ok_or("shot ID missing")?;
            if shot.id != expected {
                return Err(format!(
                    "expected shot {expected} at board position {}, got {}",
                    index + 1,
                    shot.id
                )
                .into());
            }
            let duration = source["duration_frames"]
                .as_u64()
                .ok_or("shot duration missing")?;
            let end = frame.checked_add(duration).ok_or("frame clock overflow")?;
            let purpose = match shot.purpose {
                Purpose::Action => "action",
                Purpose::Reaction => "reaction",
                Purpose::Detail => "detail",
                Purpose::Establishing => "establishing",
                Purpose::Dialogue => "dialogue",
            };
            shots.push(json!({"id":shot.id,"purpose":purpose,"start_frame":frame,"end_frame":end}));
            index += 1;
            frame = end;
        }
        // Recommendations mirror the source's storyboard practice without constraining edits.
        let seconds =
            (frame - start) as f64 * f64::from(fps.denominator) / f64::from(fps.numerator);
        let mut notes = Vec::new();
        if !(8.0..=15.0).contains(&seconds) {
            notes.push("Segment duration is outside the reference range of 8–15 seconds.");
        }
        if !(2..=4).contains(&count) {
            notes.push("Segment shot count is outside the reference range of 2–4.");
        }
        segments.push(json!({"id":segment.id,"location":segment.location,"start_frame":start,"end_frame":frame,"duration_seconds":seconds,"shots":shots,"notes":notes}));
    }
    if index != plan_shots.len() {
        return Err(format!(
            "board omits {} trailing plan shots",
            plan_shots.len() - index
        )
        .into());
    }
    Ok(
        json!({"fps":fps,"duration_frames":frame,"segments":segments,
        "scope":"Authored location and shot roles on the selected plan clock; location continuity requires editorial review."}),
    )
}
