// The storage buffer contains six 64x32 radiance levels and a 33x33 split-sum LUT.
fn environment_level(direction: vec3<f32>, level: u32) -> vec3<f32> {
    var longitude = 0.5;
    if direction.x != 0.0 || direction.z != 0.0 {
        longitude = fract(atan2(direction.z, direction.x) / 6.283185307179586 + 0.5);
    }
    let x = longitude * 64.0 - 0.5;
    let y = clamp(acos(clamp(direction.y, -1.0, 1.0)) / 3.141592653589793 * 32.0 - 0.5, 0.0, 31.0);
    let xf = floor(x);
    let yf = floor(y);
    let x0 = u32((i32(xf) + 64) % 64);
    let x1 = (x0 + 1u) % 64u;
    let y0 = u32(yf);
    let y1 = min(y0 + 1u, 31u);
    let tx = x - xf;
    let ty = y - yf;
    let start = level * 2048u;
    let top = environment_data[start + y0 * 64u + x0].rgb * (1.0 - tx)
        + environment_data[start + y0 * 64u + x1].rgb * tx;
    let bottom = environment_data[start + y1 * 64u + x0].rgb * (1.0 - tx)
        + environment_data[start + y1 * 64u + x1].rgb * tx;
    return top * (1.0 - ty) + bottom * ty;
}

fn environment_brdf_cell(index: u32) -> vec2<f32> {
    let pair = environment_data[12288u + index / 2u];
    if (index % 2u) == 0u { return pair.xy; }
    return pair.zw;
}

fn environment_brdf(ndotv: f32, roughness: f32) -> vec2<f32> {
    let x = clamp(ndotv, 0.0, 1.0) * 32.0;
    let y = clamp(roughness, 0.0, 1.0) * 32.0;
    let x0 = u32(floor(x));
    let y0 = u32(floor(y));
    let x1 = min(x0 + 1u, 32u);
    let y1 = min(y0 + 1u, 32u);
    let tx = x - f32(x0);
    let ty = y - f32(y0);
    let a = environment_brdf_cell(y0 * 33u + x0) * (1.0 - tx)
        + environment_brdf_cell(y0 * 33u + x1) * tx;
    let b = environment_brdf_cell(y1 * 33u + x0) * (1.0 - tx)
        + environment_brdf_cell(y1 * 33u + x1) * tx;
    return a * (1.0 - ty) + b * ty;
}

fn environment_specular(base: vec3<f32>, metallic: f32, roughness: f32,
                        normal: vec3<f32>, view: vec3<f32>) -> vec3<f32> {
    // Orthographic rays are parallel even away from the viewport center.
    let environment_view = select(view, vec3<f32>(0.0, 0.0, 1.0), globals.env_world_x.w == 1.0);
    let ndotv = clamp(dot(normal, environment_view), 0.0, 1.0);
    if ndotv <= 0.0 { return vec3<f32>(0.0); }
    let reflected = 2.0 * ndotv * normal - environment_view;
    let world = normal_or_zero(vec3<f32>(dot(globals.env_world_x.xyz, reflected),
                                         dot(globals.env_world_y.xyz, reflected),
                                         dot(globals.env_world_z.xyz, reflected)));
    if world.w == 0.0 { return vec3<f32>(0.0); }
    let level = clamp(roughness, 0.0, 1.0) * 5.0;
    let low = u32(floor(level));
    let high = min(low + 1u, 5u);
    let blend = level - f32(low);
    let radiance = environment_level(world.xyz, low) * (1.0 - blend)
        + environment_level(world.xyz, high) * blend;
    let coefficients = environment_brdf(ndotv, roughness);
    let f0 = vec3<f32>(0.04 * (1.0 - metallic)) + base * metallic;
    return radiance * (f0 * coefficients.x + vec3<f32>(coefficients.y));
}
