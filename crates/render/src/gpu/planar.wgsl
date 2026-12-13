// One invocation owns two rows of eight luma samples and four U/V pairs.
// Padding the luma pitch to eight gives disjoint word stores on every plane.
@group(0) @binding(3) var<uniform> cells: vec4u;
@compute @workgroup_size(8, 8)
fn planar_full(@builtin(global_invocation_id) id: vec3u) {
    let size = textureDimensions(src);
    pack_cell(id.xy, id.xy, ((size.x+7u)/8u)*2u, size.y);
}
@compute @workgroup_size(8, 8)
fn planar_patch(@builtin(global_invocation_id) local: vec3u) {
    if any(local.xy >= cells.zw) { return; }
    // Keep source coordinates absolute and pack only the changed rectangle.
    pack_cell(local.xy + cells.xy, local.xy, cells.z*2u, cells.w*2u);
}
fn pack_cell(source: vec2u, id: vec2u, pitch: u32, rows: u32) {
    let size = textureDimensions(src);
    let p = source * vec2u(8,2);
    if any(p >= size) { return; }
    var u = 0u;
    var v = 0u;
    for (var word = 0u; word < 2u; word += 1u) {
        var top = 0u;
        var bottom = 0u;
        for (var half_word = 0u; half_word < 2u; half_word += 1u) {
            let cell = 2u*word+half_word;
            let q = p + vec2u(2u*cell,0);
            if q.x >= size.x { break; }
            let a = sample_codes(q);
            let b = sample_codes(q+vec2u(1,0));
            let c = sample_codes(q+vec2u(0,1));
            let d = sample_codes(q+vec2u(1,1));
            let uv = vec2u(clamp(floor(vec2f(128.5)+56.0*(a.yz+b.yz+c.yz+d.yz)),vec2f(16),vec2f(240)));
            u |= uv.x << (cell*8u);
            v |= uv.y << (cell*8u);
            top |= (u32(a.x) | (u32(b.x)<<8u)) << (half_word*16u);
            bottom |= (u32(c.x) | (u32(d.x)<<8u)) << (half_word*16u);
        }
        let base = 2u*id.y*pitch + 2u*id.x + word;
        dst[base] = top;
        dst[base+pitch] = bottom;
    }
    let y_words = rows*pitch;
    let chroma = y_words + id.y*(pitch/2u) + id.x;
    dst[chroma] = u;
    dst[chroma + y_words/4u] = v;
}
