// GGX direct-light reference. Caller applies light color, intensity and visibility.
fn pbr_direct(base: vec3<f32>, metallic: f32, roughness: f32,
              n_dot_v: f32, n_dot_l: f32, n_dot_h: f32, v_dot_h: f32) -> vec3<f32> {
    let nv = clamp(n_dot_v, 0.0, 1.0);
    let nl = clamp(n_dot_l, 0.0, 1.0);
    if nv <= 0.0 || nl <= 0.0 { return vec3<f32>(0.0); }
    let nh = clamp(n_dot_h, 0.0, 1.0);
    let vh = clamp(v_dot_h, 0.0, 1.0);
    let perceptual = clamp(roughness, 0.045, 1.0);
    let alpha = perceptual * perceptual;
    let alpha2 = alpha * alpha;
    let denom = nh * nh * (alpha2 - 1.0) + 1.0;
    let distribution = alpha2 * 0.3183098861837907 / (denom * denom);
    let gv = nl * sqrt(nv * nv * (1.0 - alpha2) + alpha2);
    let gl = nv * sqrt(nl * nl * (1.0 - alpha2) + alpha2);
    let visibility = 0.5 / max(gv + gl, 1.0e-6);
    let om = 1.0 - vh;
    let schlick = om * om * om * om * om;
    let f0 = vec3<f32>(0.04 * (1.0 - metallic)) + base * metallic;
    let fresnel = f0 + (vec3<f32>(1.0) - f0) * schlick;
    let diffuse = (vec3<f32>(1.0) - fresnel) * (1.0 - metallic) * base * 0.3183098861837907;
    return (diffuse + distribution * visibility * fresnel) * nl;
}
