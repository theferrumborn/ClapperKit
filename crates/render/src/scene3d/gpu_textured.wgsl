// Appended to gpu.wgsl and gpu_texture.wgsl for the gated textured draw path.
// The caller binds a validated opaque, linear RGBA32Float texture at group 2.
@group(2) @binding(0) var native_base_color_texture: texture_2d<f32>;
@group(2) @binding(1) var native_material_texture: texture_2d<f32>;
@group(2) @binding(2) var native_emissive_texture: texture_2d<f32>;
@group(2) @binding(3) var native_normal_texture: texture_2d<f32>;

struct TexturedVertexOutput3d {
    @builtin(position) clip: vec4<f32>,
    @location(0) view_position: vec3<f32>,
    @location(1) view_normal: vec3<f32>,
    @location(2) rgba: vec4<f32>,
    @location(3) shadow_clip: vec4<f32>,
    @location(4) @interpolate(perspective, center) uv: vec2<f32>,
};

@vertex
fn vertex_textured(input: VertexInput3d) -> TexturedVertexOutput3d {
    var output: TexturedVertexOutput3d;
    output.clip = input.clip;
    output.view_position = input.view_position.xyz;
    output.view_normal = input.view_normal.xyz;
    output.rgba = input.rgba;
    output.shadow_clip = input.shadow_clip;
    // The prepared vertex's unused fourth lanes carry post-clipping UVs.
    output.uv = vec2<f32>(input.view_position.w, input.view_normal.w);
    return output;
}

// Share the exact material, lighting and shadow evaluation with future samplers.
fn native_shade_textured(input: TexturedVertexOutput3d, front: bool, texel: vec4<f32>, packed: vec4<f32>, emission: vec4<f32>) -> vec4<f32> {
    // The texture is opaque and linear; its RGB modulates diffuse base, not specular.
    let base = (material.base.rgb * texel.rgb) * input.rgba.rgb;
    let metallic = material.reserved.z * packed.b;
    let roughness = material.reserved.w * packed.g;
    var rgb = base * globals.ambient.rgb;
    if material.reserved.y == 1.0 { rgb *= 1.0 - metallic; }
    var input_normal = input.view_normal;
    if !front {
        input_normal = -input_normal;
    }
    let normal = normal_or_zero(input_normal);
    if normal.w != 0.0 {
        if material.reserved.y == 1.0 && globals.env_mean.w == 1.0 {
            let irradiance = clamp(globals.env_mean.rgb + globals.env_x.rgb * normal.x
                + globals.env_y.rgb * normal.y + globals.env_z.rgb * normal.z,
                vec3<f32>(0.0), vec3<f32>(64.0));
            rgb += irradiance * base * (1.0 - metallic) * 0.96;
        }
        let view = normal_or_zero(-input.view_position);
        if material.reserved.y == 1.0 && globals.env_mean.w == 1.0 && (view.w != 0.0 || globals.env_world_x.w == 1.0) {
            rgb += environment_specular(base, metallic, roughness, normal.xyz, view.xyz);
        }
        for (var index = 0u; index < globals.info.z; index += 1u) {
            let light = globals.lights[index];
            let surface_light = evaluate_light(light, globals.emitters[index], input.view_position, material.lens_offset.xy);
            let direction = vec4<f32>(surface_light.xyz, 1.0);
            let lambert = max(unit_dot(normal.xyz, direction.xyz), 0.0);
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
                    response = pbr_direct(base, metallic, roughness,
                        unit_dot(normal.xyz, view.xyz), unit_dot(normal.xyz, direction.xyz),
                        unit_dot(normal.xyz, half_pbr.xyz), unit_dot(view.xyz, half_pbr.xyz));
                }
            }
            rgb += light.rgb.rgb * weight * response;
        }
    }
    // PBR repurposes the legacy specular RGB lanes for linear emissive radiance.
    // Skip black to preserve the existing zero-emission arithmetic path.
    if material.reserved.y == 1.0 && any(material.specular_shininess.rgb != vec3<f32>(0.0)) {
        rgb += material.specular_shininess.rgb * emission.rgb;
    }
    // Preserve the legacy alpha behavior; current textured admission requires opaque material.
    var alpha = 1.0;
    if material.settings.z == 2.0 {
        let vertex = alpha_unscale_bits(bitcast<u32>(input.rgba.a), u32(material.reserved.x));
        alpha = bitcast<f32>(alpha_product_bits(bitcast<u32>(material.base.a), vertex));
    }
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * alpha, alpha);
}

@fragment
fn fragment_textured(input: TexturedVertexOutput3d, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if alpha_discard(input.rgba.a) {
        discard;
    }
    var texel = vec4<f32>(1.0);
    var packed = vec4<f32>(1.0);
    if material.lens_offset.z != 0.0 {
        texel = native_sample_opaque_texture(native_base_color_texture, input.uv);
    }
    if material.lens_offset.w != 0.0 {
        packed = native_sample_opaque_texture(native_material_texture, input.uv);
    }
    return native_shade_textured(input, front, texel, packed, vec4<f32>(1.0));
}

// This entry does not reach the material-map binding and keeps the original
// two-sampled-texture device requirement for base-color-only scenes.
@fragment
fn fragment_textured_single(input: TexturedVertexOutput3d, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if alpha_discard(input.rgba.a) {
        discard;
    }
    let texel = native_sample_opaque_texture(native_base_color_texture, input.uv);
    return native_shade_textured(input, front, texel, vec4<f32>(1.0), vec4<f32>(1.0));
}

// Three texture roles share UV coordinates but retain independent decoded images.
@fragment
fn fragment_textured_emissive(input: TexturedVertexOutput3d, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if alpha_discard(input.rgba.a) { discard; }
    var texel = vec4<f32>(1.0);
    var packed = vec4<f32>(1.0);
    var emission = vec4<f32>(1.0);
    if material.lens_offset.z != 0.0 {
        texel = native_sample_opaque_texture(native_base_color_texture, input.uv);
    }
    // The second spare lane packs independent data and emissive presence bits.
    if u32(material.lens_offset.w) % 2u != 0u {
        packed = native_sample_opaque_texture(native_material_texture, input.uv);
    }
    if material.lens_offset.w >= 2.0 {
        emission = native_sample_opaque_texture(native_emissive_texture, input.uv);
    }
    return native_shade_textured(input, front, texel, packed, emission);
}

// Normal-mapped scenes use an extra perspective-interpolated tangent stream.
// Legacy pipelines retain their original vertex layout and fragment entry points.
struct NormalVertexOutput3d {
    @builtin(position) clip: vec4<f32>,
    @location(0) view_position: vec3<f32>,
    @location(1) view_normal: vec3<f32>,
    @location(2) rgba: vec4<f32>,
    @location(3) shadow_clip: vec4<f32>,
    @location(4) @interpolate(perspective, center) uv: vec2<f32>,
    @location(5) @interpolate(perspective, center) tangent: vec4<f32>,
};

@vertex
fn vertex_textured_normal(input: VertexInput3d, @location(5) tangent: vec4<f32>) -> NormalVertexOutput3d {
    var output: NormalVertexOutput3d;
    output.clip = input.clip;
    output.view_position = input.view_position.xyz;
    output.view_normal = input.view_normal.xyz;
    output.rgba = input.rgba;
    output.shadow_clip = input.shadow_clip;
    output.uv = vec2<f32>(input.view_position.w, input.view_normal.w);
    output.tangent = tangent;
    return output;
}

fn normal_mapped_input(input: NormalVertexOutput3d, normal_texel: vec4<f32>) -> TexturedVertexOutput3d {
    var result: TexturedVertexOutput3d;
    result.clip = input.clip;
    result.view_position = input.view_position;
    result.view_normal = input.view_normal;
    result.rgba = input.rgba;
    result.shadow_clip = input.shadow_clip;
    result.uv = input.uv;
    // PBR ignores the legacy diffuse coefficient, so the host stores normal scale there.
    let normal = normal_or_zero(input.view_normal);
    let tangent = normal_or_zero(input.tangent.xyz - normal.xyz * dot(normal.xyz, input.tangent.xyz));
    if normal.w != 0.0 && tangent.w != 0.0 {
        let bitangent = cross(normal.xyz, tangent.xyz) * select(-1.0, 1.0, input.tangent.w >= 0.0);
        var decoded = normal_texel.rgb * 2.0 - vec3<f32>(1.0);
        decoded.x *= material.settings.x;
        decoded.y *= material.settings.x;
        let mapped = normal_or_zero(tangent.xyz * decoded.x + bitangent * decoded.y + normal.xyz * decoded.z);
        if mapped.w != 0.0 {
            result.view_normal = mapped.xyz;
        }
    }
    return result;
}

@fragment
fn fragment_textured_normal(input: NormalVertexOutput3d, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if alpha_discard(input.rgba.a) { discard; }
    var texel = vec4<f32>(1.0);
    var packed = vec4<f32>(1.0);
    var emission = vec4<f32>(1.0);
    var ordinary: TexturedVertexOutput3d;
    ordinary.clip = input.clip;
    ordinary.view_position = input.view_position;
    ordinary.view_normal = input.view_normal;
    ordinary.rgba = input.rgba;
    ordinary.shadow_clip = input.shadow_clip;
    ordinary.uv = input.uv;
    let flags = u32(material.lens_offset.w);
    if material.lens_offset.z != 0.0 { texel = native_sample_opaque_texture(native_base_color_texture, input.uv); }
    if (flags & 1u) != 0u { packed = native_sample_opaque_texture(native_material_texture, input.uv); }
    if (flags & 2u) != 0u { emission = native_sample_opaque_texture(native_emissive_texture, input.uv); }
    if (flags & 4u) != 0u {
        ordinary = normal_mapped_input(input, native_sample_opaque_texture(native_normal_texture, input.uv));
    }
    return native_shade_textured(ordinary, front, texel, packed, emission);
}
