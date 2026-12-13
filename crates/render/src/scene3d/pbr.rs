//! Linear-light metallic/roughness BRDF and split-sum image-lighting response.
//! Callers validate finite [0,1] factors and compute the normalized dot products.
pub(crate) const MIN_PERCEPTUAL_ROUGHNESS: f32 = 0.045;
const INV_PI: f32 = std::f32::consts::FRAC_1_PI;
const ENVIRONMENT_LUT_SIDE: usize = 33;
pub(crate) const ENVIRONMENT_LUT_BYTES: usize = ENVIRONMENT_LUT_SIDE * ENVIRONMENT_LUT_SIDE * 8;

// Each texel stores the Schlick F0 and (1-F0) integrals of the same
// height-correlated Smith GGX used by direct(), with 65536 Hammersley samples.
// Rows cover perceptual roughness and columns cover N.V, both inclusive 0..1.
pub(crate) fn environment_lut() -> &'static [u8; ENVIRONMENT_LUT_BYTES] {
    include_bytes!("environment_brdf_lut.bin")
}

fn environment_lut_ab(roughness: f32, n_dot_v: f32) -> [f32; 2] {
    let x = n_dot_v.clamp(0.0, 1.0) * (ENVIRONMENT_LUT_SIDE - 1) as f32;
    let y = roughness.clamp(0.0, 1.0) * (ENVIRONMENT_LUT_SIDE - 1) as f32;
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(ENVIRONMENT_LUT_SIDE - 1);
    let y1 = (y0 + 1).min(ENVIRONMENT_LUT_SIDE - 1);
    let tx = x - x0 as f32;
    let ty = y - y0 as f32;
    let sample = |x: usize, y: usize, channel: usize| {
        let offset = (y * ENVIRONMENT_LUT_SIDE + x) * 8 + channel * 4;
        // The checked-in coefficients are little-endian regardless of host architecture.
        f32::from_le_bytes(
            environment_lut()[offset..offset + 4]
                .try_into()
                .expect("fixed LUT offsets stay in range"),
        )
    };
    let mut ab = [0.0; 2];
    for (channel, value) in ab.iter_mut().enumerate() {
        let top = sample(x0, y0, channel) * (1.0 - tx) + sample(x1, y0, channel) * tx;
        let bottom = sample(x0, y1, channel) * (1.0 - tx) + sample(x1, y1, channel) * tx;
        *value = top * (1.0 - ty) + bottom * ty;
    }
    ab
}

pub(crate) fn environment_response(
    base: [f32; 3],
    metallic: f32,
    roughness: f32,
    n_dot_v: f32,
) -> [f32; 3] {
    let ab = environment_lut_ab(roughness, n_dot_v);
    std::array::from_fn(|i| {
        let f0 = 0.04 * (1.0 - metallic) + base[i] * metallic;
        f0 * ab[0] + ab[1]
    })
}

/// Kulla-Conty / Filament multi-scattering energy conservation for IBL specular.
/// Preserves energy on rough conductors where single-scattering GGX darkens.
pub(crate) fn environment_response_multiscatter(
    base: [f32; 3],
    metallic: f32,
    roughness: f32,
    n_dot_v: f32,
) -> [f32; 3] {
    let ab = environment_lut_ab(roughness, n_dot_v);
    let ess = (ab[0] + ab[1]).max(1.0e-4);
    let inv_ess_minus_one = 1.0 / ess - 1.0;
    std::array::from_fn(|i| {
        let f0 = 0.04 * (1.0 - metallic) + base[i] * metallic;
        let energy_comp = 1.0 + f0 * inv_ess_minus_one;
        (f0 * ab[0] + ab[1]) * energy_comp
    })
}

/// Return the direct-light BRDF times N dot L; light RGB/intensity/visibility
/// are applied by the caller. All color inputs and results are linear.
pub(crate) fn direct(
    base: [f32; 3],
    metallic: f32,
    roughness: f32,
    n_dot_v: f32,
    n_dot_l: f32,
    n_dot_h: f32,
    v_dot_h: f32,
) -> [f32; 3] {
    let nv = n_dot_v.clamp(0.0, 1.0);
    let nl = n_dot_l.clamp(0.0, 1.0);
    if nv <= 0.0 || nl <= 0.0 {
        return [0.0; 3];
    }
    let nh = n_dot_h.clamp(0.0, 1.0);
    let vh = v_dot_h.clamp(0.0, 1.0);
    let perceptual = roughness.clamp(MIN_PERCEPTUAL_ROUGHNESS, 1.0);
    let alpha = perceptual * perceptual;
    let alpha2 = alpha * alpha;
    let denom = nh * nh * (alpha2 - 1.0) + 1.0;
    let distribution = alpha2 * INV_PI / (denom * denom);
    // Height-correlated Smith GGX; epsilon only guards degenerate f32 boundaries.
    let gv = nl * (nv * nv * (1.0 - alpha2) + alpha2).sqrt();
    let gl = nv * (nl * nl * (1.0 - alpha2) + alpha2).sqrt();
    let visibility = 0.5 / (gv + gl).max(1.0e-6);
    let one_minus_vh = 1.0 - vh;
    let schlick = one_minus_vh * one_minus_vh * one_minus_vh * one_minus_vh * one_minus_vh;
    std::array::from_fn(|i| {
        let f0 = 0.04 * (1.0 - metallic) + base[i] * metallic;
        let fresnel = f0 + (1.0 - f0) * schlick;
        // Schlick energy split suppresses Lambert for conductors and specular reflection.
        let diffuse = (1.0 - fresnel) * (1.0 - metallic) * base[i] * INV_PI;
        (diffuse + distribution * visibility * fresnel) * nl
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Independent half-vector integration checks the compact table between
    // grid nodes against the same height-correlated masking model.
    fn integrated_environment(base: [f64; 3], metal: f64, roughness: f64, nv: f64) -> [f64; 3] {
        const SAMPLES: u32 = 32_768;
        let alpha2 = roughness.max(f64::from(MIN_PERCEPTUAL_ROUGHNESS)).powi(4);
        let vx = (1.0 - nv * nv).sqrt();
        let mut result = [0.0; 3];
        for i in 0..SAMPLES {
            let u = (f64::from(i) + 0.5) / f64::from(SAMPLES);
            let phi = std::f64::consts::TAU * f64::from(i.reverse_bits()) / 4_294_967_296.0;
            let nh = ((1.0 - u) / (1.0 + (alpha2 - 1.0) * u)).sqrt();
            let hx = (1.0 - nh * nh).sqrt() * phi.cos();
            let vh = nv * nh + vx * hx;
            let nl = 2.0 * vh * nh - nv;
            if vh <= 0.0 || nl <= 0.0 {
                continue;
            }
            let gv = nl * (nv * nv * (1.0 - alpha2) + alpha2).sqrt();
            let gl = nv * (nl * nl * (1.0 - alpha2) + alpha2).sqrt();
            let weight = 2.0 * nl * vh / ((gv + gl).max(1.0e-6) * nh);
            let fresnel = (1.0 - vh.clamp(0.0, 1.0)).powi(5);
            for i in 0..3 {
                let f0 = 0.04 * (1.0 - metal) + base[i] * metal;
                result[i] += weight * (f0 + (1.0 - f0) * fresnel) / f64::from(SAMPLES);
            }
        }
        result
    }

    #[test]
    fn environment_response_tracks_independent_ggx_integration() {
        let base = [0.9_f32, 0.35, 0.12];
        for metallic in [0.0_f32, 0.4, 1.0] {
            for (roughness, nv) in [
                (0.045_f32, 1.0_f32),
                (0.23, 0.19),
                (0.54, 0.51),
                (0.88, 0.08),
                (1.0, 1.0),
            ] {
                let actual = environment_response(base, metallic, roughness, nv);
                let expected = integrated_environment(
                    base.map(f64::from),
                    f64::from(metallic),
                    f64::from(roughness),
                    f64::from(nv),
                );
                for i in 0..3 {
                    assert!(
                        (f64::from(actual[i]) - expected[i]).abs() < 0.012,
                        "metal={metallic}, roughness={roughness}, nv={nv}, channel={i}, actual={actual:?}, expected={expected:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn normal_incidence_matches_closed_form_dielectric_and_metal() {
        let dielectric = direct([0.5; 3], 0.0, 1.0, 1.0, 1.0, 1.0, 1.0);
        let metal = direct([0.5; 3], 1.0, 1.0, 1.0, 1.0, 1.0, 1.0);
        // D=1/pi, Smith visibility=1/4, F=0.04 or F=0.5.
        assert!((dielectric[0] - 0.49 / std::f32::consts::PI).abs() < 1.0e-6);
        assert!((metal[0] - 0.125 / std::f32::consts::PI).abs() < 1.0e-6);
    }
    #[test]
    fn grazing_backface_and_roughness_floor_are_finite() {
        assert_eq!(direct([1.0; 3], 0.2, 0.5, 0.0, 1.0, 1.0, 1.0), [0.0; 3]);
        assert_eq!(direct([1.0; 3], 0.2, 0.5, 1.0, 0.0, 1.0, 1.0), [0.0; 3]);
        assert_eq!(
            direct([0.5; 3], 0.0, 0.0, 1.0, 1.0, 1.0, 1.0),
            direct([0.5; 3], 0.0, MIN_PERCEPTUAL_ROUGHNESS, 1.0, 1.0, 1.0, 1.0)
        );
        assert!(
            direct([0.5; 3], 0.5, 0.0, 0.0001, 0.0001, 0.0, 0.0)
                .iter()
                .all(|v| v.is_finite())
        );
    }

    #[test]
    fn multiscatter_conserves_energy_on_rough_conductors() {
        let single = environment_response([1.0; 3], 1.0, 0.85, 0.5);
        let multi = environment_response_multiscatter([1.0; 3], 1.0, 0.85, 0.5);
        // Single-scattering loses energy on rough metals; Kulla-Conty recovers white-furnace unity.
        assert!(
            single[0] < 0.85,
            "expected single-scattering loss: {single:?}"
        );
        assert!(
            (multi[0] - 1.0).abs() < 1.0e-3,
            "expected multi-scattering white-furnace conservation: {multi:?}"
        );
        // Colored conductor stays strictly bounded and brighter than single scattering.
        let gold_single = environment_response([1.0, 0.78, 0.34], 1.0, 0.7, 0.6);
        let gold_multi = environment_response_multiscatter([1.0, 0.78, 0.34], 1.0, 0.7, 0.6);
        for i in 0..3 {
            assert!(gold_multi[i] > gold_single[i]);
            assert!(gold_multi[i] <= 1.01);
        }
    }
}
