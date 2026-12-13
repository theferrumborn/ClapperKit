// Merge two independent light-space reservoirs. Current BRDF, the actual
// jittered direction, and visibility are evaluated at the current surface.
fn resampleLight(n:vec3f)->vec2f{
    let base=8u+2u*u32(cfg[3].w);
    let pair=cfg[base+min(1023u,u32(rand()*1024.))];
    let a=8u+2u*u32(pair.x);let b=8u+2u*u32(pair.z);
    // Never erase support near grazing incidence or soft shadow boundaries.
    let ta=max(1e-8,luminance(cfg[a+1u].xyz))*max(0.05,dot(n,cfg[a].xyz));
    let tb=max(1e-8,luminance(cfg[b+1u].xyz))*max(0.05,dot(n,cfg[b].xyz));
    let total=ta*pair.y+tb*pair.w;
    if rand()*total<ta*pair.y{return vec2f(pair.x,0.5*total/ta);}
    return vec2f(pair.z,0.5*total/tb);
}
