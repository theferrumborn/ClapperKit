// Trusted Scene14 sampled-glyph field kernel; scenes provide numeric data, never shader text.
// Uniform layout and completed-source tint/gradient order match the existing paint kernels.
struct Stop {offset:vec4<f32>,color:vec4<f32>}
struct Parameters {
    color:vec4<f32>,dimensions:vec4<u32>,inverse_a:vec4<f32>,inverse_b:vec4<f32>,
    gradient:vec4<f32>,flags:vec4<u32>,extra:vec4<f32>,glow:vec4<f32>,
    stops:array<Stop,16>,weights:array<vec4<f32>,193>,
    seed_tick:vec4<u32>,fx:vec4<f32>,fx_flags:vec4<u32>,liquid:vec4<f32>,blobs:array<vec4<f32>,32>,
    pixel_flags:vec4<u32>,pixel_grid:vec4<i32>,pixel_policy:vec4<f32>,raster_x:vec4<i32>,raster_y:vec4<i32>,
    image_region_source:vec4<f32>,image_region_destination:vec4<f32>,image_region_anchor:vec4<f32>,
}
@group(0) @binding(0) var<storage,read> field:array<u32>;
@group(0) @binding(1) var<storage,read_write> destination:array<vec4<f32>>;
@group(0) @binding(2) var<uniform> params:Parameters;

fn scalar(word:u32)->f32 {return bitcast<f32>(field[word]);}
fn mapped(start:u32,point:vec2<f32>)->vec2<f32> {
    return vec2<f32>(scalar(start)*point.x+scalar(start+2u)*point.y+scalar(start+4u),
                     scalar(start+1u)*point.x+scalar(start+3u)*point.y+scalar(start+5u));
}
fn glyph_distance(point:vec2<f32>)->f32 {
    let range=scalar(8u);
    if field[11u]!=0u {return range;}
    let position=mapped(12u,point);
    let size=vec2<u32>(field[2u],field[3u]);
    // Border samples are +range. Check finite bounds before any unsigned integer conversion.
    if any(position<vec2<f32>(0.0)) || any(position>vec2<f32>(size-vec2<u32>(1u))) {
        return range;
    }
    let base=vec2<u32>(floor(position));
    let next=min(base+vec2<u32>(1u),size-vec2<u32>(1u));
    let fraction=position-vec2<f32>(base);
    let offset=field[6u];
    let a=scalar(offset+base.y*size.x+base.x);
    let b=scalar(offset+base.y*size.x+next.x);
    let c=scalar(offset+next.y*size.x+base.x);
    let d=scalar(offset+next.y*size.x+next.x);
    let top=a+(b-a)*fraction.x;
    let bottom=c+(d-c)*fraction.x;
    return top+(bottom-top)*fraction.y;
}
fn smooth_minimum(a:f32,b:f32,k:f32)->f32 {
    if k==0.0 {return min(a,b);}
    let h=max(1.0-abs(a-b)/k,0.0);
    return min(a,b)-0.25*k*h*h;
}
fn coverage(point:vec2<f32>)->f32 {
    let glyph=glyph_distance(point);
    let count=field[4u];
    var distance=glyph;
    if count!=0u {
        let local=mapped(18u,point);
        let first=field[5u];
        let delta=local-vec2<f32>(scalar(first),scalar(first+1u));
        var circles=sqrt(delta.x*delta.x+delta.y*delta.y)-scalar(first+2u);
        let k=scalar(9u);
        // Fold the circles in authored order, then combine the whole circle field with glyph once.
        for(var index=1u;index<count;index+=1u) {
            let start=first+4u*index;
            let v=local-vec2<f32>(scalar(start),scalar(start+1u));
            circles=smooth_minimum(circles,sqrt(v.x*v.x+v.y*v.y)-scalar(start+2u),k);
        }
        if field[7u]==0u {distance=smooth_minimum(glyph,circles,k);}
        else {distance=-smooth_minimum(-glyph,-circles,k);}
    }
    let edge=scalar(10u);
    if edge==0.0 {return select(0.0,1.0,distance<=0.0);}
    return clamp(0.5-distance/edge,0.0,1.0);
}
fn local_position(point:vec2<f32>)->vec2<f32> {
    return vec2<f32>(params.inverse_a.x*point.x+params.inverse_a.z*point.y+params.inverse_b.x,
                     params.inverse_a.y*point.x+params.inverse_a.w*point.y+params.inverse_b.y);
}
fn gradient_color(local:vec2<f32>)->vec4<f32> {
    if params.flags.x==0u {return vec4<f32>(1.0);}
    var position=0.0;
    if params.flags.x==1u {position=dot(local-params.gradient.xy,params.gradient.zw)*params.extra.w;}
    else {position=length(local-params.gradient.xy)*params.gradient.z;}
    if position<=params.stops[0].offset.x {return params.stops[0].color;}
    for(var stop=1u;stop<params.flags.y;stop+=1u) {
        if position<=params.stops[stop].offset.x {
            let first=params.stops[stop-1u];let second=params.stops[stop];
            return mix(first.color,second.color,(position-first.offset.x)/(second.offset.x-first.offset.x));
        }
    }
    return params.stops[params.flags.y-1u].color;
}
@compute @workgroup_size(8,8)
fn glyph_field_paint(@builtin(global_invocation_id) invocation:vec3<u32>) {
    let point=invocation.xy;
    if any(point>=params.dimensions.xy) {return;}
    let pixel=vec2<f32>(point);
    let filtered=(coverage(pixel+vec2<f32>(0.25,0.25))+coverage(pixel+vec2<f32>(0.75,0.25))
                 +coverage(pixel+vec2<f32>(0.25,0.75))+coverage(pixel+vec2<f32>(0.75,0.75)))*0.25;
    // Effects, masks and whole-layer opacity follow this completed neutral source through existing passes.
    destination[point.y*params.dimensions.x+point.x]=vec4<f32>(filtered)*params.color*gradient_color(local_position(pixel+vec2<f32>(0.5)));
}
