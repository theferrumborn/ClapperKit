//! Automated pre-delivery render QA gate (`rve qa-check`), combining pixel-level
//! inspection (`openfilm look` / `ffmpeg-skill` style) with persistence-aware
//! geometric layout and craft checks (`hyperframes check` style).
//!
//! Renders evenly spaced frames, re-renders a shuffled subset to prove pixel-exact seek
//! determinism, inspects for blank/flat/black frames, dead stretches, held sibling
//! `content_overlap`, `canvas_overflow`, and `text_below_floor`, and audits mixed scene
//! audio for clipping or dead silence.

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use clap::Args;
use rve_audio::AudioSource;
use rve_project::Project;
use rve_render::{Backend, Frame, Renderer};
use rve_scene::{Content, EvaluatedVisual, Layer, Scene};
use serde_json::{Value, json};

use crate::cli_args::BackendChoice;
mod surface;

#[derive(Args)]
pub(crate) struct QaCheck {
    /// Input scene JSON path.
    pub(crate) scene: PathBuf,
    /// Number of evenly spaced frames to render and inspect (2..=64).
    #[arg(long, default_value_t = 8, value_parser = clap::value_parser!(u32).range(2..=64))]
    pub(crate) samples: u32,
    /// Number of sampled frames to re-render in reversed order for determinism verification (0..=16).
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(0..=16))]
    pub(crate) determinism_samples: u32,
    /// Rendering backend used for QA frames (`auto`, `cpu`, `cinema`, or `gpu`).
    #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
    pub(crate) backend: BackendChoice,
    /// Optional directory where annotated red-box overview PNGs and zoomed per-finding crop PNGs are written for detected issues.
    #[arg(long)]
    pub(crate) snapshots: Option<PathBuf>,
    /// Return a nonzero exit status when any QA issue is detected.
    #[arg(long)]
    pub(crate) deny_issues: bool,
    /// Declare an intentional 2D overlap as two comma-separated layer paths. Repeat for each pair.
    #[arg(long, value_name = "LEFT,RIGHT", value_parser = parse_overlap)]
    pub(crate) allow_overlap: Vec<(String, String)>,
}

fn parse_overlap(value: &str) -> Result<(String, String), String> {
    let mut ids = value.split(',').map(str::trim);
    match (ids.next(), ids.next(), ids.next()) {
        (Some(a), Some(b), None) if !a.is_empty() && !b.is_empty() && a != b => {
            Ok((a.min(b).to_owned(), a.max(b).to_owned()))
        }
        _ => Err("expected two different layer paths separated by a comma".to_owned()),
    }
}

#[derive(Debug, Clone)]
struct FrameMetrics {
    frame: u64,
    opaque_ratio: f64,
    luma_min: f64,
    luma_max: f64,
    flat_color: bool,
    blank_or_black: bool,
}

#[derive(Debug, Clone)]
struct QaIssue {
    severity: &'static str,
    code: &'static str,
    message: String,
    frame: Option<u64>,
    time_seconds: Option<f64>,
    elements: Vec<String>,
    highlight_box: Option<[f64; 4]>,
}

impl QaIssue {
    fn simple(severity: &'static str, code: &'static str, message: String) -> Self {
        Self {
            severity,
            code,
            message,
            frame: None,
            time_seconds: None,
            elements: Vec::new(),
            highlight_box: None,
        }
    }
}

pub(crate) fn run(args: QaCheck) -> Result<Value, Box<dyn Error>> {
    let backend = args.backend.engine()?;
    let project = Project::open(&args.scene)?;
    let report = run_qa_on_project_with_snapshots(
        &project,
        args.samples,
        args.determinism_samples,
        backend,
        args.snapshots.as_deref(),
        &args.allow_overlap,
    )?;
    if args.deny_issues
        && report["issues"]
            .as_array()
            .is_some_and(|issues| !issues.is_empty())
    {
        return Err(format!(
            "qa-check found {} issue(s) (verdict: {}, score: {})",
            report["issues"].as_array().map_or(0, Vec::len),
            report["verdict"].as_str().unwrap_or("fail"),
            report["score"].as_u64().unwrap_or(0)
        )
        .into());
    }
    Ok(report)
}

#[cfg(test)]
pub(crate) fn run_qa_on_project(
    project: &Project,
    samples: u32,
    determinism_samples: u32,
    backend: Backend,
) -> Result<Value, Box<dyn Error>> {
    run_qa_on_project_with_snapshots(project, samples, determinism_samples, backend, None, &[])
}

pub(crate) fn run_qa_on_project_with_snapshots(
    project: &Project,
    samples: u32,
    determinism_samples: u32,
    backend: Backend,
    snapshots_dir: Option<&Path>,
    allowed_overlaps: &[(String, String)],
) -> Result<Value, Box<dyn Error>> {
    let duration = project.scene.duration_frames;
    let indices = sample_frame_indices(duration, samples as usize);

    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), backend)?;
    let gpu_adapter = renderer.gpu_adapter_info().map(str::to_owned);

    let mut issues: Vec<QaIssue> = Vec::new();
    let mut rendered_frames: Vec<(u64, Frame)> = Vec::with_capacity(indices.len());
    let mut frame_metrics: Vec<FrameMetrics> = Vec::with_capacity(indices.len());

    for &idx in &indices {
        let frame = renderer.render(&project.scene, idx)?;
        let metrics = analyze_frame(idx, &frame);
        if metrics.blank_or_black {
            issues.push(QaIssue {
                severity: "warning",
                code: "blank_or_black_frame",
                message: format!(
                    "frame {idx} appears blank or completely black (opaque_ratio={:.3}, luma_max={:.3})",
                    metrics.opaque_ratio, metrics.luma_max
                ),
                frame: Some(idx),
                time_seconds: Some(frame_time_seconds(&project.scene, idx)),
                elements: Vec::new(),
                highlight_box: None,
            });
        } else if metrics.flat_color {
            issues.push(QaIssue {
                severity: "warning",
                code: "flat_solid_frame",
                message: format!(
                    "frame {idx} contains only a single flat color with no visible elements"
                ),
                frame: Some(idx),
                time_seconds: Some(frame_time_seconds(&project.scene, idx)),
                elements: Vec::new(),
                highlight_box: None,
            });
        }
        frame_metrics.push(metrics);
        rendered_frames.push((idx, frame));
    }

    // Check consecutive frame change for frozen / static holds and >= 3s dead stretches.
    let mut static_pairs = 0_usize;
    let mut max_static_run = 0_usize;
    let mut cur_static_run = 0_usize;
    let mut static_run_start_frame: Option<u64> = None;
    let mut max_dead_stretch_sec = 0.0_f64;
    let mut dead_stretch_span: Option<(u64, u64)> = None;
    let mut pair_diffs = Vec::new();
    for pair in rendered_frames.windows(2) {
        let diff = mean_abs_diff(&pair[0].1.rgba, &pair[1].1.rgba);
        pair_diffs.push(json!({
            "from_frame": pair[0].0,
            "to_frame": pair[1].0,
            "mean_abs_diff": (diff * 1000.0).round() / 1000.0,
        }));
        if diff < 0.001 {
            static_pairs += 1;
            cur_static_run += 1;
            max_static_run = max_static_run.max(cur_static_run);
            let start_f = *static_run_start_frame.get_or_insert(pair[0].0);
            let span_sec = frame_time_seconds(&project.scene, pair[1].0)
                - frame_time_seconds(&project.scene, start_f);
            if span_sec > max_dead_stretch_sec {
                max_dead_stretch_sec = span_sec;
                dead_stretch_span = Some((start_f, pair[1].0));
            }
        } else {
            cur_static_run = 0;
            static_run_start_frame = None;
        }
    }
    if max_dead_stretch_sec >= 3.0
        && let Some((start_f, end_f)) = dead_stretch_span
    {
        issues.push(QaIssue {
            severity: "warning",
            code: "dead_stretch",
            message: format!(
                "no visual change for {:.2}s (frames {start_f}..{end_f}, >= 3.0s threshold)",
                max_dead_stretch_sec
            ),
            frame: Some(start_f),
            time_seconds: Some(frame_time_seconds(&project.scene, start_f)),
            elements: Vec::new(),
            highlight_box: None,
        });
    } else if duration >= 30 && max_static_run >= 3 {
        issues.push(QaIssue::simple(
            "warning",
            "static_hold",
            format!(
                "{} consecutive sampled frame transitions had zero visual change (possible frozen timeline)",
                max_static_run
            ),
        ));
    }

    // Persistence-aware geometric layout & craft audit (`content_overlap`,
    // `canvas_overflow`, `text_below_floor`) across sampled frames.
    let layout_audit = audit_scene_layout(&project.scene, &indices, &mut issues, allowed_overlaps);

    // Cut-seam continuity check (`seam_blank_dip` — catches unintended black/blank flash at cut boundaries).
    let seam_audit = check_cut_seams(&project.scene, &mut renderer, &mut issues)?;

    // Shuffled-order determinism verification (`openfilm look` technique): re-render in reversed order.
    let det_count = (determinism_samples as usize).min(rendered_frames.len());
    let mut first_pass_map: HashMap<u64, &[u8]> = HashMap::with_capacity(rendered_frames.len());
    for (idx, frame) in &rendered_frames {
        first_pass_map.insert(*idx, frame.rgba.as_slice());
    }
    let mut determinism_checked = 0_usize;
    let mut determinism_mismatches = 0_usize;
    let mut gpu_lsb_pixels = 0_usize;
    // Only the raster backend gets the one-LSB tolerance.
    let is_gpu = backend == Backend::Gpu;
    let total_px = (project.scene.width.max(1) as usize) * (project.scene.height.max(1) as usize);
    let gpu_lsb_pixel_budget = (total_px / 10_000).max(8);
    for &(idx, _) in rendered_frames.iter().rev().take(det_count) {
        let second = renderer.render(&project.scene, idx)?;
        determinism_checked += 1;
        if let Some(&first_rgba) = first_pass_map.get(&idx)
            && second.rgba.as_slice() != first_rgba
        {
            let mut diff_pixels = 0_usize;
            let mut max_delta = 0_u8;
            let mut first_xy: Option<(usize, usize)> = None;
            let w = project.scene.width.max(1) as usize;
            for (p, (a, b)) in first_rgba
                .chunks_exact(4)
                .zip(second.rgba.chunks_exact(4))
                .enumerate()
            {
                let d = a[0]
                    .abs_diff(b[0])
                    .max(a[1].abs_diff(b[1]))
                    .max(a[2].abs_diff(b[2]))
                    .max(a[3].abs_diff(b[3]));
                if d > 0 {
                    diff_pixels += 1;
                    max_delta = max_delta.max(d);
                    if first_xy.is_none() {
                        first_xy = Some((p % w, p / w));
                    }
                }
            }
            // GPU parallel compute shaders (Vello/Metal) can round an occasional
            // half-integer edge pixel by +/-1 LSB (`<= 1/255`), matching the crate's
            // canonical `abs_diff <= 1` GPU parity contract. CPU must stay bit-exact.
            if is_gpu && max_delta <= 1 && diff_pixels <= gpu_lsb_pixel_budget {
                gpu_lsb_pixels = gpu_lsb_pixels.saturating_add(diff_pixels);
                continue;
            }
            determinism_mismatches += 1;
            let loc = first_xy
                .map(|(x, y)| format!(" first at ({x},{y})"))
                .unwrap_or_default();
            issues.push(QaIssue {
                severity: "error",
                code: "determinism_mismatch",
                message: format!(
                    "frame {idx} rendered different pixels on reversed-order seek ({diff_pixels} px, max_delta={max_delta}{loc})"
                ),
                frame: Some(idx),
                time_seconds: Some(frame_time_seconds(&project.scene, idx)),
                elements: Vec::new(),
                highlight_box: None,
            });
        }
    }

    // Optional audio QA check when root audio timeline exists.
    let audio_qa = if let Some(audio) = &project.scene.audio {
        let mut source = project
            .audio_inputs
            .timeline_source_cancellable(&project.scene, || false)?;
        let channels = usize::from(audio.channels.max(1));
        let sr = audio.sample_rate.max(1);
        let win_frames = ((sr as usize) / 50).max(1); // 20 ms onset windows
        let mut peak = 0.0_f32;
        let mut sum_sq = 0.0_f64;
        let mut sum_signed = 0.0_f64;
        let mut total_samples = 0_u64;
        let mut total_frames = 0_u64;
        let mut clipped_samples = 0_u64;
        let mut silent_samples = 0_u64;
        let mut first_edge_abs = 0.0_f32;
        let mut last_edge_abs = 0.0_f32;
        let mut prev_ch0: Option<f32> = None;
        let mut discontinuity_clicks = 0_u64;
        let mut first_audible_frame: Option<u64> = None;
        let mut last_audible_frame: Option<u64> = None;
        let mut win_sq = 0.0_f64;
        let mut win_count = 0_usize;
        let mut prev_win_rms = 0.0_f64;
        let mut onset_times_ms: Vec<f64> = Vec::new();

        while let Some(block) = source.read_block_cancellable(4096, &mut || false)? {
            for frame_slice in block.samples.chunks(channels) {
                let mut frame_abs = 0.0_f32;
                let mut frame_sq = 0.0_f64;
                for &s in frame_slice {
                    let a = s.abs();
                    frame_abs = frame_abs.max(a);
                    peak = peak.max(a);
                    sum_sq += f64::from(s) * f64::from(s);
                    sum_signed += f64::from(s);
                    frame_sq += f64::from(s) * f64::from(s);
                    total_samples += 1;
                    if a >= 0.999 {
                        clipped_samples += 1;
                    }
                    if a < 0.001 {
                        silent_samples += 1;
                    }
                }
                if total_frames == 0 {
                    first_edge_abs = frame_abs;
                }
                last_edge_abs = frame_abs;
                if let Some(ch0) = frame_slice.first().copied() {
                    if let Some(prev) = prev_ch0
                        && (ch0 - prev).abs() > 0.85
                    {
                        discontinuity_clicks += 1;
                    }
                    prev_ch0 = Some(ch0);
                }
                if frame_abs >= 0.005 {
                    if first_audible_frame.is_none() {
                        first_audible_frame = Some(total_frames);
                    }
                    last_audible_frame = Some(total_frames);
                }
                win_sq += frame_sq / channels as f64;
                win_count += 1;
                if win_count >= win_frames {
                    let cur_rms = (win_sq / win_count as f64).sqrt();
                    if cur_rms >= 0.025 && cur_rms >= prev_win_rms * 2.5 + 0.01 {
                        let t_ms = (total_frames as f64 / sr as f64) * 1000.0;
                        if onset_times_ms
                            .last()
                            .is_none_or(|&prev_t| t_ms - prev_t >= 60.0)
                        {
                            onset_times_ms.push(t_ms);
                        }
                    }
                    prev_win_rms = cur_rms;
                    win_sq = 0.0;
                    win_count = 0;
                }
                total_frames += 1;
            }
        }
        let rms = if total_samples > 0 {
            (sum_sq / total_samples as f64).sqrt()
        } else {
            0.0
        };
        let dc_offset = if total_samples > 0 {
            sum_signed / total_samples as f64
        } else {
            0.0
        };
        let peak_dbfs = if peak > 1e-6 {
            20.0 * f64::from(peak).log10()
        } else {
            -120.0
        };
        let rms_dbfs = if rms > 1e-6 {
            20.0 * rms.log10()
        } else {
            -120.0
        };
        let silent_ratio = if total_samples > 0 {
            silent_samples as f64 / total_samples as f64
        } else {
            1.0
        };
        let leading_silence_ms = first_audible_frame
            .map(|f| (f as f64 / sr as f64) * 1000.0)
            .unwrap_or((total_frames as f64 / sr as f64) * 1000.0);
        let trailing_silence_ms = last_audible_frame
            .map(|f| (total_frames.saturating_sub(f + 1) as f64 / sr as f64) * 1000.0)
            .unwrap_or((total_frames as f64 / sr as f64) * 1000.0);

        // Compute AV-sync alignment using exact scene-graph visual cue frames (layer entrances &
        // animation keyframes, 1-frame precision at zero render cost) combined with sampled frame beats.
        let mut raw_visual_beats_ms: Vec<f64> = Vec::new();
        for layer in &project.scene.layers {
            if layer.start_frame > 0 && layer.start_frame < duration {
                raw_visual_beats_ms
                    .push(frame_time_seconds(&project.scene, layer.start_frame) * 1000.0);
            }
            for track in &layer.animations {
                for kf in &track.keyframes {
                    if kf.frame < duration {
                        raw_visual_beats_ms
                            .push(frame_time_seconds(&project.scene, kf.frame) * 1000.0);
                    }
                }
            }
        }
        for p in &pair_diffs {
            if let (Some(d), Some(to_frame)) = (p["mean_abs_diff"].as_f64(), p["to_frame"].as_u64())
                && d >= 0.02
            {
                raw_visual_beats_ms.push(frame_time_seconds(&project.scene, to_frame) * 1000.0);
            }
        }
        raw_visual_beats_ms.sort_by(|a, b| a.total_cmp(b));
        let mut visual_beats_ms: Vec<f64> = Vec::new();
        for t in raw_visual_beats_ms {
            if visual_beats_ms.last().is_none_or(|&prev| t - prev >= 100.0) {
                visual_beats_ms.push(t);
            }
        }
        let mut matched_lags: Vec<f64> = Vec::new();
        for &vt in &visual_beats_ms {
            if let Some(best_lag) = onset_times_ms
                .iter()
                .map(|&at| at - vt)
                .min_by(|a, b| a.abs().total_cmp(&b.abs()))
                && best_lag.abs() <= 250.0
            {
                matched_lags.push(best_lag);
            }
        }
        matched_lags.sort_by(|a, b| a.total_cmp(b));
        let median_lag_ms = if matched_lags.is_empty() {
            None
        } else {
            Some((matched_lags[matched_lags.len() / 2] * 10.0).round() / 10.0)
        };

        if clipped_samples > 0 {
            issues.push(QaIssue::simple(
                "warning",
                "audio_clipping",
                format!(
                    "mixed audio clipped on {clipped_samples} sample(s) (peak {peak_dbfs:.2} dBFS)"
                ),
            ));
        }
        if silent_ratio > 0.95 {
            issues.push(QaIssue::simple(
                "warning",
                "audio_mostly_silent",
                format!(
                    "mixed audio is {:.1}% silent (RMS {rms_dbfs:.1} dBFS)",
                    silent_ratio * 100.0
                ),
            ));
        }
        if dc_offset.abs() > 0.015 {
            issues.push(QaIssue::simple(
                "warning",
                "audio_dc_offset",
                format!(
                    "mixed audio has measurable DC offset ({dc_offset:+.4}); high-pass or center before delivery"
                ),
            ));
        }
        if first_edge_abs > 0.12 || last_edge_abs > 0.12 {
            issues.push(QaIssue::simple(
                "warning",
                "audio_cut_end",
                format!(
                    "mixed audio starts/ends abruptly (start={first_edge_abs:.3}, end={last_edge_abs:.3}); add a short fade to prevent clicks"
                ),
            ));
        }
        if discontinuity_clicks > 0 {
            issues.push(QaIssue::simple(
                "warning",
                "audio_click",
                format!(
                    "mixed audio has {discontinuity_clicks} abrupt single-sample discontinuity step(s)"
                ),
            ));
        }
        Some(json!({
            "sample_rate": audio.sample_rate,
            "channels": audio.channels,
            "total_samples": total_samples,
            "peak_dbfs": (peak_dbfs * 100.0).round() / 100.0,
            "rms_dbfs": (rms_dbfs * 100.0).round() / 100.0,
            "dc_offset": (dc_offset * 10000.0).round() / 10000.0,
            "clipped_samples": clipped_samples,
            "discontinuity_clicks": discontinuity_clicks,
            "start_edge_abs": (f64::from(first_edge_abs) * 1000.0).round() / 1000.0,
            "end_edge_abs": (f64::from(last_edge_abs) * 1000.0).round() / 1000.0,
            "leading_silence_ms": leading_silence_ms.round() as u64,
            "trailing_silence_ms": trailing_silence_ms.round() as u64,
            "silent_ratio": (silent_ratio * 1000.0).round() / 1000.0,
            "av_sync": {
                "audio_onsets": onset_times_ms.len(),
                "visual_beats": visual_beats_ms.len(),
                "matched_visual_beats": matched_lags.len(),
                "median_lag_ms": median_lag_ms,
            },
        }))
    } else {
        None
    };

    let scene3d_contacts = analyze_scene3d_contacts(&project.scene, &indices, &mut issues);
    let scene3d_topology = analyze_scene3d_topology(&project.scene, &mut issues);
    let color_scope = rendered_frames.first().map(|(_, frame)| {
        let m = crate::scopes::analyze_frame_color_metrics(frame);
        let r3 = |v: f64| (v * 1000.0).round() / 1000.0;
        json!({
            "mean_luma": r3(m.mean_luma),
            "dynamic_range_span": r3((m.p95_luma - m.p05_luma).max(0.0)),
            "clipped_highlights_pct": r3(m.clipped_highlights_pct),
            "crushed_shadows_pct": r3(m.crushed_shadows_pct),
        })
    });

    // Compute overall QA score (0..=100).
    let mut score: i32 = 100;
    let mut has_error = false;
    for issue in &issues {
        if issue.severity == "error" {
            has_error = true;
        }
        match issue.code {
            "determinism_mismatch" => score -= 40,
            "content_overlap" => score -= if issue.severity == "error" { 20 } else { 10 },
            "blank_or_black_frame" => score -= 15,
            "flat_solid_frame" => score -= 10,
            "dead_stretch" | "static_hold" => score -= 12,
            "canvas_overflow" => score -= 10,
            "text_below_floor" => score -= 8,
            "audio_clipping" => score -= 10,
            "audio_mostly_silent" => score -= 10,
            _ => score -= 5,
        }
    }
    let score = score.clamp(0, 100) as u32;
    let verdict = if has_error || score < 60 {
        "fail"
    } else if !issues.is_empty() {
        "warn"
    } else {
        "pass"
    };

    let frames_json: Vec<Value> = frame_metrics
        .iter()
        .map(|m| {
            json!({
                "frame": m.frame,
                "opaque_ratio": (m.opaque_ratio * 1000.0).round() / 1000.0,
                "luma_min": (m.luma_min * 1000.0).round() / 1000.0,
                "luma_max": (m.luma_max * 1000.0).round() / 1000.0,
                "flat_color": m.flat_color,
                "blank_or_black": m.blank_or_black,
            })
        })
        .collect();
    let issues_json: Vec<Value> = issues
        .iter()
        .map(|i| {
            let mut obj = json!({
                "severity": i.severity,
                "code": i.code,
                "message": i.message,
            });
            if let Some(f) = i.frame {
                obj["frame"] = json!(f);
            }
            if let Some(t) = i.time_seconds {
                obj["time_seconds"] = json!((t * 100.0).round() / 100.0);
            }
            if !i.elements.is_empty() {
                obj["elements"] = json!(i.elements);
            }
            obj
        })
        .collect();

    let snapshots_json = if let Some(dir) = snapshots_dir {
        Some(write_finding_snapshots(
            &project.scene,
            &mut renderer,
            &issues,
            dir,
        )?)
    } else {
        None
    };

    Ok(json!({
        "scene": project.scene.name,
        "duration_frames": duration,
        "backend": if backend == Backend::Cinema { "cinema" } else if gpu_adapter.is_some() { "gpu" } else { "cpu" },
        "gpu_adapter": gpu_adapter,
        "score": score,
        "verdict": verdict,
        "sampled_frames": frames_json,
        "frame_transitions": pair_diffs,
        "static_pairs": static_pairs,
        "layout_audit": layout_audit,
        "seam_audit": seam_audit,
        "scene3d_contacts": scene3d_contacts,
        "scene3d_topology": scene3d_topology,
        "color_scope": color_scope,
        "snapshots": snapshots_json,
        "determinism": {
            "checked_frames": determinism_checked,
            "mismatches": determinism_mismatches,
            "gpu_lsb_rounding_pixels": gpu_lsb_pixels,
            "passed": determinism_mismatches == 0,
        },
        "audio": audio_qa,
        "issues": issues_json,
    }))
}

fn frame_time_seconds(scene: &Scene, frame: u64) -> f64 {
    let num = f64::from(scene.fps.numerator.max(1));
    let den = f64::from(scene.fps.denominator.max(1));
    (frame as f64) * den / num
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoxKind {
    Text,
    Card,
    Block,
    Inset,
}

#[derive(Debug, Clone)]
struct LayoutBox {
    // Head artwork must remain readable beneath root-level captions.
    head: bool,
    scope: String,
    id: String,
    kind: BoxKind,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    text_size: Option<f64>,
}

impl LayoutBox {
    fn width(&self) -> f64 {
        (self.x1 - self.x0).max(0.0)
    }
    fn height(&self) -> f64 {
        (self.y1 - self.y0).max(0.0)
    }
    fn area(&self) -> f64 {
        self.width() * self.height()
    }
}

fn estimate_text_box(text: &str, size: f64, max_width: f64) -> (f64, f64) {
    if text.is_empty() || size <= 0.0 {
        return (0.0, 0.0);
    }
    let char_w = size * 0.56;
    let bound_w = if max_width.is_finite() && max_width > 0.0 && max_width < 9_000.0 {
        max_width
    } else {
        f64::INFINITY
    };
    let mut max_line_w = 0.0_f64;
    let mut lines = 0_usize;
    for raw in text.split('\n') {
        let mut cur_w = 0.0_f64;
        let mut line_count = 1_usize;
        for word in raw.split_whitespace() {
            let ww = word.chars().count() as f64 * char_w;
            if cur_w > 0.0 && cur_w + char_w + ww > bound_w {
                max_line_w = max_line_w.max(cur_w);
                line_count += 1;
                cur_w = ww;
            } else if cur_w > 0.0 {
                cur_w += char_w + ww;
            } else {
                cur_w = ww;
            }
        }
        max_line_w = max_line_w.max(cur_w);
        lines += line_count;
    }
    let w = max_line_w.min(bound_w).max(size * 0.6);
    let h = (lines.max(1) as f64) * size * 1.22;
    (w, h)
}

fn is_decorative_or_backdrop_id(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    lower.starts_with("pt-")
        || lower.contains("bokeh")
        || lower.contains("particle")
        || lower.contains("backdrop")
        || lower.contains("paper")
        || lower.ends_with("-bg")
        || lower.ends_with("-shadow")
        || lower.ends_with("-border")
}

/// Compute the tight canvas-space union bounding box of a component's visible
/// children so transparent margin inside a diagram or callout canvas does not
/// cause false overlaps with neighboring elements.
fn tight_child_bounds(
    child: &EvaluatedVisual<'_>,
    ox: f64,
    oy: f64,
    sx: f64,
    sy: f64,
) -> Option<(f64, f64, f64, f64)> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for sub in &child.layers {
        let sl = sub.layer;
        let tr = sl.evaluated_transform(child.frame);
        if tr.opacity * f64::from(sl.color[3]) < 0.08
            || tr.scale_x.abs() < 0.05
            || tr.scale_y.abs() < 0.05
        {
            continue;
        }
        let lx = ox + tr.x * sx;
        let ly = oy + tr.y * sy;
        let esx = sx * tr.scale_x.abs();
        let esy = sy * tr.scale_y.abs();
        let rect = match &sl.content {
            Content::Circle { radius } => {
                let rx = *radius * esx;
                let ry = *radius * esy;
                Some((lx - rx, ly - ry, lx + rx, ly + ry))
            }
            Content::Text {
                text,
                size,
                max_width,
                ..
            } => {
                if text.trim().is_empty() {
                    None
                } else {
                    let (tw, th) = estimate_text_box(text, *size, *max_width);
                    Some((lx, ly, lx + tw * esx, ly + th * esy))
                }
            }
            other => content_box_size(other).map(|(w, h)| (lx, ly, lx + w * esx, ly + h * esy)),
        };
        if let Some((x0, y0, x1, y1)) = rect {
            min_x = min_x.min(x0);
            min_y = min_y.min(y0);
            max_x = max_x.max(x1);
            max_y = max_y.max(y1);
        }
    }
    if min_x.is_finite() && max_x > min_x && max_y > min_y {
        Some((min_x, min_y, max_x, max_y))
    } else {
        None
    }
}

fn is_scene_wrapper(layer: &Layer, comp_w: u32, comp_h: u32, scene: &Scene) -> bool {
    let id = layer.id.as_str();
    (comp_w == scene.width && comp_h == scene.height)
        || id.starts_with("scene-")
        || id.starts_with("motion-scene-")
}

fn collect_foreground_boxes_from_visual(
    scene: &Scene,
    visual: &EvaluatedVisual<'_>,
    scope_prefix: &str,
    ox: f64,
    oy: f64,
    out: &mut Vec<LayoutBox>,
) {
    let canvas_w = f64::from(scene.width);
    let canvas_h = f64::from(scene.height);
    let canvas_area = (canvas_w * canvas_h).max(1.0);

    for eval_layer in &visual.layers {
        let layer = eval_layer.layer;
        if let Some(rig) = eval_layer.rig
            && !matches!(layer.content, Content::Composition { .. })
        {
            // The evaluated matrix already includes pose, shear, pivot and camera.
            // Reapplying local transforms would move the face away from its eyes.
            let m = rig.source.matrix;
            if rig.source.intentional_singular
                || rig.source.opacity * f64::from(layer.color[3]) < 0.12
                || is_decorative_or_backdrop_id(&layer.id)
            {
                continue;
            }
            let head = layer
                .rig_attachment
                .as_ref()
                .is_some_and(|a| a.bone == "head");
            let mut text_size = None;
            let (cx, cy, rx, ry) = match &layer.content {
                Content::Circle { radius } => {
                    (m.x, m.y, radius * m.a.hypot(m.c), radius * m.b.hypot(m.d))
                }
                other => {
                    let (w, h) = if let Content::Text {
                        text,
                        size,
                        max_width,
                        ..
                    } = other
                    {
                        if text.trim().is_empty() {
                            continue;
                        }
                        text_size = Some(size * m.c.hypot(m.d));
                        estimate_text_box(text, *size, *max_width)
                    } else if let Some(size) = content_box_size(other) {
                        size
                    } else {
                        continue;
                    };
                    let [x, y] = m.point(w * 0.5, h * 0.5);
                    (
                        x,
                        y,
                        (m.a.abs() * w + m.c.abs() * h) * 0.5,
                        (m.b.abs() * w + m.d.abs() * h) * 0.5,
                    )
                }
            };
            if rx <= 0.5
                || ry <= 0.5
                || (!head
                    && text_size.is_none()
                    && (rx <= 5. || ry <= 5. || rx * ry * 4. >= canvas_area * 0.65))
            {
                continue;
            }
            out.push(LayoutBox {
                head,
                scope: scope_prefix.to_owned(),
                id: layer.id.clone(),
                kind: if text_size.is_some() {
                    BoxKind::Text
                } else {
                    BoxKind::Card
                },
                x0: ox + cx - rx,
                y0: oy + cy - ry,
                x1: ox + cx + rx,
                y1: oy + cy + ry,
                text_size,
            });
            continue;
        }
        let tr = layer.evaluated_transform(visual.frame);
        let eff_alpha = tr.opacity * f64::from(layer.color[3]);
        if eff_alpha < 0.12 || tr.scale_x.abs() < 0.05 || tr.scale_y.abs() < 0.05 {
            continue;
        }
        let lx = ox + tr.x;
        let ly = oy + tr.y;
        let sx = tr.scale_x.abs();
        let sy = tr.scale_y.abs();

        match &layer.content {
            Content::Composition { .. } => {
                let Some(child) = eval_layer.child.as_deref() else {
                    continue;
                };
                let cw = f64::from(child.visual.width) * sx;
                let ch = f64::from(child.visual.height) * sy;

                // Skip decorative particle/bokeh compositions completely.
                if is_decorative_or_backdrop_id(&layer.id) {
                    continue;
                }

                // Recurse through root scene wrapper compositions.
                if scope_prefix.is_empty()
                    && is_scene_wrapper(layer, child.visual.width, child.visual.height, scene)
                {
                    collect_foreground_boxes_from_visual(scene, child, &layer.id, lx, ly, out);
                    continue;
                }

                // Local-warp isolated component (`*-warp-body` single child): use the
                // inner body's true dimensions so transparent tilt margin is ignored.
                if child.layers.len() == 1 && child.layers[0].layer.id.ends_with("-warp-body") {
                    let inner = child.layers[0].layer;
                    let itr = inner.evaluated_transform(child.frame);
                    let ix = lx + itr.x * sx;
                    let iy = ly + itr.y * sy;
                    let isx = sx * itr.scale_x.abs();
                    let isy = sy * itr.scale_y.abs();
                    if let Some((w, h)) = content_box_size(&inner.content) {
                        let bw = w * isx;
                        let bh = h * isy;
                        if bw * bh < canvas_area * 0.65 && bw > 10.0 && bh > 10.0 {
                            out.push(LayoutBox {
                                head: false,
                                scope: scope_prefix.to_owned(),
                                id: layer.id.clone(),
                                kind: BoxKind::Card,
                                x0: ix,
                                y0: iy,
                                x1: ix + bw,
                                y1: iy + bh,
                                text_size: None,
                            });
                        }
                    }
                    continue;
                }

                // Large container component (e.g. `pip` or full-canvas `particles`):
                // skip backdrop rects, but promote foreground inset panels (any solid
                // non-decorative child occupying < 48% of the canvas, regardless of ID)
                // so collisions between sibling blocks (e.g. `code_diff`) and a PiP inset
                // are caught mathematically.
                if cw * ch >= canvas_area * 0.62 {
                    for sub in &child.layers {
                        let sl = sub.layer;
                        let lower_id = sl.id.to_ascii_lowercase();
                        if is_decorative_or_backdrop_id(&sl.id)
                            || lower_id.ends_with("-label")
                            || lower_id.ends_with("-label-bg")
                            || lower_id.contains("pip-bg")
                        {
                            continue;
                        }
                        let str_ = sl.evaluated_transform(child.frame);
                        if str_.opacity * f64::from(sl.color[3]) < 0.12 {
                            continue;
                        }
                        if let Some((sw, sh)) = content_box_size(&sl.content) {
                            let bw = sw * sx * str_.scale_x.abs();
                            let bh = sh * sy * str_.scale_y.abs();
                            if bw * bh < canvas_area * 0.48 && bw > 40.0 && bh > 40.0 {
                                let bx = lx + str_.x * sx;
                                let by = ly + str_.y * sy;
                                out.push(LayoutBox {
                                    head: false,
                                    scope: scope_prefix.to_owned(),
                                    id: format!("{}/{}", layer.id, sl.id),
                                    kind: BoxKind::Inset,
                                    x0: bx,
                                    y0: by,
                                    x1: bx + bw,
                                    y1: by + bh,
                                    text_size: None,
                                });
                            }
                        }
                    }
                    continue;
                }

                if is_decorative_or_backdrop_id(&layer.id) || cw <= 10.0 || ch <= 10.0 {
                    continue;
                }
                let (bx0, by0, bx1, by1) =
                    tight_child_bounds(child, lx, ly, sx, sy).unwrap_or((lx, ly, lx + cw, ly + ch));
                if (bx1 - bx0) <= 10.0 || (by1 - by0) <= 10.0 {
                    continue;
                }
                out.push(LayoutBox {
                    head: false,
                    scope: scope_prefix.to_owned(),
                    id: layer.id.clone(),
                    kind: BoxKind::Block,
                    x0: bx0,
                    y0: by0,
                    x1: bx1,
                    y1: by1,
                    text_size: None,
                });
            }
            Content::Text {
                text,
                size,
                max_width,
                ..
            } => {
                if text.trim().is_empty() {
                    continue;
                }
                let eff_size = *size * sy;
                let (tw, th) = estimate_text_box(text, *size, *max_width);
                let (x0, y0, x1, y1) =
                    transformed_aabb(lx, ly, tw, th, tr.scale_x, tr.scale_y, tr.rotation_degrees);
                if (x1 - x0) <= 1.0 || (y1 - y0) <= 1.0 {
                    continue;
                }
                out.push(LayoutBox {
                    head: false,
                    scope: scope_prefix.to_owned(),
                    id: layer.id.clone(),
                    kind: BoxKind::Text,
                    x0,
                    y0,
                    x1,
                    y1,
                    text_size: Some(eff_size),
                });
            }
            Content::Circle { radius } => {
                if is_decorative_or_backdrop_id(&layer.id) {
                    continue;
                }
                let rx = *radius * sx;
                let ry = *radius * sy;
                if rx * ry * 4.0 >= canvas_area * 0.65 || rx <= 6.0 || ry <= 6.0 {
                    continue;
                }
                out.push(LayoutBox {
                    head: false,
                    scope: scope_prefix.to_owned(),
                    id: layer.id.clone(),
                    kind: BoxKind::Card,
                    x0: lx - rx,
                    y0: ly - ry,
                    x1: lx + rx,
                    y1: ly + ry,
                    text_size: None,
                });
            }
            other => {
                if is_decorative_or_backdrop_id(&layer.id) {
                    continue;
                }
                if let Some((w, h)) = content_box_size(other) {
                    let (x0, y0, x1, y1) =
                        transformed_aabb(lx, ly, w, h, tr.scale_x, tr.scale_y, tr.rotation_degrees);
                    let bw = x1 - x0;
                    let bh = y1 - y0;
                    if bw * bh >= canvas_area * 0.65 || bw <= 10.0 || bh <= 10.0 {
                        continue;
                    }
                    out.push(LayoutBox {
                        head: false,
                        scope: scope_prefix.to_owned(),
                        id: layer.id.clone(),
                        kind: BoxKind::Card,
                        x0,
                        y0,
                        x1,
                        y1,
                        text_size: None,
                    });
                }
            }
        }
    }
}

fn content_box_size(content: &Content) -> Option<(f64, f64)> {
    match content {
        Content::Rect { width, height, .. }
        | Content::Image { width, height, .. }
        | Content::ImageRegion { width, height, .. }
        | Content::Svg { width, height, .. }
        | Content::VideoClip { width, height, .. } => Some((*width, *height)),
        _ => None,
    }
}

fn intersection_box(a: &LayoutBox, b: &LayoutBox) -> Option<(f64, f64, f64)> {
    let ix0 = a.x0.max(b.x0);
    let iy0 = a.y0.max(b.y0);
    let ix1 = a.x1.min(b.x1);
    let iy1 = a.y1.min(b.y1);
    let iw = ix1 - ix0;
    let ih = iy1 - iy0;
    if iw > 0.0 && ih > 0.0 {
        Some((iw, ih, iw * ih))
    } else {
        None
    }
}

fn is_real_overlap(a: &LayoutBox, b: &LayoutBox) -> Option<f64> {
    let caption_on_head = (a.head && b.kind == BoxKind::Text && !b.head)
        || (b.head && a.kind == BoxKind::Text && !a.head);
    if a.scope == b.scope && a.id == b.id {
        return None;
    }
    if a.scope != b.scope && !(caption_on_head && (a.scope.is_empty() || b.scope.is_empty())) {
        return None;
    }
    let (iw, ih, inter_area) = intersection_box(a, b)?;
    if iw < 6.0 || ih < 6.0 {
        return None;
    }
    let min_area = a.area().min(b.area()).max(1.0);
    let ratio = inter_area / min_area;
    // A caption wholly inside a face is still an occlusion.
    if caption_on_head {
        return (ratio >= 0.10).then_some(ratio);
    }

    match (a.kind, b.kind) {
        // Two texts colliding is always a defect.
        (BoxKind::Text, BoxKind::Text) => (ratio >= 0.10).then_some(ratio),
        // Two blocks or block vs PiP inset colliding (even a >=6x6px corner overlap) is always a defect.
        (BoxKind::Block | BoxKind::Inset, BoxKind::Block | BoxKind::Inset) => {
            (iw >= 6.0 && ih >= 6.0 && inter_area >= 120.0).then_some(ratio)
        }
        // Text sitting cleanly inside a card/inset container (>= 82% contained) is intentional;
        // text crossing a card/block edge (partially overlapping 12%..82%) is a real collision.
        (BoxKind::Text, BoxKind::Card | BoxKind::Block | BoxKind::Inset)
        | (BoxKind::Card | BoxKind::Block | BoxKind::Inset, BoxKind::Text) => {
            let text_area = if a.kind == BoxKind::Text {
                a.area()
            } else {
                b.area()
            }
            .max(1.0);
            let text_cov = inter_area / text_area;
            (0.12..0.82).contains(&text_cov).then_some(text_cov)
        }
        // Card vs Block/Inset partial collision (ignore full containment like accent bar inside card).
        (BoxKind::Card, BoxKind::Block | BoxKind::Inset)
        | (BoxKind::Block | BoxKind::Inset, BoxKind::Card) => {
            (iw >= 10.0 && ih >= 10.0 && (0.08..0.85).contains(&ratio)).then_some(ratio)
        }
        // Two peer Cards partially colliding (ignore small accent bars wholly inside a larger card).
        (BoxKind::Card, BoxKind::Card) => {
            (iw >= 12.0 && ih >= 12.0 && (0.12..0.85).contains(&ratio)).then_some(ratio)
        }
    }
}

fn layout_audit_frames(scene: &Scene, base_samples: &[u64]) -> Vec<u64> {
    let mut frames: Vec<u64> = base_samples.to_vec();
    let duration = scene.duration_frames;
    if duration > 1 {
        // Guarantee at least two settled interior samples per root scene segment
        // so persistence-aware checks catch held defects in every scene.
        let mut cuts: Vec<u64> = vec![0, duration];
        for layer in &scene.layers {
            if layer.start_frame > 0 && layer.start_frame < duration {
                cuts.push(layer.start_frame);
            }
            if let Some(end) = layer.end_frame
                && end > 0
                && end < duration
            {
                cuts.push(end);
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        for seg in cuts.windows(2) {
            let span = seg[1].saturating_sub(seg[0]);
            if span >= 6 {
                frames.push((seg[0] + span / 3).min(duration - 1));
                frames.push((seg[0] + (span * 2) / 3).min(duration - 1));
            }
        }
    }
    frames.sort_unstable();
    frames.dedup();
    frames
}

fn audit_scene_layout(
    scene: &Scene,
    base_samples: &[u64],
    issues: &mut Vec<QaIssue>,
    allowed_overlaps: &[(String, String)],
) -> Value {
    let audit_frames = layout_audit_frames(scene, base_samples);
    let canvas_w = f64::from(scene.width);
    let canvas_h = f64::from(scene.height);
    let short_side = canvas_w.min(canvas_h);
    let text_floor = (short_side * 0.014).max(10.5);
    let overflow_tol_x = (canvas_w * 0.02).max(8.0);
    let overflow_tol_y = (canvas_h * 0.02).max(8.0);

    struct OverlapHit {
        frames: Vec<u64>,
        max_ratio: f64,
        hbox: [f64; 4],
    }
    struct OverflowHit {
        frames: Vec<u64>,
        side: &'static str,
        max_px: f64,
        hbox: [f64; 4],
    }

    // Track persistence across sampled frames along with each finding's bounding box for `--snapshots`.
    let mut overlap_hits: BTreeMap<(String, String), OverlapHit> = BTreeMap::new();
    let mut overflow_hits: BTreeMap<String, OverflowHit> = BTreeMap::new();
    let mut small_text_hits: BTreeMap<String, (u64, f64, [f64; 4])> = BTreeMap::new();

    for &frame in &audit_frames {
        let Ok(tree) = scene.evaluate_tree(frame) else {
            continue;
        };
        let mut boxes = Vec::new();
        collect_foreground_boxes_from_visual(scene, &tree, "", 0.0, 0.0, &mut boxes);

        for b in &boxes {
            if let Some(sz) = b.text_size
                && sz < text_floor
            {
                small_text_hits.entry(b.id.clone()).or_insert((
                    frame,
                    sz,
                    [b.x0, b.y0, b.x1, b.y1],
                ));
            }
            let over_left = -b.x0;
            let over_right = b.x1 - canvas_w;
            let over_top = -b.y0;
            let over_bottom = b.y1 - canvas_h;
            let worst = [
                ("left", over_left, overflow_tol_x),
                ("right", over_right, overflow_tol_x),
                ("top", over_top, overflow_tol_y),
                ("bottom", over_bottom, overflow_tol_y),
            ]
            .into_iter()
            .filter(|&(_, d, tol)| d > tol)
            .max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((side, px, _)) = worst {
                let entry = overflow_hits
                    .entry(b.id.clone())
                    .or_insert_with(|| OverflowHit {
                        frames: Vec::new(),
                        side,
                        max_px: px,
                        hbox: [b.x0, b.y0, b.x1, b.y1],
                    });
                entry.frames.push(frame);
                if px > entry.max_px {
                    entry.side = side;
                    entry.max_px = px;
                    entry.hbox = [b.x0, b.y0, b.x1, b.y1];
                }
            }
        }

        for i in 0..boxes.len() {
            for j in (i + 1)..boxes.len() {
                if let Some(ratio) = is_real_overlap(&boxes[i], &boxes[j]) {
                    // Identical local IDs in different shots cannot share a waiver.
                    let path = |b: &LayoutBox| {
                        if b.scope.is_empty() {
                            b.id.clone()
                        } else {
                            format!("{}/{}", b.scope, b.id)
                        }
                    };
                    let mut key = (path(&boxes[i]), path(&boxes[j]));
                    if key.0 > key.1 {
                        std::mem::swap(&mut key.0, &mut key.1);
                    }
                    let ix0 = boxes[i].x0.max(boxes[j].x0);
                    let iy0 = boxes[i].y0.max(boxes[j].y0);
                    let ix1 = boxes[i].x1.min(boxes[j].x1);
                    let iy1 = boxes[i].y1.min(boxes[j].y1);
                    let entry = overlap_hits.entry(key).or_insert_with(|| OverlapHit {
                        frames: Vec::new(),
                        max_ratio: 0.0,
                        hbox: [ix0, iy0, ix1, iy1],
                    });
                    entry.frames.push(frame);
                    if ratio > entry.max_ratio {
                        entry.max_ratio = ratio;
                        entry.hbox = [ix0, iy0, ix1, iy1];
                    }
                }
            }
        }
    }

    let mut reported_overlaps = 0_usize;
    let mut intentional = Vec::new();
    for ((a, b), hit) in overlap_hits {
        if hit.frames.len() >= 2 || hit.max_ratio >= 0.25 {
            if allowed_overlaps
                .iter()
                .any(|(left, right)| left == &a && right == &b)
            {
                intentional
                    .push(json!({"elements":[a,b],"frames":hit.frames,"max_ratio":hit.max_ratio}));
                continue;
            }
            reported_overlaps += 1;
            let first = hit.frames[0];
            let severity = if hit.frames.len() >= 2 {
                "error"
            } else {
                "warning"
            };
            issues.push(QaIssue {
                severity,
                code: "content_overlap",
                message: format!(
                    "`{a}` overlaps `{b}` ({:.0}% of smaller box across {} sampled frame(s), first at frame {first} / t={:.2}s)",
                    hit.max_ratio * 100.0,
                    hit.frames.len(),
                    frame_time_seconds(scene, first)
                ),
                frame: Some(first),
                time_seconds: Some(frame_time_seconds(scene, first)),
                elements: vec![a, b],
                highlight_box: Some(hit.hbox),
            });
        }
    }

    let mut reported_overflows = 0_usize;
    for (id, hit) in overflow_hits {
        if hit.frames.len() >= 2 {
            reported_overflows += 1;
            let first = hit.frames[0];
            issues.push(QaIssue {
                severity: "warning",
                code: "canvas_overflow",
                message: format!(
                    "`{id}` overflows the {} canvas edge by {:.0}px across {} sampled frame(s) (first at frame {first} / t={:.2}s)",
                    hit.side,
                    hit.max_px,
                    hit.frames.len(),
                    frame_time_seconds(scene, first)
                ),
                frame: Some(first),
                time_seconds: Some(frame_time_seconds(scene, first)),
                elements: vec![id],
                highlight_box: Some(hit.hbox),
            });
        }
    }

    let small_text_count = small_text_hits.len();
    for (id, (frame, sz, hbox)) in small_text_hits {
        issues.push(QaIssue {
            severity: "warning",
            code: "text_below_floor",
            message: format!(
                "text `{id}` size {:.1}px is below readability floor {:.1}px (frame {frame} / t={:.2}s)",
                sz,
                text_floor,
                frame_time_seconds(scene, frame)
            ),
            frame: Some(frame),
            time_seconds: Some(frame_time_seconds(scene, frame)),
            elements: vec![id],
            highlight_box: Some(hbox),
        });
    }

    json!({
        "checked_frames": audit_frames.len(),
        "overlaps": reported_overlaps,
        "intentional_overlaps": intentional,
        "overflows": reported_overflows,
        "small_texts": small_text_count,
        "text_floor_px": (text_floor * 10.0).round() / 10.0,
    })
}

fn transformed_aabb(
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    sx: f64,
    sy: f64,
    rot_deg: f64,
) -> (f64, f64, f64, f64) {
    let bw = w * sx;
    let bh = h * sy;
    if rot_deg.abs() < 1e-6 {
        return (x.min(x + bw), y.min(y + bh), x.max(x + bw), y.max(y + bh));
    }
    let rad = rot_deg.to_radians();
    let (s, c) = rad.sin_cos();
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for (dx, dy) in [(0.0, 0.0), (bw, 0.0), (0.0, bh), (bw, bh)] {
        let px = x + dx * c - dy * s;
        let py = y + dx * s + dy * c;
        min_x = min_x.min(px);
        min_y = min_y.min(py);
        max_x = max_x.max(px);
        max_y = max_y.max(py);
    }
    (min_x, min_y, max_x, max_y)
}

/// Inspect root scene cut boundaries for unintended blank/black dip frames at seams.
fn check_cut_seams(
    scene: &Scene,
    renderer: &mut Renderer,
    issues: &mut Vec<QaIssue>,
) -> Result<Value, Box<dyn Error>> {
    let duration = scene.duration_frames;
    if duration < 6 {
        return Ok(json!({"checked_seams": 0, "blank_dips": 0}));
    }
    let mut cuts: Vec<u64> = Vec::new();
    for layer in &scene.layers {
        if layer.start_frame > 2 && layer.start_frame + 2 < duration {
            cuts.push(layer.start_frame);
        }
        if let Some(end) = layer.end_frame
            && end > 2
            && end + 2 < duration
        {
            cuts.push(end);
        }
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut merged: Vec<u64> = Vec::new();
    for c in cuts {
        if merged
            .last()
            .is_none_or(|&prev| c.saturating_sub(prev) > 15)
        {
            merged.push(c);
        }
    }
    let mut blank_dips = 0_usize;
    let mut checked = 0_usize;
    for &c in merged.iter().take(8) {
        checked += 1;
        let before = analyze_frame(c - 2, &renderer.render(scene, c - 2)?);
        let at_cut = analyze_frame(c, &renderer.render(scene, c)?);
        let after = analyze_frame(c + 2, &renderer.render(scene, c + 2)?);
        if (at_cut.blank_or_black || at_cut.flat_color)
            && !(before.blank_or_black || before.flat_color)
            && !(after.blank_or_black || after.flat_color)
        {
            blank_dips += 1;
            issues.push(QaIssue {
                severity: "warning",
                code: "seam_blank_dip",
                message: format!(
                    "blank/flat flash frame at cut seam frame {c} (t={:.2}s) while adjacent frames have content",
                    frame_time_seconds(scene, c)
                ),
                frame: Some(c),
                time_seconds: Some(frame_time_seconds(scene, c)),
                elements: Vec::new(),
                highlight_box: None,
            });
        }
    }
    Ok(json!({
        "checked_seams": checked,
        "blank_dips": blank_dips,
    }))
}

fn draw_red_rect(frame: &mut Frame, rect: [f64; 4], thickness: u32) {
    let w = frame.width as i64;
    let h = frame.height as i64;
    let x0 = (rect[0].floor() as i64).clamp(0, w.saturating_sub(1));
    let y0 = (rect[1].floor() as i64).clamp(0, h.saturating_sub(1));
    let x1 = (rect[2].ceil() as i64).clamp(x0 + 1, w);
    let y1 = (rect[3].ceil() as i64).clamp(y0 + 1, h);
    let t = i64::from(thickness.max(1));
    let color = [255_u8, 48, 48, 255];
    for y in y0..y1 {
        let on_h_edge = y < y0 + t || y >= y1 - t;
        for x in x0..x1 {
            let on_v_edge = x < x0 + t || x >= x1 - t;
            if on_h_edge || on_v_edge {
                let off = (y as usize * frame.width as usize + x as usize) * 4;
                frame.rgba[off..off + 4].copy_from_slice(&color);
            }
        }
    }
}

fn crop_frame(frame: &Frame, rect: [f64; 4], pad: i64) -> Frame {
    let w = frame.width as i64;
    let h = frame.height as i64;
    let x0 = (rect[0].floor() as i64 - pad).clamp(0, w.saturating_sub(1));
    let y0 = (rect[1].floor() as i64 - pad).clamp(0, h.saturating_sub(1));
    let x1 = (rect[2].ceil() as i64 + pad).clamp(x0 + 1, w);
    let y1 = (rect[3].ceil() as i64 + pad).clamp(y0 + 1, h);
    let cw = (x1 - x0) as usize;
    let ch = (y1 - y0) as usize;
    let mut rgba = vec![0_u8; cw * ch * 4];
    let src_stride = frame.width as usize * 4;
    let dst_stride = cw * 4;
    for row in 0..ch {
        let sy = (y0 as usize + row) * src_stride + (x0 as usize) * 4;
        let dy = row * dst_stride;
        rgba[dy..dy + dst_stride].copy_from_slice(&frame.rgba[sy..sy + dst_stride]);
    }
    Frame {
        width: cw as u32,
        height: ch as u32,
        rgba,
    }
}

fn write_finding_snapshots(
    scene: &Scene,
    renderer: &mut Renderer,
    issues: &[QaIssue],
    dir: &Path,
) -> Result<Value, Box<dyn Error>> {
    fs::create_dir_all(dir)?;
    let mut entries = Vec::new();
    for (idx, issue) in issues.iter().take(12).enumerate() {
        let Some(frame_idx) = issue.frame else {
            continue;
        };
        let mut overview = renderer.render(scene, frame_idx)?;
        let crop_path = if let Some(hbox) = issue.highlight_box {
            draw_red_rect(&mut overview, hbox, 3);
            let crop = crop_frame(&overview, hbox, 72);
            let cp = dir.join(format!(
                "issue-{:02}-frame-{:05}-crop.png",
                idx + 1,
                frame_idx
            ));
            crop.save_png(&cp)?;
            Some(fs::canonicalize(&cp)?)
        } else {
            None
        };
        let overview_path = dir.join(format!(
            "issue-{:02}-frame-{:05}-overview.png",
            idx + 1,
            frame_idx
        ));
        overview.save_png(&overview_path)?;
        entries.push(json!({
            "issue_index": idx,
            "code": issue.code,
            "frame": frame_idx,
            "overview": fs::canonicalize(&overview_path)?,
            "crop": crop_path,
        }));
    }
    Ok(json!(entries))
}

fn sample_frame_indices(duration: u64, count: usize) -> Vec<u64> {
    if duration <= 1 {
        return vec![0];
    }
    let last = duration - 1;
    let n = count.max(2).min(duration as usize);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let f = (i as u64 * last) / (n as u64 - 1);
        if out.last() != Some(&f) {
            out.push(f);
        }
    }
    out
}

fn analyze_frame(frame_idx: u64, frame: &Frame) -> FrameMetrics {
    let pixel_count = (frame.rgba.len() / 4).max(1);
    let mut opaque = 0_usize;
    let mut min_r = 255_u8;
    let mut max_r = 0_u8;
    let mut min_g = 255_u8;
    let mut max_g = 0_u8;
    let mut min_b = 255_u8;
    let mut max_b = 0_u8;
    let mut luma_min = 1.0_f64;
    let mut luma_max = 0.0_f64;

    for px in frame.rgba.chunks_exact(4) {
        let (r, g, b, a) = (px[0], px[1], px[2], px[3]);
        if a > 0 {
            opaque += 1;
        }
        min_r = min_r.min(r);
        max_r = max_r.max(r);
        min_g = min_g.min(g);
        max_g = max_g.max(g);
        min_b = min_b.min(b);
        max_b = max_b.max(b);
        let luma = (0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b)) / 255.0;
        luma_min = luma_min.min(luma);
        luma_max = luma_max.max(luma);
    }

    let opaque_ratio = opaque as f64 / pixel_count as f64;
    let flat_color = max_r.saturating_sub(min_r) <= 1
        && max_g.saturating_sub(min_g) <= 1
        && max_b.saturating_sub(min_b) <= 1;
    let blank_or_black = opaque_ratio < 0.005 || (flat_color && luma_max < 0.03);

    FrameMetrics {
        frame: frame_idx,
        opaque_ratio,
        luma_min,
        luma_max,
        flat_color,
        blank_or_black,
    }
}

fn mean_abs_diff(a: &[u8], b: &[u8]) -> f64 {
    let len = a.len().min(b.len());
    if len == 0 {
        return 0.0;
    }
    let total: u64 = a[..len]
        .iter()
        .zip(&b[..len])
        .map(|(&x, &y)| u64::from(x.abs_diff(y)))
        .sum();
    total as f64 / len as f64
}

fn mesh_local_aabb(source: &rve_scene::scene3d::MeshSource3d) -> Option<([f64; 3], [f64; 3])> {
    use rve_scene::scene3d::MeshSource3d;
    match source {
        MeshSource3d::Box { size } => Some((
            [-size[0] * 0.5, -size[1] * 0.5, -size[2] * 0.5],
            [size[0] * 0.5, size[1] * 0.5, size[2] * 0.5],
        )),
        MeshSource3d::Plane { size } => Some((
            [-size[0] * 0.5, 0.0, -size[1] * 0.5],
            [size[0] * 0.5, 0.0, size[1] * 0.5],
        )),
        MeshSource3d::UvSphere { radius, .. } => Some(([-*radius; 3], [*radius; 3])),
        MeshSource3d::Cylinder {
            radius_top,
            radius_bottom,
            height,
            ..
        } => {
            let r = radius_top.max(*radius_bottom);
            Some(([-r, -height * 0.5, -r], [r, height * 0.5, r]))
        }
        MeshSource3d::Torus {
            major_radius,
            minor_radius,
            ..
        } => {
            let r = major_radius + minor_radius;
            Some(([-r, -*minor_radius, -r], [r, *minor_radius, r]))
        }
        MeshSource3d::Capsule {
            radius,
            cylinder_height,
            ..
        } => {
            let hy = cylinder_height * 0.5 + radius;
            Some(([-*radius, -hy, -*radius], [*radius, hy, *radius]))
        }
        MeshSource3d::Revolve { profile, .. } => {
            if profile.is_empty() {
                return None;
            }
            let max_r = profile.iter().map(|p| p[0]).fold(0.0_f64, f64::max);
            let min_y = profile.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
            let max_y = profile
                .iter()
                .map(|p| p[1])
                .fold(f64::NEG_INFINITY, f64::max);
            Some(([-max_r, min_y, -max_r], [max_r, max_y, max_r]))
        }
        MeshSource3d::BevelBox { size, .. } => Some((
            [-size[0] * 0.5, -size[1] * 0.5, -size[2] * 0.5],
            [size[0] * 0.5, size[1] * 0.5, size[2] * 0.5],
        )),
        MeshSource3d::Sweep { path, radius, .. } => {
            if path.is_empty() {
                return None;
            }
            let mut mn = [f64::INFINITY; 3];
            let mut mx = [f64::NEG_INFINITY; 3];
            for p in path {
                for i in 0..3 {
                    mn[i] = mn[i].min(p[i] - radius);
                    mx[i] = mx[i].max(p[i] + radius);
                }
            }
            Some((mn, mx))
        }
        MeshSource3d::Loft { rings } => {
            let mut mn = [f64::INFINITY; 3];
            let mut mx = [f64::NEG_INFINITY; 3];
            let mut any = false;
            for ring in rings {
                for p in ring {
                    any = true;
                    for i in 0..3 {
                        mn[i] = mn[i].min(p[i]);
                        mx[i] = mx[i].max(p[i]);
                    }
                }
            }
            any.then_some((mn, mx))
        }
        MeshSource3d::Heightfield {
            size, amplitude, ..
        } => Some((
            [-size[0] * 0.5, -*amplitude, -size[1] * 0.5],
            [size[0] * 0.5, *amplitude, size[1] * 0.5],
        )),
        MeshSource3d::Indexed { vertices, .. } | MeshSource3d::SkinnedIndexed { vertices, .. } => {
            if vertices.is_empty() {
                return None;
            }
            let mut mn = [f64::INFINITY; 3];
            let mut mx = [f64::NEG_INFINITY; 3];
            for v in vertices {
                for i in 0..3 {
                    mn[i] = mn[i].min(v.position[i]);
                    mx[i] = mx[i].max(v.position[i]);
                }
            }
            Some((mn, mx))
        }
    }
}

fn rotate_quat_xyzw(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
    let [qx, qy, qz, qw] = q;
    let tx = 2.0 * (qy * v[2] - qz * v[1]);
    let ty = 2.0 * (qz * v[0] - qx * v[2]);
    let tz = 2.0 * (qx * v[1] - qy * v[0]);
    [
        v[0] + qw * tx + (qy * tz - qz * ty),
        v[1] + qw * ty + (qz * tx - qx * tz),
        v[2] + qw * tz + (qx * ty - qy * tx),
    ]
}

fn world_aabb(
    local_min: [f64; 3],
    local_max: [f64; 3],
    tr: &rve_scene::scene3d::Transform3d,
) -> ([f64; 3], [f64; 3]) {
    let mut mn = [f64::INFINITY; 3];
    let mut mx = [f64::NEG_INFINITY; 3];
    for ix in 0..2 {
        for iy in 0..2 {
            for iz in 0..2 {
                let corner = [
                    (if ix == 0 { local_min[0] } else { local_max[0] }) * tr.scale[0],
                    (if iy == 0 { local_min[1] } else { local_max[1] }) * tr.scale[1],
                    (if iz == 0 { local_min[2] } else { local_max[2] }) * tr.scale[2],
                ];
                let r = rotate_quat_xyzw(tr.rotation_xyzw, corner);
                for k in 0..3 {
                    let p = r[k] + tr.translation[k];
                    mn[k] = mn[k].min(p);
                    mx[k] = mx[k].max(p);
                }
            }
        }
    }
    (mn, mx)
}

struct ContactInstance<'a> {
    source: &'a rve_scene::scene3d::Scene3d,
    duration: u64,
    samples: Vec<(u64, rve_scene::FrameSample)>,
}

fn collect_contact_samples<'a>(
    visual: &EvaluatedVisual<'a, rve_scene::FrameSample>,
    version: u32,
    frame: u64,
    prefix: &str,
    instances: &mut BTreeMap<String, ContactInstance<'a>>,
    remaining: &mut usize,
) -> bool {
    for item in &visual.layers {
        let layer = item.layer;
        let id = layer.id.replace('~', "~0").replace('/', "~1");
        let path = if prefix.is_empty() {
            id
        } else {
            format!("{prefix}/{id}")
        };
        if let Some(child) = item.child.as_deref()
            && !collect_contact_samples(child, version, frame, &path, instances, remaining)
        {
            return false;
        }
        let source = match &layer.content {
            Content::Scene3d { scene } | Content::Scene3dTextured { scene, .. } => scene,
            _ => continue,
        };
        // The evaluated owner clock includes every composition's retiming.
        let Some(local) = layer.local_sample(visual.frame) else {
            continue;
        };
        if *remaining == 0 {
            return false;
        }
        *remaining -= 1;
        instances
            .entry(path)
            .or_insert_with(|| ContactInstance {
                source,
                duration: layer.content_duration(version, visual.visual.duration_frames),
                samples: Vec::new(),
            })
            .samples
            .push((frame, local));
    }
    true
}

fn analyze_scene3d_contacts(scene: &Scene, frames: &[u64], issues: &mut Vec<QaIssue>) -> Value {
    analyze_contacts_with_budget(scene, frames, issues, 200_000)
}

fn analyze_contacts_with_budget(
    scene: &Scene,
    frames: &[u64],
    issues: &mut Vec<QaIssue>,
    mut remaining_faces: usize,
) -> Value {
    use rve_scene::scene3d::{SourceLimits3d, Transform3d};
    use rve_scene::scene3d_eval::sample_scene3d;

    // Cache unchanged poses (especially large static meshes behind moving hands).
    struct Geometry<'a> {
        id: &'a str,
        pose: Transform3d,
        bounds: ([f64; 3], [f64; 3]),
        surface: Option<surface::Surface>,
        indexed: bool,
    }
    #[derive(Default)]
    struct Pair {
        frames: Vec<u64>,
        bounds_only: Vec<u64>,
        max_overlap: f64,
        min_gap: Option<f64>,
        surface_result: Option<bool>,
    }
    // Above either budget preserve the conservative broad-phase warning.
    let mut remaining_tests = 32_000_000;
    let mut remaining_pairs = 1_000_000_usize;
    let mut separated_surfaces = 0_usize;
    let mut layers_checked = 0_usize;
    let mut objects_checked = 0_usize;
    let mut intersections = 0_usize;
    let mut contacts = 0_usize;
    let mut near_gaps = 0_usize;
    let mut pairs = Vec::new();

    let mut instances = BTreeMap::new();
    let mut remaining_samples = 32_768;
    for &frame in frames {
        let Ok(visual) = scene.evaluate_tree_sample(rve_scene::FrameSample::integer(frame)) else {
            issues.push(QaIssue::simple(
                "error",
                "scene3d_contact_sample",
                format!("cannot evaluate composition at frame {frame}"),
            ));
            break;
        };
        if !collect_contact_samples(
            &visual,
            scene.schema_version,
            frame,
            "",
            &mut instances,
            &mut remaining_samples,
        ) {
            issues.push(QaIssue::simple(
                "warning",
                "scene3d_contact_budget",
                "3D sampling exceeded 32,768 layer samples".to_owned(),
            ));
            break;
        }
    }
    'layers: for (path, instance) in instances {
        let s3d = instance.source;
        layers_checked += 1;
        let bounds: Vec<_> = s3d
            .meshes
            .iter()
            .map(|m| mesh_local_aabb(&m.source))
            .collect();
        let duration = instance.duration;
        let mut cache: Vec<Option<Geometry>> = (0..s3d.objects.len()).map(|_| None).collect();
        let mut results: BTreeMap<(&str, &str), Pair> = BTreeMap::new();
        for (frame, local) in instance.samples {
            // Even tiny instanced objects can create quadratic reports. Never
            // certify a scene when the global sampling budget is exhausted.
            let count = cache.len();
            let sample_pairs = count.saturating_mul(count.saturating_sub(1)) / 2;
            if sample_pairs > remaining_pairs {
                issues.push(QaIssue::simple(
                    "warning",
                    "scene3d_contact_budget",
                    format!("contact sampling stopped at layer `{path}`, frame {frame}: pair budget exceeded"),
                ));
                break;
            }
            remaining_pairs -= sample_pairs;
            let state =
                match sample_scene3d(s3d, local, duration, &SourceLimits3d::default(), &path) {
                    Ok(state) => state,
                    Err(err) => {
                        issues.push(QaIssue::simple(
                            "error",
                            "scene3d_contact_sample",
                            format!("contact evaluation failed at frame {frame}: {err}"),
                        ));
                        break;
                    }
                };
            let mut changed = vec![false; cache.len()];
            for object in state.objects() {
                let index = object.source_index;
                let Some((min, max)) = bounds[object.mesh_index] else {
                    continue;
                };
                let tr = object.transform;
                let pose = Transform3d {
                    translation: tr.pose.translation,
                    rotation_xyzw: tr.pose.rotation.to_array(),
                    scale: tr.scale,
                };
                if cache[index].as_ref().is_some_and(|g| g.pose == pose) {
                    continue;
                }
                changed[index] = true;
                if cache[index].is_none() {
                    objects_checked += 1;
                }
                cache[index] = Some(Geometry {
                    id: &s3d.objects[index].id,
                    bounds: world_aabb(min, max, &pose),
                    // Exhausting the triangle budget must not hide flat crossings.
                    indexed: matches!(
                        s3d.meshes[object.mesh_index].source,
                        rve_scene::scene3d::MeshSource3d::Indexed { .. }
                    ),
                    surface: surface::Surface::from_mesh(
                        &s3d.meshes[object.mesh_index].source,
                        &pose,
                        &mut remaining_faces,
                    ),
                    pose,
                });
            }
            for (i, a) in cache.iter().enumerate() {
                let Some(a) = a else { continue };
                for (j, b) in cache.iter().enumerate().skip(i + 1) {
                    let Some(b) = b else { continue };
                    let key = (a.id, b.id);
                    if !changed[i] && !changed[j] {
                        if let Some(pair) = results.get_mut(&key)
                            && pair.surface_result != Some(false)
                            && !pair.frames.is_empty()
                        {
                            pair.frames.push(frame);
                            if pair.surface_result.is_none() {
                                pair.bounds_only.push(frame);
                            }
                        }
                        continue;
                    }
                    let mut overlap_min = f64::INFINITY;
                    let mut gap_sq = 0.0_f64;
                    for k in 0..3 {
                        let ov =
                            a.bounds.1[k].min(b.bounds.1[k]) - a.bounds.0[k].max(b.bounds.0[k]);
                        overlap_min = overlap_min.min(ov);
                        if ov < 0.0 {
                            gap_sq += ov * ov;
                        }
                    }
                    if overlap_min > 0.01 || (overlap_min >= 0. && a.indexed && b.indexed) {
                        let pair = results.entry(key).or_default();
                        let relation = a
                            .surface
                            .as_ref()
                            .zip(b.surface.as_ref())
                            .and_then(|(left, right)| left.relation(right, &mut remaining_tests));
                        pair.surface_result = relation.map(|r| r == surface::Relation::Crossing);
                        match relation {
                            Some(surface::Relation::Separated) => {
                                separated_surfaces += 1;
                                continue;
                            }
                            Some(surface::Relation::Touch) => {
                                pair.min_gap = Some(0.);
                                continue;
                            }
                            _ => (),
                        }
                        if pair.surface_result.is_none() {
                            pair.bounds_only.push(frame);
                        }
                        pair.max_overlap = pair.max_overlap.max(overlap_min);
                        pair.frames.push(frame);
                    } else {
                        let gap = gap_sq.sqrt();
                        if let Some(pair) = results.get_mut(&key) {
                            pair.surface_result = Some(false);
                        }
                        if gap <= 0.25 {
                            let pair = results.entry(key).or_default();
                            pair.min_gap = Some(pair.min_gap.unwrap_or(gap).min(gap));
                        }
                    }
                }
            }
        }
        for ((a, b), pair) in results {
            if let Some(&first) = pair.frames.first() {
                intersections += 1;
                let pen = (pair.max_overlap * 1000.).round() / 1000.;
                let evidence = if pair.bounds_only.is_empty() {
                    "indexed_surfaces"
                } else if pair.bounds_only.len() == pair.frames.len() {
                    "bounds_only"
                } else {
                    "mixed"
                };
                let mut issue = QaIssue::simple(
                    "warning",
                    "scene3d_object_intersection",
                    format!(
                        "3D layer `{}` objects `{a}` and `{b}` overlap ({evidence}, bounds overlap={pen:.3}, first frame {first})",
                        path
                    ),
                );
                issue.frame = Some(first);
                issue.time_seconds = Some(frame_time_seconds(scene, first));
                issues.push(issue);
                pairs.push(json!({
                    "layer": path, "a": a, "b": b, "status": "INTERSECTING",
                    "evidence": evidence, "frames": pair.frames,
                    "bounds_only_frames": pair.bounds_only, "penetration": pen,
                }));
            } else if let Some(gap) = pair.min_gap {
                let status = if gap <= 0.02 {
                    contacts += 1;
                    "CONTACT"
                } else {
                    near_gaps += 1;
                    "NEAR_GAP"
                };
                pairs.push(json!({
                    "layer": path, "a": a, "b": b,
                    "status": status, "gap": (gap * 1000.).round() / 1000.,
                }));
            }
            if pairs.len() >= 32_768 {
                issues.push(QaIssue::simple(
                    "warning",
                    "scene3d_contact_budget",
                    "contact report reached its 32,768-pair limit".to_owned(),
                ));
                break 'layers;
            }
        }
    }
    json!({
        "layers_checked": layers_checked,
        "objects_checked": objects_checked,
        "separated_surfaces": separated_surfaces,
        "intersections": intersections,
        "contacts": contacts,
        "near_gaps": near_gaps,
        "pairs": pairs,
    })
}

fn analyze_scene3d_topology(scene: &Scene, issues: &mut Vec<QaIssue>) -> Value {
    let limits = rve_scene::scene3d::SourceLimits3d::default();
    let max_bytes = 32 * 1024 * 1024;
    let mut meshes_checked = 0_usize;
    let mut total_triangles = 0_usize;
    let mut degenerate_triangles = 0_usize;
    let mut offscreen_objects = 0_usize;

    for layer in &scene.layers {
        let s3d = match &layer.content {
            Content::Scene3d { scene } => scene,
            Content::Scene3dTextured { scene, .. } => scene,
            _ => continue,
        };
        let mut mesh_bounds = std::collections::HashMap::new();
        for mesh in &s3d.meshes {
            if let Some(b) = mesh_local_aabb(&mesh.source) {
                mesh_bounds.insert(mesh.id.as_str(), b);
            }
            if let Ok(gm) =
                rve_render::scene3d::mesh::generate_mesh(&mesh.source, &limits, max_bytes, &mesh.id)
            {
                meshes_checked += 1;
                let verts = gm.vertices();
                for &[i0, i1, i2] in gm.triangles() {
                    total_triangles += 1;
                    let a = verts[i0 as usize].position;
                    let b = verts[i1 as usize].position;
                    let c = verts[i2 as usize].position;
                    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                    let cx = ab[1] * ac[2] - ab[2] * ac[1];
                    let cy = ab[2] * ac[0] - ab[0] * ac[2];
                    let cz = ab[0] * ac[1] - ab[1] * ac[0];
                    if cx * cx + cy * cy + cz * cz <= 1e-18 {
                        degenerate_triangles += 1;
                    }
                }
            }
        }
        // Check whether any 3D object's bounding sphere sits completely behind the camera or past far plane.
        let cam_pos = s3d.camera.pose.translation;
        let q = s3d.camera.pose.rotation_xyzw;
        let inv_q = [-q[0], -q[1], -q[2], q[3]];
        for obj in &s3d.objects {
            let Some(&(lmin, lmax)) = mesh_bounds.get(obj.mesh.as_str()) else {
                continue;
            };
            let (wmin, wmax) = world_aabb(lmin, lmax, &obj.transform);
            let center = [
                (wmin[0] + wmax[0]) * 0.5,
                (wmin[1] + wmax[1]) * 0.5,
                (wmin[2] + wmax[2]) * 0.5,
            ];
            let radius = (((wmax[0] - wmin[0]).powi(2)
                + (wmax[1] - wmin[1]).powi(2)
                + (wmax[2] - wmin[2]).powi(2))
            .sqrt())
                * 0.5;
            let rel = [
                center[0] - cam_pos[0],
                center[1] - cam_pos[1],
                center[2] - cam_pos[2],
            ];
            let view = rotate_quat_xyzw(inv_q, rel);
            // Camera looks along -Z, so visible objects have view[2] in [-far, -near].
            let depth = -view[2];
            if depth + radius < s3d.camera.near || depth - radius > s3d.camera.far {
                offscreen_objects += 1;
                issues.push(QaIssue::simple(
                    "warning",
                    "scene3d_offscreen_object",
                    format!(
                        "3D layer `{}` object `{}` is outside camera near/far frustum (depth={depth:.2})",
                        layer.id, obj.id
                    ),
                ));
            }
        }
    }

    if degenerate_triangles > 0 {
        issues.push(QaIssue::simple(
            "warning",
            "scene3d_degenerate_triangles",
            format!("3D scenes contain {degenerate_triangles} zero-area degenerate triangle(s)"),
        ));
    }

    json!({
        "meshes_checked": meshes_checked,
        "total_triangles": total_triangles,
        "degenerate_triangles": degenerate_triangles,
        "offscreen_objects": offscreen_objects,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn root_caption_checks_the_projected_head_in_a_sequence() {
        use rve_compose::prelude::*;
        // Local origin is far from the final face. Rotation swaps the ellipse radii.
        let mut rig = rve_scene::Rig::default();
        rig.bones.push(rve_scene::Bone {
            id: "head".into(),
            parent: None,
            rest: rve_scene::BoneTransform {
                x: 150.,
                y: 110.,
                rotation_degrees: 90.,
                scale_x: 1.5,
                ..Default::default()
            },
        });
        let face = Film::new(300, 400, 30, 30)
            .rig(rig)
            .add(Layer::circle("face", 0., 0., 50., Color::hex("#eeaa80")).attached("head"));
        for (y, expected) in [(148., 1), (280., 0)] {
            let scene = Film::sequence([face.clone()])
                .unwrap()
                .font(Font::new("body", "font.ttf", "Noto Sans"))
                .add(Layer::text(
                    "caption",
                    "ABC",
                    128.,
                    y,
                    20.,
                    Color::hex("#ffffff"),
                    "body",
                ))
                .validated_scene()
                .unwrap();
            let mut issues = vec![];
            let audit = audit_scene_layout(&scene, &[0, 10], &mut issues, &[]);
            assert_eq!(audit["overflows"], 0, "{audit}");
            assert_eq!(audit["overlaps"], expected, "{audit}");
        }
    }

    #[test]
    fn qa_check_passes_animated_scene_and_flags_blank_frozen_scene() {
        let dir = std::env::temp_dir().join(format!(
            "rve-qa-check-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();

        let good_path = dir.join("good.json");
        fs::write(
            &good_path,
            serde_json::to_vec(&json!({
                "schema_version": rve_scene::SCHEMA_VERSION,
                "name": "animated-ok",
                "width": 64,
                "height": 64,
                "fps": {"numerator": 30, "denominator": 1},
                "duration_frames": 60,
                "background": [0.1, 0.12, 0.18, 1.0],
                "fonts": [],
                "layers": [{
                    "id": "mover",
                    "content": {"type": "rect", "width": 20, "height": 20, "radius": 4},
                    "color": [0.95, 0.75, 0.2, 1.0],
                    "transform": {"x": 4.0, "y": 20.0},
                    "animations": [{
                        "property": "x",
                        "keyframes": [
                            {"frame": 0, "value": 4.0},
                            {"frame": 59, "value": 40.0}
                        ]
                    }]
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let good_project = Project::open(&good_path).unwrap();
        let good_report = run_qa_on_project(&good_project, 6, 3, Backend::Cpu).unwrap();
        assert_eq!(good_report["verdict"], "pass", "{good_report}");
        assert_eq!(good_report["score"], 100);
        assert_eq!(good_report["determinism"]["passed"], true);
        assert_eq!(good_report["determinism"]["checked_frames"], 3);

        let blank_path = dir.join("blank.json");
        fs::write(
            &blank_path,
            serde_json::to_vec(&json!({
                "schema_version": rve_scene::SCHEMA_VERSION,
                "name": "all-black",
                "width": 64,
                "height": 64,
                "fps": {"numerator": 30, "denominator": 1},
                "duration_frames": 60,
                "background": [0.0, 0.0, 0.0, 1.0],
                "fonts": [],
                "layers": []
            }))
            .unwrap(),
        )
        .unwrap();
        let blank_project = Project::open(&blank_path).unwrap();
        let blank_report = run_qa_on_project(&blank_project, 5, 2, Backend::Cpu).unwrap();
        assert_ne!(blank_report["verdict"], "pass");
        assert!(
            blank_report["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["code"] == "blank_or_black_frame")
        );

        // Scene with held sibling overlap (`code_diff` colliding with `pip` inset) + canvas overflow.
        let overlap_path = dir.join("overlap.json");
        fs::write(
            &overlap_path,
            serde_json::to_vec(&json!({
                "schema_version": rve_scene::SCHEMA_VERSION,
                "name": "overlap-check",
                "width": 1280,
                "height": 720,
                "fps": {"numerator": 30, "denominator": 1},
                "duration_frames": 60,
                "background": [0.05, 0.07, 0.12, 1.0],
                "fonts": [],
                "compositions": [
                    {
                        "id": "pip-comp",
                        "width": 1200,
                        "height": 640,
                        "duration_frames": 60,
                        "background": [0.0, 0.0, 0.0, 0.0],
                        "layers": [
                            {"id": "pip-main", "content": {"type": "rect", "width": 1200, "height": 640}, "color": [0.06, 0.09, 0.16, 1.0], "transform": {"x": 0.0, "y": 0.0}},
                            {"id": "pip-inset", "content": {"type": "rect", "width": 360, "height": 220}, "color": [0.1, 0.4, 0.9, 1.0], "transform": {"x": 800.0, "y": 390.0}}
                        ]
                    },
                    {
                        "id": "diff-comp",
                        "width": 840,
                        "height": 480,
                        "duration_frames": 60,
                        "background": [0.0, 0.0, 0.0, 0.0],
                        "layers": [
                            {"id": "diff-bg", "content": {"type": "rect", "width": 840, "height": 480}, "color": [0.12, 0.14, 0.2, 1.0], "transform": {"x": 0.0, "y": 0.0}}
                        ]
                    }
                ],
                "layers": [
                    {"id": "pip", "content": {"type": "composition", "composition": "pip-comp"}, "color": [1.0, 1.0, 1.0, 1.0], "transform": {"x": 40.0, "y": 40.0}},
                    {"id": "diff", "content": {"type": "composition", "composition": "diff-comp"}, "color": [1.0, 1.0, 1.0, 1.0], "transform": {"x": 80.0, "y": 100.0}},
                    {"id": "off-edge", "content": {"type": "rect", "width": 200, "height": 80}, "color": [0.9, 0.3, 0.2, 1.0], "transform": {"x": 1160.0, "y": 20.0}}
                ]
            }))
            .unwrap(),
        )
        .unwrap();
        let overlap_project = Project::open(&overlap_path).unwrap();
        let overlap_report = run_qa_on_project(&overlap_project, 4, 0, Backend::Cpu).unwrap();
        let issue_codes: Vec<&str> = overlap_report["issues"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|i| i["code"].as_str())
            .collect();
        assert!(
            issue_codes.contains(&"content_overlap"),
            "expected content_overlap in {overlap_report}"
        );
        assert!(
            issue_codes.contains(&"canvas_overflow"),
            "expected canvas_overflow in {overlap_report}"
        );
        assert_eq!(overlap_report["verdict"], "fail");
        let mut remaining = Vec::new();
        let layout = audit_scene_layout(
            &overlap_project.scene,
            &[0, 10, 20],
            &mut remaining,
            &[parse_overlap("pip/pip-inset,diff").unwrap()],
        );
        assert_eq!(layout["intentional_overlaps"].as_array().unwrap().len(), 1);
        assert_eq!(layout["overlaps"], 0);
        assert!(
            remaining
                .iter()
                .any(|issue| issue.code == "canvas_overflow")
        );
        assert!(parse_overlap("diff,diff").is_err());
        assert!(parse_overlap("diff,").is_err());
        assert!(!is_decorative_or_backdrop_id("watch-main-hand"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn audio_qa_detects_dc_offset_cut_end_and_reports_av_sync() {
        let dir = std::env::temp_dir().join(format!("rve_qa_audio_metrics_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let wav_path = dir.join("dc_cut.wav");
        // Constant +0.25 DC bias with abrupt non-zero start/end.
        let bad_samples = vec![0.25_f32; 48_000];
        let file = fs::File::create(&wav_path).unwrap();
        rve_audio::sfx::write_mono_wav(file, 48_000, &bad_samples).unwrap();

        let scene_path = dir.join("scene.json");
        fs::write(
            &scene_path,
            serde_json::to_string_pretty(&json!({
                "schema_version": 27,
                "name": "audio_qa_test",
                "width": 160,
                "height": 90,
                "fps": {"numerator": 30, "denominator": 1},
                "duration_frames": 30,
                "background": [0.1, 0.1, 0.15, 1.0],
                "fonts": [],
                "assets": [],
                "audio": {
                    "sample_rate": 48000,
                    "channels": 1,
                    "assets": [{"id": "bad", "path": "dc_cut.wav"}],
                    "tracks": [{"id": "t1", "asset": "bad", "start_frame": 0, "end_frame": 30, "gain": 1.0, "channel_map": [[1.0]]}]
                },
                "layers": [
                    {
                        "id": "mover",
                        "content": {"type": "circle", "radius": 20.0},
                        "color": [0.9, 0.5, 0.2, 1.0],
                        "transform": {"x": 20.0, "y": 45.0},
                        "animations": [{
                            "property": "x",
                            "keyframes": [
                                {"frame": 0, "value": 20.0, "easing": {"type": "linear"}},
                                {"frame": 29, "value": 140.0, "easing": {"type": "linear"}}
                            ]
                        }]
                    }
                ]
            }))
            .unwrap(),
        )
        .unwrap();
        let project = Project::open(&scene_path).unwrap();
        let report = run_qa_on_project(&project, 4, 0, Backend::Cpu).unwrap();
        let codes: Vec<&str> = report["issues"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|i| i["code"].as_str())
            .collect();
        assert!(
            codes.contains(&"audio_dc_offset"),
            "expected audio_dc_offset in {report}"
        );
        assert!(
            codes.contains(&"audio_cut_end"),
            "expected audio_cut_end in {report}"
        );
        assert!(report["audio"]["av_sync"].is_object());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scene3d_contact_graph_flags_intersections_and_recognizes_clean_contact() {
        use rve_scene::scene3d::{
            AlphaMode3d, Camera3d, CullMode3d, DirectionalLight3d, Material3d, Mesh3d,
            MeshSource3d, Object3d, Pose3d, PoseAnimation3d, Projection3d, Scene3d, Shadow3d,
            SpatialSamples3d, Transform3d, TransformAnimation3d,
        };
        use std::sync::Arc;

        let make_scene3d = |top_y: f64| -> Scene {
            let s3d = Scene3d {
                width: 160,
                height: 120,
                clear_rgba: [0.05, 0.06, 0.08, 1.0],
                samples: SpatialSamples3d::Center,
                ambient_rgb: [0.25, 0.25, 0.25],
                environment_asset: None,
                camera: Camera3d {
                    pose: Pose3d {
                        translation: [0.0, 0.5, 4.0],
                        rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                    },
                    projection: Projection3d::Perspective {
                        vertical_fov_degrees: 45.0,
                    },
                    near: 0.1,
                    far: 50.0,
                    animations: PoseAnimation3d {
                        translation: Vec::new(),
                        rotation: Vec::new(),
                    },
                    depth_of_field: None,
                    focus_object: None,
                    atmosphere: None,
                },
                meshes: vec![Mesh3d {
                    id: "unit-box".into(),
                    source: MeshSource3d::Box {
                        size: [1.0, 1.0, 1.0],
                    },
                }],
                materials: vec![Material3d {
                    id: "mat".into(),
                    base_rgba: [0.7, 0.7, 0.8, 1.0],
                    alpha: AlphaMode3d::Opaque {},
                    diffuse: 0.8,
                    specular_rgb: [0.2, 0.2, 0.2],
                    shininess: 32.0,
                    cull: CullMode3d::Back,
                    pbr: None,
                }],
                objects: vec![
                    Object3d {
                        id: "base".into(),
                        mesh: "unit-box".into(),
                        material: "mat".into(),
                        transform: Transform3d {
                            translation: [0.0, 0.0, 0.0],
                            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                            scale: [1.0, 1.0, 1.0],
                        },
                        animations: TransformAnimation3d {
                            translation: Vec::new(),
                            rotation: Vec::new(),
                            scale: Vec::new(),
                        },
                        casts_shadow: false,
                        receives_shadow: false,
                    },
                    Object3d {
                        id: "top".into(),
                        mesh: "unit-box".into(),
                        material: "mat".into(),
                        transform: Transform3d {
                            translation: [0.0, top_y, 0.0],
                            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                            scale: [1.0, 1.0, 1.0],
                        },
                        animations: TransformAnimation3d {
                            translation: Vec::new(),
                            rotation: Vec::new(),
                            scale: Vec::new(),
                        },
                        casts_shadow: false,
                        receives_shadow: false,
                    },
                ],
                lights: vec![DirectionalLight3d {
                    id: "key".into(),
                    linear_rgb: [1.0, 1.0, 1.0],
                    intensity: 1.0,
                    intensity_keys: Vec::new(),
                    rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                    rotation_keys: Vec::new(),
                    shadow: Shadow3d::None {},
                    emitter: None,
                    position_tracks: Vec::new(),
                }],
            };
            let mut scene = rve_scene::parse_scene_bytes(
                &serde_json::to_vec(&json!({
                    "schema_version": 35,
                    "name": "contact-test",
                    "width": 160,
                    "height": 120,
                    "fps": {"numerator": 30, "denominator": 1},
                    "duration_frames": 4,
                    "background": [0.05, 0.05, 0.08, 1.0],
                    "fonts": [],
                    "layers": []
                }))
                .unwrap(),
            )
            .unwrap();
            scene.layers.push(rve_scene::Layer::for_duration(
                "stage".into(),
                Content::Scene3d {
                    scene: Arc::new(s3d),
                },
                4,
            ));
            scene
        };

        // Intersecting boxes (top_y = 0.5 => penetration = 0.5 > 0.01).
        let mut issues_hit = Vec::new();
        let report_hit = analyze_scene3d_contacts(&make_scene3d(0.5), &[0], &mut issues_hit);
        assert_eq!(report_hit["intersections"].as_u64(), Some(1));
        assert!(
            issues_hit
                .iter()
                .any(|i| i.code == "scene3d_object_intersection")
        );

        // Clean flush contact (top_y = 1.0 => gap == 0.0).
        let mut issues_clean = Vec::new();
        let report_clean = analyze_scene3d_contacts(&make_scene3d(1.0), &[0], &mut issues_clean);
        assert_eq!(report_clean["intersections"].as_u64(), Some(0));
        assert_eq!(report_clean["contacts"].as_u64(), Some(1));
        assert!(issues_clean.is_empty());

        // Two consecutive hits followed by a held clear pose must create
        // only one finding and must not reuse the earlier hit on frame 3.
        let mut animated = make_scene3d(2.);
        let Content::Scene3d { scene: source } = &mut animated.layers[0].content else {
            unreachable!()
        };
        Arc::make_mut(source).objects[1]
            .animations
            .translation
            .push(rve_scene::scene3d::AxisTrack3d {
                axis: rve_scene::scene3d::Axis3d::Y,
                keyframes: [(0, 0.5), (2, 2.)]
                    .into_iter()
                    .map(|(frame, value)| rve_scene::Keyframe {
                        frame,
                        value,
                        easing: rve_scene::Easing::Step,
                    })
                    .collect(),
            });
        let mut findings = Vec::new();
        let report = analyze_scene3d_contacts(&animated, &[0, 1, 2, 3], &mut findings);
        assert_eq!(findings.len(), 1);
        assert_eq!(report["pairs"][0]["frames"], json!([0, 1]));
        assert_eq!(report["pairs"][0]["bounds_only_frames"], json!([0, 1]));
        assert_eq!(report["intersections"], 1);

        let mut nested = animated.clone();
        nested.duration_frames = 6;
        nested.compositions.push(
            serde_json::from_value(json!({
                "id":"mechanism", "duration_frames":4, "width":160,"height":120,
                "background":[0.,0.,0.,0.],"layers":animated.layers,
            }))
            .unwrap(),
        );
        nested.layers = [("first", 0), ("later", 2)]
            .into_iter()
            .map(|(id, start)| {
                let mut layer = Layer::for_duration(
                    id.into(),
                    Content::Composition {
                        composition: "mechanism".into(),
                    },
                    start + 4,
                );
                layer.start_frame = start;
                layer
            })
            .collect();
        nested.validate().unwrap();
        let report = analyze_scene3d_contacts(&nested, &[0, 1, 2, 3, 4, 5], &mut Vec::new());
        assert_eq!(report["pairs"][0]["layer"], "first/stage");
        assert_eq!(report["pairs"][0]["frames"], json!([0, 1]));
        assert_eq!(report["pairs"][1]["layer"], "later/stage");
        assert_eq!(report["pairs"][1]["frames"], json!([2, 3]));

        // A transverse intersection can have zero bounding-box thickness.
        let mut flat = make_scene3d(0.);
        let Content::Scene3d { scene: source } = &mut flat.layers[0].content else {
            unreachable!()
        };
        let source = Arc::make_mut(source);
        let indexed = |points: [[f64; 3]; 3]| MeshSource3d::Indexed {
            vertices: points
                .map(|position| rve_scene::scene3d::Vertex3d {
                    position,
                    normal: [0., 0., 1.],
                    color: [1.; 4],
                })
                .to_vec(),
            triangles: vec![[0, 1, 2]],
        };
        source.meshes[0].source = indexed([[0., 0., 0.], [2., 0., 0.], [0., 2., 0.]]);
        source.meshes.push(Mesh3d {
            id: "blade".into(),
            source: indexed([[0.2, 0.2, -1.], [0.2, 0.2, 1.], [2., 1., 1.]]),
        });
        source.objects[1].mesh = "blade".into();
        flat.validate().unwrap();
        let report = analyze_scene3d_contacts(&flat, &[0, 1], &mut Vec::new());
        assert_eq!(report["intersections"], 1);
        let fallback = super::analyze_contacts_with_budget(&flat, &[0, 1], &mut Vec::new(), 1);
        assert_eq!(fallback["pairs"][0]["bounds_only_frames"], json!([0, 1]));
        assert_eq!(fallback["contacts"], 0);
        assert_eq!(report["pairs"][0]["frames"], json!([0, 1]));
        let Content::Scene3d { scene: source } = &mut flat.layers[0].content else {
            unreachable!()
        };
        Arc::make_mut(source).objects[1].transform.translation[2] = 1.;
        let report = analyze_scene3d_contacts(&flat, &[0, 1], &mut Vec::new());
        assert_eq!(report["intersections"], 0);
        assert_eq!(report["contacts"], 1);
    }
}
