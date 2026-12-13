// Behavior reference: HyperFrames shader-transitions flash-through-white,
// commit 48a2b4e019f7fe7643a5888f1a2802dd29e577e9; root license Apache-2.0,
// while the shader package README states MIT.
struct Parameters { width: u32, height: u32, progress: f32, kind: u32, accent: vec4<f32>, dark: vec4<f32>, bright: vec4<f32> }
@group(0) @binding(0) var<storage, read> from_pixels: array<u32>;
@group(0) @binding(1) var<storage, read> to_pixels: array<u32>;
@group(0) @binding(2) var<storage, read_write> result: array<u32>;
@group(0) @binding(3) var<uniform> parameters: Parameters;
@group(0) @binding(4) var<storage, read> noise_lattice: array<f32>;

// The lattice is computed once with portable libm on the CPU to avoid GPU sin drift.
fn lattice_hash(p: vec2<i32>) -> f32 {
    return noise_lattice[u32(p.y + 128) * 257u + u32(p.x + 128)];
}

fn transition_noise(p: vec2<f32>) -> f32 {
    let base = vec2<i32>(floor(p));
    let f = p - floor(p);
    let q = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let a = mix(lattice_hash(base), lattice_hash(base + vec2<i32>(1, 0)), q.x);
    let b = mix(lattice_hash(base + vec2<i32>(0, 1)), lattice_hash(base + vec2<i32>(1, 1)), q.x);
    return mix(a, b, q.y);
}

fn transition_fbm(initial: vec2<f32>) -> f32 {
    var point = initial;
    var value = 0.0;
    var amplitude = 0.5;
    for (var i = 0; i < 5; i = i + 1) {
        value += amplitude * transition_noise(point);
        point = vec2<f32>(0.8 * point.x - 0.6 * point.y, 0.6 * point.x + 0.8 * point.y) * 2.02;
        amplitude *= 0.5;
    }
    return value;
}

fn rgb(value: u32) -> vec3<f32> {
    return vec3<f32>(f32(value & 255u), f32((value >> 8u) & 255u), f32((value >> 16u) & 255u)) / 255.0;
}

// Manual bilinear sampling matches LINEAR plus CLAMP_TO_EDGE over packed RGBA8.
fn texel(which: u32, xy: vec2<i32>, channel: u32) -> f32 {
    let xy_clamped = clamp(xy, vec2<i32>(0), vec2<i32>(i32(parameters.width) - 1, i32(parameters.height) - 1));
    let offset = u32(xy_clamped.y) * parameters.width + u32(xy_clamped.x);
    var word = from_pixels[offset];
    if which == 1u { word = to_pixels[offset]; }
    return f32((word >> (channel * 8u)) & 255u) / 255.0;
}

fn sample_channel(which: u32, uv: vec2<f32>, channel: u32) -> f32 {
    let dims = vec2<f32>(f32(parameters.width), f32(parameters.height));
    let position = clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)) * dims - 0.5;
    let low = vec2<i32>(floor(position));
    let f = position - floor(position);
    let a = mix(texel(which, low, channel), texel(which, low + vec2<i32>(1, 0), channel), f.x);
    let b = mix(texel(which, low + vec2<i32>(0, 1), channel), texel(which, low + vec2<i32>(1, 1), channel), f.x);
    return mix(a, b, f.y);
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= parameters.width || id.y >= parameters.height { return; }
    let index = id.y * parameters.width + id.x;
    let p = parameters.progress;
    var value: vec3<f32>;
    var alpha = 1.0;
    if parameters.kind == 10u {
        let uv = (vec2<f32>(f32(id.x), f32(id.y)) + 0.5) / vec2<f32>(f32(parameters.width), f32(parameters.height));
        let radial = uv - 0.5;
        let distance = length(radial);
        let warp = transition_fbm(uv * 4.0) * 0.5;
        let from_angle = p * (1.0 - distance) * 10.0 + warp * p * 3.0;
        let to_angle = -(1.0 - p) * (1.0 - distance) * 10.0 - warp * (1.0 - p) * 3.0;
        let fs = sin(from_angle); let fc = cos(from_angle);
        let ts = sin(to_angle); let tc = cos(to_angle);
        let from_uv = vec2<f32>(radial.x * fc - radial.y * fs, radial.x * fs + radial.y * fc) + 0.5;
        let to_uv = vec2<f32>(radial.x * tc - radial.y * ts, radial.x * ts + radial.y * tc) + 0.5;
        let a = vec3<f32>(sample_channel(0u, from_uv, 0u), sample_channel(0u, from_uv, 1u), sample_channel(0u, from_uv, 2u));
        let b = vec3<f32>(sample_channel(1u, to_uv, 0u), sample_channel(1u, to_uv, 1u), sample_channel(1u, to_uv, 2u));
        value = mix(a, b, p);
        // Unlike the opaque effects, swirl blends sampled source alpha too.
        alpha = mix(sample_channel(0u, from_uv, 3u), sample_channel(1u, to_uv, 3u), p);
    } else if parameters.kind == 9u {
        let uv = (vec2<f32>(f32(id.x), f32(id.y)) + 0.5) / vec2<f32>(f32(parameters.width), f32(parameters.height));
        var point = uv * 4.0;
        var noise = 0.0;
        var amplitude = 0.5;
        for (var i = 0; i < 5; i = i + 1) {
            noise += amplitude * abs(transition_noise(point) * 2.0 - 1.0);
            point = vec2<f32>(0.8 * point.x - 0.6 * point.y, 0.6 * point.x + 0.8 * point.y) * 2.02;
            amplitude *= 0.5;
        }
        let edge = smoothstep(p - 0.04, p + 0.04, noise);
        // Use the defined inverse of the source's reversed-edge smoothstep.
        let heat = (1.0 - smoothstep(0.0, 0.12, abs(noise - p))) * (1.0 - step(1.0, p));
        var burn = mix(parameters.dark.xyz, parameters.accent.xyz, smoothstep(0.0, 0.25, heat));
        burn = mix(burn, parameters.bright.xyz, smoothstep(0.25, 0.5, heat));
        burn = mix(burn, vec3<f32>(1.0), smoothstep(0.5, 1.0, heat));
        let sparks = step(0.92, transition_noise(uv * 80.0)) * heat * 3.0;
        value = mix(rgb(to_pixels[index]), rgb(from_pixels[index]), edge) + burn * heat * 3.5 + parameters.bright.xyz * sparks;
    } else if parameters.kind == 8u {
        // The native frame pipeline is RGB8; the source layered path uses RGB16.
        value = mix(rgb(from_pixels[index]), rgb(to_pixels[index]), p);
    } else if parameters.kind == 1u {
        let uv = (vec2<f32>(f32(id.x), f32(id.y)) + 0.5) / vec2<f32>(f32(parameters.width), f32(parameters.height));
        let radial = uv - 0.5;
        let a_shift = radial * (p * 0.06);
        let b_shift = radial * ((1.0 - p) * 0.06);
        let a = vec3<f32>(sample_channel(0u, uv + a_shift, 0u), sample_channel(0u, uv, 1u), sample_channel(0u, uv - a_shift, 2u));
        let b = vec3<f32>(sample_channel(1u, uv - b_shift, 0u), sample_channel(1u, uv, 1u), sample_channel(1u, uv + b_shift, 2u));
        value = mix(a, b, p);
    } else if parameters.kind == 5u {
        let uv = (vec2<f32>(f32(id.x), f32(id.y)) + 0.5) / vec2<f32>(f32(parameters.width), f32(parameters.height));
        let delta = (uv - 0.5) * vec2<f32>(f32(parameters.width) / f32(parameters.height), 1.0);
        let distance = length(delta);
        let radius = p * 1.2;
        // Avoid the upstream reversed-edge smoothstep's undefined ordering.
        let edge = 1.0 - smoothstep(radius - 0.003, radius + 0.003, distance);
        let rings = exp(-abs(distance - radius) * 25.0) + exp(-abs(distance - radius + 0.04) * 20.0) * 0.5
            + exp(-abs(distance - radius + 0.08) * 15.0) * 0.25;
        let glow = rings * p * (1.0 - p) * 4.0;
        value = mix(rgb(from_pixels[index]), rgb(to_pixels[index]), edge) + parameters.bright.xyz * glow * 0.6;
    } else if parameters.kind == 6u {
        let uv = (vec2<f32>(f32(id.x), f32(id.y)) + 0.5) / vec2<f32>(f32(parameters.width), f32(parameters.height));
        let radial = uv - 0.5;
        let distance = length(radial);
        let shifted = radial + 0.001;
        let magnitude = length(shifted);
        var direction = vec2<f32>(0.0);
        if magnitude > 0.0 { direction = shifted / magnitude; }
        let fw1 = exp(sin(distance * 25.0 - p * 12.0) - 1.0);
        let fw2 = exp(sin(distance * 50.0 - p * 18.0) - 1.0) * 0.5;
        let tw1 = exp(sin(distance * 25.0 + p * 12.0) - 1.0);
        let tw2 = exp(sin(distance * 50.0 + p * 18.0) - 1.0) * 0.5;
        let from_uv = uv + direction * ((fw1 + fw2) * p * 0.04);
        let to_uv = uv - direction * ((tw1 + tw2) * (1.0 - p) * 0.04);
        let a = vec3<f32>(sample_channel(0u, from_uv, 0u),sample_channel(0u, from_uv, 1u),sample_channel(0u, from_uv, 2u));
        let b = vec3<f32>(sample_channel(1u, to_uv, 0u),sample_channel(1u, to_uv, 1u),sample_channel(1u, to_uv, 2u));
        value = mix(a + parameters.bright.xyz * fw1 * p * 0.1, b, p);
    } else if parameters.kind == 7u {
        let uv = (vec2<f32>(f32(id.x), f32(id.y)) + 0.5) / vec2<f32>(f32(parameters.width), f32(parameters.height));
        let distance = length(uv - vec2<f32>(1.3, -0.2));
        let leak = clamp(exp(-distance * 1.8) * p * 4.0, 0.0, 1.0);
        let warm = mix(parameters.accent.xyz, parameters.bright.xyz, distance * 0.7);
        let flare = exp(-abs(uv.y - (-0.2 + uv.x * 0.3)) * 15.0) * leak * 0.3;
        let exposure = rgb(from_pixels[index]) + warm * leak * 3.0 + parameters.bright.xyz * flare;
        // Preserve the source ACES curve before the destination crossfade.
        let mapped = clamp(exposure * (2.51 * exposure + 0.03) / (exposure * (2.43 * exposure + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
        value = mix(mapped, rgb(to_pixels[index]), smoothstep(0.15, 0.85, p));
    } else if parameters.kind == 4u {
        // The RGB channels bend by different radii before the source horizon fades.
        let uv = (vec2<f32>(f32(id.x), f32(id.y)) + 0.5) / vec2<f32>(f32(parameters.width), f32(parameters.height));
        let radial = uv - 0.5;
        let distance = length(radial);
        let warp = p * 0.6 / (distance + 0.1);
        let shift = p * 0.04 / (distance + 0.2);
        let horizon = smoothstep(0.0, 0.3, distance / (1.0 - p * 0.85 + 0.001));
        let darken = mix(1.0, horizon, smoothstep(0.0, 0.3, p));
        let source = vec3<f32>(sample_channel(0u, uv - radial * (warp + shift), 0u),
            sample_channel(0u, uv - radial * warp, 1u), sample_channel(0u, uv - radial * (warp - shift), 2u)) * darken;
        let destination = vec3<f32>(sample_channel(1u, uv, 0u), sample_channel(1u, uv, 1u), sample_channel(1u, uv, 2u));
        value = mix(source, destination, smoothstep(0.3, 0.9, p));
    } else if parameters.kind == 2u || parameters.kind == 3u {
        let uv = (vec2<f32>(f32(id.x), f32(id.y)) + 0.5) / vec2<f32>(f32(parameters.width), f32(parameters.height));
        let radial = uv - 0.5;
        let taps = select(10u, 12u, parameters.kind == 3u);
        var a = vec3<f32>(0.0);
        var b = vec3<f32>(0.0);
        for (var i = 0u; i < taps; i = i + 1u) {
            let f = f32(i) / f32(taps);
            if parameters.kind == 2u {
                // Ten horizontal taps translate and blur the two captured scenes in opposite directions.
                let a_uv = uv + vec2<f32>(p * 1.5 + p * 0.08 * f, 0.0);
                let b_uv = uv - vec2<f32>((1.0 - p) * 1.5 + (1.0 - p) * 0.08 * f, 0.0);
                a += vec3<f32>(sample_channel(0u, a_uv, 0u), sample_channel(0u, a_uv, 1u), sample_channel(0u, a_uv, 2u));
                b += vec3<f32>(sample_channel(1u, b_uv, 0u), sample_channel(1u, b_uv, 1u), sample_channel(1u, b_uv, 2u));
            } else {
                let a_scale = p * 0.08 * f;
                let b_scale = (1.0 - p) * 0.06 * f;
                a += vec3<f32>(sample_channel(0u, uv - radial * (a_scale * 1.06), 0u),
                    sample_channel(0u, uv - radial * a_scale, 1u),
                    sample_channel(0u, uv - radial * (a_scale * 0.94), 2u));
                b += vec3<f32>(sample_channel(1u, uv + radial * (b_scale * 1.06), 0u),
                    sample_channel(1u, uv + radial * b_scale, 1u),
                    sample_channel(1u, uv + radial * (b_scale * 0.94), 2u));
            }
        }
        value = mix(a / f32(taps), b / f32(taps), p);
    } else {
        let outgoing = mix(rgb(from_pixels[index]), vec3<f32>(1.0), smoothstep(0.0, 0.45, p));
        let incoming = mix(rgb(to_pixels[index]), vec3<f32>(1.0), 1.0 - smoothstep(0.5, 1.0, p));
        value = mix(outgoing, incoming, smoothstep(0.35, 0.65, p));
    }
    value = clamp(value, vec3<f32>(0.0), vec3<f32>(1.0));
    let bytes = vec3<u32>(round(value * 255.0));
    let alpha_byte = u32(round(clamp(alpha, 0.0, 1.0) * 255.0));
    result[index] = bytes.x | (bytes.y << 8u) | (bytes.z << 16u) | (alpha_byte << 24u);
}
