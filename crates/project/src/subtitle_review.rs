//! Review SRT cue timing and shape the text with the project's actual font.
use crate::{Project, ProjectError, subtitle_cues::parse_srt_cues};
use rve_render::{Backend, Renderer};
use rve_scene::Content;
use serde::Serialize;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Serialize)]
pub struct CueReview {
    pub number: usize,
    pub start_ms: u64,
    pub end_ms: u64,
    pub gap_before_ms: Option<u64>,
    pub graphemes_per_second: f64,
    pub authored_lines: usize,
    pub visual_lines: u32,
    pub layout_width_px: f64,
    pub findings: Vec<&'static str>,
}

pub fn review(
    project: &Project,
    srt: &[u8],
    layer_id: &str,
    max_cps: u32,
    max_lines: u32,
    lane_width: Option<f64>,
) -> Result<Vec<CueReview>, ProjectError> {
    let invalid = |s: &str| ProjectError::Invalid(s.into());
    if max_cps == 0 || max_lines == 0 {
        return Err(invalid("caption limits must be positive"));
    }
    let mut layer = project
        .scene
        .layers
        .iter()
        .find(|l| l.id == layer_id)
        .ok_or_else(|| invalid("caption template layer was not found at the scene root"))?
        .clone();
    let Content::Text { max_width, .. } = &mut layer.content else {
        return Err(invalid("caption template must be a text layer"));
    };
    if let Some(w) = lane_width {
        if !w.is_finite() || w <= 0.0 || w > f64::from(project.scene.width) {
            return Err(invalid("caption lane width must fit the scene canvas"));
        }
        *max_width = w;
    }
    let width = *max_width;
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
    let fps = project.scene.fps;
    let mut previous = None;
    // A 1 kHz clock preserves the exact millisecond timestamps in the sidecar.
    let cues = parse_srt_cues(srt, 1000)?;
    let mut result = Vec::with_capacity(cues.len());
    for (i, cue) in cues.into_iter().enumerate() {
        let duration = cue.end_sample - cue.start_sample;
        let authored_lines = cue.text.lines().count();
        // A displayed line break is a single separator for reading-speed purposes.
        let count = cue
            .text
            .lines()
            .map(|line| line.graphemes(true).count())
            .sum::<usize>()
            + authored_lines
            - 1;
        let Content::Text { text, .. } = &mut layer.content else {
            unreachable!()
        };
        *text = cue.text;
        let layout = renderer
            .measure_text_layout(&layer)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        let extent = layout.bounds.right - layout.bounds.left;
        let mut findings = Vec::new();
        if count as u128 * 1000 > u128::from(duration) * u128::from(max_cps) {
            findings.push("reading_speed");
        }
        if layout.visual_lines as usize > authored_lines {
            findings.push("auto_wrap");
        }
        if layout.visual_lines > max_lines {
            findings.push("line_count");
        }
        if extent > width {
            findings.push("width");
        }
        if u128::from(cue.end_sample) * u128::from(fps.numerator)
            > u128::from(project.scene.duration_frames) * u128::from(fps.denominator) * 1000
        {
            findings.push("outside_scene");
        }
        result.push(CueReview {
            number: i + 1,
            start_ms: cue.start_sample,
            end_ms: cue.end_sample,
            gap_before_ms: previous.map(|end| cue.start_sample - end),
            graphemes_per_second: count as f64 * 1000.0 / duration as f64,
            authored_lines,
            visual_lines: layout.visual_lines,
            layout_width_px: extent,
            findings,
        });
        previous = Some(cue.end_sample);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphemes_gaps_and_authored_breaks_follow_the_sidecar_clock() {
        let scene = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/portrait-recipes/orbit.scene.json");
        let project = Project::open(&scene).unwrap();
        // The Turkish dotted I consists of two scalars but one visible grapheme.
        let srt = "1\n00:00:00,000 --> 00:00:00,500\nI\u{307}\n\n2\n00:00:09,500 --> 00:00:10,001\nİki\nkişi\n";
        let cues = review(&project, srt.as_bytes(), "r.orbit.eyebrow", 2, 1, None).unwrap();
        assert_eq!(cues[0].graphemes_per_second, 2.0);
        assert!(cues[0].findings.is_empty());
        assert_eq!(cues[1].gap_before_ms, Some(9000));
        assert_eq!(cues[1].authored_lines, 2);
        assert_eq!(
            cues[1].findings,
            ["reading_speed", "line_count", "outside_scene"]
        );
    }
}
