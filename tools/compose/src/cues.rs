//! Named, frame-exact cue scheduling over the existing native motion tree.
//!
//! This is declarative placement, not a Motion Canvas coroutine runtime.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::{Film, schedule::Motion};

const MAX_CUES: usize = 4096;
const MAX_PLACEMENTS: usize = 4096;
const MAX_CUE_NAME_BYTES: usize = 128;

/// Absolute frame or an offset from another named cue, including forward references.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum CuePosition {
    Frame(u32),
    Relative { cue: String, offset: i64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cue {
    pub name: String,
    pub position: CuePosition,
}

/// The motion starts at the referenced cue's absolute frame.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CuePlacement {
    pub cue: String,
    pub motion: Motion,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CueSheet {
    pub cues: Vec<Cue>,
    pub placements: Vec<CuePlacement>,
}

/// Resolved cue positions and the complete schedule duration in frames.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedCueMotion {
    pub cue_frames: BTreeMap<String, u32>,
    pub motion: Motion,
    pub duration_frames: u32,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_CUE_NAME_BYTES
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

impl CueSheet {
    /// Rename a cue and all references without changing frame positions.
    pub fn renamed(mut self, old: &str, new: &str) -> Result<Self, String> {
        // Validate the original graph before making a potentially ambiguous edit.
        self.clone().resolve()?;
        if !valid_name(new) {
            return Err(format!("invalid cue name: {new}"));
        }
        if !self.cues.iter().any(|cue| cue.name == old) {
            return Err(format!("unknown cue: {old}"));
        }
        if old != new && self.cues.iter().any(|cue| cue.name == new) {
            return Err(format!("duplicate cue name: {new}"));
        }
        for cue in &mut self.cues {
            if cue.name == old {
                cue.name = new.to_owned();
            }
            if let CuePosition::Relative { cue: reference, .. } = &mut cue.position
                && reference.as_str() == old
            {
                *reference = new.to_owned();
            }
        }
        for placement in &mut self.placements {
            if placement.cue == old {
                placement.cue = new.to_owned();
            }
        }
        // The resulting schedule remains subject to the same cue and track limits.
        self.clone().resolve()?;
        Ok(self)
    }

    /// Shift the entire sheet by a signed number of frames while retaining cue dependencies.
    ///
    /// Relative offsets stay unchanged. The resulting sheet is resolved before it is
    /// returned, so out-of-range cues, placement overflows and conflicting motion fail
    /// without mutating any sheet held by the caller.
    pub fn shifted(mut self, offset: i64) -> Result<Self, String> {
        for cue in &mut self.cues {
            if let CuePosition::Frame(frame) = &mut cue.position {
                // Moving only absolute anchors preserves every relative dependency.
                *frame = i64::from(*frame)
                    .checked_add(offset)
                    .and_then(|value| u32::try_from(value).ok())
                    .ok_or_else(|| format!("cue {} is outside the frame range", cue.name))?;
            }
        }
        // Check relative frames and scheduled motion ends, not only absolute anchors.
        self.clone().resolve()?;
        Ok(self)
    }

    /// Resolve all cue dependencies and compile the placed motion trees.
    pub fn resolve(self) -> Result<ResolvedCueMotion, String> {
        if self.cues.len() > MAX_CUES || self.placements.len() > MAX_PLACEMENTS {
            return Err("cue sheet exceeds item limit".into());
        }
        let mut indices = BTreeMap::new();
        for (index, cue) in self.cues.iter().enumerate() {
            if !valid_name(&cue.name) || indices.insert(cue.name.clone(), index).is_some() {
                return Err(format!("invalid or duplicate cue name: {}", cue.name));
            }
        }
        let mut resolved = vec![None; self.cues.len()];
        let mut visiting = vec![false; self.cues.len()];
        for root in 0..self.cues.len() {
            if resolved[root].is_some() {
                continue;
            }
            let mut path = Vec::new();
            let mut cursor = root;
            loop {
                if resolved[cursor].is_some() {
                    break;
                }
                if visiting[cursor] {
                    return Err(format!(
                        "cue dependency cycle at {}",
                        self.cues[cursor].name
                    ));
                }
                visiting[cursor] = true;
                path.push(cursor);
                match &self.cues[cursor].position {
                    CuePosition::Frame(frame) => {
                        resolved[cursor] = Some(*frame);
                        break;
                    }
                    CuePosition::Relative { cue, .. } => {
                        cursor = *indices
                            .get(cue)
                            .ok_or_else(|| format!("unknown cue: {cue}"))?;
                    }
                }
            }
            while let Some(index) = path.pop() {
                visiting[index] = false;
                if resolved[index].is_some() {
                    continue;
                }
                if let CuePosition::Relative { cue, offset } = &self.cues[index].position {
                    let target = *indices
                        .get(cue)
                        .ok_or_else(|| format!("unknown cue: {cue}"))?;
                    let base = i64::from(resolved[target].ok_or("unresolved cue dependency")?);
                    // i64 checking prevents wrap and u32 admission keeps the scene clock portable.
                    let frame = base
                        .checked_add(*offset)
                        .and_then(|value| u32::try_from(value).ok())
                        .ok_or_else(|| {
                            format!("cue {} is outside the frame range", self.cues[index].name)
                        })?;
                    resolved[index] = Some(frame);
                }
            }
        }
        let cue_frames: BTreeMap<String, u32> = self
            .cues
            .iter()
            .enumerate()
            .map(|(index, cue)| Ok((cue.name.clone(), resolved[index].ok_or("unresolved cue")?)))
            .collect::<Result<_, String>>()?;
        let mut branches = Vec::with_capacity(self.placements.len());
        for placement in self.placements {
            let start = *cue_frames
                .get(&placement.cue)
                .ok_or_else(|| format!("unknown cue: {}", placement.cue))?;
            branches.push(Motion::sequence([Motion::Wait(start), placement.motion]));
        }
        let motion = Motion::parallel(branches);
        // The existing compiler rejects overlaps, discontinuities and oversized nested trees.
        let duration_frames = motion.compile()?.duration_frames;
        Ok(ResolvedCueMotion {
            cue_frames,
            motion,
            duration_frames,
        })
    }
}

impl Film {
    /// Attach a resolved cue sheet while retaining the existing layer/window checks.
    pub fn with_cues(self, cues: CueSheet) -> Result<(Self, BTreeMap<String, u32>), String> {
        let resolved = cues.resolve()?;
        if resolved
            .cue_frames
            .values()
            .any(|frame| *frame > self.duration_frames)
        {
            return Err("cue lies outside film duration".into());
        }
        let film = self.with_motion(&resolved.motion)?;
        Ok((film, resolved.cue_frames))
    }
}

// Layout is measured once against the project font. Playback needs no additional feature.
#[cfg(feature = "text-fit")]
pub struct CueList {
    pub id: String,
    pub font: String,
    pub origin: [f64; 2],
    pub width: f64,
    pub row_height: f64,
    pub sizes: [f64; 2],
    pub base: crate::Color,
    pub accent: crate::Color,
}

#[cfg(feature = "text-fit")]
impl Film {
    /// Keep rows stationary. Drive the marker, graphic and word colour from the same sample clock.
    pub fn spoken_list(
        mut self,
        root: &std::path::Path,
        style: CueList,
        rows: Vec<(std::ops::Range<u32>, Vec<crate::Layer>)>,
    ) -> Result<Self, String> {
        use crate::Layer;
        let [x, y] = style.origin;
        let [min, max] = style.sizes;
        let h = style.row_height;
        let w = style.width;
        let bar = h * 0.045;
        let inset = h * 0.2;
        if rows.is_empty()
            || rows.len() > 32
            || style.id.trim().is_empty()
            || self.camera.is_some()
            || ![x, y, h, w, min, max].iter().all(|v| v.is_finite())
            || x < 0.
            || y < 0.
            || min <= 0.
            || max < min
            || h <= 0.
            || w <= inset
            || x + w > f64::from(self.width)
            || y + h * rows.len() as f64 > f64::from(self.height)
        {
            return Err(
                "expected 1..=32 rows inside a flat viewport with positive type sizes".into(),
            );
        }
        let audio = self
            .audio
            .as_ref()
            .ok_or("spoken list requires word cues")?;
        if audio.sample_rate == 0 {
            return Err("zero cue sample rate".into());
        }
        let mut previous = 0;
        let mut windows = Vec::new();
        for (i, (range, _)) in rows.iter().enumerate() {
            if range.start < previous || range.start >= range.end {
                return Err(format!("unordered or empty cue range at row {i}"));
            }
            previous = range.end;
            let cues = audio
                .word_cues
                .get(range.start as usize..range.end as usize)
                .ok_or_else(|| format!("missing word at row {i}"))?;
            // First integer frame whose floor(sample clock) reaches the cue.
            let frame = |s: u64| {
                u32::try_from(
                    (u128::from(s) * u128::from(self.fps)).div_ceil(u128::from(audio.sample_rate)),
                )
                .map_err(|_| "cue time overflow")
            };
            let start = frame(cues[0].start_sample)?;
            let end = frame(cues[cues.len() - 1].end_sample)?;
            if start >= end || end > self.duration_frames {
                return Err(format!(
                    "row {i} occupies no whole sample or exceeds the film"
                ));
            }
            let label = cues
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let id = format!("{}-row-{i}", style.id);
            self.layers.push(
                Layer::text(
                    id,
                    label,
                    x + inset,
                    y + i as f64 * h,
                    max,
                    style.base,
                    &style.font,
                )
                .max_width(w - inset)
                .highlight_words(
                    range.start,
                    style.accent,
                    rve_scene::KaraokeMode::Step,
                ),
            );
            windows.push((start, end));
        }
        let scene = self.validated_scene()?;
        let mut renderer = rve_render::Renderer::new(&scene, root).map_err(|e| e.to_string())?;
        let first = self.layers.len() - rows.len();
        let offset = scene.layers.len() - rows.len();
        for (i, ((_, art), (start, end))) in rows.into_iter().zip(windows).enumerate() {
            let fit = renderer
                .fit_text_layout(&scene.layers[offset + i], h * 0.86, min, max, 16)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("row {i} does not fit at minimum {min}px"))?;
            let b = fit.layout.bounds;
            let layer = &mut self.layers[first + i];
            if let crate::Content::Text { size, .. } = &mut layer.content {
                *size = fit.font_size;
            }
            layer.x += fit.align_offset[0];
            layer.y += fit.align_offset[1] + (h - (b.bottom - b.top)) * 0.5;
            let marker = Layer::rect(
                format!("{}-marker-{i}", style.id),
                x,
                y + (i as f64 + 0.16) * h,
                bar,
                h * 0.68,
                style.accent,
            );
            self = self.cue(
                start,
                end,
                std::iter::once(marker).chain(art).collect(),
                vec![],
            )?;
        }
        self.validated_scene()?;
        Ok(self)
    }
}
