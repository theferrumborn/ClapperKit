//! Pure-Rust YouTube pre-production & packaging toolkit (`rve yt-package`),
//! inspired by `youtube-agent-skill`:
//! - Paired title + thumbnail text linter (truncation, duplication, word budget, vagueness)
//! - 5-axis 3-second spoken hook scorer
//! - YouTube-validated chapter generator from `motion.json` scenes
//! - SRT transcript dead-air & filler Edit Decision List (EDL) analyzer

use clap::Args;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::path::PathBuf;

const MAX_INPUT_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Args)]
pub(crate) struct YtPackage {
    /// Video title to lint (optionally paired with --thumbnail).
    #[arg(long)]
    pub(crate) title: Option<String>,
    /// Text placed on the thumbnail/poster to lint against --title for duplication and readability.
    #[arg(long)]
    pub(crate) thumbnail: Option<String>,
    /// Opening spoken hook line (first ~3 seconds) to score on a 5-axis 0..=100 panel.
    #[arg(long)]
    pub(crate) hook: Option<String>,
    /// Path to a `motion.json` document whose scenes are converted into validated YouTube chapters.
    #[arg(long)]
    pub(crate) motion: Option<PathBuf>,
    /// Path to a UTF-8 `.srt` transcript to analyze for dead-air gaps and filler cues (EDL).
    #[arg(long)]
    pub(crate) srt: Option<PathBuf>,
    /// Minimum silence gap in milliseconds flagged as dead air in `--srt` (default 1200).
    #[arg(long, default_value_t = 1200)]
    pub(crate) dead_air_ms: u64,
}

pub(crate) fn run(args: YtPackage) -> Result<Value, Box<dyn Error>> {
    if args.title.is_none()
        && args.thumbnail.is_none()
        && args.hook.is_none()
        && args.motion.is_none()
        && args.srt.is_none()
    {
        return Err(
            "provide at least one of --title, --thumbnail, --hook, --motion, or --srt".into(),
        );
    }

    let mut report = serde_json::Map::new();
    report.insert("status".into(), json!("ok"));

    if args.title.is_some() || args.thumbnail.is_some() {
        report.insert(
            "package_lint".into(),
            lint_title_and_thumbnail(args.title.as_deref(), args.thumbnail.as_deref()),
        );
    }
    if let Some(hook) = args.hook.as_deref() {
        report.insert("hook_score".into(), score_hook(hook));
    }
    if let Some(motion_path) = args.motion.as_ref() {
        let meta = fs::metadata(motion_path)?;
        if meta.len() > MAX_INPUT_BYTES {
            return Err(format!("motion file exceeds {MAX_INPUT_BYTES} bytes").into());
        }
        let raw = fs::read_to_string(motion_path)?;
        let doc: Value = serde_json::from_str(&raw)?;
        report.insert("chapters".into(), chapters_from_motion(&doc)?);
    }
    if let Some(srt_path) = args.srt.as_ref() {
        let meta = fs::metadata(srt_path)?;
        if meta.len() > MAX_INPUT_BYTES {
            return Err(format!("SRT file exceeds {MAX_INPUT_BYTES} bytes").into());
        }
        let raw = fs::read_to_string(srt_path)?;
        report.insert("srt_edl".into(), analyze_srt_edl(&raw, args.dead_air_ms));
    }

    Ok(Value::Object(report))
}

fn content_words(text: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "the", "a", "an", "and", "or", "of", "to", "in", "on", "for", "with", "is", "it", "this",
        "that", "my", "your", "i", "we", "you", "be", "at", "by", "from", "as", "ve", "bir", "bu",
        "ile", "için", "de", "da", "mi", "mı",
    ];
    let stop: HashSet<&str> = STOP.iter().copied().collect();
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.chars().count() >= 2 && !stop.contains(w.as_str()))
        .collect()
}

pub(crate) fn lint_title_and_thumbnail(title: Option<&str>, thumbnail: Option<&str>) -> Value {
    let mut issues: Vec<Value> = Vec::new();
    let mut score: i32 = 100;

    if let Some(t) = title {
        let trimmed = t.trim();
        let chars = trimmed.chars().count();
        if trimmed.is_empty() {
            issues.push(
                json!({"severity": "error", "code": "empty_title", "message": "title is empty"}),
            );
            score -= 40;
        } else if chars > 70 {
            issues.push(json!({
                "severity": "error",
                "code": "title_truncated",
                "message": format!("title is {chars} chars (>70); it will truncate on desktop and mobile")
            }));
            score -= 20;
        } else if chars > 60 {
            issues.push(json!({
                "severity": "warning",
                "code": "title_mobile_truncation",
                "message": format!("title is {chars} chars (>60); mobile feeds may clip the ending")
            }));
            score -= 10;
        }
        let lower = trimmed.to_lowercase();
        for vague in [
            "video about",
            "my thoughts on",
            "everything you need to know",
            "talking about",
            "bu videoda",
            "hakkında düşüncelerim",
        ] {
            if lower.contains(vague) {
                issues.push(json!({
                    "severity": "warning",
                    "code": "vague_title_phrase",
                    "message": format!("title contains generic filler phrase `{vague}`")
                }));
                score -= 10;
                break;
            }
        }
    }

    if let Some(th) = thumbnail {
        let trimmed = th.trim();
        let words: Vec<&str> = trimmed.split_whitespace().collect();
        if words.len() > 4 {
            issues.push(json!({
                "severity": "warning",
                "code": "thumbnail_too_many_words",
                "message": format!("thumbnail has {} words (target <= 4 words for 360px phone legibility)", words.len())
            }));
            score -= 15;
        }
    }

    let mut overlap_ratio = 0.0_f64;
    if let (Some(t), Some(th)) = (title, thumbnail) {
        let title_set: HashSet<String> = content_words(t).into_iter().collect();
        let thumb_words = content_words(th);
        if !thumb_words.is_empty() {
            let shared = thumb_words
                .iter()
                .filter(|w| title_set.contains(*w))
                .count();
            overlap_ratio = shared as f64 / thumb_words.len() as f64;
            if overlap_ratio >= 0.5 {
                issues.push(json!({
                    "severity": "warning",
                    "code": "title_thumbnail_duplication",
                    "message": format!(
                        "{:.0}% of thumbnail content words repeat the title; use the thumbnail for a complementary visual angle",
                        overlap_ratio * 100.0
                    )
                }));
                score -= 20;
            }
        }
    }

    json!({
        "score": score.clamp(0, 100),
        "title_chars": title.map(|t| t.trim().chars().count()),
        "thumbnail_words": thumbnail.map(|t| t.split_whitespace().count()),
        "duplication_ratio": (overlap_ratio * 1000.0).round() / 1000.0,
        "issues": issues,
    })
}

pub(crate) fn score_hook(hook: &str) -> Value {
    let trimmed = hook.trim();
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    let word_count = words.len();
    let lower = trimmed.to_lowercase();

    // 1. Brevity (ideal 3-second spoken opening: 8..=22 words).
    let brevity = if (8..=22).contains(&word_count) {
        20
    } else if (5..=28).contains(&word_count) {
        14
    } else if word_count > 0 {
        6
    } else {
        0
    };

    // 2. Specificity (digits, metrics, quoted terms, or concrete multi-char tokens).
    let has_number = trimmed.chars().any(|c| c.is_ascii_digit());
    let has_specific_mark = trimmed.contains('%')
        || trimmed.contains('$')
        || trimmed.contains('x')
        || trimmed.contains("ms")
        || trimmed.contains("fps");
    let specificity = if has_number && has_specific_mark {
        20
    } else if has_number || content_words(trimmed).len() >= 4 {
        16
    } else if word_count > 0 {
        8
    } else {
        0
    };

    // 3. Tension / curiosity / contrast.
    let tension_markers = [
        "?", "but", "yet", "instead", "never", "stop", "why", "how", "secret", "mistake", "broken",
        "actually", "ama", "neden", "nasıl", "hiç", "aslında", "hata", "gerçek",
    ];
    let has_tension = tension_markers.iter().any(|m| lower.contains(m));
    let tension = if has_tension { 20 } else { 10 };

    // 4. Active opening (zero throat-clearing).
    let throat_clearers = [
        "hey guys",
        "hello everyone",
        "welcome back",
        "in this video",
        "today we are going to",
        "so basically",
        "merhaba arkadaşlar",
        "kanalıma hoş geldiniz",
        "bu videoda",
        "bugün sizlerle",
    ];
    let matched_filler = throat_clearers.iter().find(|p| lower.starts_with(**p));
    let active_opening = if matched_filler.is_some() { 0 } else { 20 };

    // 5. Clarity (1..=2 tight sentences).
    let sentence_breaks = trimmed
        .chars()
        .filter(|&c| c == '.' || c == '!' || c == '?')
        .count();
    let clarity = if word_count == 0 {
        0
    } else if sentence_breaks <= 2 && word_count <= 26 {
        20
    } else {
        12
    };

    let total = brevity + specificity + tension + active_opening + clarity;
    let mut notes: Vec<String> = Vec::new();
    if let Some(p) = matched_filler {
        notes.push(format!(
            "Cut throat-clearing opening `{p}` — start directly on the conflict or visual claim."
        ));
    }
    if word_count > 22 {
        notes.push(format!(
            "Hook is {word_count} words (~{:.1}s spoken); trim to <= 22 words for a 3-second lock.",
            word_count as f64 / 2.8
        ));
    }
    if !has_tension {
        notes.push(
            "Add a contrast, question, or concrete stakes word (why/but/instead/mistake) to open a curiosity gap."
                .into(),
        );
    }

    json!({
        "total": total,
        "word_count": word_count,
        "estimated_spoken_seconds": ((word_count as f64 / 2.8) * 10.0).round() / 10.0,
        "axes": {
            "brevity": brevity,
            "specificity": specificity,
            "tension": tension,
            "active_opening": active_opening,
            "clarity": clarity,
        },
        "notes": notes,
    })
}

fn format_yt_timestamp(seconds: u64) -> String {
    let h = seconds / 3600;
    let m = (seconds % 3600) / 60;
    let s = seconds % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub(crate) fn chapters_from_motion(doc: &Value) -> Result<Value, Box<dyn Error>> {
    let fps = doc
        .get("fps")
        .and_then(Value::as_f64)
        .filter(|&v| v.is_finite() && v > 0.0)
        .unwrap_or(30.0);
    let scenes = doc
        .get("scenes")
        .and_then(Value::as_array)
        .ok_or("motion document is missing a `scenes` array")?;

    let mut entries: Vec<(u64, String, u64)> = Vec::new();
    let mut cursor_frames = 0_u64;
    for (idx, scene) in scenes.iter().enumerate() {
        let dur_frames = scene
            .get("duration_frames")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let label = scene
            .get("title")
            .or_else(|| scene.get("name"))
            .or_else(|| scene.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.replace(['_', '-'], " "))
            .unwrap_or_else(|| format!("Chapter {}", idx + 1));
        let start_sec = (cursor_frames as f64 / fps).round() as u64;
        let dur_sec = (dur_frames as f64 / fps).round() as u64;
        entries.push((start_sec, label, dur_sec));
        cursor_frames = cursor_frames.saturating_add(dur_frames);
    }

    let mut validation_issues: Vec<String> = Vec::new();
    if entries.len() < 3 {
        validation_issues.push(format!(
            "YouTube requires at least 3 chapters to render chapter bars (found {})",
            entries.len()
        ));
    }
    if entries.first().is_none_or(|(t, _, _)| *t != 0) {
        validation_issues.push("First chapter must start at 0:00".into());
    }
    for pair in entries.windows(2) {
        let gap = pair[1].0.saturating_sub(pair[0].0);
        if pair[1].0 <= pair[0].0 {
            validation_issues.push(format!(
                "Chapter `{}` timestamp is not strictly ascending after `{}`",
                pair[1].1, pair[0].1
            ));
        } else if gap < 10 {
            validation_issues.push(format!(
                "Chapter `{}` is {gap}s long (YouTube requires >= 10s per chapter)",
                pair[0].1
            ));
        }
    }
    if let Some((_, last_label, last_dur)) = entries.last()
        && *last_dur < 10
    {
        validation_issues.push(format!(
            "Final chapter `{last_label}` is {last_dur}s long (YouTube requires >= 10s)"
        ));
    }

    let lines: Vec<String> = entries
        .iter()
        .map(|(sec, label, _)| format!("{} {label}", format_yt_timestamp(*sec)))
        .collect();

    Ok(json!({
        "youtube_valid": validation_issues.is_empty(),
        "chapter_count": entries.len(),
        "total_duration_seconds": (cursor_frames as f64 / fps).round() as u64,
        "text": lines.join("\n"),
        "lines": lines,
        "issues": validation_issues,
    }))
}

fn parse_srt_time_ms(token: &str) -> Option<u64> {
    let token = token.trim().replace(',', ".");
    let mut parts = token.split(':');
    let h: u64 = parts.next()?.parse().ok()?;
    let m: u64 = parts.next()?.parse().ok()?;
    let sec_part = parts.next()?;
    let (s_str, ms_str) = sec_part.split_once('.').unwrap_or((sec_part, "0"));
    let s: u64 = s_str.parse().ok()?;
    let ms: u64 = ms_str.get(..3).unwrap_or(ms_str).parse().ok()?;
    Some(h * 3_600_000 + m * 60_000 + s * 1_000 + ms)
}

pub(crate) fn analyze_srt_edl(srt: &str, dead_air_ms: u64) -> Value {
    let mut cues: Vec<(u64, u64, String)> = Vec::new();
    let normalized = srt.replace("\r\n", "\n");
    for block in normalized.split("\n\n") {
        let lines: Vec<&str> = block
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let Some(arrow_pos) = lines.iter().position(|l| l.contains("-->")) else {
            continue;
        };
        let Some((lhs, rhs)) = lines[arrow_pos].split_once("-->") else {
            continue;
        };
        let (Some(start_ms), Some(end_ms)) = (parse_srt_time_ms(lhs), parse_srt_time_ms(rhs))
        else {
            continue;
        };
        let text = lines[arrow_pos + 1..].join(" ");
        cues.push((start_ms, end_ms, text));
    }

    let mut dead_air: Vec<Value> = Vec::new();
    for pair in cues.windows(2) {
        let gap = pair[1].0.saturating_sub(pair[0].1);
        if gap >= dead_air_ms {
            dead_air.push(json!({
                "start_ms": pair[0].1,
                "end_ms": pair[1].0,
                "gap_ms": gap,
                "after": pair[0].2,
                "before": pair[1].2,
            }));
        }
    }

    const FILLERS: &[&str] = &["um", "uh", "erm", "like,", "you know", "yani", "şey", "eee"];
    let mut filler_hits: Vec<Value> = Vec::new();
    for (start_ms, end_ms, text) in &cues {
        let lower = text.to_lowercase();
        let found: Vec<&str> = FILLERS
            .iter()
            .copied()
            .filter(|f| {
                lower
                    .split(|c: char| !c.is_alphanumeric() && c != ',')
                    .any(|tok| tok == *f)
                    || (f.contains(' ') && lower.contains(*f))
            })
            .collect();
        if !found.is_empty() {
            filler_hits.push(json!({
                "start_ms": start_ms,
                "end_ms": end_ms,
                "fillers": found,
                "text": text,
            }));
        }
    }

    let total_dead_air_ms: u64 = dead_air.iter().filter_map(|g| g["gap_ms"].as_u64()).sum();
    json!({
        "cue_count": cues.len(),
        "dead_air_threshold_ms": dead_air_ms,
        "dead_air_cuts": dead_air,
        "total_dead_air_ms": total_dead_air_ms,
        "filler_cues": filler_hits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_thumbnail_linter_catches_duplication_and_truncation() {
        let dup = lint_title_and_thumbnail(
            Some(
                "How I Built a Fast Rust Video Engine From Scratch in 2026 With Zero Dependencies",
            ),
            Some("Fast Rust Video Engine"),
        );
        let codes: Vec<&str> = dup["issues"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|i| i["code"].as_str())
            .collect();
        assert!(codes.contains(&"title_truncated"));
        assert!(codes.contains(&"title_thumbnail_duplication"));

        let clean = lint_title_and_thumbnail(
            Some("I Replaced FFmpeg With Pure Safe Rust"),
            Some("4x Faster"),
        );
        assert_eq!(clean["score"], 100);
        assert!(clean["issues"].as_array().unwrap().is_empty());
    }

    #[test]
    fn hook_scorer_penalizes_throat_clearing_and_rewards_specific_tension() {
        let weak = score_hook(
            "Hey guys welcome back to my channel, in this video we are going to talk about rendering.",
        );
        let strong = score_hook(
            "Every 3D frame stalled our GPU for 14ms until we deleted one single line of Rust — why?",
        );
        assert!(
            strong["total"].as_u64().unwrap() > weak["total"].as_u64().unwrap() + 25,
            "strong={strong} weak={weak}"
        );
    }

    #[test]
    fn chapters_from_motion_validates_youtube_rules() {
        let motion = json!({
            "fps": 30,
            "scenes": [
                {"id": "hook_intro", "duration_frames": 360},
                {"id": "architecture_deep_dive", "duration_frames": 600},
                {"id": "benchmarks_and_takeaways", "duration_frames": 450}
            ]
        });
        let ch = chapters_from_motion(&motion).unwrap();
        assert_eq!(ch["youtube_valid"], true);
        assert_eq!(ch["chapter_count"], 3);
        assert!(ch["text"].as_str().unwrap().starts_with("0:00 hook intro"));
    }

    #[test]
    fn srt_edl_detects_dead_air_and_fillers() {
        let srt = "1\n00:00:00,000 --> 00:00:02,000\nUm let's start here.\n\n2\n00:00:04,500 --> 00:00:06,000\nNow look at the chart.\n";
        let edl = analyze_srt_edl(srt, 1200);
        assert_eq!(edl["cue_count"], 2);
        assert_eq!(edl["dead_air_cuts"].as_array().unwrap().len(), 1);
        assert_eq!(edl["dead_air_cuts"][0]["gap_ms"], 2500);
        assert_eq!(edl["filler_cues"].as_array().unwrap().len(), 1);
    }
}
