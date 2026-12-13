// Experimental f32 footprint evaluation; callers validate planes and resources.
// Result.w is zero on invalid arithmetic. This is not a CPU-f64 parity guarantee.
struct NativeFootprintResult {
    uv_lod_valid: vec4<f32>,
    derivatives: vec4<f32>,
}

fn native_footprint_finite(v: f32) -> bool {
    // The comparison also rejects NaN without relying on an optional extension.
    return abs(v) <= 3.402823466e38;
}

fn native_footprint_length(v: vec2<f32>) -> f32 {
    let scale = max(abs(v.x), abs(v.y));
    if scale == 0.0 { return 0.0; }
    if !native_footprint_finite(scale) { return scale; }
    let n = v / scale;
    return scale * sqrt(n.x * n.x + n.y * n.y);
}

fn native_texture_footprint(p0: vec3<f32>, p1: vec3<f32>, p2: vec3<f32>,
    point: vec2<f32>, size: vec2<u32>, levels: u32) -> NativeFootprintResult {
    var result: NativeFootprintResult;
    result.uv_lod_valid = vec4<f32>(0.0);
    result.derivatives = vec4<f32>(0.0);
    if size.x == 0u || size.y == 0u || levels == 0u { return result; }
    let u = p0.x + p0.y * point.x + p0.z * point.y;
    let v = p1.x + p1.y * point.x + p1.z * point.y;
    let q = p2.x + p2.y * point.x + p2.z * point.y;
    if !native_footprint_finite(u) || !native_footprint_finite(v) ||
       !native_footprint_finite(q) || q < 1.175494351e-38 { return result; }
    let uv = vec2<f32>(u, v) / q;
    let dx = (vec2<f32>(p0.y, p1.y) - uv * p2.y) / q;
    let dy = (vec2<f32>(p0.z, p1.z) - uv * p2.z) / q;
    if !native_footprint_finite(uv.x) || !native_footprint_finite(uv.y) ||
       !native_footprint_finite(dx.x) || !native_footprint_finite(dx.y) ||
       !native_footprint_finite(dy.x) || !native_footprint_finite(dy.y) { return result; }
    // Singleton axes have no varying texels, as in the CPU reference.
    let extent = vec2<f32>(select(f32(size.x), 0.0, size.x == 1u),
                           select(f32(size.y), 0.0, size.y == 1u));
    let rho = max(native_footprint_length(dx * extent), native_footprint_length(dy * extent));
    var lod = f32(levels - 1u);
    if native_footprint_finite(rho) {
        lod = clamp(log2(max(1.0, rho)), 0.0, lod);
    }
    result.uv_lod_valid = vec4<f32>(uv, lod, 1.0);
    result.derivatives = vec4<f32>(dx, dy);
    return result;
}
