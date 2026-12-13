//! Pure-Rust seamless procedural PBR texture synthesizer (`rve tex-gen`).
//!
//! Generates tileable `<preset>_albedo.png`, `<preset>_normal.png`, and `<preset>_mr.png`
//! (glTF metallic-roughness: G = roughness, B = metallic) maps from deterministic 2D
//! procedural noise, brick bonds, wood grains, marble veins, felt fibers, brushed metal,
//! and cobblestone cellular fields.

use clap::Args;
use rve_render::Frame;
use serde_json::{Value, json};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

const MIN_SIZE: u32 = 32;
const MAX_SIZE: u32 = 2048;

#[derive(Args)]
pub(crate) struct TexGen {
    /// Material preset: brick, wet_asphalt, wood, marble, felt, brushed_metal, or cobblestone.
    #[arg(long)]
    pub(crate) preset: String,
    /// Output directory where `<preset>_albedo.png`, `<preset>_normal.png`, and `<preset>_mr.png` are created.
    #[arg(long)]
    pub(crate) out_dir: PathBuf,
    /// Square texture resolution in pixels (32..=2048, default 512).
    #[arg(long, default_value_t = 512)]
    pub(crate) size: u32,
    /// Deterministic PRNG seed (default 1).
    #[arg(long, default_value_t = 1)]
    pub(crate) seed: u64,
    /// Seamless tiling frequency scale (1.0..=32.0, default 4.0).
    #[arg(long, default_value_t = 4.0)]
    pub(crate) scale: f32,
    /// Surface weathering / roughness variation intensity in 0.0..=1.0 (default 0.35).
    #[arg(long, default_value_t = 0.35)]
    pub(crate) wear: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Preset {
    Brick,
    WetAsphalt,
    Wood,
    Marble,
    Felt,
    BrushedMetal,
    Cobblestone,
}

impl Preset {
    fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "brick" => Ok(Self::Brick),
            "wet_asphalt" => Ok(Self::WetAsphalt),
            "wood" => Ok(Self::Wood),
            "marble" => Ok(Self::Marble),
            "felt" => Ok(Self::Felt),
            "brushed_metal" => Ok(Self::BrushedMetal),
            "cobblestone" => Ok(Self::Cobblestone),
            other => Err(format!(
                "unsupported tex-gen preset `{other}` (expected brick, wet_asphalt, wood, marble, felt, brushed_metal, cobblestone)"
            )),
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Brick => "brick",
            Self::WetAsphalt => "wet_asphalt",
            Self::Wood => "wood",
            Self::Marble => "marble",
            Self::Felt => "felt",
            Self::BrushedMetal => "brushed_metal",
            Self::Cobblestone => "cobblestone",
        }
    }
}

fn hash_2d(ix: i32, iy: i32, seed: u64) -> f32 {
    let mut h = (ix as u32 as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add((iy as u32 as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9))
        .wrapping_add(seed.wrapping_mul(0x94D0_49BB_1331_11EB));
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 31;
    ((h >> 40) as f32) * (1.0 / 16_777_216.0)
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

/// Periodic value noise that tiles seamlessly over `period` cells along both axes.
fn tile_value_noise(u: f32, v: f32, period: i32, seed: u64) -> f32 {
    let p = period.max(1);
    let x = u.rem_euclid(1.0) * (p as f32);
    let y = v.rem_euclid(1.0) * (p as f32);
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = smoothstep(x - x.floor());
    let fy = smoothstep(y - y.floor());
    let x0 = ix.rem_euclid(p);
    let y0 = iy.rem_euclid(p);
    let x1 = (x0 + 1).rem_euclid(p);
    let y1 = (y0 + 1).rem_euclid(p);
    let n00 = hash_2d(x0, y0, seed);
    let n10 = hash_2d(x1, y0, seed);
    let n01 = hash_2d(x0, y1, seed);
    let n11 = hash_2d(x1, y1, seed);
    lerp(lerp(n00, n10, fx), lerp(n01, n11, fx), fy)
}

fn tile_fbm(u: f32, v: f32, base_period: i32, octaves: u32, seed: u64) -> f32 {
    let mut sum = 0.0_f32;
    let mut amp = 0.5_f32;
    let mut norm = 0.0_f32;
    let mut period = base_period.max(1);
    for oct in 0..octaves {
        sum += amp * tile_value_noise(u, v, period, seed.wrapping_add(u64::from(oct) * 131));
        norm += amp;
        amp *= 0.5;
        period = (period * 2).min(512);
    }
    if norm > 0.0 { sum / norm } else { 0.5 }
}

/// Periodic Worley cellular distance (returns `(f1, f2 - f1, cell_hash)`).
fn tile_worley(u: f32, v: f32, period: i32, seed: u64) -> (f32, f32, f32) {
    let p = period.max(1);
    let x = u.rem_euclid(1.0) * (p as f32);
    let y = v.rem_euclid(1.0) * (p as f32);
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let mut f1 = 1e9_f32;
    let mut f2 = 1e9_f32;
    let mut best_id = 0.0_f32;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let cx = (ix + dx).rem_euclid(p);
            let cy = (iy + dy).rem_euclid(p);
            let jx = hash_2d(cx, cy, seed.wrapping_add(17));
            let jy = hash_2d(cx, cy, seed.wrapping_add(73));
            let px = (ix + dx) as f32 + jx;
            let py = (iy + dy) as f32 + jy;
            let d = ((px - x) * (px - x) + (py - y) * (py - y)).sqrt();
            if d < f1 {
                f2 = f1;
                f1 = d;
                best_id = hash_2d(cx, cy, seed.wrapping_add(211));
            } else if d < f2 {
                f2 = d;
            }
        }
    }
    (f1, (f2 - f1).max(0.0), best_id)
}

struct Sample {
    albedo: [f32; 3],
    height: f32,
    roughness: f32,
    metallic: f32,
}

fn eval_preset(preset: Preset, u: f32, v: f32, scale: f32, wear: f32, seed: u64) -> Sample {
    let p = (scale.round() as i32).clamp(1, 32);
    let fbm_lo = tile_fbm(u, v, p * 2, 4, seed);
    let fbm_hi = tile_fbm(u, v, p * 8, 3, seed.wrapping_add(997));

    match preset {
        Preset::Brick => {
            let rows = (p * 2).max(2) as f32;
            let cols = p.max(1) as f32;
            let ry = v * rows;
            let row = ry.floor() as i32;
            let row_frac = ry - ry.floor();
            let stagger = if row.rem_euclid(2) == 1 { 0.5 } else { 0.0 };
            let rx = u * cols + stagger;
            let col = (rx.floor() as i32).rem_euclid(p.max(1));
            let col_frac = rx - rx.floor();
            let mortar_y = 0.08;
            let mortar_x = 0.05;
            let edge_x = (col_frac.min(1.0 - col_frac) / mortar_x).clamp(0.0, 1.0);
            let edge_y = (row_frac.min(1.0 - row_frac) / mortar_y).clamp(0.0, 1.0);
            let brick_mask = smoothstep(edge_x.min(edge_y));
            let brick_var = hash_2d(col, row.rem_euclid(p * 2), seed.wrapping_add(41));
            let brick_col = lerp3([0.52, 0.21, 0.14], [0.68, 0.29, 0.18], brick_var);
            let weathered = lerp3(brick_col, [0.36, 0.28, 0.24], wear * fbm_lo * 0.5);
            let mortar_col = lerp3([0.56, 0.54, 0.50], [0.42, 0.40, 0.37], fbm_hi);
            let albedo = lerp3(mortar_col, weathered, brick_mask);
            let height = lerp(
                0.15 + fbm_hi * 0.1,
                0.75 + fbm_hi * 0.25 - wear * fbm_lo * 0.15,
                brick_mask,
            );
            let roughness = lerp(0.92, 0.68 + wear * 0.2 * fbm_lo, brick_mask).clamp(0.1, 1.0);
            Sample {
                albedo,
                height,
                roughness,
                metallic: 0.0,
            }
        }
        Preset::WetAsphalt => {
            let grain = tile_fbm(u, v, p * 12, 4, seed.wrapping_add(13));
            let puddle_field = tile_fbm(u, v, p, 4, seed.wrapping_add(503));
            let puddle = smoothstep(((puddle_field - (0.56 - wear * 0.22)) / 0.12).clamp(0.0, 1.0));
            let dry_col = lerp3([0.10, 0.11, 0.12], [0.19, 0.20, 0.22], grain);
            let wet_col = [dry_col[0] * 0.42, dry_col[1] * 0.45, dry_col[2] * 0.50];
            let albedo = lerp3(dry_col, wet_col, puddle);
            let height = lerp(0.35 + grain * 0.55, 0.12, puddle);
            let roughness = lerp(0.82 - grain * 0.15, 0.07, puddle).clamp(0.05, 1.0);
            Sample {
                albedo,
                height,
                roughness,
                metallic: 0.0,
            }
        }
        Preset::Wood => {
            let warp = tile_fbm(u, v, p * 2, 4, seed.wrapping_add(29)) * 0.35;
            let ring_coord = (u * (p as f32) * 3.0 + warp * 2.5) * std::f32::consts::TAU;
            let rings = 0.5 + 0.5 * ring_coord.sin();
            let fine_fiber = tile_fbm(u, v * 0.25, p * 8, 3, seed.wrapping_add(101));
            let t = (rings * 0.72 + fine_fiber * 0.28).clamp(0.0, 1.0);
            let dark = [0.24, 0.14, 0.08];
            let light = [0.56, 0.36, 0.20];
            let albedo = lerp3(dark, light, t * (1.0 - wear * 0.25 * fbm_lo));
            let height = 0.35 + t * 0.45 + fine_fiber * 0.2;
            let roughness = (0.42 + (1.0 - t) * 0.28 + wear * 0.2 * fbm_hi).clamp(0.15, 1.0);
            Sample {
                albedo,
                height,
                roughness,
                metallic: 0.0,
            }
        }
        Preset::Marble => {
            let turb = tile_fbm(u, v, p * 2, 5, seed.wrapping_add(313));
            let vein_phase = ((u + v) * (p as f32) + turb * 3.2) * std::f32::consts::PI;
            let vein = (1.0 - vein_phase.sin().abs()).powf(5.0);
            let base = lerp3([0.86, 0.85, 0.83], [0.94, 0.93, 0.91], fbm_lo);
            let vein_col = lerp3([0.34, 0.36, 0.40], [0.52, 0.48, 0.44], wear);
            let albedo = lerp3(base, vein_col, vein * 0.75);
            let height = 0.85 - vein * 0.12 + fbm_hi * 0.05;
            let roughness = (0.14 + vein * 0.18 + wear * 0.22 * fbm_lo).clamp(0.06, 0.95);
            Sample {
                albedo,
                height,
                roughness,
                metallic: 0.0,
            }
        }
        Preset::Felt => {
            let wool_a = tile_fbm(u, v, p * 10, 4, seed.wrapping_add(7));
            let wool_b = tile_fbm(u + 0.31, v + 0.17, p * 16, 3, seed.wrapping_add(59));
            let fibers = (wool_a * 0.6 + wool_b * 0.4).clamp(0.0, 1.0);
            let base = lerp3([0.22, 0.30, 0.44], [0.34, 0.44, 0.58], fibers);
            let albedo = lerp3(base, [0.46, 0.52, 0.60], wear * fbm_hi * 0.35);
            let height = 0.25 + fibers * 0.75;
            let roughness = (0.86 + fibers * 0.12).clamp(0.75, 1.0);
            Sample {
                albedo,
                height,
                roughness,
                metallic: 0.0,
            }
        }
        Preset::BrushedMetal => {
            let streaks = tile_fbm(u * 0.125, v, p * 16, 4, seed.wrapping_add(19));
            let micro = tile_fbm(u, v, p * 12, 3, seed.wrapping_add(233));
            let base = lerp3([0.62, 0.65, 0.69], [0.80, 0.83, 0.86], streaks);
            let albedo = lerp3(base, [0.48, 0.49, 0.52], wear * micro * 0.4);
            let height = 0.45 + streaks * 0.35 + micro * 0.1;
            let roughness = (0.20 + (1.0 - streaks) * 0.18 + wear * 0.25 * micro).clamp(0.08, 0.9);
            let metallic = (0.94 - wear * 0.15 * micro).clamp(0.6, 1.0);
            Sample {
                albedo,
                height,
                roughness,
                metallic,
            }
        }
        Preset::Cobblestone => {
            let (_, edge_dist, cell_id) = tile_worley(u, v, p * 2, seed.wrapping_add(83));
            let stone_mask = smoothstep((edge_dist / 0.11).clamp(0.0, 1.0));
            let stone_col = lerp3([0.36, 0.35, 0.34], [0.54, 0.52, 0.49], cell_id);
            let moss_col = [0.22, 0.28, 0.18];
            let grout_col = lerp3([0.24, 0.23, 0.21], moss_col, wear * fbm_lo);
            let albedo = lerp3(
                grout_col,
                lerp3(stone_col, [0.28, 0.27, 0.26], fbm_hi * 0.35),
                stone_mask,
            );
            let height = lerp(0.10, 0.65 + fbm_hi * 0.25 + cell_id * 0.1, stone_mask);
            let roughness = lerp(0.92, 0.60 + wear * 0.25 * fbm_lo, stone_mask).clamp(0.15, 1.0);
            Sample {
                albedo,
                height,
                roughness,
                metallic: 0.0,
            }
        }
    }
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn write_opaque_png(
    path: &Path,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
) -> Result<(), Box<dyn Error>> {
    let frame = Frame {
        width,
        height,
        rgba,
    };
    frame.save_png_new(path)?;
    Ok(())
}

pub(crate) fn run(args: TexGen) -> Result<Value, Box<dyn Error>> {
    let preset = Preset::parse(&args.preset)?;
    if !(MIN_SIZE..=MAX_SIZE).contains(&args.size) {
        return Err(format!("--size must be in {MIN_SIZE}..={MAX_SIZE}").into());
    }
    if !args.scale.is_finite() || !(1.0..=32.0).contains(&args.scale) {
        return Err("--scale must be finite and in 1.0..=32.0".into());
    }
    if !args.wear.is_finite() || !(0.0..=1.0).contains(&args.wear) {
        return Err("--wear must be finite and in 0.0..=1.0".into());
    }

    fs::create_dir_all(&args.out_dir)?;
    let size = args.size as usize;
    let pixels = size * size;
    let mut albedo = vec![255u8; pixels * 4];
    let mut heights = vec![0.0_f32; pixels];
    let mut mr = vec![255u8; pixels * 4];

    let inv = 1.0 / (size as f32);
    for y in 0..size {
        let v = (y as f32 + 0.5) * inv;
        for x in 0..size {
            let u = (x as f32 + 0.5) * inv;
            let s = eval_preset(preset, u, v, args.scale, args.wear, args.seed);
            let idx = y * size + x;
            let o = idx * 4;
            albedo[o] = to_u8(s.albedo[0]);
            albedo[o + 1] = to_u8(s.albedo[1]);
            albedo[o + 2] = to_u8(s.albedo[2]);
            albedo[o + 3] = 255;
            heights[idx] = s.height;
            // glTF metallic-roughness: G = roughness, B = metallic.
            mr[o] = 0;
            mr[o + 1] = to_u8(s.roughness);
            mr[o + 2] = to_u8(s.metallic);
            mr[o + 3] = 255;
        }
    }

    // Derive seamless tangent-space normal map from heightfield via periodic central differences.
    let mut normal = vec![255u8; pixels * 4];
    let strength = 2.6_f32;
    for y in 0..size {
        let ym = (y + size - 1) % size;
        let yp = (y + 1) % size;
        for x in 0..size {
            let xm = (x + size - 1) % size;
            let xp = (x + 1) % size;
            let dh_dx = (heights[y * size + xp] - heights[y * size + xm]) * strength;
            let dh_dy = (heights[yp * size + x] - heights[ym * size + x]) * strength;
            let nx = -dh_dx;
            let ny = -dh_dy;
            let nz = 1.0_f32;
            let inv_len = (nx * nx + ny * ny + nz * nz).sqrt().recip();
            let o = (y * size + x) * 4;
            normal[o] = to_u8((nx * inv_len) * 0.5 + 0.5);
            normal[o + 1] = to_u8((ny * inv_len) * 0.5 + 0.5);
            normal[o + 2] = to_u8((nz * inv_len) * 0.5 + 0.5);
            normal[o + 3] = 255;
        }
    }

    let slug = preset.slug();
    let albedo_path = args.out_dir.join(format!("{slug}_albedo.png"));
    let normal_path = args.out_dir.join(format!("{slug}_normal.png"));
    let mr_path = args.out_dir.join(format!("{slug}_mr.png"));
    write_opaque_png(&albedo_path, args.size, args.size, albedo)?;
    write_opaque_png(&normal_path, args.size, args.size, normal)?;
    write_opaque_png(&mr_path, args.size, args.size, mr)?;

    Ok(json!({
        "preset": slug,
        "size": args.size,
        "seed": args.seed,
        "scale": args.scale,
        "wear": args.wear,
        "albedo": albedo_path.display().to_string(),
        "normal": normal_path.display().to_string(),
        "metallic_roughness": mr_path.display().to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_presets_generate_deterministic_pbr_maps_without_clobbering() {
        let presets = [
            "brick",
            "wet_asphalt",
            "wood",
            "marble",
            "felt",
            "brushed_metal",
            "cobblestone",
        ];
        let base = std::env::temp_dir().join(format!("rve-texgen-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        for preset in presets {
            let dir_a = base.join(format!("{preset}_a"));
            let dir_b = base.join(format!("{preset}_b"));
            run(TexGen {
                preset: preset.into(),
                out_dir: dir_a.clone(),
                size: 64,
                seed: 7,
                scale: 4.0,
                wear: 0.35,
            })
            .unwrap();
            run(TexGen {
                preset: preset.into(),
                out_dir: dir_b.clone(),
                size: 64,
                seed: 7,
                scale: 4.0,
                wear: 0.35,
            })
            .unwrap();
            for suffix in ["albedo", "normal", "mr"] {
                let a = fs::read(dir_a.join(format!("{preset}_{suffix}.png"))).unwrap();
                let b = fs::read(dir_b.join(format!("{preset}_{suffix}.png"))).unwrap();
                assert!(
                    a.starts_with(b"\x89PNG\r\n\x1a\n"),
                    "valid PNG header expected"
                );
                assert_eq!(a, b, "determinism mismatch for {preset}_{suffix}");
            }
        }
        // Existing files must not be overwritten.
        let err = run(TexGen {
            preset: "brick".into(),
            out_dir: base.join("brick_a"),
            size: 64,
            seed: 7,
            scale: 4.0,
            wear: 0.35,
        })
        .unwrap_err();
        assert!(!err.to_string().is_empty());
        let _ = fs::remove_dir_all(&base);
    }
}
