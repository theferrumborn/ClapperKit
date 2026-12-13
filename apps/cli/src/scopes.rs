//! Pure-Rust video scopes & color telemetry (`rve scopes`):
//! - 256-bin Luma/RGB Histogram
//! - RGB Parade
//! - Luma Waveform
//! - Rec.709 YUV Vectorscope with 123-degree skin-tone indicator line
//!
//! Renders a 2×2 diagnostic PNG when `--output` is supplied and always returns compact
//! color/exposure telemetry JSON (`clipped_highlights_pct`, `crushed_shadows_pct`,
//! `mean_luma`, `rgb_balance`, `dynamic_range_ratio`).

use clap::Args;
use rve_project::Project;
use rve_render::{Frame, Renderer};
use serde_json::{Value, json};
use std::error::Error;
use std::fs;
use std::path::PathBuf;

use crate::cli_args::BackendChoice;

#[derive(Args)]
pub(crate) struct ScopesArgs {
    /// Input scene JSON path.
    pub(crate) scene: PathBuf,
    /// Frame index to measure (default 0).
    #[arg(long, default_value_t = 0)]
    pub(crate) frame: u64,
    /// Optional path to write a 2×2 diagnostic scopes PNG (Histogram, Waveform, RGB Parade, Vectorscope).
    #[arg(long)]
    pub(crate) output: Option<PathBuf>,
    /// Render backend (auto, cpu, gpu).
    #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
    pub(crate) backend: BackendChoice,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ColorMetrics {
    pub mean_luma: f64,
    pub p05_luma: f64,
    pub p95_luma: f64,
    pub clipped_highlights_pct: f64,
    pub crushed_shadows_pct: f64,
    pub mean_r: f64,
    pub mean_g: f64,
    pub mean_b: f64,
}

pub(crate) fn analyze_frame_color_metrics(frame: &Frame) -> ColorMetrics {
    let mut luma_hist = [0u64; 256];
    let mut sum_luma = 0.0_f64;
    let mut sum_r = 0.0_f64;
    let mut sum_g = 0.0_f64;
    let mut sum_b = 0.0_f64;
    let mut clipped = 0_u64;
    let mut crushed = 0_u64;
    let total = (frame.rgba.len() / 4).max(1) as u64;

    for px in frame.rgba.chunks_exact(4) {
        let r = f64::from(px[0]) / 255.0;
        let g = f64::from(px[1]) / 255.0;
        let b = f64::from(px[2]) / 255.0;
        let y = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
        let bin = (y * 255.0).round() as usize;
        luma_hist[bin.min(255)] += 1;
        sum_luma += y;
        sum_r += r;
        sum_g += g;
        sum_b += b;
        if px[0] >= 253 || px[1] >= 253 || px[2] >= 253 {
            clipped += 1;
        }
        if px[0] <= 4 && px[1] <= 4 && px[2] <= 4 {
            crushed += 1;
        }
    }

    let percentile = |q: f64| -> f64 {
        let target = (total as f64 * q).ceil() as u64;
        let mut acc = 0_u64;
        for (i, &c) in luma_hist.iter().enumerate() {
            acc += c;
            if acc >= target {
                return (i as f64) / 255.0;
            }
        }
        1.0
    };

    let inv = 1.0 / (total as f64);
    ColorMetrics {
        mean_luma: sum_luma * inv,
        p05_luma: percentile(0.05),
        p95_luma: percentile(0.95),
        clipped_highlights_pct: (clipped as f64) * 100.0 * inv,
        crushed_shadows_pct: (crushed as f64) * 100.0 * inv,
        mean_r: sum_r * inv,
        mean_g: sum_g * inv,
        mean_b: sum_b * inv,
    }
}

pub(crate) fn render_scopes_quad(frame: &Frame) -> Frame {
    const PW: usize = 256;
    const PH: usize = 256;
    const GW: usize = PW * 2;
    const GH: usize = PH * 2;
    let mut rgba = vec![0u8; GW * GH * 4];
    for px in rgba.chunks_exact_mut(4) {
        px[0] = 14;
        px[1] = 17;
        px[2] = 24;
        px[3] = 255;
    }

    let add_px = |buf: &mut [u8], x: usize, y: usize, r: u8, g: u8, b: u8| {
        if x < GW && y < GH {
            let o = (y * GW + x) * 4;
            buf[o] = buf[o].saturating_add(r);
            buf[o + 1] = buf[o + 1].saturating_add(g);
            buf[o + 2] = buf[o + 2].saturating_add(b);
        }
    };

    // Panel borders & graticule lines.
    for x in 0..GW {
        add_px(&mut rgba, x, PH, 32, 42, 58);
    }
    for y in 0..GH {
        add_px(&mut rgba, PW, y, 32, 42, 58);
    }

    let fw = (frame.width as usize).max(1);
    let fh = (frame.height as usize).max(1);
    let mut hr = [0u32; 256];
    let mut hg = [0u32; 256];
    let mut hb = [0u32; 256];

    for y in 0..fh {
        for x in 0..fw {
            let o = (y * fw + x) * 4;
            let r = frame.rgba[o];
            let g = frame.rgba[o + 1];
            let b = frame.rgba[o + 2];
            hr[usize::from(r)] += 1;
            hg[usize::from(g)] += 1;
            hb[usize::from(b)] += 1;

            // Top-right: Luma Waveform (x mapped to PW..2*PW, y inverted luma).
            let luma = (0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b))
                .clamp(0.0, 255.0) as usize;
            let wx = PW + (x * PW) / fw;
            let wy = (PH - 1).saturating_sub(luma);
            add_px(&mut rgba, wx, wy, 22, 34, 42);

            // Bottom-left: RGB Parade (3 horizontal thirds in 0..PW, PH..2*PH).
            let third = PW / 3;
            let px_r = (x * third) / fw;
            let px_g = third + (x * third) / fw;
            let px_b = 2 * third + (x * third) / fw;
            add_px(
                &mut rgba,
                px_r,
                PH + (PH - 1).saturating_sub(usize::from(r)),
                36,
                4,
                4,
            );
            add_px(
                &mut rgba,
                px_g,
                PH + (PH - 1).saturating_sub(usize::from(g)),
                4,
                36,
                4,
            );
            add_px(
                &mut rgba,
                px_b,
                PH + (PH - 1).saturating_sub(usize::from(b)),
                4,
                10,
                42,
            );

            // Bottom-right: Rec.709 YUV Vectorscope (Cb on X, Cr on -Y).
            let rf = f32::from(r) / 255.0;
            let gf = f32::from(g) / 255.0;
            let bf = f32::from(b) / 255.0;
            let cb = -0.1146 * rf - 0.3854 * gf + 0.5 * bf;
            let cr = 0.5 * rf - 0.4542 * gf - 0.0458 * bf;
            let vx = (PW as f32 + (PW as f32) * 0.5 + cb * (PW as f32) * 0.9)
                .clamp(PW as f32, (GW - 1) as f32) as usize;
            let vy = (PH as f32 + (PH as f32) * 0.5 - cr * (PH as f32) * 0.9)
                .clamp(PH as f32, (GH - 1) as f32) as usize;
            add_px(&mut rgba, vx, vy, 20, 32, 36);
        }
    }

    // Top-left: 256-bin RGB Histogram.
    let max_h = hr
        .iter()
        .chain(hg.iter())
        .chain(hb.iter())
        .copied()
        .max()
        .unwrap_or(1)
        .max(1) as f32;
    for bin in 0..256 {
        let rr = ((hr[bin] as f32 / max_h) * (PH as f32 - 8.0)).round() as usize;
        let gg = ((hg[bin] as f32 / max_h) * (PH as f32 - 8.0)).round() as usize;
        let bb = ((hb[bin] as f32 / max_h) * (PH as f32 - 8.0)).round() as usize;
        for dy in 0..rr {
            add_px(&mut rgba, bin, (PH - 1).saturating_sub(dy), 120, 0, 0);
        }
        for dy in 0..gg {
            add_px(&mut rgba, bin, (PH - 1).saturating_sub(dy), 0, 120, 0);
        }
        for dy in 0..bb {
            add_px(&mut rgba, bin, (PH - 1).saturating_sub(dy), 0, 0, 140);
        }
    }

    // Draw 123-degree skin-tone indicator line on the Vectorscope.
    let angle = 123.0_f32.to_radians();
    for step in 0..100 {
        let rad = step as f32;
        let sx = (PW as f32 + 128.0 + angle.cos() * rad).round() as usize;
        let sy = (PH as f32 + 128.0 - angle.sin() * rad).round() as usize;
        add_px(&mut rgba, sx, sy, 90, 65, 25);
    }

    Frame {
        width: GW as u32,
        height: GH as u32,
        rgba,
    }
}

pub(crate) fn run(args: ScopesArgs) -> Result<Value, Box<dyn Error>> {
    let project = Project::open(&args.scene)?;
    if args.frame >= project.scene.duration_frames {
        return Err("scopes --frame outside scene duration".into());
    }
    let mut renderer = Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        args.backend.engine()?,
    )?;
    let frame = renderer.render(&project.scene, args.frame)?;
    let m = analyze_frame_color_metrics(&frame);
    let output_str = if let Some(ref out) = args.output {
        if let Some(parent) = out.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let scopes_img = render_scopes_quad(&frame);
        scopes_img.save_png(out)?;
        Some(out.display().to_string())
    } else {
        None
    };

    let r3 = |v: f64| (v * 1000.0).round() / 1000.0;
    Ok(json!({
        "scene": project.scene.name,
        "frame": args.frame,
        "output": output_str,
        "mean_luma": r3(m.mean_luma),
        "p05_luma": r3(m.p05_luma),
        "p95_luma": r3(m.p95_luma),
        "dynamic_range_span": r3((m.p95_luma - m.p05_luma).max(0.0)),
        "clipped_highlights_pct": r3(m.clipped_highlights_pct),
        "crushed_shadows_pct": r3(m.crushed_shadows_pct),
        "rgb_balance": [r3(m.mean_r), r3(m.mean_g), r3(m.mean_b)],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_measure_clipping_and_render_512x512_quad() {
        let mut rgba = vec![0u8; 64 * 64 * 4];
        for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
            if i < 64 * 16 {
                px.copy_from_slice(&[255, 255, 255, 255]);
            } else {
                px.copy_from_slice(&[90, 120, 150, 255]);
            }
        }
        let frame = Frame {
            width: 64,
            height: 64,
            rgba,
        };
        let m = analyze_frame_color_metrics(&frame);
        assert!((m.clipped_highlights_pct - 25.0).abs() < 0.2);
        assert!(m.mean_b > m.mean_r);
        let quad = render_scopes_quad(&frame);
        assert_eq!((quad.width, quad.height), (512, 512));
        assert_eq!(quad.rgba.len(), 512 * 512 * 4);
    }
}
