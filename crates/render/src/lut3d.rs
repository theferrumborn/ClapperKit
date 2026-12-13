//! Pure-safe-Rust Adobe/DaVinci `.cube` 3D LUT parser, preset synthesizer, and trilinear applier.
//!
//! Follows the standard `.cube` specification:
//! - `TITLE "..."`
//! - `LUT_3D_SIZE N` (`2..=65`)
//! - `DOMAIN_MIN r g b` (default `0.0 0.0 0.0`)
//! - `DOMAIN_MAX r g b` (default `1.0 1.0 1.0`)
//! - `N^3` RGB float rows ordered with Red fastest, Green middle, Blue slowest.

pub const MIN_LUT_3D_SIZE: usize = 2;
pub const MAX_LUT_3D_SIZE: usize = 65;

/// Parsed 3D color lookup table (`.cube` format) with trilinear interpolation.
#[derive(Debug, Clone, PartialEq)]
pub struct CubeLut3d {
    pub title: Option<String>,
    pub size: usize,
    pub domain_min: [f32; 3],
    pub domain_max: [f32; 3],
    /// Flattened `size^3` entries indexed by `(b * size + g) * size + r`.
    pub table: Vec<[f32; 3]>,
}

impl CubeLut3d {
    /// Parse a standard `.cube` 3D LUT from UTF-8 text.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut title: Option<String> = None;
        let mut size: Option<usize> = None;
        let mut domain_min = [0.0_f32; 3];
        let mut domain_max = [1.0_f32; 3];
        let mut table: Vec<[f32; 3]> = Vec::new();

        for (line_no, raw_line) in text.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("TITLE")
                && rest.starts_with(char::is_whitespace)
            {
                let cleaned = rest.trim().trim_matches('"').to_owned();
                title = Some(cleaned);
                continue;
            }
            if line.starts_with("LUT_1D_SIZE") {
                return Err(format!(
                    "line {}: 1D .cube LUTs are unsupported; expected LUT_3D_SIZE",
                    line_no + 1
                ));
            }
            if let Some(rest) = line.strip_prefix("LUT_3D_SIZE")
                && rest.starts_with(char::is_whitespace)
            {
                let n: usize = rest
                    .trim()
                    .parse()
                    .map_err(|_| format!("line {}: invalid LUT_3D_SIZE", line_no + 1))?;
                if !(MIN_LUT_3D_SIZE..=MAX_LUT_3D_SIZE).contains(&n) {
                    return Err(format!(
                        "line {}: LUT_3D_SIZE {n} outside supported range {MIN_LUT_3D_SIZE}..={MAX_LUT_3D_SIZE}",
                        line_no + 1
                    ));
                }
                size = Some(n);
                table.reserve(n * n * n);
                continue;
            }
            if let Some(rest) = line.strip_prefix("DOMAIN_MIN")
                && rest.starts_with(char::is_whitespace)
            {
                domain_min = parse_rgb_triple(rest, line_no + 1)?;
                continue;
            }
            if let Some(rest) = line.strip_prefix("DOMAIN_MAX")
                && rest.starts_with(char::is_whitespace)
            {
                domain_max = parse_rgb_triple(rest, line_no + 1)?;
                continue;
            }
            // Skip unknown header keywords only before table rows begin.
            if table.is_empty() && line.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
                continue;
            }
            table.push(parse_rgb_triple(line, line_no + 1)?);
        }

        let size = size.ok_or_else(|| "missing LUT_3D_SIZE header in .cube file".to_owned())?;
        for c in 0..3 {
            if !domain_min[c].is_finite()
                || !domain_max[c].is_finite()
                || domain_max[c] <= domain_min[c]
            {
                return Err(format!(
                    "invalid .cube domain range on channel {c}: min={} max={}",
                    domain_min[c], domain_max[c]
                ));
            }
        }
        let expected = size * size * size;
        if table.len() != expected {
            return Err(format!(
                ".cube table length {} does not match LUT_3D_SIZE^3 ({expected})",
                table.len()
            ));
        }

        Ok(Self {
            title,
            size,
            domain_min,
            domain_max,
            table,
        })
    }

    /// Synthesize a deterministic starter 3D LUT preset (`identity`, `teal_orange`,
    /// `kodak_warm`, `noir`, `cyber_neon`).
    pub fn preset(name: &str, size: usize) -> Result<Self, String> {
        if !(MIN_LUT_3D_SIZE..=MAX_LUT_3D_SIZE).contains(&size) {
            return Err(format!(
                "LUT size {size} outside supported range {MIN_LUT_3D_SIZE}..={MAX_LUT_3D_SIZE}"
            ));
        }
        let canonical = name.trim().to_ascii_lowercase();
        let valid = matches!(
            canonical.as_str(),
            "identity" | "teal_orange" | "kodak_warm" | "noir" | "cyber_neon"
        );
        if !valid {
            return Err(format!(
                "unsupported LUT preset `{name}` (expected identity, teal_orange, kodak_warm, noir, cyber_neon)"
            ));
        }
        let denom = (size - 1) as f32;
        let mut table = Vec::with_capacity(size * size * size);
        for bi in 0..size {
            let b = bi as f32 / denom;
            for gi in 0..size {
                let g = gi as f32 / denom;
                for ri in 0..size {
                    let r = ri as f32 / denom;
                    let graded = eval_preset_rgb(&canonical, [r, g, b]);
                    table.push(graded);
                }
            }
        }
        Ok(Self {
            title: Some(format!("RustVideo {canonical}")),
            size,
            domain_min: [0.0; 3],
            domain_max: [1.0; 3],
            table,
        })
    }

    /// Serialize this 3D LUT to standard `.cube` text.
    pub fn to_cube_string(&self) -> String {
        let mut out = String::with_capacity(self.table.len() * 28 + 128);
        if let Some(title) = &self.title {
            out.push_str(&format!("TITLE \"{title}\"\n"));
        }
        out.push_str(&format!("LUT_3D_SIZE {}\n", self.size));
        out.push_str(&format!(
            "DOMAIN_MIN {:.6} {:.6} {:.6}\n",
            self.domain_min[0], self.domain_min[1], self.domain_min[2]
        ));
        out.push_str(&format!(
            "DOMAIN_MAX {:.6} {:.6} {:.6}\n",
            self.domain_max[0], self.domain_max[1], self.domain_max[2]
        ));
        for [r, g, b] in &self.table {
            out.push_str(&format!("{r:.6} {g:.6} {b:.6}\n"));
        }
        out
    }

    /// Sample the 3D LUT with 8-corner trilinear interpolation in normalized `[0, 1]` sRGB space.
    #[inline]
    pub fn sample_trilinear(&self, rgb: [f32; 3]) -> [f32; 3] {
        let max_idx = (self.size - 1) as f32;
        let mut coords = [0.0_f32; 3];
        for c in 0..3 {
            let t = ((rgb[c] - self.domain_min[c]) / (self.domain_max[c] - self.domain_min[c]))
                .clamp(0.0, 1.0);
            coords[c] = t * max_idx;
        }
        let r0 = (coords[0].floor() as usize).min(self.size - 1);
        let g0 = (coords[1].floor() as usize).min(self.size - 1);
        let b0 = (coords[2].floor() as usize).min(self.size - 1);
        let r1 = (r0 + 1).min(self.size - 1);
        let g1 = (g0 + 1).min(self.size - 1);
        let b1 = (b0 + 1).min(self.size - 1);
        let dr = coords[0] - r0 as f32;
        let dg = coords[1] - g0 as f32;
        let db = coords[2] - b0 as f32;

        let s = self.size;
        let at = |r: usize, g: usize, b: usize| self.table[(b * s + g) * s + r];
        let c000 = at(r0, g0, b0);
        let c100 = at(r1, g0, b0);
        let c010 = at(r0, g1, b0);
        let c110 = at(r1, g1, b0);
        let c001 = at(r0, g0, b1);
        let c101 = at(r1, g0, b1);
        let c011 = at(r0, g1, b1);
        let c111 = at(r1, g1, b1);

        let mut out = [0.0_f32; 3];
        for c in 0..3 {
            let c00 = c000[c] + (c100[c] - c000[c]) * dr;
            let c10 = c010[c] + (c110[c] - c010[c]) * dr;
            let c01 = c001[c] + (c101[c] - c001[c]) * dr;
            let c11 = c011[c] + (c111[c] - c011[c]) * dr;
            let c0 = c00 + (c10 - c00) * dg;
            let c1 = c01 + (c11 - c01) * dg;
            out[c] = (c0 + (c1 - c0) * db).clamp(0.0, 1.0);
        }
        out
    }

    /// Apply this 3D LUT in-place to an RGBA8 pixel buffer (preserving alpha), blended by `mix` in `0..=1`.
    pub fn apply_rgba_u8(&self, rgba: &mut [u8], mix: f32) {
        let mix = mix.clamp(0.0, 1.0);
        if mix <= 0.0 || rgba.len() < 4 {
            return;
        }
        let apply_chunk = |chunk: &mut [u8]| {
            for px in chunk.chunks_exact_mut(4) {
                let src = [
                    f32::from(px[0]) / 255.0,
                    f32::from(px[1]) / 255.0,
                    f32::from(px[2]) / 255.0,
                ];
                let graded = self.sample_trilinear(src);
                for c in 0..3 {
                    let v = (src[c] + (graded[c] - src[c]) * mix).clamp(0.0, 1.0);
                    px[c] = (v * 255.0).round() as u8;
                }
            }
        };
        let pixel_count = rgba.len() / 4;
        let workers = if pixel_count >= 32_768 {
            std::thread::available_parallelism()
                .map(|n| n.get().min(8))
                .unwrap_or(1)
        } else {
            1
        };
        if workers > 1 {
            let pixels_per_worker = pixel_count.div_ceil(workers);
            let bytes_per_worker = pixels_per_worker * 4;
            std::thread::scope(|scope| {
                for chunk in rgba.chunks_mut(bytes_per_worker) {
                    scope.spawn(move || apply_chunk(chunk));
                }
            });
        } else {
            apply_chunk(rgba);
        }
    }
}

fn parse_rgb_triple(line: &str, line_no: usize) -> Result<[f32; 3], String> {
    let mut parts = line.split_whitespace();
    let r: f32 = parts
        .next()
        .ok_or_else(|| format!("line {line_no}: missing red value"))?
        .parse()
        .map_err(|_| format!("line {line_no}: invalid red float"))?;
    let g: f32 = parts
        .next()
        .ok_or_else(|| format!("line {line_no}: missing green value"))?
        .parse()
        .map_err(|_| format!("line {line_no}: invalid green float"))?;
    let b: f32 = parts
        .next()
        .ok_or_else(|| format!("line {line_no}: missing blue value"))?
        .parse()
        .map_err(|_| format!("line {line_no}: invalid blue float"))?;
    if !r.is_finite() || !g.is_finite() || !b.is_finite() {
        return Err(format!("line {line_no}: non-finite RGB value in .cube"));
    }
    Ok([r, g, b])
}

fn s_curve(x: f32, amount: f32) -> f32 {
    let smooth = x * x * (3.0 - 2.0 * x);
    (x + (smooth - x) * amount).clamp(0.0, 1.0)
}

fn eval_preset_rgb(preset: &str, rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb;
    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    match preset {
        "identity" => rgb,
        "teal_orange" => {
            // Cool teal shadows, warm golden-orange highlights, subtle filmic S-curve.
            let shadow = (1.0 - luma).powi(2);
            let high = luma.powi(2);
            let nr = s_curve((r + 0.14 * high - 0.06 * shadow).clamp(0.0, 1.0), 0.25);
            let ng = s_curve((g + 0.04 * high + 0.02 * shadow).clamp(0.0, 1.0), 0.25);
            let nb = s_curve((b - 0.10 * high + 0.12 * shadow).clamp(0.0, 1.0), 0.25);
            [nr, ng, nb]
        }
        "kodak_warm" => {
            // Warm sunlit analog print with slightly lifted blacks and golden mids.
            let nr = s_curve((0.02 + r * 1.04 + 0.04 * luma).clamp(0.0, 1.0), 0.20);
            let ng = s_curve((0.02 + g * 1.00 + 0.01 * luma).clamp(0.0, 1.0), 0.20);
            let nb = s_curve((0.03 + b * 0.90).clamp(0.0, 1.0), 0.20);
            [nr, ng, nb]
        }
        "noir" => {
            // High-contrast monochrome with subtle cool silver tint.
            let c = s_curve(luma, 0.55);
            [
                (c * 0.97).clamp(0.0, 1.0),
                (c * 0.99).clamp(0.0, 1.0),
                (c * 1.03).clamp(0.0, 1.0),
            ]
        }
        "cyber_neon" => {
            // Deep indigo shadows + vivid magenta/cyan chroma boost.
            let sat = 1.28;
            let sr = luma + (r - luma) * sat;
            let sg = luma + (g - luma) * sat;
            let sb = luma + (b - luma) * sat;
            let shadow = (1.0 - luma).powi(2);
            [
                s_curve((sr + 0.06 * shadow).clamp(0.0, 1.0), 0.30),
                s_curve((sg - 0.03 * shadow).clamp(0.0, 1.0), 0.30),
                s_curve((sb + 0.14 * shadow).clamp(0.0, 1.0), 0.30),
            ]
        }
        _ => rgb,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_cube_roundtrip_and_trilinear_exact() {
        let lut = CubeLut3d::preset("identity", 9).unwrap();
        let text = lut.to_cube_string();
        let parsed = CubeLut3d::parse(&text).unwrap();
        assert_eq!(parsed.size, 9);
        assert_eq!(parsed.title.as_deref(), Some("RustVideo identity"));
        for sample in [[0.0, 0.0, 0.0], [0.23, 0.57, 0.91], [1.0, 1.0, 1.0]] {
            let out = parsed.sample_trilinear(sample);
            for c in 0..3 {
                assert!(
                    (out[c] - sample[c]).abs() < 1e-4,
                    "identity mismatch on ch {c}: in={sample:?} out={out:?}"
                );
            }
        }
    }

    #[test]
    fn trilinear_midpoint_interpolates_smoothly() {
        // 2x2x2 LUT that swaps R and B channels.
        let cube = "\
TITLE \"SwapRB\"
LUT_3D_SIZE 2
0.0 0.0 0.0
0.0 0.0 1.0
0.0 1.0 0.0
0.0 1.0 1.0
1.0 0.0 0.0
1.0 0.0 1.0
1.0 1.0 0.0
1.0 1.0 1.0
";
        let lut = CubeLut3d::parse(cube).unwrap();
        let out = lut.sample_trilinear([0.2, 0.5, 0.8]);
        assert!((out[0] - 0.8).abs() < 1e-5);
        assert!((out[1] - 0.5).abs() < 1e-5);
        assert!((out[2] - 0.2).abs() < 1e-5);
    }

    #[test]
    fn presets_generate_parse_and_grade_rgba() {
        for name in ["teal_orange", "kodak_warm", "noir", "cyber_neon"] {
            let lut = CubeLut3d::preset(name, 9).unwrap();
            let parsed = CubeLut3d::parse(&lut.to_cube_string()).unwrap();
            let mut buf = vec![180u8, 120, 90, 255, 40, 50, 70, 200];
            let orig = buf.clone();
            parsed.apply_rgba_u8(&mut buf, 1.0);
            assert_ne!(buf, orig, "preset {name} should modify pixel RGB");
            assert_eq!(buf[3], 255);
            assert_eq!(buf[7], 200);
        }
    }

    #[test]
    fn invalid_cube_size_or_row_count_rejected() {
        assert!(CubeLut3d::parse("LUT_1D_SIZE 32\n0 0 0\n").is_err());
        assert!(CubeLut3d::parse("LUT_3D_SIZE 1\n0 0 0\n").is_err());
        assert!(CubeLut3d::parse("LUT_3D_SIZE 2\n0 0 0\n").is_err());
    }
}
