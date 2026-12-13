    // Reconstruct a subpixel history sample from immutable pilot data only.
    // No neighboring invocation reads the in-place temporal output.
    let point=q.xy-vec2f(0.5);
    let corner=vec2i(floor(point));
    let frac=fract(point);
    var sum=0.;var oldDiff=vec3f(0.);var oldRest=vec3f(0.);var second=0.;
    if length(n)<1e-6{return;}
    for(var tap=0u;tap<4u;tap++){
        let delta=vec2i(i32(tap&1u),i32(tap>>1u));
        let coord=corner+delta;
        if any(coord<vec2i(0)) || any(coord>=vec2i(sz)){continue;}
        let j=(u32(coord.y)*u32(sz.x)+u32(coord.x))*3u;
        let depth=prior[j+2u];
        if prior[j].w!=obj || abs(depth.w+p.z)>2.*q.z || dot(n,depth.xyz)<0.91*length(n){continue;}
        let axis=select(vec2f(1.)-frac,frac,delta!=vec2i(0));
        let w=axis.x*axis.y;
        oldDiff+=w*prior[j].xyz;oldRest+=w*prior[j+1u].xyz;
        second+=w*prior[j+1u].w;sum+=w;
    }
    if sum<0.5{return;}
    oldDiff/=sum;oldRest/=sum;second/=sum;
    let now=result[at].xyz;let specular=result[at+1u].xyz;
    let oldMean=luminance(oldDiff+oldRest);
    let discrepancy=abs(oldMean-luminance(now+specular));
    let noiseFloor=0.015+sqrt(max(0.,second-oldMean*oldMean))*0.5;
    let trust=sum/(1.+discrepancy/noiseFloor);
    let motion=length(point-xy);
    // Highlights slide over the surface, so fade specular history faster.
    let diffuse=mix(now,blend(now,oldDiff),trust);
    let reflection=mix(specular,blend(specular,oldRest),trust/(1.+motion));
    if cfg[4].z>0.{
        let moment=outputColor[i];
        outputColor[i]=vec4f(mix(moment.xy,vec2f(oldMean,second),0.2*trust),moment.zw);
    }
    result[at]=vec4f(diffuse,obj);
    result[at+1u]=vec4f(reflection,result[at+1u].w);
