// One invocation owns one native pixel; passes resolve in the declared spatial order.
@group(0) @binding(0) var native_color: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> output: array<vec4<f32>>;
@group(0) @binding(2) var<uniform> parameters: vec4<u32>;

@compute @workgroup_size(8, 8, 1)
fn resolve_native(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= parameters.x || id.y >= parameters.y {
        return;
    }
    let index = id.y * parameters.x + id.x;
    let value = textureLoad(native_color, vec2<i32>(id.xy), 0) / f32(parameters.w);
    if parameters.z == 0u {
        output[index] = value;
    } else {
        output[index] += value;
    }
}
