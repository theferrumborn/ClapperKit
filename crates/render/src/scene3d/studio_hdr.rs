//! Procedural Three.js `RoomEnvironment`-inspired Radiance RGBE (`.hdr`) studio
//! lighting presets for pure-Rust PBR image-based lighting.
//!
//! Generates deterministic 2:1 equirectangular HDR panoramas with softbox light
//! panels, rim strips, and bounce floors that decode directly through
//! `LinearLatLong::from_rgbe` without external HDR files.

use std::f64::consts::PI;

/// Built-in procedural HDRI studio lighting presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioEnvironmentPreset {
    /// Neutral photographic softbox studio (overhead + key + cool fill + rim).
    Studio,
    /// Warm gallery studio (amber key + cream overhead + slate fill + gold rim).
    WarmStudio,
    /// Cool product/tech studio (ice-blue key + bright overhead + cyan rim).
    CoolStudio,
    /// Golden-hour sky dome (low warm sun + amber horizon + violet-blue zenith).
    Sunset,
}

impl StudioEnvironmentPreset {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "studio" => Some(Self::Studio),
            "warm_studio" => Some(Self::WarmStudio),
            "cool_studio" => Some(Self::CoolStudio),
            "sunset" => Some(Self::Sunset),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Studio => "studio",
            Self::WarmStudio => "warm_studio",
            Self::CoolStudio => "cool_studio",
            Self::Sunset => "sunset",
        }
    }
}

/// Rectangular emissive softbox panel placed on the unit sphere via its center
/// direction, tangent basis, angular half-extents, soft falloff, and linear RGB radiance.
struct SoftboxPanel {
    dir: [f64; 3],
    half_u: f64,
    half_v: f64,
    feather: f64,
    radiance: [f64; 3],
}

fn normalize(v: [f64; 3]) -> [f64; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-12);
    [v[0] / len, v[1] / len, v[2] / len]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn eval_panel(panel: &SoftboxPanel, ray: [f64; 3]) -> [f64; 3] {
    let center = normalize(panel.dir);
    let forward = dot(ray, center);
    if forward <= 0.05 {
        return [0.0; 3];
    }
    // Build deterministic orthonormal tangent basis around panel center.
    let ref_up = if center[1].abs() > 0.92 {
        [0.0, 0.0, 1.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let right = normalize(cross(ref_up, center));
    let up = cross(center, right);
    // Project ray onto the panel plane tangent to the unit sphere.
    let u = dot(ray, right) / forward;
    let v = dot(ray, up) / forward;
    let du = (u.abs() - panel.half_u).max(0.0);
    let dv = (v.abs() - panel.half_v).max(0.0);
    let dist = (du * du + dv * dv).sqrt();
    let mask = 1.0 - smoothstep(0.0, panel.feather, dist);
    // Gentle cosine vignette across the softbox face for realistic falloff.
    let vignette = (0.75 + 0.25 * forward).clamp(0.0, 1.0);
    let w = mask * vignette;
    [
        panel.radiance[0] * w,
        panel.radiance[1] * w,
        panel.radiance[2] * w,
    ]
}

fn eval_preset_radiance(preset: StudioEnvironmentPreset, dir: [f64; 3]) -> [f32; 3] {
    let y = dir[1].clamp(-1.0, 1.0);
    let up_t = (y * 0.5 + 0.5).clamp(0.0, 1.0);

    let (base, panels): ([f64; 3], &[SoftboxPanel]) = match preset {
        StudioEnvironmentPreset::Studio => {
            // Smooth studio cyclorama gradient: subtle dark floor -> neutral studio wall -> soft ceiling.
            let floor = [0.16, 0.17, 0.19];
            let wall = [0.34, 0.36, 0.40];
            let ceil = [0.55, 0.58, 0.62];
            let base = if y < 0.0 {
                let t = (y + 1.0).clamp(0.0, 1.0);
                [
                    floor[0] + (wall[0] - floor[0]) * t,
                    floor[1] + (wall[1] - floor[1]) * t,
                    floor[2] + (wall[2] - floor[2]) * t,
                ]
            } else {
                [
                    wall[0] + (ceil[0] - wall[0]) * y,
                    wall[1] + (ceil[1] - wall[1]) * y,
                    wall[2] + (ceil[2] - wall[2]) * y,
                ]
            };
            const PANELS: &[SoftboxPanel] = &[
                // Large overhead softbox.
                SoftboxPanel {
                    dir: [0.0, 1.0, 0.1],
                    half_u: 0.72,
                    half_v: 0.55,
                    feather: 0.30,
                    radiance: [7.5, 7.6, 8.0],
                },
                // Primary front-right key softbox.
                SoftboxPanel {
                    dir: [0.70, 0.48, 0.52],
                    half_u: 0.42,
                    half_v: 0.52,
                    feather: 0.22,
                    radiance: [14.0, 13.6, 13.0],
                },
                // Soft front-left fill strip (slightly cool).
                SoftboxPanel {
                    dir: [-0.78, 0.25, 0.56],
                    half_u: 0.38,
                    half_v: 0.65,
                    feather: 0.28,
                    radiance: [4.2, 4.8, 5.8],
                },
                // Crisp back-left rim strip to outline metallic silhouettes.
                SoftboxPanel {
                    dir: [-0.45, 0.42, -0.78],
                    half_u: 0.55,
                    half_v: 0.24,
                    feather: 0.18,
                    radiance: [10.5, 11.2, 12.5],
                },
                // Subtle low bounce card on the right.
                SoftboxPanel {
                    dir: [0.60, -0.35, -0.55],
                    half_u: 0.55,
                    half_v: 0.32,
                    feather: 0.35,
                    radiance: [1.4, 1.5, 1.7],
                },
            ];
            (base, PANELS)
        }
        StudioEnvironmentPreset::WarmStudio => {
            let floor = [0.18, 0.14, 0.11];
            let ceil = [0.58, 0.49, 0.40];
            let base = [
                floor[0] + (ceil[0] - floor[0]) * up_t,
                floor[1] + (ceil[1] - floor[1]) * up_t,
                floor[2] + (ceil[2] - floor[2]) * up_t,
            ];
            const PANELS: &[SoftboxPanel] = &[
                SoftboxPanel {
                    dir: [0.05, 1.0, 0.08],
                    half_u: 0.70,
                    half_v: 0.52,
                    feather: 0.30,
                    radiance: [7.8, 6.8, 5.6],
                },
                SoftboxPanel {
                    dir: [0.72, 0.44, 0.52],
                    half_u: 0.44,
                    half_v: 0.54,
                    feather: 0.22,
                    radiance: [16.5, 12.8, 8.8],
                },
                SoftboxPanel {
                    dir: [-0.80, 0.20, 0.55],
                    half_u: 0.40,
                    half_v: 0.62,
                    feather: 0.28,
                    radiance: [3.2, 4.0, 5.4],
                },
                SoftboxPanel {
                    dir: [-0.42, 0.38, -0.82],
                    half_u: 0.56,
                    half_v: 0.22,
                    feather: 0.18,
                    radiance: [12.5, 9.6, 6.2],
                },
            ];
            (base, PANELS)
        }
        StudioEnvironmentPreset::CoolStudio => {
            let floor = [0.09, 0.12, 0.18];
            let ceil = [0.36, 0.48, 0.66];
            let base = [
                floor[0] + (ceil[0] - floor[0]) * up_t,
                floor[1] + (ceil[1] - floor[1]) * up_t,
                floor[2] + (ceil[2] - floor[2]) * up_t,
            ];
            const PANELS: &[SoftboxPanel] = &[
                SoftboxPanel {
                    dir: [0.0, 1.0, 0.05],
                    half_u: 0.72,
                    half_v: 0.52,
                    feather: 0.28,
                    radiance: [6.8, 8.2, 10.2],
                },
                SoftboxPanel {
                    dir: [0.68, 0.48, 0.55],
                    half_u: 0.40,
                    half_v: 0.50,
                    feather: 0.20,
                    radiance: [11.5, 14.2, 17.0],
                },
                SoftboxPanel {
                    dir: [-0.76, 0.28, 0.58],
                    half_u: 0.38,
                    half_v: 0.60,
                    feather: 0.25,
                    radiance: [3.0, 5.8, 7.6],
                },
                SoftboxPanel {
                    dir: [-0.48, 0.40, -0.78],
                    half_u: 0.52,
                    half_v: 0.22,
                    feather: 0.16,
                    radiance: [4.0, 12.0, 15.5],
                },
            ];
            (base, PANELS)
        }
        StudioEnvironmentPreset::Sunset => {
            let horizon_band = (-((y - 0.04) * 5.2).powi(2)).exp();
            let zenith = [0.22, 0.30, 0.62];
            let ground = [0.16, 0.11, 0.09];
            let horizon = [3.6, 1.55, 0.55];
            let sky_mix = smoothstep(-0.08, 0.55, y);
            let base = [
                ground[0] + (zenith[0] - ground[0]) * sky_mix + horizon[0] * horizon_band,
                ground[1] + (zenith[1] - ground[1]) * sky_mix + horizon[1] * horizon_band,
                ground[2] + (zenith[2] - ground[2]) * sky_mix + horizon[2] * horizon_band,
            ];
            const PANELS: &[SoftboxPanel] = &[
                // Low golden sun disc.
                SoftboxPanel {
                    dir: [0.85, 0.22, 0.48],
                    half_u: 0.14,
                    half_v: 0.14,
                    feather: 0.16,
                    radiance: [28.0, 15.5, 6.0],
                },
                // Cool sky opposite bounce.
                SoftboxPanel {
                    dir: [-0.75, 0.55, -0.35],
                    half_u: 0.65,
                    half_v: 0.45,
                    feather: 0.40,
                    radiance: [1.6, 2.4, 4.4],
                },
            ];
            (base, PANELS)
        }
    };

    let mut total = base;
    for panel in panels {
        let contrib = eval_panel(panel, dir);
        total[0] += contrib[0];
        total[1] += contrib[1];
        total[2] += contrib[2];
    }
    // Keep comfortably inside `LinearLatLong`'s [0, 64] radiance contract.
    [
        total[0].clamp(0.0, 60.0) as f32,
        total[1].clamp(0.0, 60.0) as f32,
        total[2].clamp(0.0, 60.0) as f32,
    ]
}

fn encode_rgbe_pixel(rgb: [f32; 3]) -> [u8; 4] {
    let r = if rgb[0].is_finite() {
        rgb[0].clamp(0.0, 60.0)
    } else {
        0.0
    };
    let g = if rgb[1].is_finite() {
        rgb[1].clamp(0.0, 60.0)
    } else {
        0.0
    };
    let b = if rgb[2].is_finite() {
        rgb[2].clamp(0.0, 60.0)
    } else {
        0.0
    };
    let max_c = r.max(g).max(b);
    if max_c < 1e-32 {
        return [0, 0, 0, 0];
    }
    let exp = (max_c.log2().floor() as i32) + 1;
    let e_byte = (exp + 128).clamp(1, 255) as u8;
    let inv_scale = 2.0_f64.powi(136 - i32::from(e_byte));
    let quant = |c: f32| ((f64::from(c) * inv_scale).round().clamp(0.0, 255.0)) as u8;
    [quant(r), quant(g), quant(b), e_byte]
}

fn write_rle_channel(out: &mut Vec<u8>, channel: &[u8]) {
    let n = channel.len();
    let mut i = 0;
    while i < n {
        // Measure a potential repeat run starting at `i`.
        let mut run = 1;
        while i + run < n && run < 127 && channel[i + run] == channel[i] {
            run += 1;
        }
        if run >= 4 {
            out.push(128 + run as u8);
            out.push(channel[i]);
            i += run;
            continue;
        }
        // Otherwise accumulate literal bytes up to 128 or until a repeat run of >=4 begins.
        let lit_start = i;
        while i < n && i - lit_start < 128 {
            let mut next_run = 1;
            while i + next_run < n && next_run < 4 && channel[i + next_run] == channel[i] {
                next_run += 1;
            }
            if next_run >= 4 && i > lit_start {
                break;
            }
            i += 1;
        }
        let lit_len = i - lit_start;
        out.push(lit_len as u8);
        out.extend_from_slice(&channel[lit_start..i]);
    }
}

/// Encode a 2:1 equirectangular linear RGB image as modern Radiance RGBE RLE bytes
/// compatible with `LinearLatLong::from_rgbe`.
pub fn encode_rgbe_rle(
    width: usize,
    height: usize,
    pixels: &[[f32; 3]],
) -> Result<Vec<u8>, String> {
    if !(8..=2048).contains(&width)
        || height == 0
        || width != height * 2
        || pixels.len() != width * height
    {
        return Err("HDR dimensions must be 2:1 with width in 8..=2048".into());
    }
    let header = format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {height} +X {width}\n");
    let mut out = Vec::with_capacity(header.len() + width * height * 4);
    out.extend_from_slice(header.as_bytes());

    let mut ch_r = vec![0u8; width];
    let mut ch_g = vec![0u8; width];
    let mut ch_b = vec![0u8; width];
    let mut ch_e = vec![0u8; width];

    for y in 0..height {
        out.extend_from_slice(&[2, 2, (width >> 8) as u8, (width & 0xff) as u8]);
        let row = &pixels[y * width..(y + 1) * width];
        for (x, &rgb) in row.iter().enumerate() {
            let [r, g, b, e] = encode_rgbe_pixel(rgb);
            ch_r[x] = r;
            ch_g[x] = g;
            ch_b[x] = b;
            ch_e[x] = e;
        }
        write_rle_channel(&mut out, &ch_r);
        write_rle_channel(&mut out, &ch_g);
        write_rle_channel(&mut out, &ch_b);
        write_rle_channel(&mut out, &ch_e);
    }
    Ok(out)
}

/// Synthesize a deterministic Radiance RGBE `.hdr` panorama for a built-in studio preset.
/// Uses `256x128` by default when `width == 0`.
pub fn studio_environment_hdr(
    preset: StudioEnvironmentPreset,
    width: usize,
) -> Result<Vec<u8>, String> {
    let width = if width == 0 { 256 } else { width };
    if width % 2 != 0 || !(8..=2048).contains(&width) {
        return Err("studio HDR width must be an even integer in 8..=2048".into());
    }
    let height = width / 2;
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        let theta = PI * (y as f64 + 0.5) / height as f64;
        let sin_t = theta.sin();
        let cos_t = theta.cos();
        for x in 0..width {
            let phi = ((x as f64 + 0.5) / width as f64 - 0.5) * 2.0 * PI;
            let dir = [sin_t * phi.cos(), cos_t, sin_t * phi.sin()];
            pixels.push(eval_preset_radiance(preset, dir));
        }
    }
    encode_rgbe_rle(width, height, &pixels)
}
