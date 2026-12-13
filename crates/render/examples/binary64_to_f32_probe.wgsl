// Research-only IEEE binary64-to-binary32 bit rounding with integer limbs.
@group(0) @binding(0) var<storage, read> input: array<vec2<u32>>;
@group(0) @binding(1) var<storage, read_write> output: array<u32>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= arrayLength(&input) { return; }
    let lo = input[i].x;
    let hi = input[i].y;
    let sign = hi & 0x80000000u;
    let exponent = (hi >> 20u) & 0x7ffu;
    // The host admits only finite input; f64 subnormals round to signed zero.
    if exponent == 0u { output[i] = sign; return; }
    let e = i32(exponent) - 1023;
    if e > 127 { output[i] = sign | 0x7f800000u; return; }
    if e < -150 { output[i] = sign; return; }
    let significand_hi = (hi & 0x000fffffu) | 0x00100000u;
    var q: u32;
    var guard: bool;
    var sticky: bool;
    if e >= -126 {
        // Keep 24 bits from the 53-bit significand; round discarded 29 bits.
        q = (significand_hi << 3u) | (lo >> 29u);
        guard = (lo & 0x10000000u) != 0u;
        sticky = (lo & 0x0fffffffu) != 0u;
    } else {
        let shift = u32(-e - 97);
        if shift < 32u {
            q = (significand_hi << (32u - shift)) | (lo >> shift);
            guard = ((lo >> (shift - 1u)) & 1u) != 0u;
            sticky = (lo & ((1u << (shift - 1u)) - 1u)) != 0u;
        } else if shift == 32u {
            q = significand_hi;
            guard = (lo & 0x80000000u) != 0u;
            sticky = (lo & 0x7fffffffu) != 0u;
        } else {
            let upper_shift = shift - 32u;
            q = significand_hi >> upper_shift;
            guard = ((significand_hi >> (upper_shift - 1u)) & 1u) != 0u;
            sticky = lo != 0u || (significand_hi & ((1u << (upper_shift - 1u)) - 1u)) != 0u;
        }
    }
    if guard && (sticky || (q & 1u) != 0u) { q += 1u; }
    if e < -126 {
        // Rounding the largest subnormal can produce the smallest normal.
        output[i] = sign | q;
    } else {
        var field = u32(e + 127);
        if q == 0x01000000u { q >>= 1u; field += 1u; }
        output[i] = sign | (field << 23u) | (q & 0x007fffffu);
    }
}
