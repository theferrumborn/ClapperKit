//! Inspect an authored shot-by-shot staging plan on the selected episode clock.
use clap::Args;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, error::Error, path::PathBuf};

#[derive(Args)]
pub struct StagingReview {
    /// Selected short plan containing the cast and shot order.
    pub plan: PathBuf,
    /// Authored staging manifest with normalized screen-space coordinates.
    pub staging: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    shots: Vec<Shot>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shot {
    id: String,
    camera: Camera,
    characters: Vec<Character>,
    #[serde(default)]
    protected_regions: Vec<Region>,
    #[serde(default)]
    subjects: Vec<Subject>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Camera {
    start: String,
    end: String,
    movement: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Character {
    id: String,
    entry: Point,
    exit: Point,
    gaze: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    x: f64,
    y: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Region {
    id: String,
    bounds: Rect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Subject {
    id: String,
    phase: Phase,
    bounds: Rect,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Start,
    Middle,
    End,
}

fn text_ok(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}

fn point_ok(point: &Point) -> bool {
    (0.0..=1.0).contains(&point.x) && (0.0..=1.0).contains(&point.y)
}

fn rect_ok(rect: &Rect) -> bool {
    rect.x >= 0.0
        && rect.y >= 0.0
        && rect.width > 0.0
        && rect.height > 0.0
        && rect.x + rect.width <= 1.0
        && rect.y + rect.height <= 1.0
}

fn overlap(a: &Rect, b: &Rect) -> bool {
    // Touching edges leave no shared area and do not obscure the subject.
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

pub fn run(args: StagingReview) -> Result<Value, Box<dyn Error>> {
    let (plan, _) = crate::short_plan::checked_sequence(&args.plan)?;
    let cast: BTreeSet<_> = plan["cast"]
        .as_array()
        .ok_or("plan has no cast")?
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    let planned = plan["shots"].as_array().ok_or("plan has no shots")?;
    let manifest: Manifest =
        serde_json::from_slice(&crate::read_bounded_file(&args.staging, 1024 * 1024)?)?;
    if manifest.version != 1 || manifest.shots.len() != planned.len() {
        return Err("staging needs version 1 and exactly one entry per selected shot".into());
    }
    let mut reports = Vec::new();
    let mut frame = 0_u64;
    let mut comparison_budget = 65536_usize;
    for (shot, planned_shot) in manifest.shots.iter().zip(planned) {
        if Some(shot.id.as_str()) != planned_shot["id"].as_str() {
            return Err("staging shots must follow selected plan order".into());
        }
        if !text_ok(&shot.camera.start)
            || !text_ok(&shot.camera.end)
            || !text_ok(&shot.camera.movement)
        {
            return Err(format!("shot {} needs camera start, end and movement", shot.id).into());
        }
        let mut characters = BTreeSet::new();
        for character in &shot.characters {
            if !cast.contains(character.id.as_str())
                || !characters.insert(character.id.as_str())
                || !point_ok(&character.entry)
                || !point_ok(&character.exit)
                || !text_ok(&character.gaze)
            {
                return Err(format!(
                    "shot {} has an invalid character, position or gaze",
                    shot.id
                )
                .into());
            }
        }
        let mut regions = BTreeSet::new();
        for region in &shot.protected_regions {
            if !text_ok(&region.id)
                || !regions.insert(region.id.as_str())
                || !rect_ok(&region.bounds)
            {
                return Err(format!("shot {} has an invalid protected region", shot.id).into());
            }
        }
        // Bound the cross-product of declared subjects and regions in the JSON report.
        comparison_budget = comparison_budget
            .checked_sub(
                shot.subjects
                    .len()
                    .saturating_mul(shot.protected_regions.len()),
            )
            .ok_or("staging exceeds 65536 subject-region comparisons")?;
        let mut conflicts = Vec::new();
        for subject in &shot.subjects {
            if !text_ok(&subject.id) || !rect_ok(&subject.bounds) {
                return Err(format!("shot {} has an invalid subject rectangle", shot.id).into());
            }
            for region in &shot.protected_regions {
                if overlap(&subject.bounds, &region.bounds) {
                    conflicts.push(
                        json!({"subject":subject.id,"phase":subject.phase,"region":region.id}),
                    );
                }
            }
        }
        let duration = planned_shot["duration_frames"]
            .as_u64()
            .ok_or("shot has no duration")?;
        let end = frame.checked_add(duration).ok_or("shot clock overflow")?;
        // Preview-sheet reads source frames; an episode cut may use a nonzero in-point.
        let source_start = planned_shot["start_frame"]
            .as_u64()
            .ok_or("missing shot in-point")?;
        let offsets = [0, (duration - 1) / 2, duration - 1];
        reports.push(json!({"shot":shot.id,"start_frame":frame,"end_frame":end,
            "characters":characters,"overlaps":conflicts,"scene":planned_shot["scene"],
            "preview_source_frames":offsets.map(|offset|source_start+offset),
            "preview_episode_frames":offsets.map(|offset|frame+offset)}));
        frame = end;
    }
    Ok(
        json!({"version":1,"shots":reports,"scope":"Checks authored screen-space positions and rectangles; inspect rendered frames for actual visibility, motion and continuity."}),
    )
}
