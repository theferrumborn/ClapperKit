//! Side-by-side scene visual diff & SSIM comparison contact sheet (`rve compare-sheet`),
//! inspired by OpenDesign's `motion-compare.ts`.
//!
//! Renders matched timestamps from a reference scene and a candidate scene, computes
//! 8x8 tile luminance SSIM and mean absolute error, identifies the worst diverging frame,
//! and writes a 3-column `[Reference | Candidate | 4x Diff]` comparison PNG sheet.

use std::error::Error;
use std::fs;
use std::path::PathBuf;

use clap::Args;
use rve_project::Project;
use rve_render::{Backend, Frame, Renderer};
use rve_scene::Scene;
use serde_json::{Value, json};

use crate::cli_args::BackendChoice;
use crate::preview_sheet;

#[derive(Args)]
pub(crate) struct CompareSheet {
    /// Reference (baseline) scene JSON path.
    pub(crate) reference: PathBuf,
    /// Candidate (revised) scene JSON path.
    pub(crate) candidate: PathBuf,
    /// Output PNG path for the side-by-side comparison sheet (`[Reference | Candidate | 4x Diff]`); an existing file may be replaced.
    #[arg(long)]
    pub(crate) output: PathBuf,
    /// Number of matched timestamps to sample and compare (1..=12).
    #[arg(long, default_value_t = 6, value_parser = clap::value_parser!(u32).range(1..=12))]
    pub(crate) samples: u32,
    /// Rendering backend (`auto`, `cpu`, or `gpu`).
    #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
    pub(crate) backend: BackendChoice,
}

pub(crate) fn run(args: CompareSheet) -> Result<Value, Box<dyn Error>> {
    let backend = args.backend.engine()?;
    let ref_proj = Project::open(&args.reference)?;
    let cand_proj = Project::open(&args.candidate)?;
    if let Some(parent) = args.output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    ref_proj.check_output(&args.output)?;
    cand_proj.check_output(&args.output)?;
    compare_projects(&ref_proj, &cand_proj, &args.output, args.samples, backend)
}

pub(crate) fn compare_projects(
    ref_proj: &Project,
    cand_proj: &Project,
    output: &std::path::Path,
    samples: u32,
    backend: Backend,
) -> Result<Value, Box<dyn Error>> {
    let ref_dur = scene_duration_seconds(&ref_proj.scene);
    let cand_dur = scene_duration_seconds(&cand_proj.scene);
    let overlap_dur = ref_dur.min(cand_dur).max(0.0);
    let n = samples.clamp(1, 12) as usize;

    let mut ref_renderer =
        Renderer::new_with_inputs(&ref_proj.scene, ref_proj.render_inputs.clone(), backend)?;
    let mut cand_renderer =
        Renderer::new_with_inputs(&cand_proj.scene, cand_proj.render_inputs.clone(), backend)?;

    let (cell_w, cell_h) = scaled_cell(ref_proj.scene.width, ref_proj.scene.height, 640);
    let grid_w = cell_w * 3;
    let grid_h = cell_h * u32::try_from(n)?;
    let mut grid_rgba = vec![0_u8; (grid_w as usize) * (grid_h as usize) * 4];
    let cell_stride = (cell_w as usize) * 4;
    let grid_stride = (grid_w as usize) * 4;

    let mut pairs_json = Vec::with_capacity(n);
    let mut sum_ssim = 0.0_f64;
    let mut min_ssim = f64::INFINITY;
    let mut worst: Option<Value> = None;

    for i in 0..n {
        let t = if n <= 1 {
            0.0
        } else {
            // Avoid sampling the exclusive end instant by pulling the last sample back half a frame.
            let max_t = (overlap_dur - 1.0 / scene_fps(&ref_proj.scene).max(1.0)).max(0.0);
            (i as f64 / (n - 1) as f64) * max_t
        };
        let rf = time_to_frame(&ref_proj.scene, t);
        let cf = time_to_frame(&cand_proj.scene, t);

        let ref_img = ref_renderer.render(&ref_proj.scene, rf)?;
        let cand_raw = cand_renderer.render(&cand_proj.scene, cf)?;

        let ref_cell = preview_sheet::downscale_frame(&ref_img, cell_w, cell_h);
        let cand_cell = preview_sheet::downscale_frame(&cand_raw, cell_w, cell_h);
        let (ssim, mae, diff_cell) = compute_ssim_mae_and_diff(&ref_cell, &cand_cell);

        let row_y = i * (cell_h as usize);
        for (col, tile) in [&ref_cell, &cand_cell, &diff_cell].into_iter().enumerate() {
            let x_off = col * cell_stride;
            for y in 0..(cell_h as usize) {
                let src = y * cell_stride;
                let dst = (row_y + y) * grid_stride + x_off;
                grid_rgba[dst..dst + cell_stride]
                    .copy_from_slice(&tile.rgba[src..src + cell_stride]);
            }
        }

        sum_ssim += ssim;
        let pair_obj = json!({
            "time_seconds": (t * 1000.0).round() / 1000.0,
            "ref_frame": rf,
            "cand_frame": cf,
            "ssim": (ssim * 10_000.0).round() / 10_000.0,
            "mae": (mae * 1000.0).round() / 1000.0,
        });
        if ssim < min_ssim {
            min_ssim = ssim;
            worst = Some(pair_obj.clone());
        }
        pairs_json.push(pair_obj);
    }

    let sheet = Frame {
        width: grid_w,
        height: grid_h,
        rgba: grid_rgba,
    };
    sheet.save_png(output)?;

    let mean_ssim = sum_ssim / (n as f64);
    Ok(json!({
        "reference": ref_proj.scene.name,
        "candidate": cand_proj.scene.name,
        "reference_duration_seconds": (ref_dur * 1000.0).round() / 1000.0,
        "candidate_duration_seconds": (cand_dur * 1000.0).round() / 1000.0,
        "duration_delta_seconds": ((cand_dur - ref_dur) * 1000.0).round() / 1000.0,
        "samples": n,
        "mean_ssim": (mean_ssim * 10_000.0).round() / 10_000.0,
        "min_ssim": (min_ssim * 10_000.0).round() / 10_000.0,
        "worst": worst,
        "pairs": pairs_json,
        "output": fs::canonicalize(output)?,
        "columns": ["reference", "candidate", "diff_4x"],
        "width": grid_w,
        "height": grid_h,
        "cell_width": cell_w,
        "cell_height": cell_h,
    }))
}

fn scene_fps(scene: &Scene) -> f64 {
    f64::from(scene.fps.numerator.max(1)) / f64::from(scene.fps.denominator.max(1))
}

fn scene_duration_seconds(scene: &Scene) -> f64 {
    scene.duration_frames as f64 / scene_fps(scene)
}

fn time_to_frame(scene: &Scene, t: f64) -> u64 {
    if scene.duration_frames <= 1 {
        return 0;
    }
    let f = (t.max(0.0) * scene_fps(scene)).floor() as u64;
    f.min(scene.duration_frames - 1)
}

fn scaled_cell(w: u32, h: u32, max_w: u32) -> (u32, u32) {
    if w <= max_w {
        return (w.max(1), h.max(1));
    }
    let nw = max_w.max(1);
    let nh = ((u64::from(h) * u64::from(nw) + u64::from(w) / 2) / u64::from(w)).max(1) as u32;
    (nw, nh)
}

fn luma(px: &[u8]) -> f64 {
    0.2126 * f64::from(px[0]) + 0.7152 * f64::from(px[1]) + 0.0722 * f64::from(px[2])
}

/// Compute mean 8x8 tile luminance SSIM, channel MAE, and a 4x amplified visual diff tile.
fn compute_ssim_mae_and_diff(a: &Frame, b: &Frame) -> (f64, f64, Frame) {
    let w = a.width as usize;
    let h = a.height as usize;
    let px_count = (w * h).max(1);
    let mut diff_rgba = vec![0_u8; w * h * 4];
    let mut luma_a = vec![0.0_f64; w * h];
    let mut luma_b = vec![0.0_f64; w * h];
    let mut abs_sum = 0_u64;

    for idx in 0..(w * h) {
        let off = idx * 4;
        let pa = &a.rgba[off..off + 4];
        let pb = &b.rgba[off..off + 4];
        let dr = pa[0].abs_diff(pb[0]);
        let dg = pa[1].abs_diff(pb[1]);
        let db = pa[2].abs_diff(pb[2]);
        let da = pa[3].abs_diff(pb[3]);
        abs_sum += u64::from(dr) + u64::from(dg) + u64::from(db) + u64::from(da);
        let la = luma(pa);
        let lb = luma(pb);
        luma_a[idx] = la;
        luma_b[idx] = lb;

        // Visual diff tile: dim reference luma + bright red/amber 4x amplified delta.
        let delta = ((u16::from(dr) + u16::from(dg) + u16::from(db)) / 3) as u32;
        let amp = (delta * 4).min(255) as u8;
        let base = ((la * 0.28) as u8).min(80);
        diff_rgba[off] = base.saturating_add(amp);
        diff_rgba[off + 1] = base.saturating_add(amp / 4);
        diff_rgba[off + 2] = base;
        diff_rgba[off + 3] = 255;
    }

    let mae = abs_sum as f64 / (px_count as f64 * 4.0);

    // 8x8 tile SSIM with standard 8-bit constants C1=(0.01*255)^2, C2=(0.03*255)^2.
    const C1: f64 = 6.5025;
    const C2: f64 = 58.5225;
    let step = 8_usize;
    let mut ssim_sum = 0.0_f64;
    let mut tiles = 0_usize;
    let mut ty = 0;
    while ty < h {
        let y_end = (ty + step).min(h);
        let mut tx = 0;
        while tx < w {
            let x_end = (tx + step).min(w);
            let mut n = 0.0_f64;
            let mut mean_a = 0.0_f64;
            let mut mean_b = 0.0_f64;
            for y in ty..y_end {
                let row = y * w;
                for x in tx..x_end {
                    mean_a += luma_a[row + x];
                    mean_b += luma_b[row + x];
                    n += 1.0;
                }
            }
            mean_a /= n;
            mean_b /= n;
            let mut var_a = 0.0_f64;
            let mut var_b = 0.0_f64;
            let mut cov = 0.0_f64;
            for y in ty..y_end {
                let row = y * w;
                for x in tx..x_end {
                    let da = luma_a[row + x] - mean_a;
                    let db = luma_b[row + x] - mean_b;
                    var_a += da * da;
                    var_b += db * db;
                    cov += da * db;
                }
            }
            var_a /= n;
            var_b /= n;
            cov /= n;
            let num = (2.0 * mean_a * mean_b + C1) * (2.0 * cov + C2);
            let den = (mean_a * mean_a + mean_b * mean_b + C1) * (var_a + var_b + C2);
            ssim_sum += (num / den).clamp(-1.0, 1.0);
            tiles += 1;
            tx += step;
        }
        ty += step;
    }
    let ssim = if tiles > 0 {
        ssim_sum / tiles as f64
    } else {
        1.0
    };
    (
        ssim,
        mae,
        Frame {
            width: a.width,
            height: a.height,
            rgba: diff_rgba,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_sheet_reports_unit_ssim_for_identical_and_detects_shift() {
        let dir = std::env::temp_dir().join(format!(
            "rve-compare-sheet-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let make_scene = |name: &str, x: f64| {
            serde_json::to_vec(&json!({
                "schema_version": rve_scene::SCHEMA_VERSION,
                "name": name,
                "width": 64,
                "height": 48,
                "fps": {"numerator": 30, "denominator": 1},
                "duration_frames": 30,
                "background": [0.05, 0.08, 0.14, 1.0],
                "fonts": [],
                "layers": [{
                    "id": "box",
                    "content": {"type": "rect", "width": 24, "height": 24},
                    "color": [0.2, 0.7, 0.95, 1.0],
                    "transform": {"x": x, "y": 12.0}
                }]
            }))
            .unwrap()
        };
        let ref_p = dir.join("ref.json");
        let cand_p = dir.join("cand.json");
        fs::write(&ref_p, make_scene("ref", 8.0)).unwrap();
        fs::write(&cand_p, make_scene("cand", 32.0)).unwrap();
        let ref_proj = Project::open(&ref_p).unwrap();
        let cand_proj = Project::open(&cand_p).unwrap();

        let same_out = dir.join("same.png");
        let same = compare_projects(&ref_proj, &ref_proj, &same_out, 3, Backend::Cpu).unwrap();
        assert_eq!(same["mean_ssim"], 1.0);
        assert!(same_out.exists());

        let diff_out = dir.join("diff.png");
        let diff = compare_projects(&ref_proj, &cand_proj, &diff_out, 3, Backend::Cpu).unwrap();
        assert!(diff["min_ssim"].as_f64().unwrap() < 0.95, "{diff}");
        assert!(diff_out.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
