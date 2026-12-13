// Trusted triangle shading. CPU preparation supplies only clipped geometry and descriptors.
struct Light3d {
    direction_intensity: vec4<f32>,
    rgb: vec4<f32>,
};
struct Emitter3d {
    position_kind: vec4<f32>,
    range_cone: vec4<f32>,
};
struct Globals3d {
    info: vec4<u32>,
    ambient: vec4<f32>,
    shadow: vec4<f32>,
    lights: array<Light3d, 8>,
    env_mean: vec4<f32>,
    env_x: vec4<f32>,
    env_y: vec4<f32>,
    env_z: vec4<f32>,
    emitters: array<Emitter3d, 8>,
    env_world_x: vec4<f32>,
    env_world_y: vec4<f32>,
    env_world_z: vec4<f32>,
};
struct Material3d {
    base: vec4<f32>,
    specular_shininess: vec4<f32>,
    settings: vec4<f32>,
    reserved: vec4<f32>,
    lens_offset: vec4<f32>,
    style: vec4<f32>,
    optics: vec4<f32>,
};
@group(0) @binding(0) var<uniform> globals: Globals3d;
@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var<storage, read> environment_data: array<vec4<f32>>;
@group(1) @binding(0) var<uniform> material: Material3d;

struct VertexInput3d {
    @location(0) clip: vec4<f32>,
    @location(1) view_position: vec4<f32>,
    @location(2) view_normal: vec4<f32>,
    @location(3) rgba: vec4<f32>,
    @location(4) shadow_clip: vec4<f32>,
};
struct VertexOutput3d {
    @builtin(position) clip: vec4<f32>,
    @location(0) view_position: vec3<f32>,
    @location(1) view_normal: vec3<f32>,
    @location(2) rgba: vec4<f32>,
    @location(3) shadow_clip: vec4<f32>,
};
@vertex
fn vertex_mesh(input: VertexInput3d) -> VertexOutput3d {
    var output: VertexOutput3d;
    output.clip = input.clip;
    output.view_position = input.view_position.xyz;
    output.view_normal = input.view_normal.xyz;
    output.rgba = input.rgba;
    output.shadow_clip = input.shadow_clip;
    return output;
}

fn normal_or_zero(value: vec3<f32>) -> vec4<f32> {
    let maximum = max(max(abs(value.x), abs(value.y)), abs(value.z));
    if maximum == 0.0 {
        return vec4<f32>(0.0);
    }
    let scaled = value / maximum;
    let magnitude = sqrt(scaled.x * scaled.x + scaled.y * scaled.y + scaled.z * scaled.z);
    return vec4<f32>(scaled / magnitude, 1.0);
}

fn unit_dot(a: vec3<f32>, b: vec3<f32>) -> f32 {
    return clamp(a.x * b.x + a.y * b.y + a.z * b.z, -1.0, 1.0);
}

fn alpha_discard(alpha: f32) -> bool {
    // Undo the draw-wide power-of-two carrier scale without flushing tiny original alpha.
    let vertex=alpha_unscale_bits(bitcast<u32>(alpha),u32(material.reserved.x));
    return material.settings.z == 1.0 && alpha_below_cutoff(
        bitcast<u32>(material.base.a),vertex,bitcast<u32>(material.settings.y));
}

fn shadow_visibility(point: vec4<f32>) -> f32 {
    if point.w <= 0.0 || point.x < -point.w || point.x > point.w ||
        point.y < -point.w || point.y > point.w || point.z < 0.0 || point.z > point.w {
        return 1.0;
    }
    let ndc = point.xyz / point.w;
    let resolution = i32(globals.shadow.w);
    let uv = vec2<f32>((ndc.x + 1.0) * 0.5, (1.0 - ndc.y) * 0.5);
    // The closed +X/bottom boundary maps outside: individual out-of-map taps are lit.
    let base = vec2<i32>(floor(uv * f32(resolution)));
    let radius = select(0, 1, globals.shadow.y != 0.0);
    var lit = 0u;
    var taps = 0u;
    for (var dy = -radius; dy <= radius; dy += 1) {
        for (var dx = -radius; dx <= radius; dx += 1) {
            let pixel = base + vec2<i32>(dx, dy);
            var visible = true;
            if pixel.x >= 0 && pixel.y >= 0 && pixel.x < resolution && pixel.y < resolution {
                visible = ndc.z - globals.shadow.x <= textureLoad(shadow_map, pixel, 0);
            }
            lit += select(0u, 1u, visible);
            taps += 1u;
        }
    }
    return f32(lit) / f32(taps);
}

@fragment
fn fragment_shadow(input: VertexOutput3d) {
    if alpha_discard(input.rgba.a) {
        discard;
    }
    // Hardware writes interpolated Depth32Float only for surviving real caster triangles.
}

@fragment
fn fragment_mesh(input: VertexOutput3d, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if alpha_discard(input.rgba.a) {
        discard;
    }
    let base = material.base.rgb * input.rgba.rgb;
    var rgb = base * globals.ambient.rgb;
    if material.reserved.y == 1.0 { rgb *= 1.0 - material.reserved.z; }
    var input_normal = input.view_normal;
    if !front {
        input_normal = -input_normal;
    }
    var normal = normal_or_zero(input_normal);
    if normal.w != 0.0 {
        // Optional procedural 3D surface bump (clay fingerprints, felt fuzz, sand grain).
        if material.reserved.y == 1.0 && material.style.y > 0.0 {
            let p = input.view_position * material.style.z;
            let bump = vec3<f32>(
                sin(p.x * 1.7 + cos(p.y * 2.3 + p.z * 1.3)),
                sin(p.y * 1.9 + cos(p.z * 2.1 + p.x * 1.5)),
                sin(p.z * 2.1 + cos(p.x * 1.8 + p.y * 1.6)),
            );
            let perturbed = normal_or_zero(normal.xyz + bump * (material.style.y * 0.35));
            if perturbed.w != 0.0 {
                normal = perturbed;
            }
        }
        if material.reserved.y == 1.0 && globals.env_mean.w == 1.0 {
            let irradiance = clamp(globals.env_mean.rgb + globals.env_x.rgb * normal.x
                + globals.env_y.rgb * normal.y + globals.env_z.rgb * normal.z,
                vec3<f32>(0.0), vec3<f32>(64.0));
            rgb += irradiance * base * (1.0 - material.reserved.z) * 0.96;
        }
        let view = normal_or_zero(-input.view_position);
        if material.reserved.y == 1.0 && globals.env_mean.w == 1.0 && (view.w != 0.0 || globals.env_world_x.w == 1.0) {
            rgb += environment_specular(base, material.reserved.z, material.reserved.w,
                normal.xyz, view.xyz);
        }
        for (var index = 0u; index < globals.info.z; index += 1u) {
            let light = globals.lights[index];
            let surface_light = evaluate_light(light, globals.emitters[index], input.view_position, material.lens_offset.xy);
            let direction = vec4<f32>(surface_light.xyz, 1.0);
            let raw_nl = unit_dot(normal.xyz, direction.xyz);
            let lambert = max(raw_nl, 0.0);
            var specular = 0.0;
            if lambert > 0.0 && view.w != 0.0 {
                let half_vector = normal_or_zero(direction.xyz + view.xyz);
                if half_vector.w != 0.0 {
                    specular = pow(max(unit_dot(normal.xyz, half_vector.xyz), 0.0), material.specular_shininess.w);
                }
            }
            var visibility = 1.0;
            if index == globals.info.w && material.settings.w != 0.0 {
                visibility = shadow_visibility(input.shadow_clip);
            }
            let weight = light.direction_intensity.w * visibility * surface_light.w;
            var response = base * material.settings.x * lambert + material.specular_shininess.rgb * specular;
            if material.reserved.y == 1.0 {
                // The half vector is guarded identically to the CPU path.
                let half_pbr = normal_or_zero(direction.xyz + view.xyz);
                response = vec3<f32>(0.0);
                if view.w != 0.0 && half_pbr.w != 0.0 {
                    let nv = unit_dot(normal.xyz, view.xyz);
                    var nl_eff = raw_nl;
                    if material.style.w >= 2.0 && raw_nl > 0.0 {
                        let bands = material.style.w;
                        nl_eff = clamp(floor(raw_nl * bands + 0.5) / bands, 0.0, 1.0);
                    }
                    response = pbr_direct(base, material.reserved.z, material.reserved.w,
                        nv, nl_eff,
                        unit_dot(normal.xyz, half_pbr.xyz), unit_dot(view.xyz, half_pbr.xyz));
                    if material.style.x > 0.0 {
                        let sheen = material.style.x;
                        let rim = pow(1.0 - clamp(nv, 0.0, 1.0), 3.0);
                        let wrap = clamp((raw_nl + 0.35 * sheen) / (1.0 + 0.35 * sheen), 0.0, 1.0);
                        response += base * (rim * sheen * 0.55 + max(wrap - lambert, 0.0) * sheen * 0.25);
                    }
                }
            }
            rgb += light.rgb.rgb * weight * response;
        }
    }
    // PBR repurposes the legacy specular RGB lanes for linear emissive radiance.
    // Skip black to preserve the existing zero-emission arithmetic path.
    if material.reserved.y == 1.0 && any(material.specular_shininess.rgb != vec3<f32>(0.0)) {
        rgb += material.specular_shininess.rgb;
    }
    // Blend output is premultiplied in linear light; opaque and mask retain alpha one.
    var alpha=1.0;
    if material.settings.z == 2.0 {
        let vertex=alpha_unscale_bits(bitcast<u32>(input.rgba.a),u32(material.reserved.x));
        alpha=bitcast<f32>(alpha_product_bits(bitcast<u32>(material.base.a),vertex));
    }
    if material.reserved.y == 1.0 && material.optics.x > 0.0 && normal.w != 0.0 {
        let view_glass = normal_or_zero(-input.view_position);
        if view_glass.w != 0.0 {
            let transmission = material.optics.x;
            let ior = material.optics.y;
            let nv = clamp(unit_dot(normal.xyz, view_glass.xyz), 0.0, 1.0);
            let r0 = (ior - 1.0) / (ior + 1.0);
            let f0 = r0 * r0;
            let fresnel = f0 + (1.0 - f0) * pow(1.0 - nv, 5.0);
            let tint = (1.0 - fresnel) * transmission * 0.25;
            let rim_refl = fresnel * transmission * 0.85;
            rgb += base * tint + vec3<f32>(rim_refl);
            if material.settings.z == 2.0 {
                let glass_alpha = clamp(fresnel + (1.0 - transmission) * alpha, 0.14, 1.0);
                alpha = alpha + transmission * (glass_alpha - alpha);
            }
        }
    }
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0))*alpha, alpha);
}
