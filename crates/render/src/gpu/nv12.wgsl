// One invocation owns two complete chroma cells and their eight luma samples.
// One invocation fills a complete 2x2 cell of the encoder's IOSurface.
@group(0) @binding(3) var luma: texture_storage_2d<r8unorm, write>;
@group(0) @binding(4) var chroma_plane: texture_storage_2d<rg8unorm, write>;

@compute @workgroup_size(8, 8)
fn convert_planes(@builtin(global_invocation_id) id: vec3u) {
    let p = id.xy * 2u;
    if any(p >= textureDimensions(src)) { return; }
    let a = sample_codes(p);
    let b = sample_codes(p + vec2u(1,0));
    let c = sample_codes(p + vec2u(0,1));
    let d = sample_codes(p + vec2u(1,1));
    let uv = clamp(floor(vec2f(128.5) + 56.0*(a.yz+b.yz+c.yz+d.yz)),vec2f(16.0),vec2f(240.0));
    textureStore(luma, p, vec4f(a.x / 255.0));
    textureStore(luma, p + vec2u(1,0), vec4f(b.x / 255.0));
    textureStore(luma, p + vec2u(0,1), vec4f(c.x / 255.0));
    textureStore(luma, p + vec2u(1,1), vec4f(d.x / 255.0));
    textureStore(chroma_plane, id.xy, vec4f(uv / 255.0, 0.0, 1.0));
}

@compute @workgroup_size(8, 8)
fn convert(@builtin(global_invocation_id) id: vec3u) {
    let size = textureDimensions(src);
    let p = id.xy * vec2u(4u, 2u);
    if any(p >= size) { return; }
    let pitch = ((size.x + 255u) / 256u) * 64u;
    var top = 0u;
    var bottom = 0u;
    var uv = 0u;
    for (var x = 0u; x < 4u && p.x+x < size.x; x += 2u) {
        let a = sample_codes(p + vec2u(x,0u));
        let b = sample_codes(p + vec2u(x+1u,0u));
        let c = sample_codes(p + vec2u(x,1u));
        let d = sample_codes(p + vec2u(x+1u,1u));
        let chroma = vec2u(clamp(floor(vec2f(128.5) + 56.0*(a.yz+b.yz+c.yz+d.yz)),vec2f(16.0),vec2f(240.0)));
        top |= (u32(a.x) | (u32(b.x)<<8u)) << (8u*x);
        bottom |= (u32(c.x) | (u32(d.x)<<8u)) << (8u*x);
        uv |= (chroma.x | (chroma.y<<8u)) << (8u*x);
    }
    dst[p.y*pitch+id.x] = top;
    dst[(p.y+1u)*pitch+id.x] = bottom;
    dst[(size.y+id.y)*pitch+id.x] = uv;
}
