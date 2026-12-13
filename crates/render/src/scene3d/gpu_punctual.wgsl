// Point and spot emitters use camera-space positions from the center lens.
fn evaluate_light(light: Light3d, emitter: Emitter3d, position: vec3<f32>, lens: vec2<f32>) -> vec4<f32> {
    let axis = normal_or_zero(light.direction_intensity.xyz).xyz;
    if emitter.position_kind.w == 0.0 {
        return vec4<f32>(axis, 1.0);
    }
    // Lens samples translate the camera and the shaded surface together.
    let delta = emitter.position_kind.xyz - (position + vec3<f32>(lens, 0.0));
    let direction = normal_or_zero(delta);
    if direction.w == 0.0 {
        return vec4<f32>(0.0);
    }
    let distance_squared = dot(delta, delta);
    let distance = sqrt(distance_squared);
    var factor = 1.0 / max(distance_squared, 0.0001);
    let range = emitter.range_cone.x;
    if emitter.range_cone.w != 0.0 {
        // A flushed subnormal range remains present and cannot illuminate a resolved distance.
        if range == 0.0 || distance >= range {
            return vec4<f32>(direction.xyz, 0.0);
        }
        let ratio = distance / range;
        let ratio_squared = ratio * ratio;
        factor *= max(1.0 - ratio_squared * ratio_squared, 0.0);
    }
    if emitter.position_kind.w == 2.0 {
        let inner = emitter.range_cone.y;
        let outer = emitter.range_cone.z;
        let angular = clamp((unit_dot(axis, direction.xyz) - outer) / (inner - outer), 0.0, 1.0);
        factor *= angular * angular;
    }
    return vec4<f32>(direction.xyz, factor);
}
