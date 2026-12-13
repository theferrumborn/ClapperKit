// Integer-limb arithmetic shared by the opt-in canonical raster pass.
// Its domain is finite normal binary64 or signed zero; this is not a general IEEE runtime.
// Bounded canonical raster signed binary64 addition using integer limbs, round-to-nearest-even.
// Inputs are finite normals or signed zero; nonzero results must be finite normal.
struct Pair { lo: u32, hi: u32 }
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
fn fadd(bits:vec4<u32>)->vec2<u32> {
    var left = Pair(bits.x, bits.y & 0x7fffffffu);
    var right = Pair(bits.z, bits.w & 0x7fffffffu);
    var ls = bits.y >> 31u;
    var rs = bits.w >> 31u;
    // Magnitude ordering selects the result sign in subtraction.
    if less(left, right) { let temp = left; left = right; right = temp; let s = ls; ls = rs; rs = s; }
    // Under nearest-even, only two negative zeros sum to negative zero.
    if (left.lo | left.hi) == 0u { return vec2<u32>(0u, (ls & rs) << 31u); }
    if (right.lo | right.hi) == 0u { return vec2<u32>(left.lo, left.hi | (ls << 31u)); }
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
        if (sum.lo | sum.hi) == 0u { return vec2<u32>(0u); }
        // Match the original 53-step limit while shifting both limbs exactly once.
        var n = 0u;
        if sum.hi != 0u {
            n = countLeadingZeros(sum.hi) - 8u;
        } else {
            n = 24u + countLeadingZeros(sum.lo);
        }
        n = min(n, 53u);
        if n >= 32u {
            sum = Pair(0u, sum.lo << (n - 32u));
        } else if n != 0u {
            sum = Pair(sum.lo << n, (sum.hi << n) | (sum.lo >> (32u - n)));
        }
        exponent -= i32(n);
    }
    var rounded = Pair((sum.lo >> 3u) | (sum.hi << 29u), sum.hi >> 3u);
    let guard = (sum.lo & 4u) != 0u;
    let lower = (sum.lo & 3u) != 0u;
    if guard && (lower || (rounded.lo & 1u) != 0u) {
        let old = rounded.lo; rounded.lo += 1u;
        rounded.hi += select(0u, 1u, rounded.lo < old);
        if (rounded.hi & 0x200000u) != 0u { rounded = shift_right_jam(rounded, 1u); exponent += 1; }
    }
    return vec2<u32>(rounded.lo, (rounded.hi & 0xfffffu) | (u32(exponent) << 20u) | (ls << 31u));
}


// Bounded canonical raster signed normal binary64 multiplication using base-65536 limbs.
// Nonzero subnormal operands/results and nonfinite values are outside the contract.
fn fmul(bits:vec4<u32>)->vec2<u32> {
    let sign = (bits.y ^ bits.w) & 0x80000000u;
    let a_hi = bits.y & 0x7fffffffu;
    let b_hi = bits.w & 0x7fffffffu;
    if (bits.x | a_hi) == 0u || (bits.z | b_hi) == 0u {
        return vec2<u32>(0u, sign);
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
    // Below half the smallest subnormal, or at the exact half-even tie, round to signed zero.
    let power_a = bits.x == 0u && (a_hi & 0xfffffu) == 0u;
    let power_b = bits.z == 0u && (b_hi & 0xfffffu) == 0u;
    if exponent < -52 || (exponent == -52 && power_a && power_b) {
        return vec2<u32>(0u, sign);
    }
    // A product just below the normal boundary can round up to MIN_NORMAL.
    let boundary = exponent == 0;
    let shift = select(52u, 53u, high) + select(0u, 1u, boundary);
    if boundary { exponent = 1; }
    // The only legal shifts are 52, 53 and 54. Assemble the 53 retained
    // bits from adjacent base-2^16 limbs rather than visiting bits one by one.
    let word = shift >> 4u;
    let offset = shift & 15u;
    let d0 = ((product[word] >> offset) | (product[word+1u] << (16u-offset))) & 65535u;
    let d1 = ((product[word+1u] >> offset) | (product[word+2u] << (16u-offset))) & 65535u;
    let d2 = ((product[word+2u] >> offset) | (product[word+3u] << (16u-offset))) & 65535u;
    let d3 = ((product[word+3u] >> offset) | (product[word+4u] << (16u-offset))) & 31u;
    var lo = d0 | (d1 << 16u);
    var hi = d2 | (d3 << 16u);
    let guard_index = shift - 1u;
    let guard = ((product[guard_index >> 4u] >> (guard_index & 15u)) & 1u) != 0u;
    // Guard is in limb 3, above all bits in the first three limbs.
    let lower = (product[0] | product[1] | product[2] |
        (product[3] & ((1u << (guard_index - 48u)) - 1u))) != 0u;
    if guard && (lower || (lo & 1u) != 0u) {
        let prior = lo;
        lo += 1u;
        hi += select(0u, 1u, lo < prior);
        if (hi & 0x200000u) != 0u { lo = (lo >> 1u) | (hi << 31u); hi >>= 1u; exponent += 1; }
    }
    return vec2<u32>(lo, (hi & 0xfffffu) | (u32(exponent) << 20u) | sign);
}


// Bounded canonical raster binary64 division for signed normal operands and normal results.
// Subnormal/nonfinite operands or results and division by zero are not admitted.

fn ge(a: vec2<u32>, b: vec2<u32>) -> bool {
    return a.y > b.y || (a.y == b.y && a.x >= b.x);
}
fn sub(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    return vec2<u32>(a.x - b.x, a.y - b.y - select(0u, 1u, a.x < b.x));
}
fn twice(a: vec2<u32>) -> vec2<u32> {
    return vec2<u32>(a.x << 1u, (a.y << 1u) | (a.x >> 31u));
}
fn fdiv(bits:vec4<u32>)->vec2<u32> {
    let sign = (bits.y ^ bits.w) & 0x80000000u;
    let ah = bits.y & 0x7fffffffu;
    let bh = bits.w & 0x7fffffffu;
    if (bits.x | ah) == 0u {
        return vec2<u32>(0u, sign);
    }
    var a = vec2<u32>(bits.x, (ah & 0xfffffu) | 0x100000u);
    let b = vec2<u32>(bits.z, (bh & 0xfffffu) | 0x100000u);
    var exponent = i32((ah >> 20u) & 2047u) - i32((bh >> 20u) & 2047u) + 1023;
    if !ge(a, b) { a = twice(a); exponent -= 1; }
    // Normalized remainder is strictly below the divisor after this subtraction.
    var rem = sub(a, b);
    var quotient = vec2<u32>(1u, 0u);
    // Execute the same ordered 52 restoring steps four at a time.
    for (var bit = 0u; bit < 52u; bit += 4u) {
        rem = twice(rem);
        quotient = twice(quotient);
        if ge(rem, b) {
            rem = sub(rem, b);
            quotient.x |= 1u;
        }
        rem = twice(rem);
        quotient = twice(quotient);
        if ge(rem, b) {
            rem = sub(rem, b);
            quotient.x |= 1u;
        }
        rem = twice(rem);
        quotient = twice(quotient);
        if ge(rem, b) {
            rem = sub(rem, b);
            quotient.x |= 1u;
        }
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
        return vec2<u32>(0u, 0x00100000u | sign);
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
    return vec2<u32>(quotient.x, (quotient.y & 0xfffffu) | (u32(exponent) << 20u) | sign);
}

