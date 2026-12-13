// Trusted built-in kernels only. Scenes provide bounded numeric data, never shader source.
struct Stop {offset:vec4<f32>,color:vec4<f32>}
struct Parameters {
    color:vec4<f32>,dimensions:vec4<u32>,inverse_a:vec4<f32>,inverse_b:vec4<f32>,
    gradient:vec4<f32>,flags:vec4<u32>,extra:vec4<f32>,glow:vec4<f32>,
    stops:array<Stop,16>,weights:array<vec4<f32>,193>,
    seed_tick:vec4<u32>,fx:vec4<f32>,fx_flags:vec4<u32>,liquid:vec4<f32>,blobs:array<vec4<f32>,32>,
    pixel_flags:vec4<u32>,pixel_grid:vec4<i32>,pixel_policy:vec4<f32>,raster_x:vec4<i32>,raster_y:vec4<i32>,
    image_region_source:vec4<f32>,image_region_destination:vec4<f32>,image_region_anchor:vec4<f32>,
    asset_window:vec4<u32>,
}
struct PaletteEntry {linear:vec4<f32>,base_code:vec4<u32>}
@group(0) @binding(0) var coverage:texture_2d<f32>;
@group(0) @binding(1) var<storage,read_write> pixels:array<vec4<f32>>;
@group(0) @binding(2) var<storage,read_write> layer:array<vec4<f32>>;
@group(0) @binding(3) var<storage,read_write> scratch_a:array<vec4<f32>>;
@group(0) @binding(4) var<storage,read_write> scratch_b:array<vec4<f32>>;
@group(0) @binding(5) var<storage,read> asset:array<vec4<f32>>;
@group(0) @binding(6) var output:texture_storage_2d<rgba8unorm,write>;
@group(0) @binding(7) var<uniform> params:Parameters;
@group(0) @binding(8) var<storage,read> palette:array<PaletteEntry>;
@group(0) @binding(9) var<storage,read> indices:array<u32>;

fn valid(p:vec3<u32>)->bool {return p.x<params.dimensions.x&&p.y<params.dimensions.y;}
fn index(p:vec3<u32>)->u32 {return p.y*params.dimensions.x+p.x;}
fn local_position(p:vec3<u32>)->vec2<f32> {
    let point=vec2<f32>(p.xy)+vec2<f32>(0.5);
    return vec2<f32>(params.inverse_a.x*point.x+params.inverse_a.z*point.y+params.inverse_b.x,params.inverse_a.y*point.x+params.inverse_a.w*point.y+params.inverse_b.y);
}
fn axis_coverage(position:f32,extent:f32,half_width:f32)->f32 {
    if half_width<=0.0 {return select(0.0,1.0,position>=0.0&&position<extent);}
    return clamp(max(0.0,min(position+half_width,extent)-max(position-half_width,0.0))/(2.0*half_width),0.0,1.0);
}
fn asset_texel(point:vec2<u32>)->vec4<f32> {
    let address=point.y*params.dimensions.z+point.x;
    if params.pixel_flags.y!=0u {
        // Native PNG indices remain four explicitly extracted bytes per storage word.
        let selected=(indices[address/4u]>>((address%4u)*8u))&255u;
        return palette[selected].linear;
    }
    // Preserve the original filter footprint, including zero taps along the crop edge.
    let window=params.asset_window;
    if window.z!=0u {
        if any(point<window.xy)||any(point>=window.xy+window.zw) {return vec4<f32>(0.0);}
        let local=point-window.xy;
        return asset[local.y*window.z+local.x];
    }
    return asset[address];
}
fn floor_quotient(numerator:i32,denominator:i32)->i32 {
    let quotient=numerator/denominator;
    return quotient-select(0,1,numerator%denominator<0);
}
fn strict_coordinate(point:vec2<u32>,axis:vec4<i32>)->i32 {
    let numerator=(2*(i32(point[u32(axis.x)])-axis.w)+1)*axis.z;
    if axis.y>0 {return floor_quotient(numerator,2*axis.y);}
    return floor_quotient(-numerator,-2*axis.y);
}
fn image_region_position(point:vec2<u32>)->vec2<f32> {
    // Rebase in screen space before the inverse to preserve fractional pixel centers.
    let delta=vec2<f32>(point)+vec2<f32>(0.5)-params.image_region_anchor.xy;
    return vec2<f32>(params.inverse_a.x*delta.x+params.inverse_a.z*delta.y,params.inverse_a.y*delta.x+params.inverse_a.w*delta.y);
}
fn sample_image_region(local:vec2<f32>)->vec4<f32> {
    let source=params.image_region_source;let dest=params.image_region_destination;
    // An empty clipped rectangle still overwrites the shared target with transparent pixels.
    if any(dest.zw<=vec2<f32>(0.0)) {return vec4<f32>(0.0);}
    let footprint=0.5*vec2<f32>(abs(params.inverse_a.x)+abs(params.inverse_a.z),abs(params.inverse_a.y)+abs(params.inverse_a.w));
    let alpha=axis_coverage(local.x,dest.z,footprint.x)*axis_coverage(local.y,dest.w,footprint.y);
    if alpha<=0.0 {return vec4<f32>(0.0);}
    let native=vec2<f32>(params.dimensions.zw);
    let mapped=source.xy+(local/dest.zw)*source.zw;
    if params.pixel_flags.x==1u {
        let selected=vec2<u32>(clamp(floor(mapped),vec2<f32>(0.0),native-vec2<f32>(1.0)));
        return asset_texel(selected)*alpha;
    }
    // Clamp against the original image, so bilinear neighbors may lie outside the source crop.
    let position=clamp(mapped-vec2<f32>(0.5),vec2<f32>(0.0),native-vec2<f32>(1.0));
    let a=vec2<u32>(floor(position));let b=min(a+vec2<u32>(1u),params.dimensions.zw-vec2<u32>(1u));let f=fract(position);
    let top=mix(asset_texel(a),asset_texel(vec2<u32>(b.x,a.y)),f.x);
    let bottom=mix(asset_texel(vec2<u32>(a.x,b.y)),asset_texel(b),f.x);
    return mix(top,bottom,f.y)*alpha;
}
fn sample_asset(local:vec2<f32>,point:vec2<u32>)->vec4<f32> {
    if params.pixel_flags.x==2u {
        // Prepared admission proves all doubled-center arithmetic fits signed i32.
        let selected=vec2<i32>(strict_coordinate(point,params.raster_x),strict_coordinate(point,params.raster_y));
        if any(selected<vec2<i32>(0))||any(selected>=vec2<i32>(params.dimensions.zw)) {return vec4<f32>(0.0);}
        return asset_texel(vec2<u32>(selected));
    }
    let size=vec2<f32>(params.dimensions.zw);
    let footprint=0.5*vec2<f32>(abs(params.inverse_a.x)+abs(params.inverse_a.z),abs(params.inverse_a.y)+abs(params.inverse_a.w));
    let alpha=axis_coverage(local.x,params.inverse_b.z,footprint.x)*axis_coverage(local.y,params.inverse_b.w,footprint.y);
    if alpha<=0.0 {return vec4<f32>(0.0);}
    if params.pixel_flags.x==1u {
        let selected=vec2<u32>(clamp(floor(local/params.inverse_b.zw*size),vec2<f32>(0.0),size-vec2<f32>(1.0)));
        return asset_texel(selected)*alpha;
    }
    // Image texels are already linear-premultiplied; clamp edge texels and antialias geometry separately.
    var position=local/params.inverse_b.zw*size-vec2<f32>(0.5);
    if params.flags.w==4u&&all(params.inverse_b.zw==size) {
        // Native composition coordinates already use texel units. A divide/multiply
        // round trip can leak an epsilon of a neighboring row under reciprocal lowering.
        position=local-vec2<f32>(0.5);
    }
    position=clamp(position,vec2<f32>(0.0),size-vec2<f32>(1.0));
    let a=vec2<u32>(floor(position));let b=min(a+vec2<u32>(1u),params.dimensions.zw-vec2<u32>(1u));let f=fract(position);
    let top=mix(asset_texel(a),asset_texel(vec2<u32>(b.x,a.y)),f.x);
    let bottom=mix(asset_texel(vec2<u32>(a.x,b.y)),asset_texel(b),f.x);
    return mix(top,bottom,f.y)*alpha;
}
// Canvas gradients interpolate straight sRGB, while the compositor stores premultiplied linear light.
fn gradient_to_linear(color:vec4<f32>)->vec4<f32> {
    if params.flags.x!=3u {return color;}
    if color.a<=0.0 {return vec4<f32>(0.0);}
    let encoded=clamp(color.rgb,vec3<f32>(0.0),vec3<f32>(1.0));
    let linear=select(pow((encoded+vec3<f32>(0.055))/1.055,vec3<f32>(2.4)),encoded/12.92,encoded<=vec3<f32>(0.04045));
    return vec4<f32>(linear*color.a,color.a);
}
fn gradient_color(local:vec2<f32>)->vec4<f32> {
    if params.flags.x==0u {return vec4<f32>(1.0);}
    var position=0.0;
    if params.flags.x==1u||params.flags.x==3u {position=dot(local-params.gradient.xy,params.gradient.zw)*params.extra.w;}
    else {position=length(local-params.gradient.xy)*params.gradient.z;}
    if position<=params.stops[0].offset.x {return gradient_to_linear(params.stops[0].color);}
    // At equal offsets the first stop owns the boundary and the last owns its right side.
    for(var stop=1u;stop<params.flags.y;stop+=1u) {
        if position<=params.stops[stop].offset.x {
            let first_stop=params.stops[stop-1u];let second_stop=params.stops[stop];
            return gradient_to_linear(mix(first_stop.color,second_stop.color,(position-first_stop.offset.x)/(second_stop.offset.x-first_stop.offset.x)));
        }
    }
    return gradient_to_linear(params.stops[params.flags.y-1u].color);
}
fn paint_pixel(p:vec3<u32>)->vec4<f32> {
    if params.flags.w==2u {return vec4<f32>(0.0);}
    var local=local_position(p);var content=vec4<f32>(0.0);
    if params.flags.w==1u||params.flags.w==4u {content=sample_asset(local,p.xy);}
    else if params.flags.w==5u {local=image_region_position(p.xy);content=sample_image_region(local);}
    else if params.flags.w==3u {content=vec4<f32>(liquid_coverage(p));}
    else {content=vec4<f32>(textureLoad(coverage,vec2<i32>(p.xy),0).a);}
    if content.a<=0.0 {return vec4<f32>(0.0);}
    return content*params.color*gradient_color(local);
}

// Root-only passes reuse four liquid vectors for disjoint windows.
// Keep absolute coordinates for Bayer ranks and discard padded lanes.
fn damage_pixel(local:vec3u)->vec3u {
    var region=vec4u(params.blobs[0]);
    if region.z==0u {return local;}
    var xy=local.xy;
    if xy.y>=region.w {
        xy.y-=region.w;
        region=vec4u(params.blobs[1]);
        if xy.y>=region.w {
            xy.y-=region.w;
            region=vec4u(params.blobs[2]);
            if xy.y>=region.w {
                xy.y-=region.w;
                region=vec4u(params.blobs[3]);
            }
        }
    }
    if any(xy>=region.zw) {return vec3u(params.dimensions.xy,0u);}
    return vec3u(xy+region.xy,0u);
}
@compute @workgroup_size(8,8)
fn restore_region(@builtin(global_invocation_id) p:vec3<u32>) {
    let q=damage_pixel(p);
    if !valid(q) {return;}
    if params.flags.w!=0u {pixels[index(q)]=scratch_b[index(q)];}
    else {pixels[index(q)]=params.color;}
}
@compute @workgroup_size(8,8)
fn clear(@builtin(global_invocation_id) p:vec3<u32>) {if valid(p) {pixels[index(p)]=params.color;}}
// These passes bind the separate root exposure plane in the scratch_b slot only for this dispatch.
// Ordinary sample filters keep their own scratch_b; no sample surface or encoded byte is accumulated.
@compute @workgroup_size(8,8)
fn temporal_add(@builtin(global_invocation_id) p:vec3<u32>) {
    if !valid(p) { return; }
    let i=index(p);
    let sample=pixels[i];
    var sum=vec4<f32>(0.0);
    if params.color.z==0.0 { sum=scratch_b[i]; }
    // A multiplication here would change rounding on held shutter samples.
    for (var n=0u; n<u32(params.color.y); n+=1u) { sum+=sample; }
    if params.color.w!=0.0 { pixels[i]=sum*params.color.x; }
    else { scratch_b[i]=sum; }
}
@compute @workgroup_size(8,8)
fn clear_layer(@builtin(global_invocation_id) p:vec3<u32>) {if valid(p) {layer[index(p)]=vec4<f32>(0.0);}}
@compute @workgroup_size(8,8)
fn paint_over(@builtin(global_invocation_id) p:vec3<u32>) {
    if !valid(p) {return;}
    let src=paint_pixel(p)*params.extra.z;
    pixels[index(p)]=src+pixels[index(p)]*(1.0-src.a);
}
// Keep sampling and gradient evaluation in absolute destination coordinates.
@compute @workgroup_size(8,8)
fn paint_over_region(@builtin(global_invocation_id) p:vec3<u32>) {
    if any(p.xy>=vec2u(params.raster_x.zw)) {return;}
    let q=vec3u(p.xy+vec2u(params.raster_x.xy),0u);
    let src=paint_pixel(q)*params.extra.z;
    pixels[index(q)]=src+pixels[index(q)]*(1.0-src.a);
}
// A mixed coverage pixel still needs the complete lower page. Skip only
// exactly opaque foreground pixels. Admission requires unit page opacity.
@compute @workgroup_size(8,8)
fn visible_pages(@builtin(global_invocation_id) p:vec3u) {
    let i=index(p);
    var front=vec4f(0.0);
    if valid(p) {
        front=layer[i];
        if front.a!=1.0 {
            let src=paint_pixel(p)*params.extra.z;
            pixels[i]=src+pixels[i]*(1.0-src.a);
        }
    }
    // Preserve the f32 storage boundary between blends. Even padding lanes
    // in the last workgroup must participate in this barrier.
    storageBarrier();
    if valid(p) {
        if front.a==1.0 {pixels[i]=front;}
        else if any(front!=vec4f(0.0)) {pixels[i]=front+pixels[i]*(1.0-front.a);}
    }
}
// Each active lane reads exactly one row of cached coverage or fills it.
// Opacity stays outside the cache so a fade retains all shutter samples.
fn blend_strip(p:vec3<u32>,save:bool){
    if p.x>=params.dimensions.x || p.y>=u32(params.raster_x.w) {return;}
    let q=vec3<u32>(p.x,p.y+u32(params.raster_x.y),0u);
    let i=index(q);
    var cov:f32;
    if save {
        cov=textureLoad(coverage,vec2<i32>(q.xy),0).a;
        scratch_a[i]=vec4<f32>(cov);
    }else{cov=scratch_a[i].x;}
    if cov>0.0 {
        let src=(vec4<f32>(cov)*params.color)*params.extra.z;
        pixels[i]=src+pixels[i]*(1.0-src.a);
    }
}
@compute @workgroup_size(8,8)
fn blend_save_text(@builtin(global_invocation_id) p:vec3<u32>) {blend_strip(p,true);}
@compute @workgroup_size(8,8)
fn blend_saved_text(@builtin(global_invocation_id) p:vec3<u32>) {blend_strip(p,false);}
@compute @workgroup_size(8,8)
fn paint(@builtin(global_invocation_id) p:vec3<u32>) {if valid(p) {layer[index(p)]=paint_pixel(p);}}
// Preserve the full paint pass's rounding before applying layer opacity.
// Write transparent texels too, as the staging layer can contain earlier ink.
@compute @workgroup_size(8,8)
fn paint_coverage_region(@builtin(global_invocation_id) local:vec3u) {
    if any(local.xy>=vec2u(params.raster_x.zw)) {return;}
    let q=local+vec3u(vec2u(params.raster_x.xy),0u);
    layer[index(q)]=paint_pixel(q);
}
@compute @workgroup_size(8,8)
fn paint_text_cluster(@builtin(global_invocation_id) p:vec3<u32>) {
    let bw=select(u32(params.raster_x.z),params.dimensions.x,params.raster_x.z<=0);
    let bh=select(u32(params.raster_x.w),params.dimensions.y,params.raster_x.w<=0);
    if p.x>=bw||p.y>=bh {return;}
    let q=vec3<u32>(p.x+u32(max(params.raster_x.x,0)),p.y+u32(max(params.raster_x.y,0)),0u);
    if !valid(q)||params.flags.w==2u {return;}
    // Glyphs start at texture zero. Flat paths retain the device-space origin.
    let cov=textureLoad(coverage,vec2<i32>(p.xy)+params.raster_y.xy,0).a;
    if cov<=0.0 {return;}
    let local=local_position(q);
    let source=vec4<f32>(cov)*params.color*gradient_color(local);
    layer[index(q)]=source+layer[index(q)]*(1.0-source.a);
}
@compute @workgroup_size(8,8)
fn paint_mask(@builtin(global_invocation_id) p:vec3<u32>) {if valid(p) {scratch_a[index(p)]=paint_pixel(p);}}
fn mask_weight(coverage_alpha:f32)->f32 {
    let a=clamp(coverage_alpha*params.extra.x,0.0,1.0);
    return select(a,1.0-a,params.extra.y>0.5);
}
// Evaluate visibility only after all neighborhood effects have completed.
// Preserve the two distinct opacity multiplications at translucent edges.
fn visible_over(i:u32,source:vec4f) {
    // An opaque filtered pixel replaces the destination without loading it.
    // Compare all four channels to retain additive HDR at zero alpha.
    if source.a==1.0 {pixels[i]=source;}
    else if any(source!=vec4f(0.0)) {pixels[i]=source+pixels[i]*(1.0-source.a);}
}
fn masked_over(i:u32,weight:f32) {
    if weight==0.0 || params.extra.z==0.0 {return;}
    visible_over(i,(layer[i]*weight)*params.extra.z);
}
@compute @workgroup_size(8,8)
fn paint_mask_over(@builtin(global_invocation_id) p:vec3u) {
    if valid(p) {masked_over(index(p),mask_weight(paint_pixel(p).a));}
}
@compute @workgroup_size(8,8)
fn stored_mask_over(@builtin(global_invocation_id) p:vec3u) {
    if valid(p) {masked_over(index(p),mask_weight(scratch_a[index(p)].a));}
}
@compute @workgroup_size(8,8)
fn paint_mask_layer(@builtin(global_invocation_id) p:vec3u) {
    if valid(p) {layer[index(p)]*=mask_weight(paint_pixel(p).a);}
}

fn horizontal_at(p:vec3u) {
    if !valid(p) {return;}var result=vec4<f32>(0.0);let radius=i32(params.flags.z);
    for(var offset=-radius;offset<=radius;offset+=1) {
        let x=i32(p.x)+offset;
        if x>=0&&x<i32(params.dimensions.x) {result+=layer[p.y*params.dimensions.x+u32(x)]*params.weights[u32(abs(offset))].x;}
    }
    scratch_a[index(p)]=result;
}
@compute @workgroup_size(8,8)
fn blur_horizontal(@builtin(global_invocation_id) p:vec3u) {horizontal_at(p);}
@compute @workgroup_size(8,8)
fn horizontal_region(@builtin(global_invocation_id) local:vec3u) {
    if any(local.xy>=vec2u(params.raster_x.zw)) {return;}
    horizontal_at(local+vec3u(vec2u(params.raster_x.xy),0u));
}
fn vertical_result(p:vec3u)->vec4f {
    var result=vec4<f32>(0.0);let radius=i32(params.flags.z);
    for(var offset=-radius;offset<=radius;offset+=1) {
        let y=i32(p.y)+offset;
        if y>=0&&y<i32(params.dimensions.y) {result+=scratch_a[u32(y)*params.dimensions.x+p.x]*params.weights[u32(abs(offset))].x;}
    }
    return result;
}
@compute @workgroup_size(8,8)
fn blur_vertical(@builtin(global_invocation_id) p:vec3u) {
    if valid(p) {scratch_b[index(p)]=vertical_result(p);}
}
// Horizontal filtering has consumed the source. The vertical pass can
// replace it directly since every read comes from the other allocation.
@compute @workgroup_size(8,8)
fn blur_to_layer(@builtin(global_invocation_id) p:vec3u) {
    if valid(p) {layer[index(p)]=vertical_result(p);}
}
@compute @workgroup_size(8,8)
fn blur_commit(@builtin(global_invocation_id) p:vec3<u32>) {if valid(p) {layer[index(p)]=scratch_b[index(p)];}}
fn apply_glow(p:vec3u,coverage:f32) {
    let source=layer[index(p)];
    let alpha=clamp(coverage*params.glow.a*params.extra.w,0.0,1.0);var behind=vec4<f32>(0.0);
    if params.glow.a>0.0 {behind=vec4<f32>(params.glow.rgb/params.glow.a*alpha,alpha);}
    layer[index(p)]=source+behind*(1.0-source.a);
}
@compute @workgroup_size(8,8)
fn glow(@builtin(global_invocation_id) p:vec3u) {
    if valid(p) {apply_glow(p,scratch_b[index(p)].a);}
}
// Neighbours come from scratch_a. Only this invocation reads the original centre.
@compute @workgroup_size(8,8)
fn glow_to_layer(@builtin(global_invocation_id) p:vec3u) {
    if valid(p) {apply_glow(p,vertical_result(p).a);}
}
@compute @workgroup_size(8,8)
fn apply_mask(@builtin(global_invocation_id) p:vec3<u32>) {
    if !valid(p) {return;}let alpha=clamp(scratch_a[index(p)].a*params.extra.x,0.0,1.0);
    layer[index(p)]*=select(alpha,1.0-alpha,params.extra.y>0.5);
}
fn composite_at(p:vec3u) {
    // Preserve the original expression for fractional layers. An early-out
    // on the scaled alpha changes Metal rounding near byte boundaries.
    if !valid(p) {return;}let source=layer[index(p)]*params.extra.z;
    pixels[index(p)]=source+pixels[index(p)]*(1.0-source.a);
}
@compute @workgroup_size(8,8)
fn composite(@builtin(global_invocation_id) p:vec3u) {composite_at(p);}
@compute @workgroup_size(8,8)
fn vertical_region(@builtin(global_invocation_id) local:vec3u) {
    if any(local.xy>=vec2u(params.raster_x.zw)) {return;}
    let p=local+vec3u(vec2u(params.raster_x.xy),0u);
    let filtered=vertical_result(p);
    if params.flags.w==1u {apply_glow(p,filtered.a);}
    else {layer[index(p)]=filtered;}
}
@compute @workgroup_size(8,8)
fn composite_region(@builtin(global_invocation_id) local:vec3u) {
    if any(local.xy>=vec2u(params.raster_x.zw)) {return;}
    composite_at(local+vec3u(vec2u(params.raster_x.xy),0u));
}
fn srgb(value:vec3<f32>)->vec3<f32> {
    let linear=clamp(value,vec3<f32>(0.0),vec3<f32>(1.0));
    return select(1.055*pow(linear,vec3<f32>(1.0/2.4))-0.055,12.92*linear,linear<=vec3<f32>(0.0031308));
}
fn store_encoded(point:vec2<i32>,encoded:vec4<f32>) {
    textureStore(output,point,encoded);
}
fn store_palette_code(point:vec2<i32>,code:vec4<u32>) {
    textureStore(output,point,vec4<f32>(code)/255.0);
}

// Exact represented-f32 half-up rounding uses bounded two-word integer math.
fn palette_linear_q15(value:f32)->u32 {
    let bits=bitcast<u32>(value);let exponent=(bits>>23u)&255u;
    if exponent==255u {return 0u;}
    if (bits&0x80000000u)!=0u||exponent<=110u {return 0u;}
    if bits>=0x3f800000u {return 32767u;}
    let mantissa=(bits&0x007fffffu)|0x00800000u;
    let low_part=(mantissa&65535u)*32767u;let high_part=(mantissa>>16u)*32767u;
    var low=low_part+(high_part<<16u);var high=(high_part>>16u)+select(0u,1u,low<low_part);
    let shift=150u-exponent;
    if shift-1u<32u {let rounded=low+(1u<<(shift-1u));high+=select(0u,1u,rounded<low);low=rounded;}
    else {high+=1u<<(shift-33u);}
    if shift<32u {return (low>>shift)|(high<<(32u-shift));}
    if shift==32u {return high;}
    return high>>(shift-32u);
}
fn palette_rgb15_distance(a:vec3<u32>,b:vec3<u32>)->u32 {
    let delta=vec3<i32>(a)-vec3<i32>(b);
    // Each square fits i32, while their sum requires the unsigned accumulator.
    return u32(delta.x*delta.x)+u32(delta.y*delta.y)+u32(delta.z*delta.z);
}
fn palette_nearest(source:vec4<f32>)->u32 {
    let straight=source.rgb/source.a;
    let query=vec3<u32>(palette_linear_q15(straight.r),palette_linear_q15(straight.g),palette_linear_q15(straight.b));
    var best=0u;var distance=0xffffffffu;
    for(var candidate=0u;candidate<params.pixel_flags.z;candidate+=1u) {
        let current=palette_rgb15_distance(query,palette[candidate].base_code.xyz);
        if current<distance {best=candidate;distance=current;}
    }
    return best;
}
fn palette_color(source:vec4<f32>)->vec4<f32> {
    if source.a<=0.0||(params.pixel_flags.w!=0u&&source.a<params.pixel_policy.x) {return vec4<f32>(0.0);}
    let selected=palette[palette_nearest(source)].linear;
    let alpha=select(source.a,1.0,params.pixel_flags.w!=0u);
    return vec4<f32>(selected.rgb*alpha,alpha);
}
fn grid_position(point:vec2<u32>)->vec2<i32> {
    let cell=params.pixel_grid.xy;let origin=params.pixel_grid.zw;let position=vec2<i32>(point);
    return origin+vec2<i32>(floor_quotient(position.x-origin.x,cell.x),floor_quotient(position.y-origin.y,cell.y))*cell+cell/2;
}
fn grid_bounded(point:vec2<u32>)->vec2<i32> {
    var selected=grid_position(point);
    if params.pixel_policy.w!=0.0 {selected=clamp(selected,vec2<i32>(0),vec2<i32>(params.dimensions.xy)-vec2<i32>(1));}
    return selected;
}
@compute @workgroup_size(8,8)
fn pixel_grid(@builtin(global_invocation_id) p:vec3<u32>) {
    if !valid(p) {return;}
    let selected=grid_bounded(p.xy);
    if any(selected<vec2<i32>(0))||any(selected>=vec2<i32>(params.dimensions.xy)) {layer[index(p)]=vec4<f32>(0.0);return;}
    layer[index(p)]=scratch_a[u32(selected.y)*params.dimensions.x+u32(selected.x)];
}
@compute @workgroup_size(8,8)
fn palette_quantize(@builtin(global_invocation_id) p:vec3<u32>) {
    if valid(p) {layer[index(p)]=palette_color(layer[index(p)]);}
}
@compute @workgroup_size(8,8)
fn alpha_outline(@builtin(global_invocation_id) p:vec3<u32>) {
    if !valid(p) {return;}
    let source=scratch_a[index(p)];let foreground=source.a>=params.pixel_policy.x;
    var dilation=false;var erosion=true;let radius=i32(params.pixel_policy.y);
    for(var y=-radius;y<=radius;y+=1) {
        for(var x=-radius;x<=radius;x+=1) {
            if x*x+y*y>radius*radius {continue;}
            let point=vec2<i32>(p.xy)+vec2<i32>(x,y);var covered=false;
            if all(point>=vec2<i32>(0))&&all(point<vec2<i32>(params.dimensions.xy)) {
                covered=scratch_a[u32(point.y)*params.dimensions.x+u32(point.x)].a>=params.pixel_policy.x;
            }
            dilation=dilation||covered;erosion=erosion&&covered;
        }
    }
    var result=source;
    if params.pixel_policy.z!=0.0&&foreground&&!erosion {
        // Inside is alpha-preserving tint, with premultiplied outline RGB.
        result=vec4<f32>(source.rgb*(1.0-params.glow.a)+params.glow.rgb*source.a,source.a);
    }
    if params.pixel_policy.z!=1.0&&dilation&&!foreground {
        result+=params.glow*(1.0-source.a);
    }
    layer[index(p)]=result;
}
@compute @workgroup_size(8,8)
fn owner_pixel_canvas(@builtin(global_invocation_id) p:vec3<u32>) {
    if !valid(p) {return;}
    let selected=grid_bounded(p.xy);
    pixels[index(p)]=palette_color(scratch_a[u32(selected.y)*params.dimensions.x+u32(selected.x)]);
}
@compute @workgroup_size(8,8)
fn pixel_canvas_resolve(@builtin(global_invocation_id) p:vec3<u32>) {
    if !valid(p) {return;}
    let selected=grid_bounded(p.xy);let source=pixels[u32(selected.y)*params.dimensions.x+u32(selected.x)];
    var code=vec4<u32>(0u);
    if source.a>0.0&&source.a>=params.pixel_policy.x {
        let packed=palette[palette_nearest(source)].base_code.w;
        code=vec4<u32>(packed&255u,(packed>>8u)&255u,(packed>>16u)&255u,(packed>>24u)&255u);
    }
    // The dedicated integer module stores these codes without a normalized-float roundtrip.
    store_palette_code(vec2<i32>(p.xy),code);
}
@compute @workgroup_size(8,8)
fn encode(@builtin(global_invocation_id) local:vec3<u32>) {
    // Bayer ranks and accumulator addresses are in absolute output coordinates.
    let p = damage_pixel(local);
    if !valid(p) {return;}let color=pixels[index(p)];var straight=vec3<f32>(0.0);
    if color.a>0.0 {straight=color.rgb/color.a;}
    var encoded=vec4<f32>(srgb(straight),color.a);
    if params.fx_flags.w!=0u {
        // Root quantization is explicit; float child surfaces never cross this boundary.
        let ranks=array<u32,64>(0u,32u,8u,40u,2u,34u,10u,42u,48u,16u,56u,24u,50u,18u,58u,26u,12u,44u,4u,36u,14u,46u,6u,38u,60u,28u,52u,20u,62u,30u,54u,22u,3u,35u,11u,43u,1u,33u,9u,41u,51u,19u,59u,27u,49u,17u,57u,25u,15u,47u,7u,39u,13u,45u,5u,37u,63u,31u,55u,23u,61u,29u,53u,21u);
        let threshold=(f32(ranks[(p.y%8u)*8u+p.x%8u])+0.5)/64.0;
        let alpha=floor(clamp(color.a,0.0,1.0)*255.0+0.5);
        var rgb=clamp(floor(encoded.rgb*255.0+vec3<f32>(threshold)),vec3<f32>(0.0),vec3<f32>(255.0));
        if alpha==0.0 {rgb=vec3<f32>(0.0);}
        encoded=vec4<f32>(rgb,alpha)/255.0;
    }
    store_encoded(vec2<i32>(p.xy),encoded);
}

// Stable integer folding is shared with the CPU reference, including both u64 halves.
fn avalanche(value:u32)->u32 {
    var h=value;h^=h>>16u;h*=0x7feb352du;h^=h>>15u;h*=0x846ca68bu;return h^(h>>16u);
}
fn field_noise(x:u32,y:u32,channel:u32)->f32 {
    var h=0x6d2b79f5u;
    h=avalanche(h^params.seed_tick.x);h=avalanche(h^params.seed_tick.y);
    h=avalanche(h^params.seed_tick.z);h=avalanche(h^params.seed_tick.w);
    h=avalanche(h^x);h=avalanche(h^y);h=avalanche(h^channel);
    return f32(h>>8u)*(1.0/16777215.0)-0.5;
}
fn field_displacement(point:vec2<f32>)->vec2<f32> {
    let q=point/params.fx.z;let base=vec2<u32>(floor(q));let f=q-floor(q);let t=f*f*(vec2<f32>(3.0)-2.0*f);
    var result=vec2<f32>(0.0);
    for(var c=0u;c<2u;c+=1u) {
        let a=field_noise(base.x,base.y,c)*2.0;let b=field_noise(base.x+1u,base.y,c)*2.0;
        let d=field_noise(base.x,base.y+1u,c)*2.0;let e=field_noise(base.x+1u,base.y+1u,c)*2.0;
        let top=a+(b-a)*t.x;let bottom=d+(e-d)*t.x;result[c]=top+(bottom-top)*t.y;
    }
    return result;
}
fn sample_scratch(point:vec2<f32>,slot:u32)->vec4<f32> {
    var q=point-vec2<f32>(0.5);
    if params.fx_flags.y!=0u {q=clamp(q,vec2<f32>(0.0),vec2<f32>(params.dimensions.xy)-vec2<f32>(1.0));}
    let base=vec2<i32>(floor(q));let f=q-floor(q);var result=vec4<f32>(0.0);
    for(var dx=0;dx<2;dx+=1) {
        let wx=select(1.0-f.x,f.x,dx==1);
        for(var dy=0;dy<2;dy+=1) {
            let wy=select(1.0-f.y,f.y,dy==1);let p=base+vec2<i32>(dx,dy);
            if all(p>=vec2<i32>(0))&&all(p<vec2<i32>(params.dimensions.xy)) {
                let i=u32(p.y)*params.dimensions.x+u32(p.x);var sample=vec4<f32>(0.0);
                if slot==0u {sample=scratch_a[i];} else {sample=scratch_b[i];}
                result+=sample*wx*wy;
            }
        }
    }
    return result;
}
fn liquid_blob_distance(point:vec2<f32>,blob:vec4<f32>)->f32 {
    let delta=point-blob.xy;let scale=max(abs(delta.x),abs(delta.y));
    if scale==0.0 {return -blob.z;}
    if !finite_value(scale) {return 3.4028234663852886e38;}
    let unit=delta/scale;
    return scale*sqrt(unit.x*unit.x+unit.y*unit.y)-blob.z;
}
fn finite_value(value:f32)->bool {return (bitcast<u32>(value)&0x7f800000u)!=0x7f800000u;}
fn liquid_distance(point:vec2<f32>)->f32 {
    // Large valid inverses can overflow a local point; that sample is outside the bounded field.
    if !finite_value(point.x)||!finite_value(point.y)||any(abs(point)>vec2<f32>(params.liquid.z)) {return 3.4028234663852886e38;}
    var distance=liquid_blob_distance(point,params.blobs[0]);
    for(var i=1u;i<params.fx_flags.z;i+=1u) {
        let current=liquid_blob_distance(point,params.blobs[i]);
        if !finite_value(distance)||!finite_value(current) {distance=min(distance,current);continue;}
        var h=0.0;if params.liquid.x>0.0 {h=max(params.liquid.x-abs(distance-current),0.0)/params.liquid.x;}
        distance=min(distance,current)-h*h*params.liquid.x*0.25;
    }
    return distance;
}
fn liquid_coverage(p:vec3<u32>)->f32 {
    var result=0.0;
    for(var dy=0u;dy<2u;dy+=1u) {for(var dx=0u;dx<2u;dx+=1u) {
        let point=vec2<f32>(p.xy)+vec2<f32>(0.25+0.5*f32(dx),0.25+0.5*f32(dy));
        let local=vec2<f32>(params.inverse_a.x*point.x+params.inverse_a.z*point.y+params.inverse_b.x,params.inverse_a.y*point.x+params.inverse_a.w*point.y+params.inverse_b.y);
        let d=liquid_distance(local);
        if params.liquid.y>0.0 {result+=clamp(0.5-d/params.liquid.y,0.0,1.0);} else {result+=select(0.0,1.0,d<=0.0);}
    }}
    return result*0.25;
}
@compute @workgroup_size(8,8)
fn copy_layer_a(@builtin(global_invocation_id) p:vec3<u32>) {if valid(p) {scratch_a[index(p)]=layer[index(p)];}}
@compute @workgroup_size(8,8)
fn copy_layer_b(@builtin(global_invocation_id) p:vec3<u32>) {if valid(p) {scratch_b[index(p)]=layer[index(p)];}}
@compute @workgroup_size(8,8)
fn snapshot_backdrop(@builtin(global_invocation_id) p:vec3<u32>) {if valid(p) {scratch_a[index(p)]=pixels[index(p)];}}
@compute @workgroup_size(8,8)
fn scratch_blur_horizontal(@builtin(global_invocation_id) p:vec3<u32>) {
    if !valid(p) {return;}var result=vec4<f32>(0.0);let radius=i32(params.flags.z);
    for(var offset=-radius;offset<=radius;offset+=1) {let x=i32(p.x)+offset;
        if x>=0&&x<i32(params.dimensions.x) {result+=scratch_a[p.y*params.dimensions.x+u32(x)]*params.weights[u32(abs(offset))].x;}}
    scratch_b[index(p)]=result;
}
@compute @workgroup_size(8,8)
fn scratch_blur_vertical(@builtin(global_invocation_id) p:vec3<u32>) {
    if !valid(p) {return;}var result=vec4<f32>(0.0);let radius=i32(params.flags.z);
    for(var offset=-radius;offset<=radius;offset+=1) {let y=i32(p.y)+offset;
        if y>=0&&y<i32(params.dimensions.y) {result+=scratch_b[u32(y)*params.dimensions.x+p.x]*params.weights[u32(abs(offset))].x;}}
    scratch_a[index(p)]=result;
}
@compute @workgroup_size(8,8)
fn drop_shadow(@builtin(global_invocation_id) p:vec3<u32>) {
    if !valid(p) {return;}let source=layer[index(p)];
    let alpha=sample_scratch(vec2<f32>(p.xy)+vec2<f32>(0.5)-params.fx.xy,1u).a;
    let behind=params.glow*alpha;layer[index(p)]=source+behind*(1.0-source.a);
}
@compute @workgroup_size(8,8)
fn bloom_extract(@builtin(global_invocation_id) p:vec3<u32>) {
    if !valid(p) {return;}let source=layer[index(p)];var weight=0.0;
    if source.a>0.0 {
        let luma=(source.r*0.2126+source.g*0.7152+source.b*0.0722)/source.a;
        if params.fx.y>0.0 {let u=clamp((luma-params.fx.x+params.fx.y)/(2.0*params.fx.y),0.0,1.0);weight=u*u*(3.0-2.0*u);}
        else {weight=select(0.0,1.0,luma>=params.fx.x);}
    }
    scratch_a[index(p)]=source*weight;
}
@compute @workgroup_size(8,8)
fn bloom_composite(@builtin(global_invocation_id) p:vec3<u32>) {
    if !valid(p) {return;}let source=layer[index(p)];let halo=scratch_a[index(p)]*params.fx.z;
    let alpha=source.a+clamp(halo.a,0.0,1.0)*(1.0-source.a);
    let cap=select(alpha,64.0*alpha,params.fx.w>0.5);
    layer[index(p)]=vec4<f32>(min(source.rgb+halo.rgb,vec3<f32>(cap)),alpha);
}
@compute @workgroup_size(8,8)
fn grain(@builtin(global_invocation_id) p:vec3<u32>) {
    if !valid(p) {return;}let source=layer[index(p)];var result=vec4<f32>(0.0);
    if source.a>0.0 {
        for(var c=0u;c<3u;c+=1u) {let channel=select(0u,c,params.fx_flags.x!=0u);result[c]=clamp(source[c]/source.a+params.fx.x*field_noise(p.x,p.y,channel),0.0,1.0)*source.a;}
        result.a=source.a;
    }
    layer[index(p)]=result;
}
@compute @workgroup_size(8,8)
fn displacement(@builtin(global_invocation_id) p:vec3<u32>) {
    if !valid(p) {return;}let point=vec2<f32>(p.xy)+vec2<f32>(0.5);
    layer[index(p)]=sample_scratch(point+params.fx.xy*field_displacement(point),0u);
}
@compute @workgroup_size(8,8)
fn backdrop_composite(@builtin(global_invocation_id) p:vec3<u32>) {
    if !valid(p) {return;}
    let mask=clamp(layer[index(p)].a*params.extra.z,0.0,1.0);
    if mask==0.0 {return;}
    var point=vec2<f32>(p.xy)+vec2<f32>(0.5);
    if any(params.fx.xy!=vec2<f32>(0.0)) {point+=params.fx.xy*field_displacement(point);}
    let background=sample_scratch(point,0u);let filtered=params.glow+background*(1.0-params.glow.a);
    pixels[index(p)]=pixels[index(p)]*(1.0-mask)+filtered*mask;
}
