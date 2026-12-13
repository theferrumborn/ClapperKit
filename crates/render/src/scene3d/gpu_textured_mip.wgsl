// Research entry points for the existing textured material/light/shadow shader.
// Host must bind pass-relative arrays and route only validated textured draws here.
// The caller must read and validate the per-frame error flag after GPU completion;
// color output is not trustworthy when any error bit is set.
@group(3) @binding(0) var<storage, read> native_footprint_mapping: array<u32>;
@group(3) @binding(1) var<storage, read> native_footprint_planes: array<vec4<f32>>;
@group(3) @binding(2) var<storage, read_write> native_footprint_error: atomic<u32>;

struct MipVertexOutput3d {
    @builtin(position) clip: vec4<f32>,
    @location(0) view_position: vec3<f32>,
    @location(1) view_normal: vec3<f32>,
    @location(2) rgba: vec4<f32>,
    @location(3) shadow_clip: vec4<f32>,
    @location(4) @interpolate(perspective, center) uv: vec2<f32>,
    @location(5) @interpolate(flat) plane_index: u32,
};

@vertex
fn vertex_textured_mip(input: VertexInput3d, @builtin(vertex_index) index: u32) -> MipVertexOutput3d {
    var output: MipVertexOutput3d;
    output.clip = input.clip;
    output.view_position = input.view_position.xyz;
    output.view_normal = input.view_normal.xyz;
    output.rgba = input.rgba;
    output.shadow_clip = input.shadow_clip;
    output.uv = vec2<f32>(input.view_position.w, input.view_normal.w);
    // The vertex buffer and this mapping are both sliced to the current pass.
    let triangle = index / 3u;
    output.plane_index = 0xffffffffu;
    if triangle < arrayLength(&native_footprint_mapping) {
        output.plane_index = native_footprint_mapping[triangle];
    }
    return output;
}

@fragment
fn fragment_textured_mip(input: MipVertexOutput3d, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if alpha_discard(input.rgba.a) { discard; }
    if input.plane_index == 0xffffffffu {
        atomicOr(&native_footprint_error, 1u);
        return vec4<f32>(0.0);
    }
    if input.plane_index >= arrayLength(&native_footprint_planes) / 3u {
        atomicOr(&native_footprint_error, 4u);
        return vec4<f32>(0.0);
    }
    let index = input.plane_index * 3u;
    let footprint = native_texture_footprint(native_footprint_planes[index].xyz,
        native_footprint_planes[index + 1u].xyz, native_footprint_planes[index + 2u].xyz,
        input.clip.xy, textureDimensions(native_base_color_texture, 0u), textureNumLevels(native_base_color_texture));
    if footprint.uv_lod_valid.w == 0.0 {
        atomicOr(&native_footprint_error, 2u);
        return vec4<f32>(0.0);
    }
    var texel = vec4<f32>(1.0);
    var packed = vec4<f32>(1.0);
    if material.lens_offset.z != 0.0 {
        texel = native_sample_opaque_texture_mip(native_base_color_texture, footprint.uv_lod_valid.xy, footprint.uv_lod_valid.z);
    }
    if material.lens_offset.w != 0.0 {
        // Each image has its own dimensions and mip count, hence its own LOD.
        let material_footprint = native_texture_footprint(native_footprint_planes[index].xyz,
            native_footprint_planes[index + 1u].xyz, native_footprint_planes[index + 2u].xyz,
            input.clip.xy, textureDimensions(native_material_texture, 0u), textureNumLevels(native_material_texture));
        if material_footprint.uv_lod_valid.w == 0.0 {
            atomicOr(&native_footprint_error, 2u);
            return vec4<f32>(0.0);
        }
        packed = native_sample_opaque_texture_mip(native_material_texture, material_footprint.uv_lod_valid.xy, material_footprint.uv_lod_valid.z);
    }
    var ordinary: TexturedVertexOutput3d;
    ordinary.clip = input.clip;
    ordinary.view_position = input.view_position;
    ordinary.view_normal = input.view_normal;
    ordinary.rgba = input.rgba;
    ordinary.shadow_clip = input.shadow_clip;
    ordinary.uv = input.uv;
    return native_shade_textured(ordinary, front, texel, packed, vec4<f32>(1.0));
}

@fragment
fn fragment_textured_mip_single(input: MipVertexOutput3d, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if alpha_discard(input.rgba.a) { discard; }
    if input.plane_index == 0xffffffffu {
        atomicOr(&native_footprint_error, 1u);
        return vec4<f32>(0.0);
    }
    if input.plane_index >= arrayLength(&native_footprint_planes) / 3u {
        atomicOr(&native_footprint_error, 4u);
        return vec4<f32>(0.0);
    }
    let index = input.plane_index * 3u;
    let footprint = native_texture_footprint(native_footprint_planes[index].xyz,
        native_footprint_planes[index + 1u].xyz, native_footprint_planes[index + 2u].xyz,
        input.clip.xy, textureDimensions(native_base_color_texture, 0u), textureNumLevels(native_base_color_texture));
    if footprint.uv_lod_valid.w == 0.0 {
        atomicOr(&native_footprint_error, 2u);
        return vec4<f32>(0.0);
    }
    let texel = native_sample_opaque_texture_mip(native_base_color_texture, footprint.uv_lod_valid.xy, footprint.uv_lod_valid.z);
    var ordinary: TexturedVertexOutput3d;
    ordinary.clip = input.clip;
    ordinary.view_position = input.view_position;
    ordinary.view_normal = input.view_normal;
    ordinary.rgba = input.rgba;
    ordinary.shadow_clip = input.shadow_clip;
    ordinary.uv = input.uv;
    return native_shade_textured(ordinary, front, texel, vec4<f32>(1.0), vec4<f32>(1.0));
}

@fragment
fn fragment_textured_mip_emissive(input: MipVertexOutput3d, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if alpha_discard(input.rgba.a) { discard; }
    if input.plane_index == 0xffffffffu {
        atomicOr(&native_footprint_error, 1u);
        return vec4<f32>(0.0);
    }
    if input.plane_index >= arrayLength(&native_footprint_planes) / 3u {
        atomicOr(&native_footprint_error, 4u);
        return vec4<f32>(0.0);
    }
    let index = input.plane_index * 3u;
    let footprint = native_texture_footprint(native_footprint_planes[index].xyz,
        native_footprint_planes[index + 1u].xyz, native_footprint_planes[index + 2u].xyz,
        input.clip.xy, textureDimensions(native_base_color_texture, 0u), textureNumLevels(native_base_color_texture));
    if footprint.uv_lod_valid.w == 0.0 {
        atomicOr(&native_footprint_error, 2u);
        return vec4<f32>(0.0);
    }
    var texel = vec4<f32>(1.0);
    var packed = vec4<f32>(1.0);
    var emission = vec4<f32>(1.0);
    if material.lens_offset.z != 0.0 {
        texel = native_sample_opaque_texture_mip(native_base_color_texture, footprint.uv_lod_valid.xy, footprint.uv_lod_valid.z);
    }
    if u32(material.lens_offset.w) % 2u != 0u {
        // Each image has its own dimensions and mip count, hence its own LOD.
        let material_footprint = native_texture_footprint(native_footprint_planes[index].xyz,
            native_footprint_planes[index + 1u].xyz, native_footprint_planes[index + 2u].xyz,
            input.clip.xy, textureDimensions(native_material_texture, 0u), textureNumLevels(native_material_texture));
        if material_footprint.uv_lod_valid.w == 0.0 {
            atomicOr(&native_footprint_error, 2u);
            return vec4<f32>(0.0);
        }
        packed = native_sample_opaque_texture_mip(native_material_texture, material_footprint.uv_lod_valid.xy, material_footprint.uv_lod_valid.z);
    }
    if material.lens_offset.w >= 2.0 {
        // Emissive image dimensions can differ from either other texture.
        let emissive_footprint = native_texture_footprint(native_footprint_planes[index].xyz,
            native_footprint_planes[index + 1u].xyz, native_footprint_planes[index + 2u].xyz,
            input.clip.xy, textureDimensions(native_emissive_texture, 0u), textureNumLevels(native_emissive_texture));
        if emissive_footprint.uv_lod_valid.w == 0.0 {
            atomicOr(&native_footprint_error, 2u);
            return vec4<f32>(0.0);
        }
        emission = native_sample_opaque_texture_mip(native_emissive_texture, emissive_footprint.uv_lod_valid.xy, emissive_footprint.uv_lod_valid.z);
    }
    var ordinary: TexturedVertexOutput3d;
    ordinary.clip = input.clip;
    ordinary.view_position = input.view_position;
    ordinary.view_normal = input.view_normal;
    ordinary.rgba = input.rgba;
    ordinary.shadow_clip = input.shadow_clip;
    ordinary.uv = input.uv;
    return native_shade_textured(ordinary, front, texel, packed, emission);
}

// The normal-map mip path retains the same explicit analytic footprint for each image.
struct NormalMipVertexOutput3d {
    @builtin(position) clip: vec4<f32>,
    @location(0) view_position: vec3<f32>,
    @location(1) view_normal: vec3<f32>,
    @location(2) rgba: vec4<f32>,
    @location(3) shadow_clip: vec4<f32>,
    @location(4) @interpolate(perspective, center) uv: vec2<f32>,
    @location(5) @interpolate(flat) plane_index: u32,
    @location(6) @interpolate(perspective, center) tangent: vec4<f32>,
};

@vertex
fn vertex_textured_mip_normal(input: VertexInput3d, @location(5) tangent: vec4<f32>, @builtin(vertex_index) index: u32) -> NormalMipVertexOutput3d {
    var output: NormalMipVertexOutput3d;
    output.clip = input.clip;
    output.view_position = input.view_position.xyz;
    output.view_normal = input.view_normal.xyz;
    output.rgba = input.rgba;
    output.shadow_clip = input.shadow_clip;
    output.uv = vec2<f32>(input.view_position.w, input.view_normal.w);
    output.tangent = tangent;
    let triangle = index / 3u;
    output.plane_index = 0xffffffffu;
    if triangle < arrayLength(&native_footprint_mapping) { output.plane_index = native_footprint_mapping[triangle]; }
    return output;
}

fn normal_mip_sample(image: texture_2d<f32>, input: NormalMipVertexOutput3d, plane: u32) -> vec4<f32> {
    let footprint = native_texture_footprint(native_footprint_planes[plane].xyz,
        native_footprint_planes[plane + 1u].xyz, native_footprint_planes[plane + 2u].xyz,
        input.clip.xy, textureDimensions(image, 0u), textureNumLevels(image));
    if footprint.uv_lod_valid.w == 0.0 {
        atomicOr(&native_footprint_error, 2u);
        return vec4<f32>(0.0);
    }
    return native_sample_opaque_texture_mip(image, footprint.uv_lod_valid.xy, footprint.uv_lod_valid.z);
}

@fragment
fn fragment_textured_mip_normal(input: NormalMipVertexOutput3d, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if alpha_discard(input.rgba.a) { discard; }
    if input.plane_index == 0xffffffffu {
        atomicOr(&native_footprint_error, 1u);
        return vec4<f32>(0.0);
    }
    if input.plane_index >= arrayLength(&native_footprint_planes) / 3u {
        atomicOr(&native_footprint_error, 4u);
        return vec4<f32>(0.0);
    }
    let plane = input.plane_index * 3u;
    var normal_input: NormalVertexOutput3d;
    normal_input.clip = input.clip;
    normal_input.view_position = input.view_position;
    normal_input.view_normal = input.view_normal;
    normal_input.rgba = input.rgba;
    normal_input.shadow_clip = input.shadow_clip;
    normal_input.uv = input.uv;
    normal_input.tangent = input.tangent;
    var ordinary: TexturedVertexOutput3d;
    ordinary.clip = input.clip;
    ordinary.view_position = input.view_position;
    ordinary.view_normal = input.view_normal;
    ordinary.rgba = input.rgba;
    ordinary.shadow_clip = input.shadow_clip;
    ordinary.uv = input.uv;
    var texel = vec4<f32>(1.0);
    var packed = vec4<f32>(1.0);
    var emission = vec4<f32>(1.0);
    let flags = u32(material.lens_offset.w);
    if material.lens_offset.z != 0.0 { texel = normal_mip_sample(native_base_color_texture, input, plane); }
    if (flags & 1u) != 0u { packed = normal_mip_sample(native_material_texture, input, plane); }
    if (flags & 2u) != 0u { emission = normal_mip_sample(native_emissive_texture, input, plane); }
    if (flags & 4u) != 0u {
        ordinary = normal_mapped_input(normal_input, normal_mip_sample(native_normal_texture, input, plane));
    }
    return native_shade_textured(ordinary, front, texel, packed, emission);
}
