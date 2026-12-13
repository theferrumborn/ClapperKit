// Research-only signed normal binary64 multiplication using base-65536 limbs.
// Nonzero subnormal operands/results and nonfinite values are outside the contract.
@group(0) @binding(0) var<storage, read> input: array<vec4<u32>>;
@group(0) @binding(1) var<storage, read_write> output: array<vec2<u32>>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= arrayLength(&input) { return; }
    let bits = input[i];
    let sign = (bits.y ^ bits.w) & 0x80000000u;
    let a_hi = bits.y & 0x7fffffffu;
    let b_hi = bits.w & 0x7fffffffu;
    if (bits.x | a_hi) == 0u || (bits.z | b_hi) == 0u {
        output[i] = vec2<u32>(0u, sign);
        return;
    }
    let a = array<u32, 4>(bits.x & 65535u, bits.x >> 16u, a_hi & 65535u, ((a_hi >> 16u) & 15u) | 16u);
    let b = array<u32, 4>(bits.z & 65535u, bits.z >> 16u, b_hi & 65535u, ((b_hi >> 16u) & 15u) | 16u);
    var product: array<u32, 8>;
    // Each partial accumulation is at most 65535² + 2×65535 = 2³²−1.
    for (var row = 0u; row < 4u; row += 1u) {
        var carry = 0u;
        for (var column = 0u; column < 4u; column += 1u) {
            let index = row + column;
            let sum = product[index] + a[row] * b[column] + carry;
            product[index] = sum & 65535u;
            carry = sum >> 16u;
        }
        product[row + 4u] = carry;
    }
    let high = (product[6] & 512u) != 0u;
    var exponent = i32((a_hi >> 20u) & 2047u) + i32((b_hi >> 20u) & 2047u) - 1023 + select(0, 1, high);
    // A product just below the normal boundary can round up to MIN_NORMAL.
    let boundary = exponent == 0;
    let shift = select(52u, 53u, high) + select(0u, 1u, boundary);
    if boundary { exponent = 1; }
    var lo = 0u;
    var hi = 0u;
    // Extract 53 retained bits; lower bits supply guard and sticky rounding.
    for (var bit = 0u; bit < 53u; bit += 1u) {
        let source = shift + bit;
        let value = (product[source >> 4u] >> (source & 15u)) & 1u;
        if bit < 32u { lo |= value << bit; } else { hi |= value << (bit - 32u); }
    }
    let guard_index = shift - 1u;
    let guard = ((product[guard_index >> 4u] >> (guard_index & 15u)) & 1u) != 0u;
    var lower = false;
    for (var bit = 0u; bit < guard_index; bit += 1u) {
        lower = lower || ((product[bit >> 4u] >> (bit & 15u)) & 1u) != 0u;
    }
    if guard && (lower || (lo & 1u) != 0u) {
        let prior = lo;
        lo += 1u;
        hi += select(0u, 1u, lo < prior);
        if (hi & 0x200000u) != 0u { lo = (lo >> 1u) | (hi << 31u); hi >>= 1u; exponent += 1; }
    }
    output[i] = vec2<u32>(lo, (hi & 0xfffffu) | (u32(exponent) << 20u) | sign);
}
