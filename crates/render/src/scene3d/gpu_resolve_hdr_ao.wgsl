// Studio HDR resolve with symmetric screen-space depth contact ambient occlusion
// and optional single-pass depth-buffer bokeh depth of field.
// Opposite-pair depth concavity cancels linear plane tilt (zero darkening on flat planes
// and ground discs) and skips silhouette depth jumps (zero dark halos around edges).
struct ResolveParams {
    info: vec4<u32>,
    dof: vec4<f32>,
    flags: vec4<f32>,
    fog: vec4<f32>,
    fog_color: vec4<f32>,
}

@group(0) @binding(0) var native_color: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> output: array<vec4<f32>>;
@group(0) @binding(2) var<uniform> params: ResolveParams;
@group(0) @binding(3) var native_depth: texture_depth_2d;

fn sample_depth_clamped(pos: vec2<i32>, dims: vec2<i32>) -> f32 {
    let clamped = clamp(pos, vec2<i32>(0, 0), dims - vec2<i32>(1, 1));
    return textureLoad(native_depth, clamped, 0);
}

fn linear_depth_from_ndc(d: f32, near: f32, far: f32) -> f32 {
    if d >= 0.99999 {
        return far;
    }
    return (near * far) / max(far - d * (far - near), 1e-5);
}

fn coc_px(d: f32, dof: vec4<f32>) -> f32 {
    let z = linear_depth_from_ndc(d, dof.z, dof.w);
    return clamp(abs(z - dof.y) / max(z, 1e-4) * dof.x, 0.0, 10.0);
}

fn gather_dof(coord: vec2<i32>, dims: vec2<i32>, center_col: vec4<f32>, dof: vec4<f32>) -> vec4<f32> {
    let d0 = sample_depth_clamped(coord, dims);
    let c0 = coc_px(d0, dof);
    if c0 <= 0.35 {
        return center_col;
    }
    var vogel = array<vec2<f32>, 12>(
        vec2<f32>(0.2041, 0.0000),
        vec2<f32>(-0.2608, 0.2386),
        vec2<f32>(0.0396, -0.4547),
        vec2<f32>(0.3297, 0.4224),
        vec2<f32>(-0.6048, -0.1062),
        vec2<f32>(0.5891, -0.3673),
        vec2<f32>(-0.2330, 0.7109),
        vec2<f32>(-0.3330, -0.7318),
        vec2<f32>(0.8014, 0.3444),
        vec2<f32>(-0.8784, 0.2888),
        vec2<f32>(0.5059, -0.8172),
        vec2<f32>(0.2007, 0.9853),
    );
    var acc = center_col;
    var wsum = 1.0;
    let fcoord = vec2<f32>(coord);
    let max_coord = dims - vec2<i32>(1, 1);
    for (var i = 0u; i < 12u; i += 1u) {
        let sp = clamp(vec2<i32>(round(fcoord + vogel[i] * c0)), vec2<i32>(0, 0), max_coord);
        let ds = textureLoad(native_depth, sp, 0);
        let cs = coc_px(ds, dof);
        var w = 1.0;
        if ds < d0 - 0.001 {
            // Only out-of-focus foreground bleeds over a blurred background; sharp foreground stays crisp.
            w = smoothstep(0.25, 1.5, cs);
        }
        acc += textureLoad(native_color, sp, 0) * w;
        wsum += w;
    }
    return acc / wsum;
}

fn contact_ao(coord: vec2<i32>, dims: vec2<i32>, strength: f32, radius_scale: f32) -> f32 {
    let d0 = sample_depth_clamped(coord, dims);
    if d0 >= 0.9995 || d0 <= 0.0001 {
        return 1.0;
    }
    var dirs = array<vec2<i32>, 8>(
        vec2<i32>(3, 0),
        vec2<i32>(0, 3),
        vec2<i32>(2, 2),
        vec2<i32>(2, -2),
        vec2<i32>(7, 0),
        vec2<i32>(0, 7),
        vec2<i32>(5, 5),
        vec2<i32>(5, -5),
    );
    let rscale = clamp(radius_scale, 0.14, 3.5);
    var occ_sum = 0.0;
    var pair_count = 0.0;
    let max_range = 0.025;
    for (var i = 0u; i < 8u; i += 1u) {
        let base_off = dirs[i];
        let sx = i32(round(f32(base_off.x) * rscale));
        let sy = i32(round(f32(base_off.y) * rscale));
        let off = vec2<i32>(
            select(sx, select(-1, 1, base_off.x > 0), base_off.x != 0 && sx == 0),
            select(sy, select(-1, 1, base_off.y > 0), base_off.y != 0 && sy == 0),
        );
        let dp = sample_depth_clamped(coord + off, dims);
        let dn = sample_depth_clamped(coord - off, dims);
        let jp = abs(dp - d0);
        let jn = abs(dn - d0);
        if dp < 0.9995 && dn < 0.9995 && jp < max_range && jn < max_range {
            let concavity = d0 - 0.5 * (dp + dn);
            let occ = clamp((concavity - 0.00018) / 0.0035, 0.0, 1.0);
            occ_sum += occ;
            pair_count += 1.0;
        }
    }
    if pair_count <= 0.0 {
        return 1.0;
    }
    return 1.0 - clamp(strength, 0.0, 1.0) * (occ_sum / pair_count);
}

fn depth_outline(coord: vec2<i32>, dims: vec2<i32>, strength: f32) -> f32 {
    let d0 = sample_depth_clamped(coord, dims);
    if d0 >= 0.9995 {
        return 1.0;
    }
    let dl = sample_depth_clamped(coord + vec2<i32>(-1, 0), dims);
    let dr = sample_depth_clamped(coord + vec2<i32>(1, 0), dims);
    let du = sample_depth_clamped(coord + vec2<i32>(0, -1), dims);
    let dd = sample_depth_clamped(coord + vec2<i32>(0, 1), dims);
    // Only darken foreground silhouettes where a neighbor sits deeper behind the surface.
    let edge = max(max(dl - d0, dr - d0), max(du - d0, dd - d0));
    let ink = smoothstep(0.008, 0.032, edge);
    return 1.0 - ink * clamp(strength, 0.0, 1.0) * 0.88;
}

fn puddle_mask(u: f32, v: f32) -> f32 {
    let w1 = sin(u * 13.7 + v * 7.3) * cos(u * 6.1 - v * 17.9);
    let w2 = sin(u * 29.3 - v * 19.1 + 1.4) * 0.5;
    return clamp(0.55 + 0.45 * (w1 + w2 * 0.5), 0.18, 1.0);
}

fn wet_ground_reflection(
    coord: vec2<i32>,
    dims: vec2<i32>,
    base_col: vec4<f32>,
    strength: f32,
    horizon: f32,
) -> vec4<f32> {
    let d0 = sample_depth_clamped(coord, dims);
    if d0 >= 0.9995 {
        return base_col;
    }
    let u = (f32(coord.x) + 0.5) / f32(dims.x);
    let v = (f32(coord.y) + 0.5) / f32(dims.y);
    if v <= horizon {
        return base_col;
    }
    let fresnel = smoothstep(horizon, 1.0, v);
    let puddle = puddle_mask(u, v);
    let wet = clamp(strength, 0.0, 1.0) * fresnel * puddle;
    let ripple_x = sin(v * 140.0 + u * 24.0) * 1.8 * fresnel;
    let mirror_v = clamp(horizon - (v - horizon) * 1.12, 0.0, max(horizon - 0.002, 0.0));
    let sx = clamp(i32(round(f32(coord.x) + ripple_x)), 0, dims.x - 1);
    let sy = clamp(i32(round(mirror_v * f32(dims.y) - 0.5)), 0, dims.y - 1);
    let refl = textureLoad(native_color, vec2<i32>(sx, sy), 0);
    // Darken wet asphalt slightly and blend mirrored scene radiance.
    let wet_base = base_col.rgb * (1.0 - 0.35 * wet);
    let blended = mix(wet_base, refl.rgb, wet * 0.68);
    return vec4<f32>(blended, base_col.a);
}

fn apply_depth_fog(
    coord: vec2<i32>,
    dims: vec2<i32>,
    base_col: vec4<f32>,
    fog: vec4<f32>,
    fog_color: vec4<f32>,
) -> vec4<f32> {
    let d0 = sample_depth_clamped(coord, dims);
    let z = linear_depth_from_ndc(d0, fog.z, fog.w);
    let dist = max(z - fog.y, 0.0);
    let fog_t = clamp(1.0 - exp(-dist * fog.x), 0.0, 0.95);
    let mixed = mix(base_col.rgb, fog_color.rgb * base_col.a, fog_t);
    return vec4<f32>(mixed, base_col.a);
}

@compute @workgroup_size(8, 8, 1)
fn resolve_native_hdr_ao(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= params.info.x || id.y >= params.info.y {
        return;
    }
    let dims = vec2<i32>(i32(params.info.x), i32(params.info.y));
    let coord = vec2<i32>(id.xy);
    let index = id.y * params.info.x + id.x;
    var value = textureLoad(native_color, coord, 0);
    if params.dof.x > 0.0 {
        value = gather_dof(coord, dims, value, params.dof);
    }
    if params.flags.z > 0.0 {
        value = wet_ground_reflection(coord, dims, value, params.flags.z, params.flags.w);
    }
    if params.flags.x > 0.0 {
        let ao_rscale = select(1.0, params.fog_color.w, params.fog_color.w > 0.0);
        let ao = contact_ao(coord, dims, params.flags.x, ao_rscale);
        value = vec4<f32>(value.rgb * ao, value.a);
    }
    if params.fog.x > 0.0 {
        value = apply_depth_fog(coord, dims, value, params.fog, params.fog_color);
    }
    if params.flags.y > 0.0 {
        let ink = depth_outline(coord, dims, params.flags.y);
        value = vec4<f32>(value.rgb * ink, value.a);
    }
    value = value / f32(params.info.w);
    if params.info.z == 0u {
        output[index] = value;
    } else {
        output[index] += value;
    }
}
