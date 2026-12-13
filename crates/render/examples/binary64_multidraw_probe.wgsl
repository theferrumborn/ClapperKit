// Research shader: CPU-order edge/depth math plus real Depth32Float writes.
struct Triangle { words: array<vec2<u32>, 12> }
@group(0) @binding(0) var<storage,read> triangles: array<Triangle>;
@group(0) @binding(1) var<storage,read> centers: array<vec4<u32>>;
fn minus(a:vec2<u32>, b:vec2<u32>)->vec2<u32> { return fadd(vec4<u32>(a,b.x,b.y^0x80000000u)); }
fn edge(a:vec2<u32>, b:vec2<u32>, c:vec2<u32>, d:vec2<u32>, x:vec2<u32>, y:vec2<u32>)->vec2<u32> {
 return minus(fmul(vec4<u32>(minus(c,a),minus(y,b))),fmul(vec4<u32>(minus(d,b),minus(x,a))));
}
fn zero(a:vec2<u32>)->bool { return (a.x | (a.y & 0x7fffffffu)) == 0u; }
fn negative(a:vec2<u32>)->bool { return !zero(a) && (a.y & 0x80000000u) != 0u; }
fn top_left(ax:vec2<u32>,ay:vec2<u32>,bx:vec2<u32>,by:vec2<u32>)->bool {
 let dx=minus(bx,ax); let dy=minus(by,ay);
 return negative(dy) || (zero(dy) && !negative(dx) && !zero(dx));
}
fn depth_to_f32(v:vec2<u32>)->u32 {
 if negative(v) || zero(v) { return 0u; }
 let exp=(v.y>>20u)&0x7ffu;
 if exp>=1023u { return 0x3f800000u; }
 var bits=((exp-896u)<<23u)|((v.y&0xfffffu)<<3u)|(v.x>>29u);
 let guard=(v.x&0x10000000u)!=0u; let sticky=(v.x&0x0fffffffu)!=0u;
 if guard && (sticky || (bits&1u)!=0u) {bits+=1u;} return bits;
}
struct Vert { @builtin(position) position:vec4<f32>, @location(0) @interpolate(flat) triangle:u32 }
@vertex fn vertex(@builtin(vertex_index) v:u32,@builtin(instance_index) t:u32)->Vert {
 var p=array<vec2<f32>,3>(vec2<f32>(-1.0,-1.0),vec2<f32>(3.0,-1.0),vec2<f32>(-1.0,3.0));
 var o:Vert; o.position=vec4<f32>(p[v],0.0,1.0); o.triangle=t; return o;
}
struct Pixel { @location(0) owner:vec4<u32>, @location(1) depth_bits:vec4<u32>, @builtin(frag_depth) depth:f32 }
@fragment fn fragment(in:Vert)->Pixel {
 var c=triangles[in.triangle].words;
 let point=centers[u32(in.position.y)*32u+u32(in.position.x)]; c[6]=point.xy; c[7]=point.zw;
 var area=edge(c[0],c[1],c[2],c[3],c[4],c[5]);
 if (area.y&0x80000000u)!=0u {
  let x=c[2]; c[2]=c[4]; c[4]=x; let y=c[3]; c[3]=c[5]; c[5]=y;
  let z=c[9]; c[9]=c[10]; c[10]=z; area.y=area.y&0x7fffffffu;
 }
 let e0=edge(c[2],c[3],c[4],c[5],c[6],c[7]);
 let e1=edge(c[4],c[5],c[0],c[1],c[6],c[7]);
 let e2=edge(c[0],c[1],c[2],c[3],c[6],c[7]);
 if negative(e0)||(zero(e0)&&!top_left(c[2],c[3],c[4],c[5]))||
    negative(e1)||(zero(e1)&&!top_left(c[4],c[5],c[0],c[1]))||
    negative(e2)||(zero(e2)&&!top_left(c[0],c[1],c[2],c[3])) {discard;}
 let l0=fdiv(vec4<u32>(e0,area)); let l1=fdiv(vec4<u32>(e1,area)); let l2=fdiv(vec4<u32>(e2,area));
 let p0=fmul(vec4<u32>(l0,c[8])); let p1=fmul(vec4<u32>(l1,c[9])); let p2=fmul(vec4<u32>(l2,c[10]));
 let bits=depth_to_f32(fadd(vec4<u32>(fadd(vec4<u32>(p0,p1)),p2)));
 var o:Pixel; o.owner=vec4<u32>(in.triangle+1u,0u,0u,255u);
 o.depth_bits=vec4<u32>(bits&255u,(bits>>8u)&255u,(bits>>16u)&255u,bits>>24u);
 o.depth=bitcast<f32>(bits); return o;
}
