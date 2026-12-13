// Research-only binary64 division for signed normal operands and normal results.
// Subnormal/nonfinite operands or results and division by zero are not admitted.
@group(0) @binding(0) var<storage, read> input: array<vec4<u32>>;
@group(0) @binding(1) var<storage, read_write> output: array<vec2<u32>>;

fn ge(a: vec2<u32>, b: vec2<u32>) -> bool {
    return a.y > b.y || (a.y == b.y && a.x >= b.x);
}
fn sub(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    return vec2<u32>(a.x - b.x, a.y - b.y - select(0u, 1u, a.x < b.x));
}
fn twice(a: vec2<u32>) -> vec2<u32> {
    return vec2<u32>(a.x << 1u, (a.y << 1u) | (a.x >> 31u));
}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= arrayLength(&input) { return; }
    let bits = input[i];
    let sign = (bits.y ^ bits.w) & 0x80000000u;
    let ah = bits.y & 0x7fffffffu;
    let bh = bits.w & 0x7fffffffu;
    if (bits.x | ah) == 0u {
        output[i] = vec2<u32>(0u, sign);
        return;
    }
    var a = vec2<u32>(bits.x, (ah & 0xfffffu) | 0x100000u);
    let b = vec2<u32>(bits.z, (bh & 0xfffffu) | 0x100000u);
    var exponent = i32((ah >> 20u) & 2047u) - i32((bh >> 20u) & 2047u) + 1023;
    if !ge(a, b) { a = twice(a); exponent -= 1; }
    // Normalized remainder is strictly below the divisor after this subtraction.
    var rem = sub(a, b);
    var quotient = vec2<u32>(1u, 0u);
    for (var bit = 0u; bit < 52u; bit += 1u) {
        rem = twice(rem);
        quotient = twice(quotient);
        if ge(rem, b) {
            rem = sub(rem, b);
            quotient.x |= 1u;
        }
    }
    // A normal result at exponent zero must be the minimum normal rounded up
    // from below the boundary; all other subnormal results are excluded by host.
    if exponent == 0 {
        output[i] = vec2<u32>(0u, 0x00100000u | sign);
        return;
    }
    let double_rem = twice(rem);
    let round_up = ge(double_rem, b);
    let lower = double_rem.x != b.x || double_rem.y != b.y;
    if round_up && (lower || (quotient.x & 1u) != 0u) {
        let old = quotient.x;
        quotient.x += 1u;
        quotient.y += select(0u, 1u, quotient.x < old);
        if (quotient.y & 0x200000u) != 0u {
            quotient = vec2<u32>((quotient.x >> 1u) | (quotient.y << 31u), quotient.y >> 1u);
            exponent += 1;
        }
    }
    output[i] = vec2<u32>(quotient.x, (quotient.y & 0xfffffu) | (u32(exponent) << 20u) | sign);
}
