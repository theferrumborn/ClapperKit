//! Transactional, in-memory edits for named Canvas motion bindings.
//!
//! Paths, publication and asset capture remain the caller's responsibility.
//! Draw names and the command fingerprint must be refreshed after source edits.

use crate::canvas_scene::{CanvasDocument, CanvasNamedMotion, commands_hash, compile_document};

/// Canvas setup edits keep animation keyframes in their authored frame numbers.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CanvasSetupEdit {
    pub name: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps_numerator: Option<u32>,
    pub fps_denominator: Option<u32>,
    pub duration_frames: Option<u64>,
    pub background: Option<[f32; 4]>,
}

/// Update scene setup transactionally while retaining command and animation content.
pub fn edit_setup(
    document: &CanvasDocument,
    edit: &CanvasSetupEdit,
    expected_commands_hash: &str,
) -> Result<CanvasDocument, String> {
    check_source(document, expected_commands_hash)?;
    let mut result = document.clone();
    if let Some(name) = &edit.name {
        result.name = name.clone();
    }
    if let Some(width) = edit.width {
        result.width = width;
    }
    if let Some(height) = edit.height {
        result.height = height;
    }
    if let Some(numerator) = edit.fps_numerator {
        result.fps_numerator = numerator;
    }
    if let Some(denominator) = edit.fps_denominator {
        result.fps_denominator = denominator;
    }
    if let Some(duration) = edit.duration_frames {
        result.duration_frames = duration;
    }
    if let Some(background) = edit.background {
        result.background = background;
    }
    // Existing frame numbers are not rescaled when FPS changes.
    compile_document(&result)?;
    Ok(result)
}

fn check_source(document: &CanvasDocument, expected_commands_hash: &str) -> Result<(), String> {
    // A caller must bind edits to the exact commands it inspected, not a stale draw ordinal.
    let actual = commands_hash(&document.commands)?;
    if actual != expected_commands_hash {
        return Err("canvas commands changed since the motion edit was prepared".into());
    }
    compile_document(document)?;
    Ok(())
}

/// Insert or replace one named motion in a new document; the input is untouched on error.
pub fn upsert_named_motion(
    document: &CanvasDocument,
    motion: CanvasNamedMotion,
    expected_commands_hash: &str,
) -> Result<CanvasDocument, String> {
    check_source(document, expected_commands_hash)?;
    let mut edited = document.clone();
    if let Some(existing) = edited
        .named_motions
        .iter_mut()
        .find(|item| item.draw_name == motion.draw_name)
    {
        *existing = motion;
    } else {
        edited.named_motions.push(motion);
    }
    // Compilation verifies that the named draw exists and does not collide with an indexed binding.
    compile_document(&edited)?;
    Ok(edited)
}

/// Remove an existing named motion in a new document; missing names are errors.
pub fn remove_named_motion(
    document: &CanvasDocument,
    draw_name: &str,
    expected_commands_hash: &str,
) -> Result<CanvasDocument, String> {
    check_source(document, expected_commands_hash)?;
    let index = document
        .named_motions
        .iter()
        .position(|item| item.draw_name == draw_name)
        .ok_or_else(|| format!("no named canvas motion for {draw_name}"))?;
    let mut edited = document.clone();
    edited.named_motions.remove(index);
    compile_document(&edited)?;
    Ok(edited)
}

/// Ordered edits are validated together before any new document is returned.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum CanvasMotionEdit {
    Upsert { motion: CanvasNamedMotion },
    Remove { draw_name: String },
}

/// Apply multiple edits atomically, allowing temporary intermediate conflicts.
pub fn edit_named_motions(
    document: &CanvasDocument,
    edits: &[CanvasMotionEdit],
    expected_commands_hash: &str,
) -> Result<CanvasDocument, String> {
    if edits.len() > 4096 {
        return Err("canvas motion edit limit exceeded".into());
    }
    check_source(document, expected_commands_hash)?;
    let mut result = document.clone();
    for edit in edits {
        match edit {
            CanvasMotionEdit::Upsert { motion } => {
                if let Some(existing) = result
                    .named_motions
                    .iter_mut()
                    .find(|item| item.draw_name == motion.draw_name)
                {
                    *existing = motion.clone();
                } else {
                    result.named_motions.push(motion.clone());
                }
            }
            CanvasMotionEdit::Remove { draw_name } => {
                let index = result
                    .named_motions
                    .iter()
                    .position(|item| item.draw_name == *draw_name)
                    .ok_or_else(|| format!("no named canvas motion for {draw_name}"))?;
                result.named_motions.remove(index);
            }
        }
    }
    // Validate the final state once so a batch is not rejected for intermediate states.
    compile_document(&result)?;
    Ok(result)
}
