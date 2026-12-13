// Research-only CPU-order edge, area, division and linear depth composition.
struct DepthCase { words: array<vec2<u32>,12> }
@group(0) @binding(0) var<storage,read> input: array<DepthCase>;
@group(0) @binding(1) var<storage,read_write> output: array<vec2<u32>>;
fn minus(a:vec2<u32>,b:vec2<u32>)->vec2<u32> {
    return fadd(vec4<u32>(a,b.x,b.y^0x80000000u));
}
fn edge(a:vec2<u32>, b:vec2<u32>, c:vec2<u32>, d:vec2<u32>, x:vec2<u32>, y:vec2<u32>)->vec2<u32> {
    return minus(fmul(vec4<u32>(minus(c,a), minus(y,b))), fmul(vec4<u32>(minus(d,b), minus(x,a))));
}
fn zero(a:vec2<u32>)->bool { return (a.x | (a.y & 0x7fffffffu)) == 0u; }
fn negative(a:vec2<u32>)->bool { return !zero(a) && (a.y & 0x80000000u) != 0u; }
fn top_left(ax:vec2<u32>, ay:vec2<u32>, bx:vec2<u32>, by:vec2<u32>)->bool {
    let dx=minus(bx,ax); let dy=minus(by,ay);
    return negative(dy) || (zero(dy) && !negative(dx) && !zero(dx));
}
// Selected nonnegative normal depths convert to f32 with nearest-even rounding.
fn depth_to_f32(v:vec2<u32>)->u32 {
    if negative(v) || zero(v) { return 0u; }
    let exp=(v.y >> 20u) & 0x7ffu;
    if exp >= 1023u { return 0x3f800000u; }
    var bits=((exp - 896u) << 23u) | ((v.y & 0xfffffu) << 3u) | (v.x >> 29u);
    let guard=(v.x & 0x10000000u) != 0u;
    let sticky=(v.x & 0x0fffffffu) != 0u;
    if guard && (sticky || (bits & 1u) != 0u) { bits += 1u; }
    return bits;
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
        let z=c[9]; c[9]=c[10]; c[10]=z;
        area.y=area.y & 0x7fffffffu;
    }
    let e0=edge(c[2],c[3],c[4],c[5],c[6],c[7]);
    let e1=edge(c[4],c[5],c[0],c[1],c[6],c[7]);
    let e2=edge(c[0],c[1],c[2],c[3],c[6],c[7]);
    let reject0=negative(e0) || (zero(e0) && !top_left(c[2],c[3],c[4],c[5]));
    let reject1=negative(e1) || (zero(e1) && !top_left(c[4],c[5],c[0],c[1]));
    let reject2=negative(e2) || (zero(e2) && !top_left(c[0],c[1],c[2],c[3]));
    if reject0 || reject1 || reject2 { output[i]=vec2<u32>(0u,0u); return; }
    let l0=fdiv(vec4<u32>(e0,area));
    let l1=fdiv(vec4<u32>(e1,area));
    let l2=fdiv(vec4<u32>(e2,area));
    // Rust iterator sum starts at positive zero and rounds after each addition.
    let p0=fmul(vec4<u32>(l0,c[8]));
    let p1=fmul(vec4<u32>(l1,c[9]));
    let p2=fmul(vec4<u32>(l2,c[10]));
    let depth=fadd(vec4<u32>(fadd(vec4<u32>(p0,p1)),p2));
    let depth_bits=depth_to_f32(depth);
    output[i]=vec2<u32>(depth_bits, 1u | select(0u,2u,depth_bits <= c[11].x));
}
