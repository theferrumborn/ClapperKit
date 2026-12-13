// Exact finite nonnegative binary32 alpha arithmetic, including subnormal nearest-even rounding.
// Inputs are admitted in [0,1]; signed zero compares as zero. No floating arithmetic is used here.
fn alpha_round_shift(value:vec2<u32>, shift:u32)->u32 {
    if shift>=64u { return 0u; }
    if shift==0u { return value.x; }
    var quotient:u32;
    if shift<32u { quotient=(value.x>>shift)|(value.y<<(32u-shift)); }
    else { quotient=value.y>>(shift-32u); }
    let bit=shift-1u;
    var guard:bool;
    var sticky:bool;
    if bit<32u {
        guard=((value.x>>bit)&1u)!=0u;
        sticky=(value.x&((1u<<bit)-1u))!=0u;
    } else {
        let upper=bit-32u;
        guard=((value.y>>upper)&1u)!=0u;
        sticky=value.x!=0u||(value.y&((1u<<upper)-1u))!=0u;
    }
    return quotient+select(0u,1u,guard&&(sticky||(quotient&1u)!=0u));
}
// Return normalized 24-bit significand and unbiased exponent; callers handle zero first.
fn alpha_normalized(bits:u32)->vec2<u32> {
    let field=(bits>>23u)&255u;
    let fraction=bits&0x7fffffu;
    if field!=0u { return vec2<u32>(fraction|0x800000u,bitcast<u32>(i32(field)-127)); }
    let high=31u-countLeadingZeros(fraction);
    return vec2<u32>(fraction<<(23u-high),bitcast<u32>(i32(high)-149));
}
fn alpha_product_bits(left:u32,right:u32)->u32 {
    let a=left&0x7fffffffu; let b=right&0x7fffffffu;
    if a==0u||b==0u { return 0u; }
    let na=alpha_normalized(a); let nb=alpha_normalized(b);
    let a0=na.x&65535u; let a1=na.x>>16u;
    let b0=nb.x&65535u; let b1=nb.x>>16u;
    let low_product=a0*b0;
    let cross=a0*b1+a1*b0;
    let low=low_product+(cross<<16u);
    let high=a1*b1+(cross>>16u)+select(0u,1u,low<low_product);
    let product=vec2<u32>(low,high);
    let sum=bitcast<i32>(na.y)+bitcast<i32>(nb.y);
    let extra=select(0u,1u,(high&0x8000u)!=0u);
    var exponent=sum+i32(extra);
    if exponent< -126 {
        // The result is an integer multiple of 2^-149; rounding can promote it to min-normal.
        return alpha_round_shift(product,u32(-sum-103));
    }
    var significand=alpha_round_shift(product,23u+extra);
    if significand==0x1000000u { significand>>=1u; exponent+=1; }
    return (u32(exponent+127)<<23u)|(significand&0x7fffffu);
}
fn alpha_below_cutoff(base:u32,vertex:u32,cutoff:u32)->bool {
    // Positive finite float encodings have the same order as their numerical values.
    return alpha_product_bits(base,vertex)<(cutoff&0x7fffffffu);
}
fn alpha_unscale_bits(scaled:u32,exponent:u32)->u32 {
    let magnitude=scaled&0x7fffffffu;
    if (scaled&0x80000000u)!=0u||magnitude==0u { return 0u; }
    let field=(magnitude>>23u)&255u;
    if field>exponent { return min(magnitude-(exponent<<23u),0x3f800000u); }
    if field==0u { return 0u; }
    return alpha_round_shift(vec2<u32>((magnitude&0x7fffffu)|0x800000u,0u),exponent+1u-field);
}
