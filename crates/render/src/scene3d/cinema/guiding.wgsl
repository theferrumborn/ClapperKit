// A four-sector incident radiance estimate is local to a pixel's primary
// diffuse event. The adaptive continuation starts an independent guide.
var<private> sectorEnergy:vec4f;
var<private> sectorVisits:vec4f;
var<private> sector:u32;
var<private> directAtScatter:f32;
var<private> correction:f32;
fn guidedDirection(n:vec3f,r:vec3f,height:f32)->vec3f{
    let tangent=normalize(cross(n,select(vec3f(0,1,0),vec3f(1,0,0),abs(n.x)<0.8)));
    let bitangent=cross(n,tangent);
    let estimate=(sectorEnergy+vec4f(0.25))/(sectorVisits+vec4f(1.));
    // Half cosine exploration guarantees support. Reflecting a uniform disk
    // into one quadrant leaves the conditional cosine density unchanged.
    let pdf=vec4f(0.125)+0.5*estimate/dot(estimate,vec4f(1.));
    let u=rand();
    sector=u32(u>=pdf.x)+u32(u>=pdf.x+pdf.y)+u32(u>=pdf.x+pdf.y+pdf.z);
    correction=0.25/pdf[sector];
    let x=abs(dot(tangent,r))*select(-1.,1.,(sector&1u)!=0u);
    let y=abs(dot(bitangent,r))*select(-1.,1.,(sector&2u)!=0u);
    return normalize(x*tangent+y*bitangent+height*n);
}
fn trainGuide(p:Pixel){
    if sector<4u{
        let incoming=max(0.,luminance(p.diff)-directAtScatter)/correction;
        sectorEnergy[sector]+=min(incoming,10.);
        sectorVisits[sector]+=1.;
    }
}
