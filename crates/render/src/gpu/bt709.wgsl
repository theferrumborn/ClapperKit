@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var<storage, read> transfer: array<f32>;
@group(0) @binding(2) var<storage, read_write> dst: array<u32>;

fn sample_codes(p: vec2u) -> vec3f {
    let rgba = vec4u(textureLoad(src, vec2i(p), 0) * 255.0 + 0.5);
    let index = rgba.rgb + vec3u(rgba.a * 256u);
    let r = transfer[index.r];
    let g = transfer[index.g];
    let b = transfer[index.b];
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    return vec3f(floor(16.5 + 219.0 * y), (b-y)/1.8556, (r-y)/1.5748);
}

