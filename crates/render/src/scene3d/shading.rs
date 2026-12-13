#[path = "pbr.rs"]
mod pbr;
// Linear SDR reference shading only: geometry, shadow visibility and color decoding belong upstream.
use std::fmt;

pub const MAX_SURFACE_LIGHTS_3D: usize = 8;

// The hardware path uploads these exact little-endian coefficients.
#[cfg(feature = "gpu")]
pub(crate) fn environment_brdf_lut() -> &'static [u8; pbr::ENVIRONMENT_LUT_BYTES] {
    pbr::environment_lut()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SurfaceAlpha3d {
    Opaque,
    Mask {
        cutoff: f32,
    },
    /// Fractional source-over; the camera pass supplies ordering and depth policy.
    Blend,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceMaterial3d {
    // Explicit PBR material selection; None executes the unchanged legacy shader.
    pub pbr: Option<[f32; 2]>,
    // glTF scales the tangent-space normal XY components before normalization.
    pub normal_scale: f32,
    // Linear emitted radiance is independent of base color and illumination.
    pub emissive_rgb: [f32; 3],
    // RGB is already decoded to linear sRGB/Rec.709 primaries; alpha remains straight coverage data.
    pub linear_base_rgba: [f32; 4],
    pub alpha: SurfaceAlpha3d,
    pub diffuse: f32,
    pub specular_rgb: [f32; 3],
    pub shininess: f32,
    /// Optional procedural style channels `[sheen, bump_strength, bump_scale, toon_bands]`.
    pub style: [f32; 4],
    /// Optional transmissive glass optics `[transmission, ior]`.
    pub optics: [f32; 2],
}

pub const DEFAULT_STYLE_3D: [f32; 4] = [0.0, 0.0, 8.0, 0.0];
pub const DEFAULT_OPTICS_3D: [f32; 2] = [0.0, 1.5];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceSample3d {
    pub linear_vertex_rgba: [f32; 4],
    // Perspective interpolation and any two-sided backface normal flip have already occurred.
    pub view_normal: [f32; 3],
    pub view_position: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceLight3d {
    // Surface-to-light direction in view space; safely renormalized after f32 preparation.
    pub view_direction: [f32; 3],
    // The position is expressed in the same camera space as the shaded point.
    pub emitter: Option<SurfaceEmitter3d>,
    pub linear_rgb: [f32; 3],
    pub intensity: f32,
    // Obtained from actual receiver/shadow-map comparison, or one for an unshadowed light.
    pub visibility: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceEmitter3d {
    pub view_position: [f32; 3],
    pub range: Option<f32>,
    // Inner and outer cone cosines, respectively, for a spot light.
    pub cone_cosines: Option<[f32; 2]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadingErrorKind3d {
    NonFinite,
    OutOfRange,
    ZeroDirection,
    TooManyLights,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShadingError3d {
    pub field: &'static str,
    pub light_index: Option<usize>,
    pub kind: ShadingErrorKind3d,
}

impl fmt::Display for ShadingError3d {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(index) = self.light_index {
            write!(formatter, "light[{index}].{}: {:?}", self.field, self.kind)
        } else {
            write!(formatter, "{}: {:?}", self.field, self.kind)
        }
    }
}
impl std::error::Error for ShadingError3d {}

fn error(
    field: &'static str,
    light_index: Option<usize>,
    kind: ShadingErrorKind3d,
) -> ShadingError3d {
    ShadingError3d {
        field,
        light_index,
        kind,
    }
}

fn finite<const N: usize>(
    values: [f32; N],
    field: &'static str,
    light_index: Option<usize>,
) -> Result<(), ShadingError3d> {
    if values.into_iter().all(f32::is_finite) {
        Ok(())
    } else {
        Err(error(field, light_index, ShadingErrorKind3d::NonFinite))
    }
}

fn bounded<const N: usize>(
    values: [f32; N],
    lower: f32,
    upper: f32,
    field: &'static str,
    light_index: Option<usize>,
) -> Result<(), ShadingError3d> {
    finite(values, field, light_index)?;
    if values
        .into_iter()
        .all(|value| (lower..=upper).contains(&value))
    {
        Ok(())
    } else {
        Err(error(field, light_index, ShadingErrorKind3d::OutOfRange))
    }
}

pub(super) fn normalized(values: [f32; 3]) -> Option<[f32; 3]> {
    // Every caller first validates finiteness. Scaling prevents MAX overflow and subnormal loss.
    let maximum = values
        .into_iter()
        .fold(0.0_f32, |value, next| value.max(next.abs()));
    if maximum == 0.0 {
        return None;
    }
    let scaled = values.map(|value| value / maximum);
    let length = (scaled[0] * scaled[0] + scaled[1] * scaled[1] + scaled[2] * scaled[2]).sqrt();
    Some(scaled.map(|value| value / length))
}

// The sampled normal is linear data. Build an orthonormal view-space TBN per
// fragment after perspective interpolation, preserving glTF's tangent sign.
pub(super) fn tangent_space_normal(
    geometric_normal: [f32; 3],
    tangent: [f32; 4],
    texel: [f32; 4],
    scale: f32,
    front_facing: bool,
) -> [f32; 3] {
    let Some(normal) = normalized(geometric_normal) else {
        return [0.0; 3];
    };
    let dot = normal[0] * tangent[0] + normal[1] * tangent[1] + normal[2] * tangent[2];
    let tangent = [
        tangent[0] - normal[0] * dot,
        tangent[1] - normal[1] * dot,
        tangent[2] - normal[2] * dot,
        tangent[3],
    ];
    let Some(tangent_xyz) = normalized([tangent[0], tangent[1], tangent[2]]) else {
        return if front_facing {
            normal
        } else {
            normal.map(|v| -v)
        };
    };
    let sign = if tangent[3] < 0.0 { -1.0 } else { 1.0 };
    let bitangent = [
        (normal[1] * tangent_xyz[2] - normal[2] * tangent_xyz[1]) * sign,
        (normal[2] * tangent_xyz[0] - normal[0] * tangent_xyz[2]) * sign,
        (normal[0] * tangent_xyz[1] - normal[1] * tangent_xyz[0]) * sign,
    ];
    let tangent_normal = [
        (texel[0] * 2.0 - 1.0) * scale,
        (texel[1] * 2.0 - 1.0) * scale,
        texel[2] * 2.0 - 1.0,
    ];
    let Some(mapped) = normalized(std::array::from_fn(|i| {
        tangent_xyz[i] * tangent_normal[0]
            + bitangent[i] * tangent_normal[1]
            + normal[i] * tangent_normal[2]
    })) else {
        return if front_facing {
            normal
        } else {
            normal.map(|v| -v)
        };
    };
    if front_facing {
        mapped
    } else {
        mapped.map(|v| -v)
    }
}

fn dot_unit(left: [f32; 3], right: [f32; 3]) -> f32 {
    // Unit-vector roundoff can cross the analytic dot bound; this is not an input repair.
    (left[0] * right[0] + left[1] * right[1] + left[2] * right[2]).clamp(-1.0, 1.0)
}

fn light_at_sample(light: &SurfaceLight3d, position: [f32; 3]) -> Option<([f32; 3], f32)> {
    let Some(emitter) = light.emitter else {
        return normalized(light.view_direction).map(|direction| (direction, 1.0));
    };
    // Calculate the subtraction in f64 to retain finite results for public API callers.
    let delta = std::array::from_fn::<_, 3, _>(|i| {
        f64::from(emitter.view_position[i]) - f64::from(position[i])
    });
    let distance_squared = delta.iter().map(|value| value * value).sum::<f64>();
    if distance_squared == 0.0 {
        return None;
    }
    let distance = distance_squared.sqrt();
    let direction = delta.map(|value| (value / distance) as f32);
    let mut attenuation = (1.0 / distance_squared.max(0.0001)) as f32;
    if let Some(range) = emitter.range {
        let ratio = distance / f64::from(range);
        // Check outside the range before exponentiation to avoid overflow.
        if ratio >= 1.0 {
            return None;
        }
        let ratio = ratio as f32;
        attenuation *= (1.0 - ratio.powi(4)).max(0.0);
    }
    if let Some([inner, outer]) = emitter.cone_cosines {
        let axis = normalized(light.view_direction)?;
        let angle = ((dot_unit(axis, direction) - outer) / (inner - outer)).clamp(0.0, 1.0);
        attenuation *= angle * angle;
    }
    Some((direction, attenuation))
}

fn finish(rgb: [f32; 3], alpha: f32, scene_linear: bool) -> [f32; 4] {
    let rgb = rgb.map(|value| {
        let value = if scene_linear {
            value
        } else {
            value.clamp(0.0, 1.0)
        };
        // Signed-zero input coefficients must not create two encodings of a black output channel.
        if value == 0.0 { 0.0 } else { value }
    });
    [rgb[0] * alpha, rgb[1] * alpha, rgb[2] * alpha, alpha]
}

fn finish_pbr(mut rgb: [f32; 3], alpha: f32, emissive: [f32; 3], scene_linear: bool) -> [f32; 4] {
    // Skip the addition for black to preserve the established zero-emission path.
    if emissive != [0.0; 3] {
        for i in 0..3 {
            rgb[i] += emissive[i];
        }
    }
    finish(rgb, alpha, scene_linear)
}

pub fn shade_surface(
    sample: &SurfaceSample3d,
    material: &SurfaceMaterial3d,
    ambient_rgb: [f32; 3],
    lights: &[SurfaceLight3d],
) -> Result<Option<[f32; 4]>, ShadingError3d> {
    shade_surface_environment(sample, material, ambient_rgb, lights, None)
}

pub(crate) fn shade_surface_environment(
    sample: &SurfaceSample3d,
    material: &SurfaceMaterial3d,
    ambient_rgb: [f32; 3],
    lights: &[SurfaceLight3d],
    environment: Option<&super::environment::EnvironmentProbe3d>,
) -> Result<Option<[f32; 4]>, ShadingError3d> {
    shade_surface_environment_mode(sample, material, ambient_rgb, lights, environment, false)
}

/// Scene-linear beauty retains radiance above display white before premultiplication.
pub(crate) fn shade_surface_linear(
    sample: &SurfaceSample3d,
    material: &SurfaceMaterial3d,
    ambient_rgb: [f32; 3],
    lights: &[SurfaceLight3d],
    environment: Option<&super::environment::EnvironmentProbe3d>,
) -> Result<Option<[f32; 4]>, ShadingError3d> {
    shade_surface_environment_mode(sample, material, ambient_rgb, lights, environment, true)
}

fn shade_surface_environment_mode(
    sample: &SurfaceSample3d,
    material: &SurfaceMaterial3d,
    ambient_rgb: [f32; 3],
    lights: &[SurfaceLight3d],
    environment: Option<&super::environment::EnvironmentProbe3d>,
    scene_linear: bool,
) -> Result<Option<[f32; 4]>, ShadingError3d> {
    // Validate every input, even when alpha discard or a zero normal would avoid its arithmetic.
    bounded(
        sample.linear_vertex_rgba,
        0.0,
        1.0,
        "linear_vertex_rgba",
        None,
    )?;
    finite(sample.view_normal, "view_normal", None)?;
    finite(sample.view_position, "view_position", None)?;
    bounded(
        material.linear_base_rgba,
        0.0,
        1.0,
        "linear_base_rgba",
        None,
    )?;
    if let Some(pbr) = material.pbr {
        bounded(pbr, 0.0, 1.0, "pbr", None)?;
    }
    if material.normal_scale != 1.0 {
        bounded(
            [material.normal_scale],
            -1_048_576.0,
            1_048_576.0,
            "normal_scale",
            None,
        )?;
    }
    if material.emissive_rgb != [0.0; 3] {
        // Legacy and ordinary black PBR materials need no emission range checks per sample.
        if material.pbr.is_none() {
            return Err(error("emissive_rgb", None, ShadingErrorKind3d::OutOfRange));
        }
        bounded(material.emissive_rgb, 0.0, 1.0, "emissive_rgb", None)?;
    }
    if material.optics != DEFAULT_OPTICS_3D {
        bounded([material.optics[0]], 0.0, 1.0, "optics.transmission", None)?;
        bounded([material.optics[1]], 1.0, 2.5, "optics.ior", None)?;
    }
    bounded([material.diffuse], 0.0, 1.0, "diffuse", None)?;
    bounded(material.specular_rgb, 0.0, 1.0, "specular_rgb", None)?;
    bounded([material.shininess], 1.0, 256.0, "shininess", None)?;
    if let SurfaceAlpha3d::Mask { cutoff } = material.alpha {
        bounded([cutoff], 0.0, 1.0, "alpha.cutoff", None)?;
    }
    bounded(ambient_rgb, 0.0, 1.0, "ambient_rgb", None)?;
    if lights.len() > MAX_SURFACE_LIGHTS_3D {
        return Err(error("lights", None, ShadingErrorKind3d::TooManyLights));
    }
    for (index, light) in lights.iter().enumerate() {
        finite(light.view_direction, "view_direction", Some(index))?;
        if light.view_direction.iter().all(|value| *value == 0.0) {
            return Err(error(
                "view_direction",
                Some(index),
                ShadingErrorKind3d::ZeroDirection,
            ));
        }
        bounded(light.linear_rgb, 0.0, 1.0, "linear_rgb", Some(index))?;
        bounded([light.intensity], 0.0, 64.0, "intensity", Some(index))?;
        bounded([light.visibility], 0.0, 1.0, "visibility", Some(index))?;
        if let Some(emitter) = light.emitter {
            finite(emitter.view_position, "emitter.view_position", Some(index))?;
            if let Some(range) = emitter.range {
                finite([range], "emitter.range", Some(index))?;
                if range <= 0.0 {
                    return Err(error(
                        "emitter.range",
                        Some(index),
                        ShadingErrorKind3d::OutOfRange,
                    ));
                }
            }
            if let Some([inner, outer]) = emitter.cone_cosines {
                bounded(
                    [inner, outer],
                    0.0,
                    1.0,
                    "emitter.cone_cosines",
                    Some(index),
                )?;
                if inner <= outer {
                    return Err(error(
                        "emitter.cone_cosines",
                        Some(index),
                        ShadingErrorKind3d::OutOfRange,
                    ));
                }
            }
        }
    }

    let alpha = material.linear_base_rgba[3] * sample.linear_vertex_rgba[3];
    // Opaque and masked modes retain their historic alpha-one output.
    let coverage = if material.alpha == SurfaceAlpha3d::Blend {
        alpha
    } else {
        1.0
    };
    if let SurfaceAlpha3d::Mask { cutoff } = material.alpha
        && alpha < cutoff
    {
        // Equality survives; a discarded surface must not write either camera or shadow depth.
        return Ok(None);
    }
    let base = std::array::from_fn::<_, 3, _>(|index| {
        material.linear_base_rgba[index] * sample.linear_vertex_rgba[index]
    });
    if let Some([metallic, roughness]) = material.pbr {
        let mut rgb = std::array::from_fn(|i| base[i] * ambient_rgb[i] * (1.0 - metallic));
        let Some(mut normal) = normalized(sample.view_normal) else {
            return Ok(Some(finish_pbr(
                rgb,
                coverage,
                material.emissive_rgb,
                scene_linear,
            )));
        };
        let [sheen, bump_strength, bump_scale, toon_bands] = material.style;
        if bump_strength > 0.0 {
            let p = sample.view_position.map(|v| v * bump_scale);
            let bump = [
                (p[0] * 1.7 + (p[1] * 2.3 + p[2] * 1.3).cos()).sin(),
                (p[1] * 1.9 + (p[2] * 2.1 + p[0] * 1.5).cos()).sin(),
                (p[2] * 2.1 + (p[0] * 1.8 + p[1] * 1.6).cos()).sin(),
            ];
            let perturbed = std::array::from_fn(|i| normal[i] + bump[i] * (bump_strength * 0.35));
            if let Some(n) = normalized(perturbed) {
                normal = n;
            }
        }
        if let Some(probe) = environment {
            let irradiance = probe.diffuse.evaluate(normal);
            // The shared probe is diffuse irradiance / pi; conductor diffuse is zero.
            for i in 0..3 {
                rgb[i] += irradiance[i] * base[i] * (1.0 - metallic) * 0.96;
            }
        }
        let view = normalized(sample.view_position.map(|v| -v));
        if let Some(probe) = environment {
            // Orthographic pixels share a parallel ray toward the camera.
            let environment_view = if probe.orthographic {
                Some([0.0, 0.0, 1.0])
            } else {
                view
            };
            if let Some(environment_view) = environment_view {
                let n_dot_v = dot_unit(normal, environment_view);
                if n_dot_v > 0.0 {
                    // Reflect the camera-to-surface ray in view space before the probe
                    // transforms it into the HDR image's world orientation.
                    let reflection =
                        std::array::from_fn(|i| 2.0 * n_dot_v * normal[i] - environment_view[i]);
                    let radiance = probe.sample_specular(reflection, roughness);
                    let response = if scene_linear {
                        pbr::environment_response_multiscatter(base, metallic, roughness, n_dot_v)
                    } else {
                        pbr::environment_response(base, metallic, roughness, n_dot_v)
                    };
                    for i in 0..3 {
                        rgb[i] += radiance[i] * response[i];
                    }
                }
            }
        }
        let Some(view) = view else {
            return Ok(Some(finish_pbr(
                rgb,
                coverage,
                material.emissive_rgb,
                scene_linear,
            )));
        };
        for light in lights {
            let Some((direction, attenuation)) = light_at_sample(light, sample.view_position)
            else {
                continue;
            };
            let Some(half) = normalized(std::array::from_fn(|i| direction[i] + view[i])) else {
                continue;
            };
            let nv = dot_unit(normal, view);
            let raw_nl = dot_unit(normal, direction);
            let nl_eff = if toon_bands >= 2.0 && raw_nl > 0.0 {
                ((raw_nl * toon_bands + 0.5).floor() / toon_bands).clamp(0.0, 1.0)
            } else {
                raw_nl
            };
            let mut response = pbr::direct(
                base,
                metallic,
                roughness,
                nv,
                nl_eff,
                dot_unit(normal, half),
                dot_unit(view, half),
            );
            if sheen > 0.0 {
                let rim = (1.0 - nv.clamp(0.0, 1.0)).powi(3);
                let wrap = ((raw_nl + 0.35 * sheen) / (1.0 + 0.35 * sheen)).clamp(0.0, 1.0);
                let extra = rim * sheen * 0.55 + (wrap - raw_nl.max(0.0)).max(0.0) * sheen * 0.25;
                for i in 0..3 {
                    response[i] += base[i] * extra;
                }
            }
            for i in 0..3 {
                rgb[i] += light.linear_rgb[i]
                    * light.intensity
                    * light.visibility
                    * attenuation
                    * response[i];
            }
        }
        let mut final_coverage = coverage;
        let [transmission, ior] = material.optics;
        if transmission > 0.0 {
            let nv = dot_unit(normal, view).clamp(0.0, 1.0);
            let r0 = (ior - 1.0) / (ior + 1.0);
            let f0 = r0 * r0;
            let fresnel = f0 + (1.0 - f0) * (1.0 - nv).powi(5);
            let tint = (1.0 - fresnel) * transmission * 0.25;
            let rim_refl = fresnel * transmission * 0.85;
            for i in 0..3 {
                rgb[i] += base[i] * tint + rim_refl;
            }
            if material.alpha == SurfaceAlpha3d::Blend {
                let glass_alpha = (fresnel + (1.0 - transmission) * coverage).clamp(0.14, 1.0);
                final_coverage = coverage + transmission * (glass_alpha - coverage);
            }
        }
        return Ok(Some(finish_pbr(
            rgb,
            final_coverage,
            material.emissive_rgb,
            scene_linear,
        )));
    }
    let mut rgb = std::array::from_fn::<_, 3, _>(|index| base[index] * ambient_rgb[index]);
    let Some(normal) = normalized(sample.view_normal) else {
        // An interpolated zero vector has no lighting direction; ambient still has a defined value.
        return Ok(Some(finish(rgb, coverage, scene_linear)));
    };
    let view = normalized(sample.view_position.map(|value| -value));
    for light in lights {
        let Some((direction, attenuation)) = light_at_sample(light, sample.view_position) else {
            continue;
        };
        let lambert = dot_unit(normal, direction).max(0.0);
        let specular = if lambert > 0.0 {
            view.and_then(|view| {
                normalized(std::array::from_fn(|index| direction[index] + view[index]))
            })
            .map_or(0.0, |half| {
                dot_unit(normal, half).max(0.0).powf(material.shininess)
            })
        } else {
            0.0
        };
        let weight = light.intensity * light.visibility * attenuation;
        for index in 0..3 {
            let response =
                base[index] * material.diffuse * lambert + material.specular_rgb[index] * specular;
            // Declaration order is preserved. The bounded SDR vocabulary limits the sum below 1025.
            rgb[index] += light.linear_rgb[index] * weight * response;
        }
    }
    // Blend colors are linear premultiplied; compositing happens in the camera pass.
    Ok(Some(finish(rgb, coverage, scene_linear)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tangent_space_normals_preserve_sign_scale_and_face_orientation() {
        let normal = [0.0, 0.0, 1.0];
        let texel = [1.0, 1.0, 1.0, 0.0];
        // The tangent has a normal component to exercise per-fragment orthogonalization.
        let positive = tangent_space_normal(normal, [1.0, 0.0, 2.0, 1.0], texel, 1.0, true);
        let negative = tangent_space_normal(normal, [1.0, 0.0, 2.0, -1.0], texel, 1.0, true);
        let expected = 1.0 / 3.0_f32.sqrt();
        for (actual, expected) in positive.iter().zip([expected, expected, expected]) {
            assert!((actual - expected).abs() < 1.0e-6);
        }
        for (actual, expected) in negative.iter().zip([expected, -expected, expected]) {
            assert!((actual - expected).abs() < 1.0e-6);
        }
        assert_eq!(
            tangent_space_normal(normal, [1.0, 0.0, 2.0, 1.0], texel, 1.0, false),
            positive.map(|v| -v)
        );
        assert_eq!(
            tangent_space_normal(normal, [1.0, 0.0, 0.0, 1.0], texel, 0.0, true),
            normal
        );
        assert_eq!(
            tangent_space_normal(normal, [0.0, 0.0, 1.0, 1.0], texel, 1.0, true),
            normal
        );
    }

    #[test]
    fn pbr_shader_matches_normal_incidence_analytic_reference() {
        let mut mat = material();
        mat.linear_base_rgba = [0.5, 0.5, 0.5, 1.0];
        mat.pbr = Some([0.0, 1.0]);
        let light = SurfaceLight3d {
            emitter: None,
            view_direction: [0.0, 0.0, 1.0],
            linear_rgb: [1.0; 3],
            intensity: 1.0,
            visibility: 1.0,
        };
        let shaded = shade_surface(&sample(), &mat, [0.0; 3], &[light])
            .unwrap()
            .unwrap();
        assert!((shaded[0] - 0.49 / std::f32::consts::PI).abs() < 1.0e-6);
        mat.pbr = Some([1.0, 1.0]);
        let metal = shade_surface(&sample(), &mat, [0.0; 3], &[light])
            .unwrap()
            .unwrap();
        assert!((metal[0] - 0.125 / std::f32::consts::PI).abs() < 1.0e-6);
    }

    #[test]
    fn pbr_emissive_is_linear_unlit_and_premultiplied_after_shading() {
        let mut mat = material();
        mat.pbr = Some([1.0, 0.8]);
        mat.emissive_rgb = [0.4, 0.2, 0.8];
        mat.linear_base_rgba = [0.0, 0.0, 0.0, 0.5];
        mat.alpha = SurfaceAlpha3d::Blend;
        let mut pixel = sample();
        pixel.linear_vertex_rgba = [0.0, 0.0, 0.0, 0.5];
        pixel.view_normal = [0.0; 3];
        let actual = shade_surface(&pixel, &mat, [0.0; 3], &[]).unwrap().unwrap();
        assert_eq!(actual, [0.1, 0.05, 0.2, 0.25]);
        // An otherwise lit material still emits the same value when incident light is black.
        pixel.view_normal = [0.0, 0.0, 1.0];
        let mut black_light = light();
        black_light.linear_rgb = [0.0; 3];
        assert_eq!(
            shade_surface(&pixel, &mat, [0.0; 3], &[black_light])
                .unwrap()
                .unwrap(),
            actual
        );
        mat.emissive_rgb = [1.01, 0.0, 0.0];
        assert!(shade_surface(&pixel, &mat, [0.0; 3], &[]).is_err());
        mat.emissive_rgb = [0.1, 0.0, 0.0];
        mat.pbr = None;
        assert!(shade_surface(&pixel, &mat, [0.0; 3], &[]).is_err());
    }

    fn sample() -> SurfaceSample3d {
        SurfaceSample3d {
            linear_vertex_rgba: [1.0; 4],
            view_normal: [0.0, 0.0, 1.0],
            view_position: [0.0, 0.0, -1.0],
        }
    }
    fn material() -> SurfaceMaterial3d {
        SurfaceMaterial3d {
            pbr: None,
            normal_scale: 1.0,
            emissive_rgb: [0.0; 3],
            style: DEFAULT_STYLE_3D,
            optics: DEFAULT_OPTICS_3D,
            linear_base_rgba: [1.0; 4],
            alpha: SurfaceAlpha3d::Opaque,
            diffuse: 1.0,
            specular_rgb: [0.0; 3],
            shininess: 16.0,
        }
    }
    fn light() -> SurfaceLight3d {
        SurfaceLight3d {
            emitter: None,
            view_direction: [0.0, 0.0, 1.0],
            linear_rgb: [1.0; 3],
            intensity: 1.0,
            visibility: 1.0,
        }
    }

    #[test]
    fn punctual_lights_follow_distance_range_and_spot_cone() {
        let mut light = light();
        light.intensity = 0.5;
        light.emitter = Some(SurfaceEmitter3d {
            view_position: [0.0, 0.0, 0.0],
            range: None,
            cone_cosines: None,
        });
        let mut material = material();
        material.diffuse = 0.25;
        let mut pixel = sample();
        let render = |pixel: SurfaceSample3d, light: SurfaceLight3d| {
            color(pixel, material, [0.0; 3], &[light])[0]
        };
        assert_eq!(render(pixel, light), 0.125);
        pixel.view_position[2] = -2.0;
        assert_eq!(render(pixel, light), 0.03125);
        pixel.view_position[2] = -1.0;
        light.emitter.as_mut().unwrap().range = Some(2.0);
        assert_eq!(render(pixel, light), 0.125 * 15.0 / 16.0);
        pixel.view_position[2] = -2.0;
        assert_eq!(render(pixel, light), 0.0);
        pixel.view_position = [0.0; 3];
        assert_eq!(render(pixel, light), 0.0);
        pixel.view_position[2] = -1.0;
        light.emitter.as_mut().unwrap().range = None;
        light.emitter.as_mut().unwrap().cone_cosines = Some([0.9, 0.1]);
        light.view_direction = [3.0_f32.sqrt() / 2.0, 0.0, 0.5];
        assert!((render(pixel, light) - 0.03125).abs() < 1e-7);
        light.view_direction = [1.0, 0.0, 0.0];
        assert_eq!(render(pixel, light), 0.0);
    }

    #[test]
    fn punctual_attenation_also_applies_to_metallic_roughness() {
        let mut material = material();
        material.pbr = Some([0.3, 0.5]);
        let mut point = light();
        point.intensity = 0.4;
        point.emitter = Some(SurfaceEmitter3d {
            view_position: [0.0, 0.0, 1.0],
            range: Some(4.0),
            cone_cosines: None,
        });
        let mut directional = point;
        directional.emitter = None;
        directional.intensity *= 15.0 / 64.0;
        let actual = color(sample(), material, [0.0; 3], &[point]);
        let expected = color(sample(), material, [0.0; 3], &[directional]);
        for channel in 0..3 {
            assert!((actual[channel] - expected[channel]).abs() < 1e-7);
        }
    }
    #[test]
    fn camera_translation_preserves_punctual_shading() {
        let mut source = light();
        source.emitter = Some(SurfaceEmitter3d {
            view_position: [0.4, 0.2, 0.0],
            range: Some(3.0),
            cone_cosines: None,
        });
        let original = color(sample(), material(), [0.0; 3], &[source]);
        let mut moved_sample = sample();
        let offset = [0.125, -0.0625];
        moved_sample.view_position[0] -= offset[0];
        moved_sample.view_position[1] -= offset[1];
        let emitter = source.emitter.as_mut().unwrap();
        emitter.view_position[0] -= offset[0];
        emitter.view_position[1] -= offset[1];
        let moved = color(moved_sample, material(), [0.0; 3], &[source]);
        for channel in 0..4 {
            assert!((original[channel] - moved[channel]).abs() < 1e-7);
        }
    }

    #[test]
    fn punctual_extreme_positions_and_small_ranges_are_finite() {
        let mut point = light();
        point.emitter = Some(SurfaceEmitter3d {
            view_position: [f32::MAX, 0.0, f32::MAX],
            range: Some(f32::from_bits(1)),
            cone_cosines: None,
        });
        let mut pixel = sample();
        pixel.view_position = [-f32::MAX, 0.0, -f32::MAX];
        assert_eq!(
            color(pixel, material(), [0.0; 3], &[point]),
            [0.0, 0.0, 0.0, 1.0]
        );
        // Coincident emitters have no defined incoming direction.
        point.emitter.as_mut().unwrap().view_position = pixel.view_position;
        assert_eq!(
            color(pixel, material(), [0.0; 3], &[point]),
            [0.0, 0.0, 0.0, 1.0]
        );
        let emitter = point.emitter.as_mut().unwrap();
        emitter.range = None;
        emitter.cone_cosines = Some([1.0, f32::from_bits(1)]);
        pixel.view_position = [0.0, 0.0, -1.0];
        emitter.view_position = [0.0, 0.0, 0.0];
        assert!(
            color(pixel, material(), [0.0; 3], &[point])
                .into_iter()
                .all(f32::is_finite)
        );
    }

    fn color(
        sample: SurfaceSample3d,
        material: SurfaceMaterial3d,
        ambient: [f32; 3],
        lights: &[SurfaceLight3d],
    ) -> [f32; 4] {
        shade_surface(&sample, &material, ambient, lights)
            .unwrap()
            .unwrap()
    }
    fn close(actual: [f32; 4], expected: [f32; 4]) {
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert!(
                (actual - expected).abs() <= 2.0e-6,
                "{actual} versus {expected}"
            );
        }
    }

    #[test]
    fn ambient_multiplies_linear_base_and_vertex_without_gamma() {
        let mut sample = sample();
        sample.linear_vertex_rgba = [0.5, 0.25, 1.0, 0.0];
        let mut material = material();
        material.linear_base_rgba = [0.25, 0.5, 0.125, 0.0];
        assert_eq!(
            color(sample, material, [0.5, 1.0, 0.25], &[]),
            [0.0625, 0.125, 0.03125, 1.0]
        );
    }

    #[test]
    fn lambert_uses_surface_to_light_direction_and_colored_coefficients() {
        let mut sample = sample();
        sample.view_position = [0.0; 3];
        let mut material = material();
        material.linear_base_rgba = [0.5, 0.25, 0.125, 1.0];
        material.diffuse = 0.5;
        let mut light = light();
        light.view_direction = [0.0, 0.6, 0.8];
        light.linear_rgb = [1.0, 0.5, 0.25];
        light.intensity = 2.0;
        light.visibility = 0.5;
        // Independently: N.L=4/5, and intensity*visibility=1.
        close(
            color(sample, material, [0.0; 3], &[light]),
            [0.2, 0.05, 0.0125, 1.0],
        );
    }

    #[test]
    fn blinn_half_angle_has_independent_quarter_power_oracle() {
        let mut material = material();
        material.linear_base_rgba = [0.0, 0.0, 0.0, 1.0];
        material.diffuse = 0.0;
        material.specular_rgb = [0.25, 0.5, 1.0];
        material.shininess = 4.0;
        let mut light = light();
        light.view_direction = [3.0_f32.sqrt() / 2.0, 0.0, 0.5];
        light.linear_rgb = [1.0, 0.5, 0.25];
        light.intensity = 0.5;
        // Angle(L,V)=60 degrees, so N.H=cos(30 degrees), its fourth power is 9/16.
        close(
            color(sample(), material, [0.0; 3], &[light]),
            [9.0 / 128.0, 9.0 / 128.0, 9.0 / 128.0, 1.0],
        );
    }

    #[test]
    fn specular_is_independent_of_black_base_and_supports_max_shininess() {
        let mut material = material();
        material.linear_base_rgba = [0.0, 0.0, 0.0, 1.0];
        material.specular_rgb = [0.25, 0.5, 0.75];
        material.shininess = 256.0;
        assert_eq!(
            color(sample(), material, [1.0; 3], &[light()]),
            [0.25, 0.5, 0.75, 1.0]
        );
    }

    #[test]
    fn backfacing_light_cannot_create_diffuse_or_specular() {
        let mut material = material();
        material.specular_rgb = [1.0; 3];
        let mut light = light();
        light.view_direction = [0.0, 0.0, -1.0];
        assert_eq!(
            color(sample(), material, [0.125; 3], &[light]),
            [0.125, 0.125, 0.125, 1.0]
        );
    }

    #[test]
    fn opposite_view_and_light_disable_zero_half_vector_specular() {
        let mut sample = sample();
        sample.view_position = [0.0, 0.0, 1.0];
        let mut material = material();
        material.diffuse = 0.25;
        material.specular_rgb = [1.0; 3];
        assert_eq!(
            color(sample, material, [0.0; 3], &[light()]),
            [0.25, 0.25, 0.25, 1.0]
        );
    }

    #[test]
    fn zero_view_disables_only_specular_and_zero_normal_keeps_only_ambient() {
        let mut sample = sample();
        sample.view_position = [0.0; 3];
        let mut material = material();
        material.diffuse = 0.25;
        material.specular_rgb = [1.0; 3];
        assert_eq!(
            color(sample, material, [0.125; 3], &[light()]),
            [0.375, 0.375, 0.375, 1.0]
        );
        sample.view_normal = [0.0, -0.0, 0.0];
        assert_eq!(
            color(sample, material, [0.125; 3], &[light()]),
            [0.125, 0.125, 0.125, 1.0]
        );
    }

    #[test]
    fn normalization_handles_maxima_subnormals_and_direction_rescaling() {
        for magnitude in [f32::MAX, f32::from_bits(1), 1.0] {
            let mut sample = sample();
            sample.view_normal = [0.0, 0.0, magnitude];
            sample.view_position = [0.0, 0.0, -magnitude];
            let mut light = light();
            light.view_direction = [0.0, 0.0, magnitude];
            assert_eq!(color(sample, material(), [0.0; 3], &[light]), [1.0; 4]);
        }
    }

    #[test]
    fn shadow_visibility_weights_both_diffuse_and_specular_without_ambient() {
        let mut material = material();
        material.diffuse = 0.25;
        material.specular_rgb = [0.25; 3];
        let mut light = light();
        for (visibility, expected) in [(0.0, 0.125), (0.5, 0.375), (1.0, 0.625)] {
            light.visibility = visibility;
            assert_eq!(
                color(sample(), material, [0.125; 3], &[light]),
                [expected, expected, expected, 1.0]
            );
        }
    }

    #[test]
    fn light_declaration_order_preserves_f32_accumulation() {
        let mut material = material();
        material.diffuse = 0.0;
        material.specular_rgb = [1.0, 0.0, 0.0];
        let mut large = light();
        large.intensity = 0.5;
        let mut small = light();
        small.intensity = 2.0_f32.powi(-25);
        let large_first = color(sample(), material, [0.0; 3], &[large, small, small]);
        let small_first = color(sample(), material, [0.0; 3], &[small, small, large]);
        assert_eq!(large_first, [0.5, 0.0, 0.0, 1.0]);
        assert_eq!(small_first, [0.5 + 2.0_f32.powi(-24), 0.0, 0.0, 1.0]);
    }

    #[test]
    fn completed_sdr_clamp_occurs_after_bounded_light_sum() {
        let mut light = light();
        light.intensity = 64.0;
        let mut material = material();
        material.specular_rgb = [1.0; 3];
        assert_eq!(
            color(
                sample(),
                material,
                [1.0; 3],
                &[light; MAX_SURFACE_LIGHTS_3D]
            ),
            [1.0; 4]
        );
    }

    #[test]
    fn black_output_canonicalizes_signed_zero_in_both_normal_paths() {
        let mut material = material();
        material.linear_base_rgba = [-0.0; 4];
        for normal in [[0.0; 3], [0.0, 0.0, 1.0]] {
            let mut sample = sample();
            sample.view_normal = normal;
            let output = color(sample, material, [1.0; 3], &[]);
            assert_eq!(output.map(f32::to_bits), [0, 0, 0, 1.0_f32.to_bits()]);
        }
    }

    #[test]
    fn alpha_mask_product_cutoff_and_exact_endpoints() {
        let mut sample = sample();
        sample.linear_vertex_rgba[3] = 0.5;
        let mut material = material();
        material.linear_base_rgba[3] = 0.5;
        for (cutoff, survives) in [
            (0.0, true),
            (0.25, true),
            (0.250_000_03, false),
            (1.0, false),
        ] {
            material.alpha = SurfaceAlpha3d::Mask { cutoff };
            assert_eq!(
                shade_surface(&sample, &material, [0.0; 3], &[])
                    .unwrap()
                    .is_some(),
                survives
            );
        }
        sample.linear_vertex_rgba[3] = 0.0;
        material.alpha = SurfaceAlpha3d::Mask { cutoff: 0.0 };
        assert!(
            shade_surface(&sample, &material, [0.0; 3], &[])
                .unwrap()
                .is_some()
        );
        sample.linear_vertex_rgba[3] = 1.0;
        material.linear_base_rgba[3] = 1.0;
        material.alpha = SurfaceAlpha3d::Mask { cutoff: 1.0 };
        assert!(
            shade_surface(&sample, &material, [0.0; 3], &[])
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn invalid_light_is_rejected_before_mask_discard_or_zero_normal() {
        let mut sample = sample();
        sample.view_normal = [0.0; 3];
        sample.linear_vertex_rgba[3] = 0.0;
        let mut material = material();
        material.alpha = SurfaceAlpha3d::Mask { cutoff: 1.0 };
        let mut light = light();
        light.linear_rgb[1] = f32::NAN;
        assert_eq!(
            shade_surface(&sample, &material, [0.0; 3], &[light]).unwrap_err(),
            ShadingError3d {
                field: "linear_rgb",
                light_index: Some(0),
                kind: ShadingErrorKind3d::NonFinite,
            }
        );
    }

    #[test]
    fn invalid_light_ranges_zero_direction_and_count_are_typed() {
        let sample = sample();
        let material = material();
        let mut zero = light();
        zero.view_direction = [0.0; 3];
        assert_eq!(
            shade_surface(&sample, &material, [0.0; 3], &[zero])
                .unwrap_err()
                .kind,
            ShadingErrorKind3d::ZeroDirection
        );
        let mut invalid = light();
        invalid.intensity = 64.000_01;
        assert_eq!(
            shade_surface(&sample, &material, [0.0; 3], &[invalid])
                .unwrap_err()
                .field,
            "intensity"
        );
        invalid = light();
        invalid.visibility = -f32::MIN_POSITIVE;
        assert_eq!(
            shade_surface(&sample, &material, [0.0; 3], &[invalid])
                .unwrap_err()
                .field,
            "visibility"
        );
        invalid = light();
        invalid.view_direction[0] = f32::INFINITY;
        assert_eq!(
            shade_surface(&sample, &material, [0.0; 3], &[invalid])
                .unwrap_err()
                .kind,
            ShadingErrorKind3d::NonFinite
        );
        assert_eq!(
            shade_surface(&sample, &material, [0.0; 3], &[light(); 9])
                .unwrap_err()
                .kind,
            ShadingErrorKind3d::TooManyLights
        );
    }

    #[test]
    fn every_sample_material_and_ambient_field_is_checked() {
        let mut invalid_sample = sample();
        invalid_sample.linear_vertex_rgba[0] = 1.000_000_1;
        assert_eq!(
            shade_surface(&invalid_sample, &material(), [0.0; 3], &[])
                .unwrap_err()
                .field,
            "linear_vertex_rgba"
        );
        invalid_sample = sample();
        invalid_sample.view_normal[0] = f32::NAN;
        assert_eq!(
            shade_surface(&invalid_sample, &material(), [0.0; 3], &[])
                .unwrap_err()
                .field,
            "view_normal"
        );
        invalid_sample = sample();
        invalid_sample.view_position[0] = f32::INFINITY;
        assert_eq!(
            shade_surface(&invalid_sample, &material(), [0.0; 3], &[])
                .unwrap_err()
                .field,
            "view_position"
        );
        let cases = [
            (
                SurfaceMaterial3d {
                    pbr: None,
                    emissive_rgb: [0.0; 3],
                    linear_base_rgba: [f32::NAN; 4],
                    ..material()
                },
                "linear_base_rgba",
            ),
            (
                SurfaceMaterial3d {
                    pbr: None,
                    emissive_rgb: [0.0; 3],
                    diffuse: -0.1,
                    ..material()
                },
                "diffuse",
            ),
            (
                SurfaceMaterial3d {
                    pbr: None,
                    emissive_rgb: [0.0; 3],
                    specular_rgb: [1.1; 3],
                    ..material()
                },
                "specular_rgb",
            ),
            (
                SurfaceMaterial3d {
                    pbr: None,
                    emissive_rgb: [0.0; 3],
                    shininess: 0.999,
                    ..material()
                },
                "shininess",
            ),
            (
                SurfaceMaterial3d {
                    pbr: None,
                    emissive_rgb: [0.0; 3],
                    shininess: 256.001,
                    ..material()
                },
                "shininess",
            ),
            (
                SurfaceMaterial3d {
                    pbr: None,
                    emissive_rgb: [0.0; 3],
                    alpha: SurfaceAlpha3d::Mask { cutoff: f32::NAN },
                    ..material()
                },
                "alpha.cutoff",
            ),
        ];
        for (material, field) in cases {
            assert_eq!(
                shade_surface(&sample(), &material, [0.0; 3], &[])
                    .unwrap_err()
                    .field,
                field
            );
        }
        assert_eq!(
            shade_surface(&sample(), &material(), [f32::NAN; 3], &[])
                .unwrap_err()
                .field,
            "ambient_rgb"
        );
    }

    #[test]
    fn pbr_style_channels_sheen_bump_and_toon_bands_shade_deterministically() {
        let mut mat = material();
        mat.pbr = Some([0.0, 0.7]);
        mat.linear_base_rgba = [0.6, 0.3, 0.2, 1.0];
        let mut l = light();
        l.view_direction = [0.6, 0.4, 0.6928203];
        let mut grazing = sample();
        grazing.view_normal = [0.7, 0.0, 0.7141428];
        grazing.view_position = [0.4, 0.2, -1.5];

        let plain = shade_surface(&grazing, &mat, [0.05; 3], &[l])
            .unwrap()
            .unwrap();
        assert_eq!(mat.style, DEFAULT_STYLE_3D);

        // Sheen lifts grazing angles + wrap diffuse without overflowing.
        let mut felt = mat;
        felt.style = [0.85, 0.0, 8.0, 0.0];
        let felt_px = shade_surface(&grazing, &felt, [0.05; 3], &[l])
            .unwrap()
            .unwrap();
        assert!(
            felt_px[0] > plain[0] + 0.02,
            "expected sheen lift: plain={plain:?} felt={felt_px:?}"
        );

        // Procedural bump perturbs the surface normal spatially.
        let mut clay = mat;
        clay.style = [0.0, 0.6, 12.0, 0.0];
        let clay_px = shade_surface(&grazing, &clay, [0.05; 3], &[l])
            .unwrap()
            .unwrap();
        assert_ne!(clay_px, plain);

        // Toon quantization produces discrete stepped luminance levels across NdotL.
        let mut anime = mat;
        anime.style = [0.0, 0.0, 8.0, 3.0];
        let mut s1 = sample();
        s1.view_normal = [0.1, 0.0, 0.9949874];
        let mut s2 = sample();
        s2.view_normal = [0.15, 0.0, 0.988686];
        let t1 = shade_surface(&s1, &anime, [0.05; 3], &[l])
            .unwrap()
            .unwrap();
        let t2 = shade_surface(&s2, &anime, [0.05; 3], &[l])
            .unwrap()
            .unwrap();
        assert!(
            (t1[0] - t2[0]).abs() < 0.05,
            "nearby normals should quantize to same cel band: t1={t1:?} t2={t2:?}"
        );
    }

    #[test]
    fn fresnel_glass_transmission_modulates_alpha_and_rim_luminance() {
        let mut glass = material();
        glass.pbr = Some([0.0, 0.06]);
        glass.alpha = SurfaceAlpha3d::Blend;
        glass.linear_base_rgba = [0.85, 0.94, 1.0, 1.0];
        glass.optics = [0.90, 1.52];

        let mut head_on = sample();
        head_on.view_position = [0.0, 0.0, -2.0];
        head_on.view_normal = [0.0, 0.0, 1.0];

        let mut grazing = sample();
        grazing.view_position = [0.0, 0.0, -2.0];
        grazing.view_normal = [0.96, 0.0, 0.28];

        let center_px = shade_surface(&head_on, &glass, [0.1; 3], &[])
            .unwrap()
            .unwrap();
        let rim_px = shade_surface(&grazing, &glass, [0.1; 3], &[])
            .unwrap()
            .unwrap();

        assert!(
            center_px[3] < 0.40,
            "head-on glass should be mostly transparent: {center_px:?}"
        );
        assert!(
            rim_px[3] > center_px[3] + 0.12,
            "grazing Fresnel rim should be more opaque than center: center={center_px:?} rim={rim_px:?}"
        );
        assert!(
            rim_px[0] > center_px[0],
            "grazing Fresnel rim should have brighter premultiplied reflection: center={center_px:?} rim={rim_px:?}"
        );
    }
}
