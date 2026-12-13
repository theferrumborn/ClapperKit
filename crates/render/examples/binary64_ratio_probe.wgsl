// Research-only IEEE binary64 division for finite nonnegative normal operands.
// The caller admits zero numerator, positive normal divisor and a normal finite result.
struct Pair { lo: u32, hi: u32 }
@group(0) @binding(0) var<storage, read> input: array<vec4<u32>>;
@group(0) @binding(1) var<storage, read_write> output: array<vec2<u32>>;

fn less(a: Pair, b: Pair) -> bool {
    return a.hi < b.hi || (a.hi == b.hi && a.lo < b.lo);
}
fn subtract(a: Pair, b: Pair) -> Pair {
    return Pair(a.lo - b.lo, a.hi - b.hi - select(0u, 1u, a.lo < b.lo));
}
fn shift_left(a: Pair) -> Pair {
    return Pair(a.lo << 1u, (a.hi << 1u) | (a.lo >> 31u));
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= arrayLength(&input) { return; }
    let bits = input[i];
    if (bits.x | bits.y) == 0u { output[i] = vec2<u32>(0u); return; }
    var numerator = Pair(bits.x, (bits.y & 0xfffffu) | 0x100000u);
    let divisor = Pair(bits.z, (bits.w & 0xfffffu) | 0x100000u);
    var exponent = i32((bits.y >> 20u) & 0x7ffu) - i32((bits.w >> 20u) & 0x7ffu);
    if less(numerator, divisor) { numerator = shift_left(numerator); exponent -= 1; }
    // The leading quotient bit is one; subsequent bits are generated exactly.
    var remainder = subtract(numerator, divisor);
    var quotient = Pair(1u, 0u);
    for (var j = 0u; j < 52u; j += 1u) {
        remainder = shift_left(remainder);
        quotient = shift_left(quotient);
        if !less(remainder, divisor) {
            remainder = subtract(remainder, divisor);
            quotient.lo |= 1u;
        }
    }
    // A guard bit and the nonzero remainder implement round-to-nearest, ties-to-even.
    remainder = shift_left(remainder);
    let guard = !less(remainder, divisor);
    if guard { remainder = subtract(remainder, divisor); }
    if guard && ((remainder.lo | remainder.hi) != 0u || (quotient.lo & 1u) != 0u) {
        let old = quotient.lo;
        quotient.lo += 1u;
        quotient.hi += select(0u, 1u, quotient.lo < old);
        if (quotient.hi & 0x200000u) != 0u {
            quotient = Pair((quotient.lo >> 1u) | (quotient.hi << 31u), quotient.hi >> 1u);
            exponent += 1;
        }
    }
    let biased = u32(exponent + 1023);
    output[i] = vec2<u32>(quotient.lo, (quotient.hi & 0xfffffu) | (biased << 20u));
}
