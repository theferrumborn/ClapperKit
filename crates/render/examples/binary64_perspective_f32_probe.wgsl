// Research-only CPU-order edge, division and perspective attribute composition.
struct DepthCase { words: array<vec2<u32>,14> }
@group(0) @binding(0) var<storage,read> input: array<DepthCase>;
@group(0) @binding(1) var<storage,read_write> output: array<vec2<u32>>;
// Compare finite binary64 values using their IEEE bit ordering.
fn key(a:vec2<u32>)->vec2<u32> {
    if (a.y & 0x80000000u) != 0u { return ~a; }
    return vec2<u32>(a.x, a.y ^ 0x80000000u);
}
fn attr_less(a:vec2<u32>,b:vec2<u32>)->bool {
    // Rust's numeric comparisons treat the two zero encodings as equal.
    if (a.y & 0x7fffffffu)==0u && a.x==0u && (b.y & 0x7fffffffu)==0u && b.x==0u { return false; }
    let x=key(a); let y=key(b);
    return x.y<y.y || (x.y==y.y && x.x<y.x);
}
// IEEE nearest-even conversion produces f32 bits without Metal float underflow.
fn to32(bits:vec2<u32>)->u32 {
    let lo=bits.x; let hi=bits.y;
    let sign=hi & 0x80000000u;
    let exponent=(hi >> 20u) & 0x7ffu;
    if exponent==0u { return sign; }
    let e=i32(exponent)-1023;
    if e>127 { return sign | 0x7f800000u; }
    if e< -150 { return sign; }
    let s=(hi & 0x000fffffu) | 0x00100000u;
    var q:u32; var guard:bool; var sticky:bool;
    if e>= -126 {
        q=(s << 3u) | (lo >> 29u);
        guard=(lo & 0x10000000u)!=0u;
        sticky=(lo & 0x0fffffffu)!=0u;
    } else {
        let shift=u32(-e-97);
        if shift<32u {
            q=(s << (32u-shift)) | (lo >> shift);
            guard=((lo >> (shift-1u)) & 1u)!=0u;
            sticky=(lo & ((1u << (shift-1u))-1u))!=0u;
        } else if shift==32u {
            q=s; guard=(lo & 0x80000000u)!=0u; sticky=(lo & 0x7fffffffu)!=0u;
        } else {
            let upper=shift-32u;
            q=s >> upper;
            guard=((s >> (upper-1u)) & 1u)!=0u;
            sticky=lo!=0u || (s & ((1u << (upper-1u))-1u))!=0u;
        }
    }
    if guard && (sticky || (q & 1u)!=0u) { q+=1u; }
    if e< -126 { return sign | q; }
    var field=u32(e+127);
    if q==0x01000000u { q >>= 1u; field+=1u; }
    return sign | (field << 23u) | (q & 0x007fffffu);
}
fn minus(a:vec2<u32>,b:vec2<u32>)->vec2<u32> {
    return fadd(vec4<u32>(a,b.x,b.y^0x80000000u));
}
fn edge(a:vec2<u32>, b:vec2<u32>, c:vec2<u32>, d:vec2<u32>, x:vec2<u32>, y:vec2<u32>)->vec2<u32> {
    return minus(fmul(vec4<u32>(minus(c,a), minus(y,b))), fmul(vec4<u32>(minus(d,b), minus(x,a))));
}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id:vec3<u32>) {
    let i=id.x;
    if i>=arrayLength(&input) { return; }
    var c=input[i].words;
    var area=edge(c[0],c[1],c[2],c[3],c[4],c[5]);
    // CPU stores abs(original area), then swaps vertices and depths for winding.
    if (area.y & 0x80000000u) != 0u {
        let x=c[2]; c[2]=c[4]; c[4]=x;
        let y=c[3]; c[3]=c[5]; c[5]=y;
        let w=c[9]; c[9]=c[10]; c[10]=w;
        let a=c[12]; c[12]=c[13]; c[13]=a;
        area.y=area.y & 0x7fffffffu;
    }
    let e0=edge(c[2],c[3],c[4],c[5],c[6],c[7]);
    let e1=edge(c[4],c[5],c[0],c[1],c[6],c[7]);
    let e2=edge(c[0],c[1],c[2],c[3],c[6],c[7]);
    let l0=fdiv(vec4<u32>(e0,area));
    let l1=fdiv(vec4<u32>(e1,area));
    let l2=fdiv(vec4<u32>(e2,area));
    // Apply reciprocal W before the ordered attribute sum, just like the CPU oracle.
    let p0=fmul(vec4<u32>(l0,c[8]));
    let p1=fmul(vec4<u32>(l1,c[9]));
    let p2=fmul(vec4<u32>(l2,c[10]));
    let denominator=fadd(vec4<u32>(fadd(vec4<u32>(p0,p1)),p2));
    let a0=fmul(vec4<u32>(p0,c[11]));
    let a1=fmul(vec4<u32>(p1,c[12]));
    let a2=fmul(vec4<u32>(p2,c[13]));
    let numerator=fadd(vec4<u32>(fadd(vec4<u32>(a0,a1)),a2));
    var value=fdiv(vec4<u32>(numerator,denominator));
    var low=c[11]; var high=c[11];
    for (var k=12u; k<=13u; k+=1u) {
        if attr_less(c[k],low) { low=c[k]; }
        if attr_less(high,c[k]) { high=c[k]; }
    }
    // Match the CPU convex-hull clamp before rounding to f32 bits.
    if attr_less(value,low) { value=low; }
    if attr_less(high,value) { value=high; }
    output[i]=vec2<u32>(to32(value),0u);
}
