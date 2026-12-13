//! Deterministic continuous-camera and beat continuity probe for native scenes.

use rve_scene::{Scene, Transform};
use serde::Serialize;
use std::collections::BTreeSet;

/// Upper bound on frames analyzed in one probe invocation.
pub const MAX_PROBE_FRAMES: u64 = 36_000;

/// Thresholds controlling what constitutes a discontinuity or static hold.
#[derive(Debug, Clone, Copy)]
pub struct CameraProbeOptions {
    /// Maximum single-frame camera translation (pixels/units) before flagging a jump.
    pub max_jump_px: f64,
    /// Maximum single-frame camera zoom ratio (`> 1.0`) before flagging a jump.
    pub max_zoom_ratio: f64,
    /// Maximum consecutive static frames before flagging a dead hold.
    pub max_static_frames: u64,
}

impl Default for CameraProbeOptions {
    fn default() -> Self {
        Self {
            max_jump_px: 180.0,
            max_zoom_ratio: 1.35,
            max_static_frames: 45,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ProbeFinding {
    pub kind: &'static str,
    pub frame: u64,
    pub end_frame: u64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CameraProbeReport {
    pub frames_analyzed: u64,
    pub truncated: bool,
    pub has_camera: bool,
    pub camera_travel_px: f64,
    pub max_frame_delta_px: f64,
    pub max_zoom_step_ratio: f64,
    pub max_static_hold_frames: u64,
    pub continuity_score: u32,
    pub passed: bool,
    pub findings: Vec<ProbeFinding>,
}

fn layer_visible(layer: &rve_scene::Layer, frame: u64, transform: &Transform) -> bool {
    if frame < layer.start_frame {
        return false;
    }
    if let Some(end) = layer.end_frame
        && frame >= end
    {
        return false;
    }
    transform.opacity > 1e-4
}

fn transform_changed(a: &Transform, b: &Transform) -> bool {
    (a.x - b.x).abs() > 1e-3
        || (a.y - b.y).abs() > 1e-3
        || (a.scale_x - b.scale_x).abs() > 1e-4
        || (a.scale_y - b.scale_y).abs() > 1e-4
        || (a.rotation_degrees - b.rotation_degrees).abs() > 1e-3
        || (a.opacity - b.opacity).abs() > 1e-4
}

/// Evaluate camera motion, layer turnover, and static holds across a scene.
pub fn probe_camera_continuity(scene: &Scene, options: CameraProbeOptions) -> CameraProbeReport {
    let frames = scene.duration_frames.min(MAX_PROBE_FRAMES);
    let truncated = scene.duration_frames > MAX_PROBE_FRAMES;
    let camera = scene.camera.as_ref();
    let has_camera = camera.is_some();

    let mut findings = Vec::new();
    let mut camera_travel_px = 0.0_f64;
    let mut max_frame_delta_px = 0.0_f64;
    let mut max_zoom_step_ratio = 1.0_f64;
    let mut max_static_hold_frames = 0_u64;

    let mut prev_cam: Option<([f64; 3], f64, f64)> = None;
    let mut prev_visible_ids: BTreeSet<usize> = BTreeSet::new();
    let mut prev_transforms: Vec<(usize, Transform)> = Vec::new();
    let mut static_run_start: Option<u64> = None;
    let mut empty_run_start: Option<u64> = None;

    for frame in 0..frames {
        let cam_pose = camera.map(|cam| cam.sample_pose(frame));
        let mut cam_moved = false;

        if let (Some((p0, z0, r0)), Some((p1, z1, r1))) = (prev_cam, cam_pose) {
            let dx = p1[0] - p0[0];
            let dy = p1[1] - p0[1];
            let dz = p1[2] - p0[2];
            let delta = (dx * dx + dy * dy + dz * dz).sqrt();
            camera_travel_px += delta;
            if delta > max_frame_delta_px {
                max_frame_delta_px = delta;
            }
            let zoom_ratio = if z0 > 0.0 && z1 > 0.0 {
                (z1 / z0).max(z0 / z1)
            } else {
                1.0
            };
            if zoom_ratio > max_zoom_step_ratio {
                max_zoom_step_ratio = zoom_ratio;
            }
            let roll_delta = (r1 - r0).abs();
            cam_moved = delta > 1e-3 || (zoom_ratio - 1.0).abs() > 1e-4 || roll_delta > 1e-3;

            if delta > options.max_jump_px {
                findings.push(ProbeFinding {
                    kind: "camera_jump",
                    frame,
                    end_frame: frame,
                    message: format!(
                        "camera jumped {delta:.1} px in one frame (threshold {:.1} px)",
                        options.max_jump_px
                    ),
                });
            }
            if zoom_ratio > options.max_zoom_ratio {
                findings.push(ProbeFinding {
                    kind: "camera_zoom_jump",
                    frame,
                    end_frame: frame,
                    message: format!(
                        "camera zoom ratio {zoom_ratio:.2}x in one frame (threshold {:.2}x)",
                        options.max_zoom_ratio
                    ),
                });
            }
        }

        let mut visible_ids = BTreeSet::new();
        let mut current_transforms = Vec::new();
        for (idx, layer) in scene.layers.iter().enumerate() {
            let local_frame = frame.saturating_sub(layer.start_frame);
            let transform = layer.evaluated_transform(local_frame);
            if layer_visible(layer, frame, &transform) {
                visible_ids.insert(idx);
                current_transforms.push((idx, transform));
            }
        }

        if visible_ids.is_empty() {
            empty_run_start.get_or_insert(frame);
        } else if let Some(start) = empty_run_start.take() {
            findings.push(ProbeFinding {
                kind: "empty_frames",
                frame: start,
                end_frame: frame - 1,
                message: format!("no visible layers from frame {start} through {}", frame - 1),
            });
        }

        if frame > 0 {
            // Detect abrupt slideshow-style scene swaps with no camera travel.
            let union_count = prev_visible_ids.union(&visible_ids).count();
            let shared_count = prev_visible_ids.intersection(&visible_ids).count();
            if union_count > 0 && !prev_visible_ids.is_empty() && !visible_ids.is_empty() {
                let turnover = 1.0 - (shared_count as f64 / union_count as f64);
                if turnover >= 0.80 && !cam_moved {
                    findings.push(ProbeFinding {
                        kind: "hard_cut_turnover",
                        frame,
                        end_frame: frame,
                        message: format!(
                            "{:.0}% of visible layers swapped on frame {frame} without camera motion",
                            turnover * 100.0
                        ),
                    });
                }
            }

            let layers_changed = prev_visible_ids != visible_ids
                || prev_transforms.len() != current_transforms.len()
                || prev_transforms
                    .iter()
                    .zip(&current_transforms)
                    .any(|((i0, t0), (i1, t1))| i0 != i1 || transform_changed(t0, t1));

            if !cam_moved && !layers_changed {
                static_run_start.get_or_insert(frame - 1);
            } else if let Some(start) = static_run_start.take() {
                let span = frame - start;
                max_static_hold_frames = max_static_hold_frames.max(span);
                if span > options.max_static_frames {
                    findings.push(ProbeFinding {
                        kind: "static_hold",
                        frame: start,
                        end_frame: frame - 1,
                        message: format!(
                            "static hold of {span} frames ({start}..{}) exceeds {} frames",
                            frame - 1,
                            options.max_static_frames
                        ),
                    });
                }
            }
        }

        prev_cam = cam_pose;
        prev_visible_ids = visible_ids;
        prev_transforms = current_transforms;
    }

    if let Some(start) = empty_run_start {
        findings.push(ProbeFinding {
            kind: "empty_frames",
            frame: start,
            end_frame: frames.saturating_sub(1),
            message: format!(
                "no visible layers from frame {start} through {}",
                frames.saturating_sub(1)
            ),
        });
    }
    if let Some(start) = static_run_start {
        let span = frames.saturating_sub(start);
        max_static_hold_frames = max_static_hold_frames.max(span);
        if span > options.max_static_frames {
            findings.push(ProbeFinding {
                kind: "static_hold",
                frame: start,
                end_frame: frames.saturating_sub(1),
                message: format!(
                    "static hold of {span} frames ({start}..{}) exceeds {} frames",
                    frames.saturating_sub(1),
                    options.max_static_frames
                ),
            });
        }
    }

    let mut penalty: u32 = 0;
    for finding in &findings {
        penalty = penalty.saturating_add(match finding.kind {
            "camera_jump" | "camera_zoom_jump" => 25,
            "hard_cut_turnover" => 20,
            "empty_frames" => 15,
            "static_hold" => 10,
            _ => 5,
        });
    }
    let continuity_score = 100u32.saturating_sub(penalty);
    let passed = findings.is_empty();

    CameraProbeReport {
        frames_analyzed: frames,
        truncated,
        has_camera,
        camera_travel_px,
        max_frame_delta_px,
        max_zoom_step_ratio,
        max_static_hold_frames,
        continuity_score,
        passed,
        findings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn smooth_onetake_camera_passes_with_perfect_score() {
        let scene: Scene = serde_json::from_value(json!({
            "schema_version": 6,
            "name": "smooth-onetake",
            "width": 640,
            "height": 360,
            "fps": {"numerator": 30, "denominator": 1},
            "duration_frames": 60,
            "background": [0.05, 0.05, 0.08, 1.0],
            "fonts": [],
            "camera": {
                "position": [320.0, 180.0, -500.0],
                "projection": {"type": "perspective", "focal_length_px": 500.0},
                "near": 10.0,
                "far": 4000.0,
                "zoom": 1.0,
                "animations": [{
                    "property": "x",
                    "keyframes": [
                        {"frame": 0, "value": 320.0},
                        {"frame": 59, "value": 920.0}
                    ]
                }]
            },
            "layers": [{
                "id": "card",
                "content": {"type": "rect", "width": 200.0, "height": 120.0, "radius": 8.0},
                "color": [1.0, 1.0, 1.0, 1.0],
                "transform": {"x": 220.0, "y": 120.0}
            }]
        }))
        .unwrap();
        let report = probe_camera_continuity(&scene, CameraProbeOptions::default());
        assert!(report.passed, "unexpected findings: {:?}", report.findings);
        assert_eq!(report.continuity_score, 100);
        assert!(report.camera_travel_px > 590.0);
    }

    #[test]
    fn slideshow_cut_and_camera_jump_are_detected() {
        let scene: Scene = serde_json::from_value(json!({
            "schema_version": 6,
            "name": "slideshow-jump",
            "width": 640,
            "height": 360,
            "fps": {"numerator": 30, "denominator": 1},
            "duration_frames": 60,
            "background": [0.05, 0.05, 0.08, 1.0],
            "fonts": [],
            "camera": {
                "position": [320.0, 180.0, -500.0],
                "projection": {"type": "perspective", "focal_length_px": 500.0},
                "near": 10.0,
                "far": 4000.0,
                "zoom": 1.0,
                "animations": [{
                    "property": "x",
                    "keyframes": [
                        {"frame": 0, "value": 320.0, "easing": {"type": "step"}},
                        {"frame": 30, "value": 900.0, "easing": {"type": "step"}}
                    ]
                }]
            },
            "layers": [
                {
                    "id": "slide-a",
                    "start_frame": 0,
                    "end_frame": 30,
                    "content": {"type": "rect", "width": 200.0, "height": 120.0, "radius": 0.0},
                    "color": [1.0, 0.2, 0.2, 1.0],
                    "transform": {"x": 100.0, "y": 100.0}
                },
                {
                    "id": "slide-b",
                    "start_frame": 30,
                    "end_frame": 60,
                    "content": {"type": "rect", "width": 200.0, "height": 120.0, "radius": 0.0},
                    "color": [0.2, 0.8, 1.0, 1.0],
                    "transform": {"x": 100.0, "y": 100.0}
                }
            ]
        }))
        .unwrap();
        let report = probe_camera_continuity(&scene, CameraProbeOptions::default());
        assert!(!report.passed);
        assert!(report.findings.iter().any(|f| f.kind == "camera_jump"));
        assert!(report.continuity_score < 100);
    }
}
