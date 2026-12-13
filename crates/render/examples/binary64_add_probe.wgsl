// Research-only signed binary64 addition using integer limbs, round-to-nearest-even.
// Inputs are finite normals or signed zero; nonzero results must be finite normal.
struct Pair { lo: u32, hi: u32 }
@group(0) @binding(0) var<storage, read> input: array<vec4<u32>>;
@group(0) @binding(1) var<storage, read_write> output: array<vec2<u32>>;
fn less(a: Pair, b: Pair) -> bool { return a.hi < b.hi || (a.hi == b.hi && a.lo < b.lo); }
fn add(a: Pair, b: Pair) -> Pair {
    let low = a.lo + b.lo;
    return Pair(low, a.hi + b.hi + select(0u, 1u, low < a.lo));
}
fn subtract(a: Pair, b: Pair) -> Pair {
    return Pair(a.lo - b.lo, a.hi - b.hi - select(0u, 1u, a.lo < b.lo));
}
fn shift_left(a: Pair) -> Pair { return Pair(a.lo << 1u, (a.hi << 1u) | (a.lo >> 31u)); }
fn shift_right_jam(a: Pair, bits: u32) -> Pair {
    if bits == 0u { return a; }
    if bits >= 64u { return Pair(select(0u, 1u, (a.lo | a.hi) != 0u), 0u); }
    if bits >= 32u {
        let n = bits - 32u;
        let discarded_hi = select(0u, a.hi & ((1u << n) - 1u), n != 0u);
        let sticky = a.lo != 0u || discarded_hi != 0u;
        return Pair((a.hi >> n) | select(0u, 1u, sticky), 0u);
    }
    let sticky = (a.lo & ((1u << bits) - 1u)) != 0u;
    return Pair((a.lo >> bits) | (a.hi << (32u - bits)) | select(0u, 1u, sticky), a.hi >> bits);
}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= arrayLength(&input) { return; }
    let bits = input[i];
    var left = Pair(bits.x, bits.y & 0x7fffffffu);
    var right = Pair(bits.z, bits.w & 0x7fffffffu);
    var ls = bits.y >> 31u;
    var rs = bits.w >> 31u;
    // Magnitude ordering selects the result sign in subtraction.
    if less(left, right) { let temp = left; left = right; right = temp; let s = ls; ls = rs; rs = s; }
    // Under nearest-even, only two negative zeros sum to negative zero.
    if (left.lo | left.hi) == 0u { output[i] = vec2<u32>(0u, (ls & rs) << 31u); return; }
    if (right.lo | right.hi) == 0u { output[i] = vec2<u32>(left.lo, left.hi | (ls << 31u)); return; }
    var exponent = i32((left.hi >> 20u) & 0x7ffu);
    let distance = u32(exponent - i32((right.hi >> 20u) & 0x7ffu));
    let a = Pair(left.lo << 3u, ((left.hi & 0xfffffu) | 0x100000u) << 3u | (left.lo >> 29u));
    let b0 = Pair(right.lo << 3u, ((right.hi & 0xfffffu) | 0x100000u) << 3u | (right.lo >> 29u));
    let b = shift_right_jam(b0, distance);
    var sum: Pair;
    if ls == rs {
        sum = add(a, b);
        if (sum.hi & 0x1000000u) != 0u { sum = shift_right_jam(sum, 1u); exponent += 1; }
    } else {
        sum = subtract(a, b);
        if (sum.lo | sum.hi) == 0u { output[i] = vec2<u32>(0u); return; }
        for (var n = 0u; n < 53u && (sum.hi & 0x800000u) == 0u; n += 1u) {
            sum = shift_left(sum); exponent -= 1;
        }
    }
    var rounded = Pair((sum.lo >> 3u) | (sum.hi << 29u), sum.hi >> 3u);
    let guard = (sum.lo & 4u) != 0u;
    let lower = (sum.lo & 3u) != 0u;
    if guard && (lower || (rounded.lo & 1u) != 0u) {
        let old = rounded.lo; rounded.lo += 1u;
        rounded.hi += select(0u, 1u, rounded.lo < old);
        if (rounded.hi & 0x200000u) != 0u { rounded = shift_right_jam(rounded, 1u); exponent += 1; }
    }
    output[i] = vec2<u32>(rounded.lo, (rounded.hi & 0xfffffu) | (u32(exponent) << 20u) | (ls << 31u));
}
