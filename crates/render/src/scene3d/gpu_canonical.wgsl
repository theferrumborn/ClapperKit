// Trusted triangle shading. CPU preparation supplies only clipped geometry and descriptors.
struct Light3d {
    direction_intensity: vec4<f32>,
    rgb: vec4<f32>,
};
struct Emitter3d {
    position_kind: vec4<f32>,
    range_cone: vec4<f32>,
};
struct Globals3d {
    info: vec4<u32>,
    ambient: vec4<f32>,
    shadow: vec4<f32>,
    lights: array<Light3d, 8>,
    env_mean: vec4<f32>,
    env_x: vec4<f32>,
    env_y: vec4<f32>,
    env_z: vec4<f32>,
    emitters: array<Emitter3d, 8>,
    env_world_x: vec4<f32>,
    env_world_y: vec4<f32>,
    env_world_z: vec4<f32>,
};
struct Material3d {
    base: vec4<f32>,
    specular_shininess: vec4<f32>,
    settings: vec4<f32>,
    reserved: vec4<f32>,
    lens_offset: vec4<f32>,
    style: vec4<f32>,
    optics: vec4<f32>,
};
@group(0) @binding(0) var<uniform> globals: Globals3d;
@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var<storage, read> environment_data: array<vec4<f32>>;
@group(1) @binding(0) var<uniform> material: Material3d;

// Opt-in production raster setup consumer. CPU uploads geometry metadata, never pixels.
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
fn edge(a:vec2<u32>, b:vec2<u32>, delta:vec4<u32>, x:vec2<u32>, y:vec2<u32>)->vec2<u32> {
    return minus(fmul(vec4<u32>(delta.xy, minus(y,b))), fmul(vec4<u32>(delta.zw, minus(x,a))));
}
// The first 17 words carry setup. Unlit scenes retain only the 12 color
// attribute bits; lit scenes retain all 42 source attribute bit patterns.
struct CanonicalTriangle3d { base:u32 }
@group(1) @binding(1) var<storage,read> canonical_words: array<vec2<u32>>;
fn triangle_base(index:u32)->u32 {
    return 1u+index*canonical_words[0].x;
}
fn triangle_word(triangle:CanonicalTriangle3d,index:u32)->vec2<u32> {
    return canonical_words[triangle.base+index];
}
struct CanonicalCarrier3d {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) triangle: u32,
    @location(1) @interpolate(flat) edge0: vec4<u32>,
    @location(2) @interpolate(flat) edge1: vec4<u32>,
    @location(3) @interpolate(flat) edge2: vec4<u32>,
};
fn band_endpoint(fields:array<u32,6>, index:u32)->u32 {
    // Each carrier word has 19 payload bits above its 13-bit coordinate.
    // An endpoint spans at most two words, so unpack it without a per-bit loop.
    let offset=index*13u;
    let word=offset/19u;
    let shift=offset%19u;
    var value=fields[word]>>(13u+shift);
    if shift>6u {
        value|=(fields[word+1u]>>13u)<<(19u-shift);
    }
    return value&8191u;
}
@vertex
fn vertex_mesh(@builtin(vertex_index) v:u32, @builtin(instance_index) t:u32)->CanonicalCarrier3d {
    let triangle=CanonicalTriangle3d(triangle_base(t));
    let info=triangle_word(triangle,13u);
    if (info.y&1u)==0u {
        // Inactive descriptors can be issued with either six or 24 vertices.
        // Return before indexing the six-corner array for the latter case.
        var inactive:CanonicalCarrier3d;
        inactive.position=vec4<f32>(-2.0,-2.0,0.0,1.0);
        inactive.triangle=t;
        return inactive;
    }
    let encoded_extent=triangle_word(triangle,14u);
    let encoded_low=triangle_word(triangle,15u);
    let encoded_high=triangle_word(triangle,16u);
    var extent=encoded_extent&vec2<u32>(8191u);
    var low=encoded_low&vec2<u32>(8191u);
    var high=encoded_high&vec2<u32>(8191u);
    var corner=v;
    if (info.y&4u)!=0u {
        let fields=array<u32,6>(encoded_extent.x,encoded_extent.y,encoded_low.x,encoded_low.y,encoded_high.x,encoded_high.y);
        let band=v/6u;
        corner=v%6u;
        let original_y=low.y;
        let height=high.y-low.y;
        low.y=original_y+height*band/4u;
        high.y=original_y+height*(band+1u)/4u;
        low.x=band_endpoint(fields,band*2u);
        high.x=band_endpoint(fields,band*2u+1u);
    }
    // Integer box boundaries remain at least half a pixel outside admitted sample centers.
    var corners=array<vec2<u32>,6>(low,vec2<u32>(high.x,low.y),high,low,high,vec2<u32>(low.x,high.y));
    let p=vec2<f32>(corners[corner])/vec2<f32>(extent);
    var result:CanonicalCarrier3d;
    result.position=vec4<f32>(2.0*p.x-1.0,1.0-2.0*p.y,0.0,1.0);
    result.triangle=t;
    // Each carrier vertex computes the same exact emulated binary64 deltas;
    // flat interpolation carries their bits unchanged to candidate pixels.
    let x0=triangle_word(triangle,0u); let y0=triangle_word(triangle,1u);
    let x1=triangle_word(triangle,2u); let y1=triangle_word(triangle,3u);
    let x2=triangle_word(triangle,4u); let y2=triangle_word(triangle,5u);
    result.edge0=vec4<u32>(minus(x2,x1),minus(y2,y1));
    result.edge1=vec4<u32>(minus(x0,x2),minus(y0,y2));
    result.edge2=vec4<u32>(minus(x1,x0),minus(y1,y0));
    return result;
}
fn zero64(a:vec2<u32>)->bool { return (a.x|(a.y&0x7fffffffu))==0u; }
fn negative64(a:vec2<u32>)->bool { return !zero64(a)&&(a.y&0x80000000u)!=0u; }
fn center64(value:u32)->vec2<u32> {
    // Native viewports are <=4096, so the exact half-integer fits wholly in the high word.
    let n=value*2u+1u;
    let exponent=31u-countLeadingZeros(n);
    return vec2<u32>(0u,((n<<(20u-exponent))&0xfffffu)|((exponent+1022u)<<20u));
}
struct CanonicalSample3d {
    depth:f32,
    front:bool,
    attributes:array<f32,14>,
};
fn canonical_sample(input:CanonicalCarrier3d, shadow_only:bool, has_lights:bool, needs_shadow:bool)->CanonicalSample3d {
    let triangle=CanonicalTriangle3d(triangle_base(input.triangle));
    let low=triangle_word(triangle,15u)&vec2<u32>(8191u); let high=triangle_word(triangle,16u)&vec2<u32>(8191u);
    let pixel=vec2<u32>(input.position.xy);
    if pixel.x<low.x||pixel.x>=high.x||pixel.y<low.y||pixel.y>=high.y { discard; }
    let x=center64(pixel.x); let y=center64(pixel.y);
    let e0=edge(triangle_word(triangle,2u),triangle_word(triangle,3u),input.edge0,x,y);
    let e1=edge(triangle_word(triangle,4u),triangle_word(triangle,5u),input.edge1,x,y);
    let e2=edge(triangle_word(triangle,0u),triangle_word(triangle,1u),input.edge2,x,y);
    let mask=triangle_word(triangle,13u).x;
    if negative64(e0)||(zero64(e0)&&(mask&1u)==0u)||
       negative64(e1)||(zero64(e1)&&(mask&2u)==0u)||
       negative64(e2)||(zero64(e2)&&(mask&4u)==0u) { discard; }
    let l0=fdiv(vec4<u32>(e0,triangle_word(triangle,12u)));
    let l1=fdiv(vec4<u32>(e1,triangle_word(triangle,12u)));
    let l2=fdiv(vec4<u32>(e2,triangle_word(triangle,12u)));
    let z0=fmul(vec4<u32>(l0,triangle_word(triangle,6u)));
    let z1=fmul(vec4<u32>(l1,triangle_word(triangle,7u)));
    let z2=fmul(vec4<u32>(l2,triangle_word(triangle,8u)));
    var result:CanonicalSample3d;
    // Match Rust Iterator::sum's initial -0 and ordered operations.
    let z=fadd(vec4<u32>(fadd(vec4<u32>(fadd(vec4<u32>(vec2<u32>(0u,0x80000000u),z0)),z1)),z2));
    result.depth=clamp(bitcast<f32>(to32(z)),0.0,1.0);
    result.front=(triangle_word(triangle,13u).y&2u)!=0u;
    // Flat attributes do not use perspective interpolation. Defer the costly
    // emulated binary64 products until a varying attribute actually needs them.
    var p0=vec2<u32>(0u); var p1=vec2<u32>(0u); var p2=vec2<u32>(0u);
    var denominator=vec2<u32>(0u); var perspective_ready=false;
    for (var a=0u;a<14u;a+=1u) {
        if shadow_only&&a!=9u { continue; }
        // Color without lights never reads position or normal, and shadow
        // coordinates are used only by a receiving draw with a shadow light.
        if !shadow_only && ((a<6u && !has_lights) || (a>=10u && !needs_shadow)) { continue; }
        let offset=a*3u;
        let a0bits=attribute_bits(triangle,offset);
        let a1bits=attribute_bits(triangle,offset+1u);
        let a2bits=attribute_bits(triangle,offset+2u);
        // The CPU convex clamp has equal endpoints here, so the result is exactly that endpoint.
        if a0bits==a1bits&&a1bits==a2bits { result.attributes[a]=bitcast<f32>(a0bits); continue; }
        if !perspective_ready {
            p0=fmul(vec4<u32>(l0,triangle_word(triangle,9u)));
            p1=fmul(vec4<u32>(l1,triangle_word(triangle,10u)));
            p2=fmul(vec4<u32>(l2,triangle_word(triangle,11u)));
            denominator=fadd(vec4<u32>(fadd(vec4<u32>(fadd(vec4<u32>(vec2<u32>(0u,0x80000000u),p0)),p1)),p2));
            perspective_ready=true;
        }
        // Widen bits rather than doing float arithmetic: Metal may flush f32 subnormals.
        let a0=finite32_to64(a0bits); let a1=finite32_to64(a1bits); let a2=finite32_to64(a2bits);
        let v0=fmul(vec4<u32>(p0,a0)); let v1=fmul(vec4<u32>(p1,a1)); let v2=fmul(vec4<u32>(p2,a2));
        let numerator=fadd(vec4<u32>(fadd(vec4<u32>(fadd(vec4<u32>(vec2<u32>(0u,0x80000000u),v0)),v1)),v2));
        var value=fdiv(vec4<u32>(numerator,denominator));
        var low_value=a0; var high_value=a0;
        if attr_less(a1,low_value) { low_value=a1; } if attr_less(high_value,a1) { high_value=a1; }
        if attr_less(a2,low_value) { low_value=a2; } if attr_less(high_value,a2) { high_value=a2; }
        if attr_less(value,low_value) { value=low_value; } if attr_less(high_value,value) { value=high_value; }
        result.attributes[a]=bitcast<f32>(to32(value));
    }
    return result;
}
fn attribute_bits(triangle:CanonicalTriangle3d,index:u32)->u32 {
    // Compact unlit descriptors contain only attributes 6..9.
    let local=select(index,index-18u,canonical_words[0].x==23u);
    let pair=triangle_word(triangle,17u+local/2u);
    return select(pair.x,pair.y,(index&1u)!=0u);
}
// Convert any finite binary32 encoding, including subnormals, without float arithmetic.
fn finite32_to64(bits:u32)->vec2<u32> {
    let sign=bits&0x80000000u;
    let fraction=bits&0x7fffffu;
    let field=(bits>>23u)&255u;
    if field==0u&&fraction==0u { return vec2<u32>(0u,sign); }
    var significand=fraction|0x800000u;
    var exponent=i32(field)-127;
    if field==0u {
        let high=31u-countLeadingZeros(fraction);
        significand=fraction<<(23u-high);
        exponent=i32(high)-149;
    }
    return vec2<u32>(significand<<29u,((significand>>3u)&0xfffffu)|(u32(exponent+1023)<<20u)|sign);
}
fn negated_vector(value:vec3<f32>)->vec3<f32> {
    // A sign-bit flip preserves subnormal payloads before the normalization scale is applied.
    return bitcast<vec3<f32>>(bitcast<vec3<u32>>(value)^vec3<u32>(0x80000000u));
}
// Equal nonzero magnitudes scale exactly to signed one, including subnormals.
fn normal_scale_component(bits:u32, maximum:u32, denominator:vec2<u32>) -> f32 {
    if (bits & 0x7fffffffu) == maximum {
        return bitcast<f32>((bits & 0x80000000u) | 0x3f800000u);
    }
    return bitcast<f32>(to32(fdiv(vec4<u32>(finite32_to64(bits),denominator))));
}
fn normal_or_zero(value: vec3<f32>) -> vec4<f32> {
    let bits=bitcast<vec3<u32>>(value);
    let magnitude_bits=bits&vec3<u32>(0x7fffffffu);
    let maximum=max(max(magnitude_bits.x,magnitude_bits.y),magnitude_bits.z);
    if maximum==0u { return vec4<f32>(0.0); }
    let denominator=finite32_to64(maximum);
    // Match the CPU's f32 divide by max, while keeping tiny inputs away from Metal FTZ arithmetic.
    let scaled=vec3<f32>(
        normal_scale_component(bits.x,maximum,denominator),
        normal_scale_component(bits.y,maximum,denominator),
        normal_scale_component(bits.z,maximum,denominator));
    let magnitude = sqrt(scaled.x * scaled.x + scaled.y * scaled.y + scaled.z * scaled.z);
    return vec4<f32>(scaled / magnitude, 1.0);
}

fn unit_dot(a: vec3<f32>, b: vec3<f32>) -> f32 {
    return clamp(a.x * b.x + a.y * b.y + a.z * b.z, -1.0, 1.0);
}

fn alpha_discard(alpha: f32) -> bool {
    // Canonical interpolation already returns the original f32 bits, including subnormal values.
    return material.settings.z == 1.0 && alpha_below_cutoff(
        bitcast<u32>(material.base.a),bitcast<u32>(alpha),bitcast<u32>(material.settings.y));
}

fn shadow_visibility(point: vec4<f32>) -> f32 {
    if point.w <= 0.0 || point.x < -point.w || point.x > point.w ||
        point.y < -point.w || point.y > point.w || point.z < 0.0 || point.z > point.w {
        return 1.0;
    }
    let ndc = point.xyz / point.w;
    let resolution = i32(globals.shadow.w);
    let uv = vec2<f32>((ndc.x + 1.0) * 0.5, (1.0 - ndc.y) * 0.5);
    // The closed +X/bottom boundary maps outside: individual out-of-map taps are lit.
    let base = vec2<i32>(floor(uv * f32(resolution)));
    let radius = select(0, 1, globals.shadow.y != 0.0);
    var lit = 0u;
    var taps = 0u;
    for (var dy = -radius; dy <= radius; dy += 1) {
        for (var dx = -radius; dx <= radius; dx += 1) {
            let pixel = base + vec2<i32>(dx, dy);
            var visible = true;
            if pixel.x >= 0 && pixel.y >= 0 && pixel.x < resolution && pixel.y < resolution {
                visible = ndc.z - globals.shadow.x <= textureLoad(shadow_map, pixel, 0);
            }
            lit += select(0u, 1u, visible);
            taps += 1u;
        }
    }
    return f32(lit) / f32(taps);
}


struct ShadingInput3d {
    view_position:vec3<f32>, view_normal:vec3<f32>, rgba:vec4<f32>, shadow_clip:vec4<f32>,
};
@fragment
fn fragment_shadow(carrier:CanonicalCarrier3d)->@builtin(frag_depth) f32 {
    let sample=canonical_sample(carrier,true,false,false);
    if alpha_discard(sample.attributes[9]) { discard; }
    return sample.depth;
}
struct CanonicalColor3d { @location(0) color:vec4<f32>, @builtin(frag_depth) depth:f32 };
@fragment
fn fragment_mesh(carrier:CanonicalCarrier3d)->CanonicalColor3d {
    let has_lights=globals.info.z!=0u || globals.env_mean.w==1.0;
    let needs_shadow=globals.info.w<globals.info.z && material.settings.w!=0.0;
    let sample=canonical_sample(carrier,false,has_lights,needs_shadow);
    let a=sample.attributes;
    var input:ShadingInput3d;
    input.view_position=vec3<f32>(a[0],a[1],a[2]);
    input.view_normal=vec3<f32>(a[3],a[4],a[5]);
    input.rgba=vec4<f32>(a[6],a[7],a[8],a[9]);
    input.shadow_clip=vec4<f32>(a[10],a[11],a[12],a[13]);
    let front=sample.front;

    if alpha_discard(input.rgba.a) {
        discard;
    }
    let base = material.base.rgb * input.rgba.rgb;
    var rgb = base * globals.ambient.rgb;
    if material.reserved.y == 1.0 { rgb *= 1.0 - material.reserved.z; }
    var input_normal = input.view_normal;
    if !front {
        input_normal = negated_vector(input_normal);
    }
    let normal = normal_or_zero(input_normal);
    if normal.w != 0.0 {
        if material.reserved.y == 1.0 && globals.env_mean.w == 1.0 {
            let irradiance = clamp(globals.env_mean.rgb + globals.env_x.rgb * normal.x
                + globals.env_y.rgb * normal.y + globals.env_z.rgb * normal.z,
                vec3<f32>(0.0), vec3<f32>(64.0));
            rgb += irradiance * base * (1.0 - material.reserved.z) * 0.96;
        }
        let view = normal_or_zero(negated_vector(input.view_position));
        if material.reserved.y == 1.0 && globals.env_mean.w == 1.0 && (view.w != 0.0 || globals.env_world_x.w == 1.0) {
            rgb += environment_specular(base, material.reserved.z, material.reserved.w,
                normal.xyz, view.xyz);
        }
        for (var index = 0u; index < globals.info.z; index += 1u) {
            let light = globals.lights[index];
            let surface_light = evaluate_light(light, globals.emitters[index], input.view_position, material.lens_offset.xy);
            let direction = vec4<f32>(surface_light.xyz, 1.0);
            let lambert = max(unit_dot(normal.xyz, direction.xyz), 0.0);
            var specular = 0.0;
            if lambert > 0.0 && view.w != 0.0 {
                let half_vector = normal_or_zero(direction.xyz + view.xyz);
                if half_vector.w != 0.0 {
                    specular = pow(max(unit_dot(normal.xyz, half_vector.xyz), 0.0), material.specular_shininess.w);
                }
            }
            var visibility = 1.0;
            if index == globals.info.w && material.settings.w != 0.0 {
                visibility = shadow_visibility(input.shadow_clip);
            }
            let weight = light.direction_intensity.w * visibility * surface_light.w;
            var response = base * material.settings.x * lambert + material.specular_shininess.rgb * specular;
            if material.reserved.y == 1.0 {
                // The half vector is guarded identically to the CPU path.
                let half_pbr = normal_or_zero(direction.xyz + view.xyz);
                response = vec3<f32>(0.0);
                if view.w != 0.0 && half_pbr.w != 0.0 {
                    response = pbr_direct(base, material.reserved.z, material.reserved.w,
                        unit_dot(normal.xyz, view.xyz), unit_dot(normal.xyz, direction.xyz),
                        unit_dot(normal.xyz, half_pbr.xyz), unit_dot(view.xyz, half_pbr.xyz));
                }
            }
            rgb += light.rgb.rgb * weight * response;
        }
    }
    // PBR repurposes the legacy specular RGB lanes for linear emissive radiance.
    // Skip black to preserve the existing zero-emission arithmetic path.
    if material.reserved.y == 1.0 && any(material.specular_shininess.rgb != vec3<f32>(0.0)) {
        rgb += material.specular_shininess.rgb;
    }
    // Blend output is premultiplied in linear light; opaque and mask retain alpha one.
    var output: CanonicalColor3d;
    var alpha=1.0;
    if material.settings.z == 2.0 {
        alpha=bitcast<f32>(alpha_product_bits(bitcast<u32>(material.base.a),bitcast<u32>(input.rgba.a)));
    }
    if material.reserved.y == 1.0 && material.optics.x > 0.0 && normal.w != 0.0 {
        let view_glass = normal_or_zero(negated_vector(input.view_position));
        if view_glass.w != 0.0 {
            let transmission = material.optics.x;
            let ior = material.optics.y;
            let nv = clamp(unit_dot(normal.xyz, view_glass.xyz), 0.0, 1.0);
            let r0 = (ior - 1.0) / (ior + 1.0);
            let f0 = r0 * r0;
            let fresnel = f0 + (1.0 - f0) * pow(1.0 - nv, 5.0);
            let tint = (1.0 - fresnel) * transmission * 0.25;
            let rim_refl = fresnel * transmission * 0.85;
            rgb += base * tint + vec3<f32>(rim_refl);
            if material.settings.z == 2.0 {
                let glass_alpha = clamp(fresnel + (1.0 - transmission) * alpha, 0.14, 1.0);
                alpha = alpha + transmission * (glass_alpha - alpha);
            }
        }
    }
    output.color=vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0))*alpha, alpha);
    output.depth=sample.depth;
    return output;
}
