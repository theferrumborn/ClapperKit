//! Bounded two-source transition reference on straight RGBA8 frame bytes.
//!
//! Behavior reference: HyperFrames shader-transitions `flash-through-white`,
//! commit 48a2b4e019f7fe7643a5888f1a2802dd29e577e9. The repository's root
//! license is Apache-2.0; the shader package README also states MIT.
use crate::{Frame, RenderError, frame_pixel_count};

/// Two-source effects implemented by the native compositor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionKind {
    FlashThroughWhite,
    ChromaticSplit,
    WhipPan,
    CinematicZoom,
    GravitationalLens,
    SdfIris,
    RippleWaves,
    LightLeak,
    Crossfade,
    RidgedBurn,
    SwirlVortex,
}

impl TransitionKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::FlashThroughWhite => "flash-through-white",
            Self::ChromaticSplit => "chromatic-split",
            Self::WhipPan => "whip-pan",
            Self::CinematicZoom => "cinematic-zoom",
            Self::GravitationalLens => "gravitational-lens",
            Self::SdfIris => "sdf-iris",
            Self::RippleWaves => "ripple-waves",
            Self::LightLeak => "light-leak",
            Self::Crossfade => "crossfade",
            Self::RidgedBurn => "ridged-burn",
            Self::SwirlVortex => "swirl-vortex",
        }
    }
}

/// Shader accent colors in normalized encoded RGB, matching the pinned upstream defaults.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransitionColors {
    pub accent: [f32; 3],
    pub dark: [f32; 3],
    pub bright: [f32; 3],
}
impl Default for TransitionColors {
    fn default() -> Self {
        Self {
            accent: [1.0, 0.6, 0.2],
            dark: [0.4, 0.15, 0.0],
            bright: [1.0, 0.85, 0.5],
        }
    }
}
impl TransitionColors {
    /// Derive the bright and dark shades from an explicit `#RRGGBB` accent.
    pub fn from_hex(hex: &str) -> Result<Self, RenderError> {
        // HyperFrames accepts both a leading hash and bare hexadecimal RGB.
        let rgb = hex.strip_prefix('#').unwrap_or(hex);
        let bytes = rgb.as_bytes();
        if bytes.len() != 6 || !bytes.iter().all(u8::is_ascii_hexdigit) {
            return Err(RenderError::Transition(
                "accent must be RRGGBB or #RRGGBB".into(),
            ));
        }
        let mut accent = [0.0; 3];
        for (index, value) in accent.iter_mut().enumerate() {
            *value = f32::from(
                u8::from_str_radix(&rgb[index * 2..2 + index * 2], 16).map_err(|_| {
                    RenderError::Transition("accent must be RRGGBB or #RRGGBB".into())
                })?,
            ) / 255.0;
        }
        Ok(Self {
            accent,
            dark: accent.map(|v| v * 0.35),
            bright: accent.map(|v| (v * 1.5 + 0.2).min(1.0)),
        })
    }
    pub(crate) fn validate(self) -> Result<(), RenderError> {
        if self
            .accent
            .into_iter()
            .chain(self.dark)
            .chain(self.bright)
            .any(|v| !v.is_finite() || !(0.0..=1.0).contains(&v))
        {
            return Err(RenderError::Transition(
                "transition colors must be finite normalized RGB".into(),
            ));
        }
        Ok(())
    }
}

/// Blend encoded RGB like the HyperFrames layered crossfade; output is opaque.
pub fn crossfade_reference(from: &Frame, to: &Frame, progress: f32) -> Result<Frame, RenderError> {
    let bytes = validate(from, to, progress)?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes)
        .map_err(|_| RenderError::ResourceLimit("transition output allocation"))?;
    // The upstream layered compositor blends encoded channels before quantization.
    for (a, b) in from.rgba.chunks_exact(4).zip(to.rgba.chunks_exact(4)) {
        for channel in 0..3 {
            rgba.push(
                (f32::from(a[channel]) * (1.0 - progress) + f32::from(b[channel]) * progress)
                    .round() as u8,
            );
        }
        rgba.push(255);
    }
    Ok(Frame {
        width: from.width,
        height: from.height,
        rgba,
    })
}

/// Warp both scenes and blend all four channels as in the pinned swirl shader.
pub fn swirl_vortex_reference(
    from: &Frame,
    to: &Frame,
    progress: f32,
) -> Result<Frame, RenderError> {
    let bytes = validate(from, to, progress)?;
    let table = crate::transition_noise::lattice()
        .ok_or(RenderError::ResourceLimit("transition noise lattice"))?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes)
        .map_err(|_| RenderError::ResourceLimit("transition output allocation"))?;
    for y in 0..from.height {
        for x in 0..from.width {
            let uv = [
                (x as f32 + 0.5) / from.width as f32,
                (y as f32 + 0.5) / from.height as f32,
            ];
            let radial = [uv[0] - 0.5, uv[1] - 0.5];
            let distance = (radial[0] * radial[0] + radial[1] * radial[1]).sqrt();
            let warp = crate::transition_noise::fbm(table, uv[0] * 4.0, uv[1] * 4.0) * 0.5;
            let angle = |t: f32| t * (1.0 - distance) * 10.0 + warp * t * 3.0;
            let rotate = |a: f32| {
                let (s, c) = a.sin_cos();
                [
                    radial[0] * c - radial[1] * s + 0.5,
                    radial[0] * s + radial[1] * c + 0.5,
                ]
            };
            let from_uv = rotate(angle(progress));
            let to_uv = rotate(-angle(1.0 - progress));
            // Source blends sampled alpha as well as RGB; it is not an opaque shader.
            for channel in 0..4 {
                let a = bilinear(from, from_uv, channel);
                let b = bilinear(to, to_uv, channel);
                rgba.push(
                    ((a * (1.0 - progress) + b * progress).clamp(0.0, 1.0) * 255.0).round() as u8,
                );
            }
        }
    }
    Ok(Frame {
        width: from.width,
        height: from.height,
        rgba,
    })
}

/// Render HyperFrames' ridged noise burn with a shared deterministic hash lattice.
pub fn ridged_burn_reference(
    from: &Frame,
    to: &Frame,
    progress: f32,
    colors: TransitionColors,
) -> Result<Frame, RenderError> {
    let bytes = validate(from, to, progress)?;
    colors.validate()?;
    let table = crate::transition_noise::lattice()
        .ok_or(RenderError::ResourceLimit("transition noise lattice"))?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes)
        .map_err(|_| RenderError::ResourceLimit("transition output allocation"))?;
    for y in 0..from.height {
        for x in 0..from.width {
            let u = (x as f32 + 0.5) / from.width as f32;
            let v = (y as f32 + 0.5) / from.height as f32;
            let (mut px, mut py, mut n, mut a) = (u * 4.0, v * 4.0, 0.0, 0.5);
            for _ in 0..5 {
                n += a * (crate::transition_noise::vnoise(table, px, py) * 2.0 - 1.0).abs();
                (px, py) = ((0.8 * px - 0.6 * py) * 2.02, (0.6 * px + 0.8 * py) * 2.02);
                a *= 0.5;
            }
            let edge = smooth(progress - 0.04, progress + 0.04, n);
            // Source GLSL reverses smoothstep edges; use the defined inverse.
            let heat = if progress < 1.0 {
                1.0 - smooth(0.0, 0.12, (n - progress).abs())
            } else {
                0.0
            };
            let sparks = if crate::transition_noise::vnoise(table, u * 80.0, v * 80.0) >= 0.92 {
                heat * 3.0
            } else {
                0.0
            };
            let offset = (y as usize * from.width as usize + x as usize) * 4;
            let mix = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;
            for channel in 0..3 {
                let mut burn = mix(
                    colors.dark[channel],
                    colors.accent[channel],
                    smooth(0.0, 0.25, heat),
                );
                burn = mix(burn, colors.bright[channel], smooth(0.25, 0.5, heat));
                burn = mix(burn, 1.0, smooth(0.5, 1.0, heat));
                let source = from.rgba[offset + channel] as f32 / 255.0;
                let target = to.rgba[offset + channel] as f32 / 255.0;
                let value =
                    mix(target, source, edge) + burn * heat * 3.5 + colors.bright[channel] * sparks;
                rgba.push((value.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
            rgba.push(255);
        }
    }
    Ok(Frame {
        width: from.width,
        height: from.height,
        rgba,
    })
}

/// Apply the pinned HyperFrames light-leak tone map to encoded RGB frames.
pub fn light_leak_reference(
    from: &Frame,
    to: &Frame,
    progress: f32,
    colors: TransitionColors,
) -> Result<Frame, RenderError> {
    let bytes = validate(from, to, progress)?;
    colors.validate()?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes)
        .map_err(|_| RenderError::ResourceLimit("transition output allocation"))?;
    let blend = smooth(0.15, 0.85, progress);
    for y in 0..from.height {
        for x in 0..from.width {
            let u = (x as f32 + 0.5) / from.width as f32;
            let v = (y as f32 + 0.5) / from.height as f32;
            let distance = ((u - 1.3).powi(2) + (v + 0.2).powi(2)).sqrt();
            let leak = ((-distance * 1.8).exp() * progress * 4.0).clamp(0.0, 1.0);
            let flare = (-(v - (-0.2 + u * 0.3)).abs() * 15.0).exp() * leak * 0.3;
            let offset = (y as usize * from.width as usize + x as usize) * 4;
            for channel in 0..3 {
                // GLSL mix extrapolates when distance * 0.7 exceeds one.
                let warm = colors.accent[channel] * (1.0 - distance * 0.7)
                    + colors.bright[channel] * distance * 0.7;
                let value = from.rgba[offset + channel] as f32 / 255.0
                    + warm * leak * 3.0
                    + colors.bright[channel] * flare;
                let mapped = ((value * (2.51 * value + 0.03))
                    / (value * (2.43 * value + 0.59) + 0.14))
                    .clamp(0.0, 1.0);
                let target = to.rgba[offset + channel] as f32 / 255.0;
                rgba.push(
                    ((mapped * (1.0 - blend) + target * blend).clamp(0.0, 1.0) * 255.0).round()
                        as u8,
                );
            }
            rgba.push(255);
        }
    }
    Ok(Frame {
        width: from.width,
        height: from.height,
        rgba,
    })
}

/// Render the aspect-correct expanding iris and its accent-colored rings.
pub fn sdf_iris_reference(
    from: &Frame,
    to: &Frame,
    progress: f32,
    colors: TransitionColors,
) -> Result<Frame, RenderError> {
    let bytes = validate(from, to, progress)?;
    colors.validate()?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes)
        .map_err(|_| RenderError::ResourceLimit("transition output allocation"))?;
    for y in 0..from.height {
        for x in 0..from.width {
            let uv = [
                (x as f32 + 0.5) / from.width as f32,
                (y as f32 + 0.5) / from.height as f32,
            ];
            let dx = (uv[0] - 0.5) * from.width as f32 / from.height as f32;
            let dy = uv[1] - 0.5;
            let distance = (dx * dx + dy * dy).sqrt();
            let radius = progress * 1.2;
            // The upstream reversed-edge smoothstep is expressed as its inverse for defined WGSL behavior.
            let edge = 1.0 - smooth(radius - 0.003, radius + 0.003, distance);
            let ring1 = (-(distance - radius).abs() * 25.0).exp();
            let ring2 = (-(distance - radius + 0.04).abs() * 20.0).exp() * 0.5;
            let ring3 = (-(distance - radius + 0.08).abs() * 15.0).exp() * 0.25;
            let glow = (ring1 + ring2 + ring3) * progress * (1.0 - progress) * 4.0;
            for (channel, &bright) in colors.bright.iter().enumerate() {
                let a = bilinear(from, uv, channel);
                let b = bilinear(to, uv, channel);
                let value = a * (1.0 - edge) + b * edge + bright * glow * 0.6;
                rgba.push((value.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
            rgba.push(255);
        }
    }
    Ok(Frame {
        width: from.width,
        height: from.height,
        rgba,
    })
}

/// Render the pinned radial wave displacement with an accent-colored source tint.
pub fn ripple_waves_reference(
    from: &Frame,
    to: &Frame,
    progress: f32,
    colors: TransitionColors,
) -> Result<Frame, RenderError> {
    let bytes = validate(from, to, progress)?;
    colors.validate()?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes)
        .map_err(|_| RenderError::ResourceLimit("transition output allocation"))?;
    for y in 0..from.height {
        for x in 0..from.width {
            let uv = [
                (x as f32 + 0.5) / from.width as f32,
                (y as f32 + 0.5) / from.height as f32,
            ];
            let d = [uv[0] - 0.5, uv[1] - 0.5];
            let distance = (d[0] * d[0] + d[1] * d[1]).sqrt();
            let v = [d[0] + 0.001, d[1] + 0.001];
            let length = (v[0] * v[0] + v[1] * v[1]).sqrt();
            // The source normalization is undefined at exactly zero; use a deterministic zero direction.
            let dir = if length > 0.0 {
                [v[0] / length, v[1] / length]
            } else {
                [0.0, 0.0]
            };
            let fw1 = ((distance * 25.0 - progress * 12.0).sin() - 1.0).exp();
            let fw2 = ((distance * 50.0 - progress * 18.0).sin() - 1.0).exp() * 0.5;
            let tw1 = ((distance * 25.0 + progress * 12.0).sin() - 1.0).exp();
            let tw2 = ((distance * 50.0 + progress * 18.0).sin() - 1.0).exp() * 0.5;
            let a_offset = (fw1 + fw2) * progress * 0.04;
            let b_offset = (tw1 + tw2) * (1.0 - progress) * 0.04;
            for (channel, &bright) in colors.bright.iter().enumerate() {
                let a = bilinear(
                    from,
                    [uv[0] + dir[0] * a_offset, uv[1] + dir[1] * a_offset],
                    channel,
                );
                let b = bilinear(
                    to,
                    [uv[0] - dir[0] * b_offset, uv[1] - dir[1] * b_offset],
                    channel,
                );
                let value = (a + bright * fw1 * progress * 0.1) * (1.0 - progress) + b * progress;
                rgba.push((value.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
            rgba.push(255);
        }
    }
    Ok(Frame {
        width: from.width,
        height: from.height,
        rgba,
    })
}

/// Apply the pinned radial lens with channel displacement and horizon darkening.
pub fn gravitational_lens_reference(
    from: &Frame,
    to: &Frame,
    progress: f32,
) -> Result<Frame, RenderError> {
    let bytes = validate(from, to, progress)?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes)
        .map_err(|_| RenderError::ResourceLimit("transition output allocation"))?;
    let handover = smooth(0.3, 0.9, progress);
    let horizon_strength = smooth(0.0, 0.3, progress);
    for y in 0..from.height {
        for x in 0..from.width {
            // UV samples are texel-centered, as in the source fragment shader.
            let uv = [
                (x as f32 + 0.5) / from.width as f32,
                (y as f32 + 0.5) / from.height as f32,
            ];
            let d = [uv[0] - 0.5, uv[1] - 0.5];
            let distance = (d[0] * d[0] + d[1] * d[1]).sqrt();
            let warp = progress * 0.6 / (distance + 0.1);
            let shift = progress * 0.04 / (distance + 0.2);
            let horizon = smooth(0.0, 0.3, distance / (1.0 - progress * 0.85 + 0.001));
            let darken = 1.0 + (horizon - 1.0) * horizon_strength;
            for (channel, extra) in [(0, shift), (1, 0.0), (2, -shift)] {
                let source = bilinear(
                    from,
                    [uv[0] - d[0] * (warp + extra), uv[1] - d[1] * (warp + extra)],
                    channel,
                ) * darken;
                let destination = bilinear(to, uv, channel);
                let value = source * (1.0 - handover) + destination * handover;
                rgba.push((value.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
            rgba.push(255);
        }
    }
    Ok(Frame {
        width: from.width,
        height: from.height,
        rgba,
    })
}

/// Render the pinned 10-tap horizontal whip-pan shader in encoded RGB space.
pub fn whip_pan_reference(from: &Frame, to: &Frame, progress: f32) -> Result<Frame, RenderError> {
    blur_reference(from, to, progress, false)
}

/// Render the pinned 12-tap radial zoom with per-channel chromatic shifts.
pub fn cinematic_zoom_reference(
    from: &Frame,
    to: &Frame,
    progress: f32,
) -> Result<Frame, RenderError> {
    blur_reference(from, to, progress, true)
}

fn blur_reference(
    from: &Frame,
    to: &Frame,
    progress: f32,
    zoom: bool,
) -> Result<Frame, RenderError> {
    let bytes = validate(from, to, progress)?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes)
        .map_err(|_| RenderError::ResourceLimit("transition output allocation"))?;
    let taps = if zoom { 12 } else { 10 };
    for y in 0..from.height {
        for x in 0..from.width {
            let uv = [
                (x as f32 + 0.5) / from.width as f32,
                (y as f32 + 0.5) / from.height as f32,
            ];
            let radial = [uv[0] - 0.5, uv[1] - 0.5];
            for channel in 0..3 {
                let mut a = 0.0_f32;
                let mut b = 0.0_f32;
                for tap in 0..taps {
                    let f = tap as f32 / taps as f32;
                    let (uv_a, uv_b) = if zoom {
                        let channel_scale = [1.06, 1.0, 0.94][channel];
                        let a_scale = progress * 0.08 * channel_scale * f;
                        let b_scale = (1.0 - progress) * 0.06 * channel_scale * f;
                        (
                            [uv[0] - radial[0] * a_scale, uv[1] - radial[1] * a_scale],
                            [uv[0] + radial[0] * b_scale, uv[1] + radial[1] * b_scale],
                        )
                    } else {
                        // The reference translates every tap, then adds its blur offset.
                        (
                            [uv[0] + progress * 1.5 + progress * 0.08 * f, uv[1]],
                            [
                                uv[0] - (1.0 - progress) * 1.5 - (1.0 - progress) * 0.08 * f,
                                uv[1],
                            ],
                        )
                    };
                    a += bilinear(from, uv_a, channel);
                    b += bilinear(to, uv_b, channel);
                }
                let value = (a / taps as f32) * (1.0 - progress) + (b / taps as f32) * progress;
                rgba.push((value.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
            rgba.push(255);
        }
    }
    Ok(Frame {
        width: from.width,
        height: from.height,
        rgba,
    })
}

/// Apply the pinned HyperFrames `chromatic-split` channel shifts using clamped bilinear RGBA8 samples.
pub fn chromatic_split_reference(
    from: &Frame,
    to: &Frame,
    progress: f32,
) -> Result<Frame, RenderError> {
    let bytes = validate(from, to, progress)?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes)
        .map_err(|_| RenderError::ResourceLimit("transition output allocation"))?;
    for y in 0..from.height {
        for x in 0..from.width {
            // Sample positions are texel-centered, with the shader's radial shifts in UV space.
            let uv = [
                (x as f32 + 0.5) / from.width as f32,
                (y as f32 + 0.5) / from.height as f32,
            ];
            let d = [uv[0] - 0.5, uv[1] - 0.5];
            let shift_a = progress * 0.06;
            let shift_b = (1.0 - progress) * 0.06;
            for (channel, sign) in [(0, 1.0), (1, 0.0), (2, -1.0)] {
                let a = bilinear(
                    from,
                    [uv[0] + d[0] * shift_a * sign, uv[1] + d[1] * shift_a * sign],
                    channel,
                );
                let b = bilinear(
                    to,
                    [uv[0] - d[0] * shift_b * sign, uv[1] - d[1] * shift_b * sign],
                    channel,
                );
                rgba.push(
                    ((a * (1.0 - progress) + b * progress).clamp(0.0, 1.0) * 255.0).round() as u8,
                );
            }
            rgba.push(255);
        }
    }
    Ok(Frame {
        width: from.width,
        height: from.height,
        rgba,
    })
}

fn bilinear(frame: &Frame, uv: [f32; 2], channel: usize) -> f32 {
    let sx = uv[0].clamp(0.0, 1.0) * frame.width as f32 - 0.5;
    let sy = uv[1].clamp(0.0, 1.0) * frame.height as f32 - 0.5;
    let x0 = sx.floor() as i64;
    let y0 = sy.floor() as i64;
    let fx = sx - x0 as f32;
    let fy = sy - y0 as f32;
    let pixel = |x: i64, y: i64| {
        let x = x.clamp(0, i64::from(frame.width) - 1) as usize;
        let y = y.clamp(0, i64::from(frame.height) - 1) as usize;
        f32::from(frame.rgba[(y * frame.width as usize + x) * 4 + channel]) / 255.0
    };
    let top = pixel(x0, y0) * (1.0 - fx) + pixel(x0 + 1, y0) * fx;
    let bottom = pixel(x0, y0 + 1) * (1.0 - fx) + pixel(x0 + 1, y0 + 1) * fx;
    top * (1.0 - fy) + bottom * fy
}

/// Composite two equally sized sRGB-code frames with the pinned flash curve.
///
/// RGB bytes are treated as normalized code values, not linear-light samples;
/// the reference effect writes opaque alpha regardless of the input alphas.
/// This is a CPU reference primitive, not a scene timeline or GPU implementation.
pub fn flash_through_white_reference(
    from: &Frame,
    to: &Frame,
    progress: f32,
) -> Result<Frame, RenderError> {
    let bytes = validate(from, to, progress)?;
    // The source effect combines the two flash curves and their smooth handover in code space.
    let from_white = smooth(0.0, 0.45, progress);
    let to_white = 1.0 - smooth(0.5, 1.0, progress);
    let handover = smooth(0.35, 0.65, progress);
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes)
        .map_err(|_| RenderError::ResourceLimit("transition output allocation"))?;
    for (a, b) in from.rgba.chunks_exact(4).zip(to.rgba.chunks_exact(4)) {
        for channel in 0..3 {
            let a = f32::from(a[channel]) / 255.0;
            let b = f32::from(b[channel]) / 255.0;
            let outgoing = a * (1.0 - from_white) + from_white;
            let incoming = b * (1.0 - to_white) + to_white;
            let value = outgoing * (1.0 - handover) + incoming * handover;
            rgba.push((value.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
        rgba.push(255);
    }
    Ok(Frame {
        width: from.width,
        height: from.height,
        rgba,
    })
}

pub(crate) fn validate(from: &Frame, to: &Frame, progress: f32) -> Result<usize, RenderError> {
    let bytes = frame_pixel_count(from.width, from.height)?
        .checked_mul(4)
        .ok_or(RenderError::ResourceLimit("transition frame bytes"))?;
    if from.width != to.width
        || from.height != to.height
        || from.rgba.len() != bytes
        || to.rgba.len() != bytes
    {
        return Err(RenderError::InvalidFrame);
    }
    if !progress.is_finite() || !(0.0..=1.0).contains(&progress) {
        return Err(RenderError::Transition(
            "progress must be finite and between zero and one".into(),
        ));
    }
    Ok(bytes)
}

fn smooth(start: f32, end: f32, progress: f32) -> f32 {
    let x = ((progress - start) / (end - start)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swirl_vortex_matches_double_precision_rgba_oracle() {
        let table = crate::transition_noise::lattice().unwrap();
        let hash = |x: i32, y: i32| f64::from(table[(y + 128) as usize * 257 + (x + 128) as usize]);
        let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
        let noise = |x: f64, y: f64| {
            let (ix, iy) = (x.floor() as i32, y.floor() as i32);
            let curve = |t: f64| t.powi(3) * (t * (t * 6.0 - 15.0) + 10.0);
            let (u, v) = (curve(x - f64::from(ix)), curve(y - f64::from(iy)));
            mix(
                mix(hash(ix, iy), hash(ix + 1, iy), u),
                mix(hash(ix, iy + 1), hash(ix + 1, iy + 1), u),
                v,
            )
        };
        for (width, height) in [(1, 1), (7, 13), (32, 19)] {
            let len = (width * height * 4) as usize;
            let a = Frame {
                width,
                height,
                rgba: (0..len).map(|i| (i.wrapping_mul(37) + 19) as u8).collect(),
            };
            let b = Frame {
                width,
                height,
                rgba: (0..len).map(|i| (i.wrapping_mul(71) + 43) as u8).collect(),
            };
            let sample = |frame: &Frame, uv: [f64; 2], channel: usize| {
                let x = uv[0].clamp(0.0, 1.0) * f64::from(width) - 0.5;
                let y = uv[1].clamp(0.0, 1.0) * f64::from(height) - 0.5;
                let (x0, y0) = (x.floor() as i64, y.floor() as i64);
                let mut result = 0.0;
                for (dy, wy) in [(0, 1.0 - (y - y.floor())), (1, y - y.floor())] {
                    for (dx, wx) in [(0, 1.0 - (x - x.floor())), (1, x - x.floor())] {
                        let sx = (x0 + dx).clamp(0, i64::from(width) - 1) as usize;
                        let sy = (y0 + dy).clamp(0, i64::from(height) - 1) as usize;
                        result += f64::from(frame.rgba[(sy * width as usize + sx) * 4 + channel])
                            * wx
                            * wy;
                    }
                }
                result
            };
            for progress in [0.0_f32, 0.15, 0.5, 0.85, 1.0] {
                let actual = swirl_vortex_reference(&a, &b, progress).unwrap();
                for y in 0..height {
                    for x in 0..width {
                        let (u, v) = (
                            (f64::from(x) + 0.5) / f64::from(width),
                            (f64::from(y) + 0.5) / f64::from(height),
                        );
                        let (mut nx, mut ny, mut weight, mut sum) = (u * 4.0, v * 4.0, 0.5, 0.0);
                        for _ in 0..5 {
                            sum += weight * noise(nx, ny);
                            (nx, ny) = ((0.8 * nx - 0.6 * ny) * 2.02, (0.6 * nx + 0.8 * ny) * 2.02);
                            weight *= 0.5;
                        }
                        let (rx, ry) = (u - 0.5, v - 0.5);
                        let coefficient = (1.0 - rx.hypot(ry)) * 10.0 + sum * 1.5;
                        let rotate = |angle: f64| {
                            let (s, c) = angle.sin_cos();
                            [rx * c - ry * s + 0.5, rx * s + ry * c + 0.5]
                        };
                        let p = f64::from(progress);
                        let (from_uv, to_uv) =
                            (rotate(coefficient * p), rotate(-coefficient * (1.0 - p)));
                        let offset = (y as usize * width as usize + x as usize) * 4;
                        for channel in 0..4 {
                            let expected =
                                mix(sample(&a, from_uv, channel), sample(&b, to_uv, channel), p)
                                    .round() as u8;
                            assert!(
                                actual.rgba[offset + channel].abs_diff(expected) <= 3,
                                "{width}x{height} ({x},{y}) p={progress} c={channel}: {} vs {expected}",
                                actual.rgba[offset + channel]
                            );
                        }
                    }
                }
            }
            assert!(swirl_vortex_reference(&a, &b, f32::NAN).is_err());
        }
    }

    #[test]
    fn ridged_burn_matches_double_precision_oracle() {
        let (width, height) = (8, 5);
        let size = (width * height * 4) as usize;
        let a = Frame {
            width,
            height,
            rgba: (0..size).map(|i| (i * 47 + 11) as u8).collect(),
        };
        let b = Frame {
            width,
            height,
            rgba: (0..size).map(|i| (i * 19 + 29) as u8).collect(),
        };
        let table = crate::transition_noise::lattice().unwrap();
        let hash = |x: i32, y: i32| f64::from(table[(y + 128) as usize * 257 + (x + 128) as usize]);
        let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
        let noise = |x: f64, y: f64| {
            let (ix, iy) = (x.floor() as i32, y.floor() as i32);
            let quintic = |t: f64| t.powi(3) * (t * (t * 6.0 - 15.0) + 10.0);
            let (u, v) = (quintic(x - f64::from(ix)), quintic(y - f64::from(iy)));
            mix(
                mix(hash(ix, iy), hash(ix + 1, iy), u),
                mix(hash(ix, iy + 1), hash(ix + 1, iy + 1), u),
                v,
            )
        };
        let smooth = |a: f64, b: f64, x: f64| {
            let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        for colors in [
            TransitionColors::default(),
            TransitionColors::from_hex("#1670c0").unwrap(),
        ] {
            for progress in [0.0_f32, 0.15, 0.3, 0.5, 0.75, 1.0] {
                let actual = ridged_burn_reference(&a, &b, progress, colors).unwrap();
                for y in 0..height {
                    for x in 0..width {
                        let (u, v) = (
                            (f64::from(x) + 0.5) / f64::from(width),
                            (f64::from(y) + 0.5) / f64::from(height),
                        );
                        let (mut px, mut py, mut amplitude, mut n) = (u * 4.0, v * 4.0, 0.5, 0.0);
                        for _ in 0..5 {
                            n += amplitude * (noise(px, py) * 2.0 - 1.0).abs();
                            (px, py) = ((0.8 * px - 0.6 * py) * 2.02, (0.6 * px + 0.8 * py) * 2.02);
                            amplitude *= 0.5;
                        }
                        let p = f64::from(progress);
                        let edge = smooth(p - 0.04, p + 0.04, n);
                        let heat = if p < 1.0 {
                            1.0 - smooth(0.0, 0.12, (n - p).abs())
                        } else {
                            0.0
                        };
                        let sparks = if noise(u * 80.0, v * 80.0) >= 0.92 {
                            heat * 3.0
                        } else {
                            0.0
                        };
                        let offset = (y as usize * width as usize + x as usize) * 4;
                        for c in 0..3 {
                            let bright = f64::from(colors.bright[c]);
                            let mut burn = mix(
                                f64::from(colors.dark[c]),
                                f64::from(colors.accent[c]),
                                smooth(0.0, 0.25, heat),
                            );
                            burn = mix(burn, bright, smooth(0.25, 0.5, heat));
                            burn = mix(burn, 1.0, smooth(0.5, 1.0, heat));
                            let value = mix(
                                f64::from(b.rgba[offset + c]) / 255.0,
                                f64::from(a.rgba[offset + c]) / 255.0,
                                edge,
                            ) + burn * heat * 3.5
                                + bright * sparks;
                            let expected = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
                            assert!(
                                actual.rgba[offset + c].abs_diff(expected) <= 3,
                                "{x},{y},p={progress},channel={c}: {} vs {expected}",
                                actual.rgba[offset + c]
                            );
                        }
                        assert_eq!(actual.rgba[offset + 3], 255);
                    }
                }
            }
        }
    }

    #[test]
    fn crossfade_uses_encoded_rgb_and_opaque_alpha() {
        let a = Frame {
            width: 2,
            height: 1,
            rgba: vec![0, 20, 250, 0, 255, 40, 10, 127],
        };
        let b = Frame {
            width: 2,
            height: 1,
            rgba: vec![100, 40, 10, 20, 0, 200, 90, 255],
        };
        assert_eq!(
            crossfade_reference(&a, &b, 0.0).unwrap().rgba,
            [0, 20, 250, 255, 255, 40, 10, 255]
        );
        assert_eq!(
            crossfade_reference(&a, &b, 0.5).unwrap().rgba,
            [50, 30, 130, 255, 128, 120, 50, 255]
        );
        assert_eq!(
            crossfade_reference(&a, &b, 1.0).unwrap().rgba,
            [100, 40, 10, 255, 0, 200, 90, 255]
        );
        assert!(crossfade_reference(&a, &b, f32::NAN).is_err());
        assert!(crossfade_reference(&a, &b, -0.1).is_err());
        let short = Frame {
            width: 2,
            height: 1,
            rgba: vec![0; 4],
        };
        assert!(crossfade_reference(&a, &short, 0.5).is_err());
    }

    #[test]
    fn light_leak_matches_double_precision_oracle() {
        for (width, height) in [(1, 1), (7, 13), (43, 19)] {
            let n = (width * height * 4) as usize;
            let a = Frame {
                width,
                height,
                rgba: (0..n).map(|i| (i.wrapping_mul(73) + 17) as u8).collect(),
            };
            let b = Frame {
                width,
                height,
                rgba: (0..n).map(|i| (i.wrapping_mul(41) + 31) as u8).collect(),
            };
            for colors in [
                TransitionColors::default(),
                TransitionColors::from_hex("#1280ed").unwrap(),
            ] {
                for p in [0.0_f32, 0.1, 0.3, 0.5, 0.8, 1.0] {
                    let actual = light_leak_reference(&a, &b, p, colors).unwrap();
                    let t = ((f64::from(p) - 0.15) / 0.7).clamp(0.0, 1.0);
                    let blend = t * t * (3.0 - 2.0 * t);
                    for y in 0..height {
                        for x in 0..width {
                            let u = (f64::from(x) + 0.5) / f64::from(width);
                            let v = (f64::from(y) + 0.5) / f64::from(height);
                            let d = (u - 1.3).hypot(v + 0.2);
                            let leak = ((-1.8 * d).exp() * f64::from(p) * 4.0).clamp(0.0, 1.0);
                            let flare = (-15.0 * (v + 0.2 - u * 0.3).abs()).exp() * leak * 0.3;
                            let off = (y as usize * width as usize + x as usize) * 4;
                            for c in 0..3 {
                                let accent = f64::from(colors.accent[c]);
                                let bright = f64::from(colors.bright[c]);
                                let exposure = f64::from(a.rgba[off + c]) / 255.0
                                    + (accent + (bright - accent) * d * 0.7) * leak * 3.0
                                    + bright * flare;
                                let mapped = (exposure * (2.51 * exposure + 0.03)
                                    / (exposure * (2.43 * exposure + 0.59) + 0.14))
                                    .clamp(0.0, 1.0);
                                let expected = ((mapped * (1.0 - blend)
                                    + f64::from(b.rgba[off + c]) / 255.0 * blend)
                                    * 255.0)
                                    .round() as u8;
                                assert!(
                                    actual.rgba[off + c].abs_diff(expected) <= 1,
                                    "{width}x{height} ({x},{y}) p={p} channel={c}"
                                );
                            }
                            assert_eq!(actual.rgba[off + 3], 255);
                        }
                    }
                }
            }
            assert!(light_leak_reference(&a, &b, f32::NAN, TransitionColors::default()).is_err());
        }
    }

    #[test]
    fn accent_shaders_match_independent_double_precision_oracle() {
        let custom = TransitionColors::from_hex("#2870d0").unwrap();
        assert_eq!(TransitionColors::default().bright, [1.0, 0.85, 0.5]);
        assert_ne!(
            TransitionColors::from_hex("#ff9933").unwrap().dark,
            TransitionColors::default().dark
        );
        assert_eq!(
            TransitionColors::from_hex("ff9933").unwrap(),
            TransitionColors::from_hex("#ff9933").unwrap()
        );
        for invalid in ["#fff", "#gg0000", "#12345678", "#é12345"] {
            assert!(TransitionColors::from_hex(invalid).is_err());
        }
        for (width, height) in [(1, 1), (7, 13), (64, 37), (257, 19)] {
            let count = (width * height * 4) as usize;
            let from = Frame {
                width,
                height,
                rgba: (0..count)
                    .map(|i| i.wrapping_mul(37).wrapping_add(i / 17) as u8)
                    .collect(),
            };
            let to = Frame {
                width,
                height,
                rgba: (0..count)
                    .map(|i| i.wrapping_mul(71).wrapping_add(i / 11) as u8)
                    .collect(),
            };
            let sample = |frame: &Frame, x: f64, y: f64, c: usize| -> f64 {
                let x0 = x.floor() as i64;
                let y0 = y.floor() as i64;
                let fx = x - x0 as f64;
                let fy = y - y0 as f64;
                let mut sum = 0.0;
                for (dy, wy) in [(0, 1.0 - fy), (1, fy)] {
                    for (dx, wx) in [(0, 1.0 - fx), (1, fx)] {
                        let px = (x0 + dx).clamp(0, i64::from(width) - 1) as usize;
                        let py = (y0 + dy).clamp(0, i64::from(height) - 1) as usize;
                        sum += f64::from(frame.rgba[(py * width as usize + px) * 4 + c]) * wx * wy
                            / 255.0;
                    }
                }
                sum
            };
            let smooth64 = |lo: f64, hi: f64, x: f64| {
                let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            };
            for colors in [TransitionColors::default(), custom] {
                for progress in [0.0_f32, 0.01, 0.125, 0.3, 0.5, 0.75, 0.9, 0.99, 1.0] {
                    let iris = sdf_iris_reference(&from, &to, progress, colors).unwrap();
                    let ripple = ripple_waves_reference(&from, &to, progress, colors).unwrap();
                    let p = f64::from(progress);
                    for y in 0..height {
                        for x in 0..width {
                            let u = (f64::from(x) + 0.5) / f64::from(width);
                            let v = (f64::from(y) + 0.5) / f64::from(height);
                            let dx = u - 0.5;
                            let dy = v - 0.5;
                            let d = (dx * dx + dy * dy).sqrt();
                            let aspect = f64::from(width) / f64::from(height);
                            let distance = ((dx * aspect).powi(2) + dy * dy).sqrt();
                            let radius = 1.2 * p;
                            let edge = 1.0 - smooth64(radius - 0.003, radius + 0.003, distance);
                            let glow = ((-25.0 * (distance - radius).abs()).exp()
                                + 0.5 * (-20.0 * (distance - radius + 0.04).abs()).exp()
                                + 0.25 * (-15.0 * (distance - radius + 0.08).abs()).exp())
                                * p
                                * (1.0 - p)
                                * 4.0;
                            let vx = dx + 0.001;
                            let vy = dy + 0.001;
                            let norm = (vx * vx + vy * vy).sqrt();
                            let dir = if norm > 0.0 {
                                [vx / norm, vy / norm]
                            } else {
                                [0.0, 0.0]
                            };
                            let fw1 = ((d * 25.0 - p * 12.0).sin() - 1.0).exp();
                            let fw2 = ((d * 50.0 - p * 18.0).sin() - 1.0).exp() * 0.5;
                            let tw1 = ((d * 25.0 + p * 12.0).sin() - 1.0).exp();
                            let tw2 = ((d * 50.0 + p * 18.0).sin() - 1.0).exp() * 0.5;
                            let ashift = (fw1 + fw2) * p * 0.04;
                            let bshift = (tw1 + tw2) * (1.0 - p) * 0.04;
                            for c in 0..3 {
                                let a = sample(&from, x as f64, y as f64, c);
                                let b = sample(&to, x as f64, y as f64, c);
                                let expected = ((a * (1.0 - edge)
                                    + b * edge
                                    + f64::from(colors.bright[c]) * glow * 0.6)
                                    .clamp(0.0, 1.0)
                                    * 255.0)
                                    .round() as u8;
                                let got = iris.rgba[((y * width + x) * 4) as usize + c];
                                assert!(
                                    got.abs_diff(expected) <= 2,
                                    "iris {width}x{height} {x},{y} c{c} p{p}: {got} vs {expected}"
                                );
                                let a = sample(
                                    &from,
                                    x as f64 + dir[0] * ashift * f64::from(width),
                                    y as f64 + dir[1] * ashift * f64::from(height),
                                    c,
                                );
                                let b = sample(
                                    &to,
                                    x as f64 - dir[0] * bshift * f64::from(width),
                                    y as f64 - dir[1] * bshift * f64::from(height),
                                    c,
                                );
                                let expected = (((a + f64::from(colors.bright[c]) * fw1 * p * 0.1)
                                    * (1.0 - p)
                                    + b * p)
                                    .clamp(0.0, 1.0)
                                    * 255.0)
                                    .round() as u8;
                                let got = ripple.rgba[((y * width + x) * 4) as usize + c];
                                assert!(
                                    got.abs_diff(expected) <= 2,
                                    "ripple {width}x{height} {x},{y} c{c} p{p}: {got} vs {expected}"
                                );
                            }
                            assert_eq!(iris.rgba[((y * width + x) * 4 + 3) as usize], 255);
                            assert_eq!(ripple.rgba[((y * width + x) * 4 + 3) as usize], 255);
                        }
                    }
                }
            }
            assert!(sdf_iris_reference(&from, &to, f32::NAN, custom).is_err());
            assert!(ripple_waves_reference(&from, &to, 1.1, custom).is_err());
        }
    }

    #[test]
    fn gravitational_lens_matches_independent_f64_oracle() {
        for (width, height) in [(1, 1), (7, 13), (64, 37), (257, 19)] {
            let count = (width * height * 4) as usize;
            let from = Frame {
                width,
                height,
                rgba: (0..count)
                    .map(|i| i.wrapping_mul(37).wrapping_add(i / 17) as u8)
                    .collect(),
            };
            let to = Frame {
                width,
                height,
                rgba: (0..count)
                    .map(|i| i.wrapping_mul(71).wrapping_add(i / 11) as u8)
                    .collect(),
            };
            // Independent oracle works in pixel coordinates and accumulates four interpolation weights.
            let sample = |frame: &Frame, x: f64, y: f64, c: usize| -> f64 {
                let x0 = x.floor() as i64;
                let y0 = y.floor() as i64;
                let fx = x - x0 as f64;
                let fy = y - y0 as f64;
                let mut sum = 0.0;
                for (dy, wy) in [(0, 1.0 - fy), (1, fy)] {
                    for (dx, wx) in [(0, 1.0 - fx), (1, fx)] {
                        let x = (x0 + dx).clamp(0, i64::from(width) - 1) as usize;
                        let y = (y0 + dy).clamp(0, i64::from(height) - 1) as usize;
                        sum += f64::from(frame.rgba[(y * width as usize + x) * 4 + c]) * wx * wy;
                    }
                }
                sum
            };
            let smooth64 = |lo: f64, hi: f64, x: f64| {
                let v = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
                v * v * (3.0 - 2.0 * v)
            };
            for p in [0.0_f32, 0.01, 0.15, 0.3, 0.5, 0.75, 0.9, 0.99, 1.0] {
                let actual = gravitational_lens_reference(&from, &to, p).unwrap();
                let p = f64::from(p);
                for y in 0..height {
                    for x in 0..width {
                        let dx = (x as f64 + 0.5) / f64::from(width) - 0.5;
                        let dy = (y as f64 + 0.5) / f64::from(height) - 0.5;
                        let d = (dx * dx + dy * dy).sqrt();
                        let warp = 0.6 * p / (d + 0.1);
                        let shift = 0.04 * p / (d + 0.2);
                        let horizon = smooth64(0.0, 0.3, d / (1.001 - 0.85 * p));
                        let dark = 1.0 + (horizon - 1.0) * smooth64(0.0, 0.3, p);
                        let blend = smooth64(0.3, 0.9, p);
                        for (c, extra) in [(0, shift), (1, 0.0), (2, -shift)] {
                            let a = sample(
                                &from,
                                x as f64 - dx * (warp + extra) * f64::from(width),
                                y as f64 - dy * (warp + extra) * f64::from(height),
                                c,
                            ) * dark;
                            let b = sample(&to, x as f64, y as f64, c);
                            let expected =
                                (a * (1.0 - blend) + b * blend).clamp(0.0, 255.0).round() as u8;
                            let got = actual.rgba[((y * width + x) * 4) as usize + c];
                            assert!(
                                got.abs_diff(expected) <= 1,
                                "{width}x{height} ({x},{y}) c{c} p{p}: {got} != {expected}"
                            );
                        }
                        assert_eq!(actual.rgba[((y * width + x) * 4 + 3) as usize], 255);
                    }
                }
            }
            assert!(gravitational_lens_reference(&from, &to, f32::NAN).is_err());
            assert!(gravitational_lens_reference(&from, &to, -0.1).is_err());
            for (progress, original) in [(0.0, &from), (1.0, &to)] {
                let endpoint = gravitational_lens_reference(&from, &to, progress).unwrap();
                for (actual, source) in endpoint
                    .rgba
                    .chunks_exact(4)
                    .zip(original.rgba.chunks_exact(4))
                {
                    assert_eq!(&actual[..3], &source[..3], "endpoint {progress}");
                    assert_eq!(actual[3], 255);
                }
            }
        }
    }

    #[test]
    fn chromatic_split_matches_independent_bilinear_oracle() {
        for (width, height) in [(1, 1), (7, 13), (64, 37), (257, 19)] {
            let count = (width * height * 4) as usize;
            let from = Frame {
                width,
                height,
                rgba: (0..count)
                    .map(|i| i.wrapping_mul(37).wrapping_add(i / 17) as u8)
                    .collect(),
            };
            let to = Frame {
                width,
                height,
                rgba: (0..count)
                    .map(|i| i.wrapping_mul(71).wrapping_add(i / 11) as u8)
                    .collect(),
            };
            // Independent f64 interpolation uses unnormalized pixel coordinates and four weights.
            let sample = |frame: &Frame, x: f64, y: f64, channel: usize| -> f64 {
                let x0 = x.floor() as i64;
                let y0 = y.floor() as i64;
                let fx = x - x0 as f64;
                let fy = y - y0 as f64;
                let mut value = 0.0;
                for (dy, wy) in [(0, 1.0 - fy), (1, fy)] {
                    for (dx, wx) in [(0, 1.0 - fx), (1, fx)] {
                        let px = (x0 + dx).clamp(0, i64::from(width) - 1) as usize;
                        let py = (y0 + dy).clamp(0, i64::from(height) - 1) as usize;
                        value += f64::from(frame.rgba[(py * width as usize + px) * 4 + channel])
                            * wx
                            * wy;
                    }
                }
                value
            };
            for progress in [0.0_f32, 0.01, 0.25, 0.5, 0.75, 0.99, 1.0] {
                let result = chromatic_split_reference(&from, &to, progress).unwrap();
                let whip = whip_pan_reference(&from, &to, progress).unwrap();
                let zoom = cinematic_zoom_reference(&from, &to, progress).unwrap();
                let p = f64::from(progress);
                for y in 0..height {
                    for x in 0..width {
                        let center_x = x as f64 + 0.5 - width as f64 / 2.0;
                        let center_y = y as f64 + 0.5 - height as f64 / 2.0;
                        for (channel, sign) in [(0, 1.0), (1, 0.0), (2, -1.0)] {
                            let a = sample(
                                &from,
                                x as f64 + center_x * p * 0.06 * sign,
                                y as f64 + center_y * p * 0.06 * sign,
                                channel,
                            );
                            let b = sample(
                                &to,
                                x as f64 - center_x * (1.0 - p) * 0.06 * sign,
                                y as f64 - center_y * (1.0 - p) * 0.06 * sign,
                                channel,
                            );
                            let expected = (a * (1.0 - p) + b * p).round() as u8;
                            let actual = result.rgba[((y * width + x) * 4) as usize + channel];
                            assert!(
                                actual.abs_diff(expected) <= 1,
                                "{width}x{height}, {x},{y}, {channel}, {progress}: {actual} != {expected}"
                            );
                            // Independently compute shifted taps in pixel rather than UV coordinates.
                            let mut whip_a = 0.0;
                            let mut whip_b = 0.0;
                            for tap in 0..10 {
                                let distance = 1.5 + 0.08 * f64::from(tap) / 10.0;
                                whip_a += sample(
                                    &from,
                                    x as f64 + f64::from(width) * p * distance,
                                    y as f64,
                                    channel,
                                );
                                whip_b += sample(
                                    &to,
                                    x as f64 - f64::from(width) * (1.0 - p) * distance,
                                    y as f64,
                                    channel,
                                );
                            }
                            let expected = ((whip_a * (1.0 - p) + whip_b * p) / 10.0).round() as u8;
                            let actual = whip.rgba[((y * width + x) * 4) as usize + channel];
                            assert!(
                                actual.abs_diff(expected) <= 1,
                                "whip {width}x{height} {x},{y} channel {channel} progress {progress}: {actual} != {expected}"
                            );
                            let mut zoom_a = 0.0;
                            let mut zoom_b = 0.0;
                            let scale = [1.06, 1.0, 0.94][channel];
                            for tap in 0..12 {
                                let f = f64::from(tap) / 12.0;
                                let a = p * 0.08 * scale * f;
                                let b = (1.0 - p) * 0.06 * scale * f;
                                zoom_a += sample(
                                    &from,
                                    x as f64 - center_x * a,
                                    y as f64 - center_y * a,
                                    channel,
                                );
                                zoom_b += sample(
                                    &to,
                                    x as f64 + center_x * b,
                                    y as f64 + center_y * b,
                                    channel,
                                );
                            }
                            let expected = ((zoom_a * (1.0 - p) + zoom_b * p) / 12.0).round() as u8;
                            let actual = zoom.rgba[((y * width + x) * 4) as usize + channel];
                            assert!(
                                actual.abs_diff(expected) <= 1,
                                "zoom {width}x{height} {x},{y} channel {channel} progress {progress}: {actual} != {expected}"
                            );
                        }
                        assert_eq!(result.rgba[((y * width + x) * 4 + 3) as usize], 255);
                        assert_eq!(whip.rgba[((y * width + x) * 4 + 3) as usize], 255);
                        assert_eq!(zoom.rgba[((y * width + x) * 4 + 3) as usize], 255);
                    }
                }
            }
            assert!(chromatic_split_reference(&from, &to, f32::NAN).is_err());
            assert!(whip_pan_reference(&from, &to, f32::NAN).is_err());
            assert!(cinematic_zoom_reference(&from, &to, 1.1).is_err());
        }
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn swirl_vortex_gpu_production_resolution() {
        if std::env::var_os("RVE_VERIFY_SWIRL_1080").is_none() {
            return;
        }
        use crate::{Backend, Renderer, RendererInputs, Scene};
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version":9,"name":"swirl parity","width":64,"height":64,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "seed":1,"background":[0.0,0.0,0.0,1.0],"fonts":[],"layers":[]
        }))
        .unwrap();
        let mut gpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        for (width, height) in [(960, 540), (1920, 1080)] {
            let bytes = (width * height * 4) as usize;
            let from = Frame {
                width,
                height,
                rgba: (0..bytes)
                    .map(|i| (i.wrapping_mul(37) + 11) as u8)
                    .collect(),
            };
            let to = Frame {
                width,
                height,
                rgba: (0..bytes)
                    .map(|i| (i.wrapping_mul(71) + 13) as u8)
                    .collect(),
            };
            let expected = swirl_vortex_reference(&from, &to, 0.35).unwrap();
            let actual = gpu
                .transition(&from, &to, 0.35, TransitionKind::SwirlVortex)
                .unwrap();
            let mut max = 0_u8;
            let mut excess = 0_usize;
            for (a, b) in actual.rgba.iter().zip(&expected.rgba) {
                let difference = a.abs_diff(*b);
                max = max.max(difference);
                excess += usize::from(difference > 2);
            }
            eprintln!("{width}x{height}: max byte difference {max}, bytes over 2: {excess}");
            assert_eq!(excess, 0, "production-size CPU/GPU differences");
            let repeated = gpu
                .transition(&from, &to, 0.35, TransitionKind::SwirlVortex)
                .unwrap();
            assert_eq!(actual.rgba, repeated.rgba);
        }
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn ridged_burn_gpu_production_resolution() {
        if std::env::var_os("RVE_VERIFY_NOISE_1080").is_none() {
            return;
        }
        use crate::{Backend, Renderer, RendererInputs, Scene};
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version":9,"name":"noise parity","width":64,"height":64,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "seed":1,"background":[0.0,0.0,0.0,1.0],"fonts":[],"layers":[]
        }))
        .unwrap();
        let mut gpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        for (width, height) in [(960, 540), (1920, 1080)] {
            let bytes = (width * height * 4) as usize;
            let from = Frame {
                width,
                height,
                rgba: (0..bytes)
                    .map(|i| (i.wrapping_mul(37) + 11) as u8)
                    .collect(),
            };
            let to = Frame {
                width,
                height,
                rgba: (0..bytes)
                    .map(|i| (i.wrapping_mul(71) + 13) as u8)
                    .collect(),
            };
            let colors = TransitionColors::from_hex("#e05813").unwrap();
            let expected = ridged_burn_reference(&from, &to, 0.35, colors).unwrap();
            let actual = gpu
                .transition_with_colors(&from, &to, 0.35, TransitionKind::RidgedBurn, colors)
                .unwrap();
            let mut max = 0_u8;
            let mut excess = 0_usize;
            for (a, b) in actual.rgba.iter().zip(&expected.rgba) {
                let difference = a.abs_diff(*b);
                max = max.max(difference);
                excess += usize::from(difference > 2);
            }
            eprintln!("{width}x{height}: max byte difference {max}, bytes over 2: {excess}");
            assert_eq!(excess, 0, "production-size CPU/GPU differences");
            let repeated = gpu
                .transition_with_colors(&from, &to, 0.35, TransitionKind::RidgedBurn, colors)
                .unwrap();
            assert_eq!(actual.rgba, repeated.rgba);
        }
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn flash_transition_gpu_matches_reference() {
        use crate::{Backend, Renderer, RendererInputs, Scene};
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version": 9, "name": "transition parity", "width": 64, "height": 64,
            "fps": {"numerator": 30, "denominator": 1}, "duration_frames": 1,
            "seed": 1, "background": [0.0, 0.0, 0.0, 1.0], "fonts": [], "layers": []
        }))
        .unwrap();
        let mut gpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        eprintln!("GPU adapter: {:?}", gpu.gpu_adapter_info());
        for (width, height) in [(1, 1), (7, 13), (64, 64), (257, 19)] {
            let count = (width * height * 4) as usize;
            // Unequal channels and alpha values exercise packing and arbitrary workgroup edges.
            let from = Frame {
                width,
                height,
                rgba: (0..count).map(|i| i.wrapping_mul(37) as u8).collect(),
            };
            let to = Frame {
                width,
                height,
                rgba: (0..count)
                    .map(|i| i.wrapping_mul(71).wrapping_add(13) as u8)
                    .collect(),
            };
            for progress in [0.0, 0.125, 0.35, 0.45, 0.5, 0.55, 0.65, 0.875, 1.0] {
                let expected = flash_through_white_reference(&from, &to, progress).unwrap();
                let actual = gpu.flash_through_white(&from, &to, progress).unwrap();
                for (i, (a, b)) in actual.rgba.iter().zip(&expected.rgba).enumerate() {
                    assert!(
                        a.abs_diff(*b) <= 1,
                        "{width}x{height} progress {progress} byte {i}: {a} vs {b}"
                    );
                }
                let repeated = gpu.flash_through_white(&from, &to, progress).unwrap();
                assert_eq!(
                    actual.rgba, repeated.rgba,
                    "GPU output must be deterministic"
                );
                let expected = chromatic_split_reference(&from, &to, progress).unwrap();
                let actual = gpu
                    .transition(&from, &to, progress, TransitionKind::ChromaticSplit)
                    .unwrap();
                for (i, (a, b)) in actual.rgba.iter().zip(&expected.rgba).enumerate() {
                    assert!(
                        a.abs_diff(*b) <= 2,
                        "chromatic {width}x{height} progress {progress} byte {i}: {a} vs {b}"
                    );
                }
                let repeated = gpu
                    .transition(&from, &to, progress, TransitionKind::ChromaticSplit)
                    .unwrap();
                assert_eq!(
                    actual.rgba, repeated.rgba,
                    "chromatic GPU output must be deterministic"
                );
                for (kind, expected) in [
                    (
                        TransitionKind::WhipPan,
                        whip_pan_reference(&from, &to, progress).unwrap(),
                    ),
                    (
                        TransitionKind::CinematicZoom,
                        cinematic_zoom_reference(&from, &to, progress).unwrap(),
                    ),
                    (
                        TransitionKind::GravitationalLens,
                        gravitational_lens_reference(&from, &to, progress).unwrap(),
                    ),
                ] {
                    let actual = gpu.transition(&from, &to, progress, kind).unwrap();
                    for (i, (a, b)) in actual.rgba.iter().zip(&expected.rgba).enumerate() {
                        assert!(
                            a.abs_diff(*b) <= 2,
                            "{kind:?} {width}x{height} progress {progress} byte {i}: {a} vs {b}"
                        );
                    }
                    let repeated = gpu.transition(&from, &to, progress, kind).unwrap();
                    assert_eq!(actual.rgba, repeated.rgba, "{kind:?} must be deterministic");
                }
                for colors in [
                    TransitionColors::default(),
                    TransitionColors::from_hex("#2870d0").unwrap(),
                ] {
                    for (kind, expected) in [
                        (
                            TransitionKind::SdfIris,
                            sdf_iris_reference(&from, &to, progress, colors).unwrap(),
                        ),
                        (
                            TransitionKind::RippleWaves,
                            ripple_waves_reference(&from, &to, progress, colors).unwrap(),
                        ),
                        (
                            TransitionKind::LightLeak,
                            light_leak_reference(&from, &to, progress, colors).unwrap(),
                        ),
                        (
                            TransitionKind::Crossfade,
                            crossfade_reference(&from, &to, progress).unwrap(),
                        ),
                        (
                            TransitionKind::RidgedBurn,
                            ridged_burn_reference(&from, &to, progress, colors).unwrap(),
                        ),
                        (
                            TransitionKind::SwirlVortex,
                            swirl_vortex_reference(&from, &to, progress).unwrap(),
                        ),
                    ] {
                        let actual = gpu
                            .transition_with_colors(&from, &to, progress, kind, colors)
                            .unwrap();
                        for (i, (a, b)) in actual.rgba.iter().zip(&expected.rgba).enumerate() {
                            assert!(
                                a.abs_diff(*b) <= 2,
                                "{kind:?} {width}x{height} p{progress} byte{i}: {a} vs {b}"
                            );
                        }
                        let again = gpu
                            .transition_with_colors(&from, &to, progress, kind, colors)
                            .unwrap();
                        assert_eq!(actual.rgba, again.rgba, "{kind:?} must be deterministic");
                    }
                }
            }
            assert!(gpu.flash_through_white(&from, &to, f32::NAN).is_err());
        }
    }

    #[test]
    fn flash_matches_independent_double_precision_expression() {
        let mut a = Vec::new();
        let mut b = Vec::new();
        for n in 0..4096u32 {
            a.extend_from_slice(&[
                (n.wrapping_mul(13) % 256) as u8,
                (n.wrapping_mul(61) % 256) as u8,
                (n.wrapping_mul(37) % 256) as u8,
                (n % 256) as u8,
            ]);
            b.extend_from_slice(&[
                (n.wrapping_mul(71) % 256) as u8,
                (n.wrapping_mul(7) % 256) as u8,
                (n.wrapping_mul(29) % 256) as u8,
                (255 - n % 256) as u8,
            ]);
        }
        let from = Frame {
            width: 64,
            height: 64,
            rgba: a,
        };
        let to = Frame {
            width: 64,
            height: 64,
            rgba: b,
        };
        let smooth64 = |low: f64, high: f64, p: f64| {
            let t = ((p - low) / (high - low)).clamp(0.0, 1.0);
            3.0 * t * t - 2.0 * t * t * t
        };
        for p in [0.0f32, 0.125, 0.35, 0.45, 0.5, 0.55, 0.65, 0.875, 1.0] {
            let output = flash_through_white_reference(&from, &to, p).unwrap();
            let f = smooth64(0.0, 0.45, f64::from(p));
            let t = 1.0 - smooth64(0.5, 1.0, f64::from(p));
            let w = smooth64(0.35, 0.65, f64::from(p));
            for (index, pixel) in output.rgba.chunks_exact(4).enumerate() {
                for c in 0..3 {
                    let x = f64::from(from.rgba[index * 4 + c]) / 255.0;
                    let y = f64::from(to.rgba[index * 4 + c]) / 255.0;
                    let expected = (((x * (1.0 - f) + f) * (1.0 - w) + (y * (1.0 - t) + t) * w)
                        * 255.0)
                        .round() as u8;
                    assert!(
                        pixel[c].abs_diff(expected) <= 1,
                        "progress {p}, pixel {index}, channel {c}"
                    );
                }
                assert_eq!(pixel[3], 255);
            }
        }
        assert!(flash_through_white_reference(&from, &to, f32::NAN).is_err());
        assert!(flash_through_white_reference(&from, &to, -0.1).is_err());
        assert!(flash_through_white_reference(&from, &to, 1.1).is_err());
        let short = Frame {
            width: 64,
            height: 64,
            rgba: vec![0; 7],
        };
        assert!(flash_through_white_reference(&from, &short, 0.5).is_err());
        let different = Frame {
            width: 32,
            height: 64,
            rgba: vec![0; 32 * 64 * 4],
        };
        assert!(flash_through_white_reference(&from, &different, 0.5).is_err());
    }
}
