// Trusted procedural dab kernel. Scenes supply admitted numeric metadata, never shader source.
// The reusable uniform and whole-layer gradient contract match composite.wgsl exactly.
struct Stop {offset:vec4<f32>,color:vec4<f32>}
struct Parameters {
    color:vec4<f32>,dimensions:vec4<u32>,inverse_a:vec4<f32>,inverse_b:vec4<f32>,
    gradient:vec4<f32>,flags:vec4<u32>,extra:vec4<f32>,glow:vec4<f32>,
    stops:array<Stop,16>,weights:array<vec4<f32>,193>,
    seed_tick:vec4<u32>,fx:vec4<f32>,fx_flags:vec4<u32>,liquid:vec4<f32>,blobs:array<vec4<f32>,32>,
    pixel_flags:vec4<u32>,pixel_grid:vec4<i32>,pixel_policy:vec4<f32>,raster_x:vec4<i32>,raster_y:vec4<i32>,
    image_region_source:vec4<f32>,image_region_destination:vec4<f32>,image_region_anchor:vec4<f32>,
}
@group(0) @binding(0) var<storage,read> brush:array<u32>;
@group(0) @binding(1) var<storage,read_write> destination:array<vec4<f32>>;
@group(0) @binding(2) var<uniform> params:Parameters;

fn scalar(word:u32)->f32 {return bitcast<f32>(brush[word]);}
fn local_position(point:vec2<f32>)->vec2<f32> {
    return vec2<f32>(params.inverse_a.x*point.x+params.inverse_a.z*point.y+params.inverse_b.x,params.inverse_a.y*point.x+params.inverse_a.w*point.y+params.inverse_b.y);
}
fn gradient_color(local:vec2<f32>)->vec4<f32> {
    if params.flags.x==0u {return vec4<f32>(1.0);}
    var position=0.0;
    if params.flags.x==1u {position=dot(local-params.gradient.xy,params.gradient.zw)*params.extra.w;}
    else {position=length(local-params.gradient.xy)*params.gradient.z;}
    if position<=params.stops[0].offset.x {return params.stops[0].color;}
    for(var stop=1u;stop<params.flags.y;stop+=1u) {
        if position<=params.stops[stop].offset.x {
            let first_stop=params.stops[stop-1u];let second_stop=params.stops[stop];
            return mix(first_stop.color,second_stop.color,(position-first_stop.offset.x)/(second_stop.offset.x-first_stop.offset.x));
        }
    }
    return params.stops[params.flags.y-1u].color;
}

fn avalanche(value:u32)->u32 {
    var hash=value;hash^=hash>>16u;hash*=0x7feb352du;
    hash^=hash>>15u;hash*=0x846ca68bu;hash^=hash>>16u;return hash;
}
fn corner_noise(cell:vec2<i32>)->f32 {
    // Admission bounds signed floors to [-1048576,1048575]; neighboring corners remain safe.
    let hash=avalanche(brush[16u]^(bitcast<u32>(cell.x)*0x9e3779b9u)^(bitcast<u32>(cell.y)*0x85ebca6bu));
    return f32(hash>>8u)*(1.0/16777216.0);
}
fn grain_factor(point:vec2<f32>)->f32 {
    let amount=scalar(14u);
    if amount==0.0 {return 1.0;}
    let local=vec2<f32>(scalar(8u)*point.x+scalar(10u)*point.y+scalar(12u),scalar(9u)*point.x+scalar(11u)*point.y+scalar(13u));
    let position=local/scalar(15u);let base=floor(position);let fraction=position-base;
    let cell=vec2<i32>(base);
    let a=corner_noise(cell);let b=corner_noise(cell+vec2<i32>(1,0));
    let c=corner_noise(cell+vec2<i32>(0,1));let d=corner_noise(cell+vec2<i32>(1,1));
    let top=a+(b-a)*fraction.x;let bottom=c+(d-c)*fraction.x;
    return 1.0-amount*(top+(bottom-top)*fraction.y);
}
fn tip_coverage(start:u32,point:vec2<f32>)->f32 {
    let nib=vec2<f32>(scalar(start)*point.x+scalar(start+2u)*point.y+scalar(start+4u),scalar(start+1u)*point.x+scalar(start+3u)*point.y+scalar(start+5u));
    let radius=sqrt(nib.x*nib.x+nib.y*nib.y);
    if radius>=1.0 {return 0.0;}
    let hardness=scalar(17u);
    if hardness==1.0 {return 1.0;}
    return clamp((1.0-radius)/(1.0-hardness),0.0,1.0);
}
@compute @workgroup_size(8,8)
fn brush_paint(@builtin(global_invocation_id) invocation:vec3<u32>) {
    let point=invocation.xy;
    if any(point>=params.dimensions.xy) {return;}
    let output_index=point.y*params.dimensions.x+point.x;
    let tile=(point.y/32u)*brush[2u]+point.x/32u;
    let offsets=brush[5u];let indices=brush[6u];let dabs=brush[7u];
    let first=brush[offsets+tile];let end=brush[offsets+tile+1u];
    if first==end {destination[output_index]=vec4<f32>(0.0);return;}
    let pixel=vec2<f32>(point);
    let a=pixel+vec2<f32>(0.25,0.25);let b=pixel+vec2<f32>(0.75,0.25);
    let c=pixel+vec2<f32>(0.25,0.75);let d=pixel+vec2<f32>(0.75,0.75);
    // Spatial grain is anchored to the stroke and shared by all dabs at each sample.
    let grain=vec4<f32>(grain_factor(a),grain_factor(b),grain_factor(c),grain_factor(d));
    var result=vec4<f32>(0.0);
    for(var item=first;item<end;item+=1u) {
        let start=dabs+brush[indices+item]*10u;
        let filtered=(tip_coverage(start,a)*grain.x+tip_coverage(start,b)*grain.y+tip_coverage(start,c)*grain.z+tip_coverage(start,d)*grain.w)*0.25;
        let alpha=scalar(start+9u)*filtered;
        let source=vec4<f32>(vec3<f32>(scalar(start+6u),scalar(start+7u),scalar(start+8u))*alpha,alpha);
        // Ordered source-over follows the original dab order retained in every CSR tile list.
        result=source+result*(1.0-alpha);
    }
    destination[output_index]=result*params.color*gradient_color(local_position(pixel+vec2<f32>(0.5)));
}
