// Opaque native base-color sampling in linear RGB. This helper declares no
// bindings or entry points; the caller supplies an admitted nonfilterable
// texture_2d<f32> backed by opaque, finite, linear RGBA32Float texels.
//
// UVs must be finite and interpolated perspective-correctly after homogeneous
// clipping. Texture dimensions must be nonzero and within admitted limits.
// Invalid inputs require rejection before dispatch; this function has no error
// channel and must not be used to validate source data or alpha.
fn native_sample_opaque_texture(image: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    let size = textureDimensions(image, 0);
    // Clamp normalized coordinates first, before multiplying by the dimensions.
    // Texel centers are ((x + 0.5) / width, (y + 0.5) / height), top-left origin.
    let x = clamp(clamp(uv.x, 0.0, 1.0) * f32(size.x) - 0.5, 0.0, f32(size.x - 1u));
    let y = clamp(clamp(uv.y, 0.0, 1.0) * f32(size.y) - 0.5, 0.0, f32(size.y - 1u));
    let x0 = u32(floor(x));
    let y0 = u32(floor(y));
    let x1 = min(x0 + 1u, size.x - 1u);
    let y1 = min(y0 + 1u, size.y - 1u);
    let tx = x - f32(x0);
    let ty = y - f32(y0);

    // Manual loads avoid hardware filtering, derivatives and implicit LOD.
    let a = textureLoad(image, vec2<i32>(i32(x0), i32(y0)), 0).rgb;
    let b = textureLoad(image, vec2<i32>(i32(x1), i32(y0)), 0).rgb;
    let c = textureLoad(image, vec2<i32>(i32(x0), i32(y1)), 0).rgb;
    let d = textureLoad(image, vec2<i32>(i32(x1), i32(y1)), 0).rgb;
    // Match the CPU's horizontal-then-vertical operation order; do not use mix.
    let top = a * (1.0 - tx) + b * tx;
    let bottom = c * (1.0 - tx) + d * tx;
    let rgb = top * (1.0 - ty) + bottom * ty;
    return vec4<f32>(rgb, 1.0);
}
