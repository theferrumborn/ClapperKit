// Experimental explicit-LOD sampling for admitted opaque, linear RGBA32Float
// mip textures. This helper declares no bindings or shader entry points and is
// not connected to the published Scene23 rendering path.
//
// The caller must supply finite UV and LOD values and an admitted, nonempty
// texture with initialized, opaque finite texels at every visible mip level.
// This function has no validation/error channel and must not be used to admit
// inputs. Levels use the texture's actual dimensions, including non-power-of-two
// and one-pixel axes. LOD 0 is the most detailed visible mip.

fn native_sample_opaque_mip_level(image: texture_2d<f32>, uv: vec2<f32>, level: u32) -> vec3<f32> {
    let size = textureDimensions(image, level);
    // Top-left normalized UVs place texel centers at (index + 0.5) / size.
    let x = clamp(clamp(uv.x, 0.0, 1.0) * f32(size.x) - 0.5, 0.0, f32(size.x - 1u));
    let y = clamp(clamp(uv.y, 0.0, 1.0) * f32(size.y) - 0.5, 0.0, f32(size.y - 1u));
    let x0 = u32(floor(x));
    let y0 = u32(floor(y));
    let x1 = min(x0 + 1u, size.x - 1u);
    let y1 = min(y0 + 1u, size.y - 1u);
    let tx = x - f32(x0);
    let ty = y - f32(y0);
    let mip = i32(level);
    let a = textureLoad(image, vec2<i32>(i32(x0), i32(y0)), mip).rgb;
    let b = textureLoad(image, vec2<i32>(i32(x1), i32(y0)), mip).rgb;
    let c = textureLoad(image, vec2<i32>(i32(x0), i32(y1)), mip).rgb;
    let d = textureLoad(image, vec2<i32>(i32(x1), i32(y1)), mip).rgb;
    // Preserve the CPU reference's horizontal-then-vertical operation order.
    let top = a * (1.0 - tx) + b * tx;
    let bottom = c * (1.0 - tx) + d * tx;
    return top * (1.0 - ty) + bottom * ty;
}

fn native_sample_opaque_texture_mip(image: texture_2d<f32>, uv: vec2<f32>, lod: f32) -> vec4<f32> {
    // Explicit LOD avoids backend-dependent implicit derivatives or filtering.
    let last = textureNumLevels(image) - 1u;
    let clamped_lod = clamp(lod, 0.0, f32(last));
    let lower = u32(floor(clamped_lod));
    let upper = min(lower + 1u, last);
    let fraction = clamped_lod - f32(lower);
    let lower_rgb = native_sample_opaque_mip_level(image, uv, lower);
    if lower == upper {
        // Avoid a redundant texture load at the final or only level.
        return vec4<f32>(lower_rgb, 1.0);
    }
    let upper_rgb = native_sample_opaque_mip_level(image, uv, upper);
    return vec4<f32>(lower_rgb * (1.0 - fraction) + upper_rgb * fraction, 1.0);
}
