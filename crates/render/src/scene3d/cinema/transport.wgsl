// Each invocation owns the full stream of one pixel. No floating point atomics.
@group(0) @binding(0) var<storage,read> cfg: array<vec4f>;
@group(0) @binding(1) var<storage,read> tree: array<vec4f>;
@group(0) @binding(2) var<storage,read> verts: array<vec4f>;
// One contiguous leaf record replaces three scattered position fetches.
struct Triangle { p:vec4u, e:vec4u, f:vec4u }
@group(0) @binding(3) var<storage,read> tris: array<Triangle>;
// Keep metadata as integers so no bit pattern is subject to float rounding.
fn triangleIds(i:u32)->vec4u{
    let ids=vec3u(tris[i].p.w,tris[i].e.w,tris[i].f.w)&vec3u(0x3fffffu);
    return vec4u(ids,tris[i].p.w>>22u);
}
fn primitiveId(i:u32)->u32{
    return (tris[i].e.w>>22u)|((tris[i].f.w>>22u)<<10u);
}
@group(0) @binding(4) var<storage,read> mats: array<vec4f>;
// Each active pixel owns one continuation, regardless of scheduling order.
struct Work { count:atomic<u32>, items:array<vec4u> }
@group(0) @binding(5) var<storage,read_write> paths: Work;
@group(0) @binding(15) var<storage,read_write> indirectArgs: array<u32>;
@group(0) @binding(7) var<storage,read_write> guide: array<vec4f>;
@group(0) @binding(8) var<storage,read> prior: array<vec4f>;
@group(0) @binding(9) var<storage,read> oldVerts: array<vec4f>;
@group(0) @binding(10) var<storage,read> cdf: array<vec2f>;
@group(0) @binding(11) var<storage,read_write> energy: array<atomic<u32>>;
@group(0) @binding(12) var<storage,read_write> scratch: array<vec4f>;
@group(0) @binding(13) var<storage,read_write> outputColor: array<vec4f>;
@group(0) @binding(14) var<storage,read> diffusion: array<vec4f>;
@group(0) @binding(6) var<storage,read_write> result: array<vec4f>;
const PI=3.141592653589793;
const ONE=vec3f(1.);
var<private> state:vec2u;
// Emulate the high word of SplitMix64 using portable 16-bit products.
fn product(a:vec2u,b:vec2u)->vec2u{
    let x=a.x&65535u; let y=a.x>>16u;
    let u=b.x&65535u; let v=b.x>>16u;
    let t=y*u+((x*u)>>16u);
    let carry=(t>>16u)+(((t&65535u)+x*v)>>16u);
    return vec2u(a.x*b.x,a.x*b.y+a.y*b.x+y*v+carry);
}
fn mixbits(a:vec2u,n:u32)->vec2u{
    return a^vec2u((a.x>>n)|(a.y<<(32u-n)),a.y>>n);
}
fn rand()->f32{
    let lo=state.x+0x7f4a7c15u;
    state=vec2u(lo,state.y+0x9e3779b9u+u32(lo<state.x));
    let a=product(mixbits(state,30u),vec2u(0x1ce4e5b9u,0xbf58476du));
    let b=product(mixbits(a,27u),vec2u(0x133111ebu,0x94d049bbu));
    return min(0.99999994,f32(mixbits(b,31u).y)*2.3283064365386963e-10);
}
fn disk(n:vec3f)->vec3f{
    let u=normalize(cross(n,select(vec3f(0,1,0),vec3f(1,0,0),abs(n.x)<0.8)));
    let a=rand()*2.*PI;
    return (u*cos(a)+cross(n,u)*sin(a))*sqrt(rand());
}
struct Hit{ t:f32, index:u32, bary:vec3f }
// Each lane tests one padded child. Zero denotes an unused slot.
fn slab4(b:u32,o:vec3f,inv:vec3f,near:f32,far:f32)->u32{
    let x=(tree[b]-o.x)*inv.x;let xx=(tree[b+3u]-o.x)*inv.x;
    let y=(tree[b+1u]-o.y)*inv.y;let yy=(tree[b+4u]-o.y)*inv.y;
    let z=(tree[b+2u]-o.z)*inv.z;let zz=(tree[b+5u]-o.z)*inv.z;
    let lo=max(max(min(x,xx),min(y,yy)),max(min(z,zz),vec4f(near)));
    let hi=min(min(max(x,xx),max(y,yy)),min(max(z,zz),vec4f(far)));
    let mask=select(vec4u(0u),vec4u(1u,2u,4u,8u),(lo<=hi)&(tree[b+6u]!=vec4f(0.)));
    return mask.x|mask.y|mask.z|mask.w;
}
// @software
fn traceTree(o:vec3f,d:vec3f,near:f32,far:f32,shadow:bool,anyHit:bool)->Hit{
    var h=Hit(far,0xffffffffu,vec3f(0.));
    // @count recordRay(rayKind);
    let inv=1./select(d,vec3f(1e-25),abs(d)<vec3f(1e-25));
    var id=0u;
    // @wide
    // 28 SAH levels plus at most 17 median levels at 500k triangles.
    // A stack entry contains the parent and all unvisited sibling bits.
    var pending:array<u32,16>;
    var sp=0u;
    var bits=0u;
    var descend=true;
    // @software
    loop{
        var start=0u;var count=0u;
        // @wide
            if descend{
                let base=id*14u;
                bits=slab4(base,o,inv,near,h.t)|(slab4(base+7u,o,inv,near,h.t)<<4u);
                descend=false;
            }
            if bits==0u{
                if sp==0u{break;}
                sp--;
                let saved=pending[sp];id=saved>>8u;bits=saved&255u;
            }
            let k=countTrailingZeros(bits);
            bits=bits&(bits-1u);
            let token=tree[id*14u+(k/4u)*7u+6u][k%4u];
            if token>0.{
                if bits!=0u{pending[sp]=(id<<8u)|bits;sp++;}
                id=u32(token)-1u;descend=true;continue;
            }
            start=u32(-token)>>3u;count=u32(-token)&7u;
        // @binary
        if id>=u32(cfg[4].x){break;}
        let b=2u*id;
        let lo=tree[b]; let hi=tree[b+1u];
        let a=(lo.xyz-o)*inv; let c=(hi.xyz-o)*inv;
        let l=min(a,c); let r=max(a,c);
        if max(max(l.x,l.y),max(l.z,near))>min(min(r.x,r.y),min(r.z,h.t)){
            id=select(u32(lo.w),id+1u,hi.w>0.); continue;
        }
        id++;
        start=u32(lo.w);count=u32(hi.w);
        // @software
        for(var j=start;j<start+count;j++){
            // @query-or-tree
            // @count recordRay(5u+rayKind);
            // @leaf-begin
            let flags=tris[j].p.w>>22u;
            if shadow && (flags&2u)==0u{continue;}
            let p=bitcast<vec3f>(tris[j].p.xyz);
            let e=bitcast<vec3f>(tris[j].e.xyz); let f=bitcast<vec3f>(tris[j].f.xyz);
            let v=cross(d,f); let det=dot(e,v);
            if det==0. || (!shadow && (flags&1u)!=0u && det<0.){continue;}
            let s=o-p; let u=dot(s,v)/det;
            if u<0. || u>1.{continue;}
            let q=cross(s,e); let w=dot(d,q)/det;
            if w<0. || u+w>1.{continue;}
            let t=dot(f,q)/det;
            // @leaf-end
            if t>=near && (t<h.t || (t==h.t && h.index!=0xffffffffu && j<h.index)){
                h=Hit(t,j,vec3f(1.-u-w,u,w));
                if anyHit{
                    // @count recordRay(10u+rayKind);
                    return h;
                }
            }
        // @software
        }
        // @end
    }
    // @count if h.index!=0xffffffffu{recordRay(10u+rayKind);}
    return h;
}
// Object-space coordinates share the spare lanes of the three vertex rows.
fn localPoint(i:u32)->vec3f{
    return vec3f(verts[i].w,verts[i+1u].w,verts[i+2u].w);
}
fn interp(ids:vec3u,b:vec3f,k:u32)->vec3f{
    return verts[ids.x+k].xyz*b.x+verts[ids.y+k].xyz*b.y+verts[ids.z+k].xyz*b.z;
}
fn fifth(x:f32)->f32{
    let v=1.-clamp(x,0.,1.);
    return v*v*v*v*v;
}
fn smith(v:f32,l:f32,a:f32)->f32{
    return 0.5/max(l*sqrt(v*v*(1.-a)+a)+v*sqrt(l*l*(1.-a)+a),1e-12);
}
fn dielectric(eye:vec3f,n:vec3f,eta:f32)->vec4f{
    let c=clamp(dot(eye,n),0.,1.);
    if eta==1.{return vec4f(-eye,0.);}
    let k=1.-eta*eta*(1.-c*c);
    if k<=0.{return vec4f(0.,0.,0.,1.);}
    let t=sqrt(k);
    let s=(eta*c-t)/(eta*c+t); let p=(c-eta*t)/(c+eta*t);
    return vec4f(normalize(n*(eta*c-t)-eye*eta),0.5*(s*s+p*p));
}
fn luminance(rgb:vec3f)->f32{return dot(rgb,vec3f(0.2126,0.7152,0.0722));}
// Each contiguous pilot / continuation group covers a complete jittered grid.
// Reorder strata per pixel without consuming any material-path random numbers.
fn jitter(i:u32,j:u32)->vec2f{
    let dx=rand();let dy=rand();
    // @jitter
    return vec2f(dx,dy);
    // @stratified
    let cols=select(4u,2u,j<4u);
    let rows=select(3u,2u,j<4u);
    let block=select((max(4u,j)-4u)/12u+1u,0u,j<4u);
    let salt=mixbits(vec2u(i^u32(cfg[5].x),block)*vec2u(2654435769u,2246822519u),13u);
    let slot=(j+(salt.x+salt.y)%(cols*rows))%(cols*rows);
    return (vec2f(f32(slot%cols),f32(slot/cols))+vec2f(dx,dy))/vec2f(f32(cols),f32(rows));
    // @end
}
struct Pixel{diff:vec3f,obj:u32,rest:vec3f,normal:vec3f,z:f32}
// Host-selected scheduling shares the exact same material and RNG code.
struct RayState {
    out:Pixel, o:vec3f, eps:f32, d:vec3f, weight:vec3f,
    diffuse:u32, media:vec3u
}
// Zero denotes air. Each byte stores a one-based object index (at most 128).
fn medium(slot:u32)->vec4f{
    if slot==0u{return vec4f(0,0,0,1);}
    return mats[(slot-1u)*8u+2u];
}
fn startPath(xy:vec3f)->RayState{
    var r:RayState;
    r.o=xy*cfg[1].y;
    r.d=normalize(xy*(1.-cfg[1].y)+vec3f(0,0,-1));
    r.weight=ONE;
    r.eps=1e-6;
    return r;
}
fn bounce(ray:ptr<function,RayState>,depth:u32)->bool{
        // @count rayKind=select(1u,0u,depth==0u);recordRay(15u+min(depth,7u));
        let h=traceTree((*ray).o,(*ray).d,select((*ray).eps,cfg[1].z/max(-(*ray).d.z,1e-20),depth==0u),select(1e30,cfg[1].w/max(-(*ray).d.z,1e-20),depth==0u),false,false);
        if h.index==0xffffffffu{
            let bg=(*ray).weight*select(cfg[3].xyz,cfg[2].xyz,depth==0u);
            if (*ray).diffuse!=0u{(*ray).out.diff+=bg;}else{(*ray).out.rest+=bg;}
            return false;
        }
        let tri=triangleIds(h.index); let obj=tri.w>>2u; let ids=tri.xyz*3u;
        let mat=obj*8u;
        // Air has exactly zero extinction. Keep its IOR for refraction.
        let slot=(*ray).media.x&255u;
        let current=medium(slot);
        if slot!=0u{(*ray).weight*=exp(-current.xyz*h.t);}
        let base=interp(ids,h.bary,2u);
        let p=(*ray).o+(*ray).d*h.t; let eye= -(*ray).d;
        // The trace already fetched the two rounded triangle edges.
        var g=normalize(cross(bitcast<vec3f>(tris[h.index].e.xyz),bitcast<vec3f>(tris[h.index].f.xyz)));
        let entering=dot(g,eye)>=0.;
        if !entering{g= -g;}
        var n=interp(ids,h.bary,1u);
        if dot(n,n)<1e-20{n=g;}else{n=normalize(n);}
        if dot(n,g)<0.{n= -n;}
        if dot(n,eye)<=0.{n=g;}
        if depth==0u{(*ray).out.normal=n;(*ray).out.z= -p.z;(*ray).out.obj=obj+1u;}
        let surf=mats[mat+4u];
        if surf.y>0.{
            let local=localPoint(ids.x)*h.bary.x+localPoint(ids.y)*h.bary.y+localPoint(ids.z)*h.bary.z;
            let q=local*(surf.x*2.*PI);
            let slope=cos(q+sin(q.yzx));
            let bump=mats[mat+5u].xyz*slope.x+mats[mat+6u].xyz*slope.y+mats[mat+7u].xyz*slope.z;
            let bn=normalize(n+surf.y*(bump-n*dot(n,bump)));
            if dot(bn,g)>0. && dot(bn,eye)>0.{n=bn;}
        }
        let alpha=mats[mat].w; let a2=alpha*alpha;
        let nv=dot(n,eye);
        let metal=mats[mat+1u].w; let optics=mats[mat+2u]; let lobes=mats[mat+3u];
        let glass=lobes.x*(1.-metal); let coat=lobes.y;
        // @count recordRay(select(select(23u,24u,metal>0.),25u,glass>0.));rayKind=2u;
        let f0=mix(mats[mat].xyz,base,metal);
        let albedo=base*(1.-metal-glass)*lobes.w;
        let coatv=coat*(0.04+0.96*fifth(nv));
        (*ray).eps=1e-6*max(1.,max(abs(p.x),max(abs(p.y),abs(p.z))));
        (*ray).o=p+g*(*ray).eps;
        var direct=vec3f(0.); var spec=mats[mat+1u].xyz;
        // @direct-start
        for(var j=0u;j<u32(cfg[3].w);j++){
            let dir=cfg[8u+2u*j].xyz; let power=cfg[9u+2u*j].xyz;
            // @direct-end
            let l=normalize(dir+disk(dir)*cfg[2].w);
            let nl=dot(n,l);
            if nl<=0. || dot(g,l)<=0.{continue;}
            if surf.z>0. && occluded((*ray).o,l,(*ray).eps){continue;}
            let halfway=normalize(l+eye);
            let nh=clamp(dot(n,halfway),0.,1.);let vh=clamp(dot(eye,halfway),0.,1.);
            let f=f0+(ONE-f0)*fifth(vh);
            let under=(1.-coatv)*(1.-coat*(0.04+0.96*fifth(nl)));
            let ct=1.-0.9975*nh*nh;
            let velvet=lobes.z*fifth(vh);
            let den=1.+nh*nh*(a2-1.);
            direct+=power*albedo*(ONE-f)*(under*nl*(1.-velvet)/PI);
            spec+=power*f*(under*nl*a2/(PI*den*den)*smith(nv,nl,a2));
            spec+=power*(coat*(0.04+0.96*fifth(vh))*0.0025/(PI*ct*ct*4.*max(max(nv,nl),1e-6))+under*velvet*nl/PI);
        }
        if depth>0u{
            let e=(*ray).weight*(direct+spec);let clampv=1.5/max(1.5,max(e.x,max(e.y,e.z)));
            direct*=clampv;spec*=clampv;
        }
        if depth==0u || (*ray).diffuse!=0u{(*ray).out.diff+=(*ray).weight*direct;}else{(*ray).out.rest+=(*ray).weight*direct;}
        if (*ray).diffuse!=0u{(*ray).out.diff+=(*ray).weight*spec;}else{(*ray).out.rest+=(*ray).weight*spec;}
        if depth==u32(cfg[0].w){return false;}
        if coat>0. && rand()<coatv{
            (*ray).d=2.*nv*n-eye;
            if dot((*ray).d,g)<=0.{return false;}
            return true;
        }
        if glass>0. && rand()<glass{
            let eta=select(optics.w/medium(((*ray).media.x>>8u)&255u).w,current.w/optics.w,entering);
            var micro=normalize(n+disk(n)*alpha);
            var t=dielectric(eye,micro,eta);
            if dot(micro,eye)<=0. || (t.w<1. && dot(g,t.xyz)>=0.){
                micro=g;t=dielectric(eye,g,eta);
            }
            if t.w<1. && rand()>=t.w{
                // Keep the active medium and its parent at fixed offsets.
                // Air shifts in at the bottom, including unmatched exits.
                let top=(*ray).media.x;let tail=(*ray).media.y;let deep=(*ray).media.z;
                if entering{
                    (*ray).media=vec3u((top<<8u)|(obj+1u),(tail<<8u)|(top>>24u),(deep<<8u)|(tail>>24u));
                }else{
                    (*ray).media=vec3u((top>>8u)|(tail<<24u),(tail>>8u)|(deep<<24u),deep>>8u);
                }
                (*ray).weight*=eta*eta;(*ray).o=p-g*(*ray).eps;(*ray).d=t.xyz;
            }else{
                (*ray).d=micro*(2.*dot(micro,eye))-eye;
                if dot((*ray).d,g)<=0.{(*ray).d=g*(2.*dot(g,eye))-eye;}
            }
            return true;
        }
        let prob=min(0.95,0.18+0.7*metal);
        let r=disk(n);let height=sqrt(max(0.,1.-dot(r,r)));
        if rand()<prob{
            let halfway=normalize(alpha*r+height*n);
            let vh=dot(eye,halfway); (*ray).d=halfway*(2.*vh)-eye;
            let nl=dot(n,(*ray).d);
            if vh<=0. || nl<=0.{return false;}
            (*ray).weight*= (f0+(ONE-f0)*fifth(vh))*(4.*vh*nl*smith(nv,nl,a2)/(prob*max(dot(n,halfway),1e-12)));
        }else{
            if depth==0u{(*ray).diffuse=1u;}
            (*ray).weight*=albedo*(ONE-f0)/((1.-glass)*(1.-prob));
            (*ray).d=normalize(r+height*n);
            // @apply-guide
        }
        if dot(g,(*ray).d)<=0.{return false;}
    return true;
}
// Both passes advance one bounce at a time. Only a finished path trains
// the guide and advances the sample cursor. Refinement starts at stratum 16.
fn advancePath(ray:ptr<function,RayState>,depth:ptr<function,u32>,i:u32,j:u32,coord:vec2f,sz:vec2f)->bool{
    if *depth==0u{
        let xy=(coord+jitter(i,j)-sz*0.5)*vec2f(1.,-1.)/sz.y;
        // @reset-guide
        *ray=startPath(vec3f(xy*cfg[1].x,0.));
    }
    if bounce(ray,*depth){*depth+=1u;return true;}
    let p=(*ray).out;
    // @train-guide
    *depth=0u;
    return false;
}
@compute @workgroup_size(8,8)
fn main(@builtin(global_invocation_id) gid:vec3u){
    let sz=cfg[0].xy;
    if any(gid.xy>=vec2u(sz)){return;}
    let i=gid.x+gid.y*u32(sz.x);
    // @count selectPixel(i,0u);
    let seed=vec4u(cfg[5]);
    state=product(vec2u(i,0u),vec2u(0xde82ef95u,0xd1342543u))^(seed.xy|(seed.zw<<vec2u(16u)));
    let index=3u*i;
    let coord=vec2f(gid.xy);
    var count=u32(cfg[0].z);
    var sum:Pixel;
    var extra=false;
    var second=0.;
    var mean=vec3f(0.);var m2=vec3f(0.);
    // Let short paths start their next sample without waiting for the longest
    // lane at every sample boundary. Keep each pixel's RNG and sum in order.
    var ray:RayState;
    var depth=0u;
    var sampleIndex=0u;
    while sampleIndex<count{
        let j=sampleIndex;
        if advancePath(&ray,&depth,i,j,coord,sz){continue;}
        let p=ray.out;
        sampleIndex++;
        // Only sample zero supplies geometry. Publish it before the long loop
        // carries another path so four immutable components can retire here.
        if j==0u{
            let geometry=vec4f(p.normal,p.z);
            guide[index+2u]=geometry;
            if count!=4u{result[index+2u]=geometry;}
            sum.obj=p.obj;sum.diff=p.diff;sum.rest=p.rest;
        }else{
            if sum.obj!=p.obj{sum.obj=0u;}
            sum.diff+=p.diff;sum.rest+=p.rest;
        }
        if j<4u{let l=luminance(p.diff+p.rest);second+=l*l;}
        if j==3u{

            guide[index]=vec4f(sum.diff*0.25,f32(sum.obj));
            guide[index+1u]=vec4f(sum.rest*0.25,second*0.25);
        }
        // Four pilot paths estimate variance. Keep their contribution fixed at 25%
        // so a bright pilot cannot reduce its own weight by asking for more paths.
        if j>=4u || cfg[4].y==0.{continue;}
        let rgb=p.diff+p.rest;
        let delta=rgb-mean;
        mean+=delta/f32(j+1u);
        m2+=delta*(rgb-mean);
        if j==3u && cfg[4].y>0.{
            let tol=vec3f(0.009)+0.065*mean;
            if any(m2>48.*tol*tol){extra=true;}
        }
    }
    // A four-sample seek stops after publishing the history guide.
    if count==4u{return;}
    result[index]=vec4f(sum.diff/f32(count),f32(sum.obj));
    result[index+1u]=vec4f(sum.rest/f32(count),f32(count));
    if extra {
        let slot=atomicAdd(&paths.count,1u);
        paths.items[slot]=vec4u(i,state,0u);
    }
}
// Build a dispatch from the device count without a mid-frame host readback.
@compute @workgroup_size(1)
fn schedule(){
    indirectArgs[0]=(atomicLoad(&paths.count)+63u)/64u;
    indirectArgs[1]=1u;
    indirectArgs[2]=1u;
}
@compute @workgroup_size(64)
fn refine(@builtin(global_invocation_id) gid:vec3u){
    if gid.x>=atomicLoad(&paths.count){return;}
    let job=paths.items[gid.x];
    state=job.yz;
    let sz=cfg[0].xy;
    let i=job.x;
    // @count selectPixel(i,0u);
    let k=3u*i;
    let coord=vec2f(vec2u(i%u32(sz.x),i/u32(sz.x)));
    var obj=u32(result[k].w);
    // Undo the power-of-two scaling exactly and resume the original RNG stream.
    var diff=result[k].xyz*16.;
    var rest=result[k+1u].xyz*16.;
    var ray:RayState;
    var depth=0u;
    var j=16u;
    while j<28u{
        if advancePath(&ray,&depth,i,j,coord,sz){continue;}
        let p=ray.out;
        j++;
        if obj!=p.obj{obj=0u;}
        diff+=p.diff;rest+=p.rest;
    }
    let pd=guide[k].xyz*4.;
    let pr=guide[k+1u].xyz*4.;
    result[k]=vec4f(pd/16.+(diff-pd)/32.,f32(obj));
    result[k+1u]=vec4f(pr/16.+(rest-pr)/32.,28.);
}
// Project a camera-space point into pixel coordinates and return its footprint.
fn project(p:vec3f,cam:vec4f)->vec3f{
    let s=cam.x*select(-p.z,1.,cam.y>0.)/cfg[0].y;
    return vec3f(cfg[0].xy*0.5+vec2f(p.x,-p.y)/max(s,1e-20),s);
}
fn peak(v:vec3f)->f32{return max(v.x,max(v.y,v.z));}
fn blend(a:vec3f,b:vec3f)->vec3f{
    let ratio=peak(abs(a-b))/(0.07+0.64*peak(a));
    return a+0.2*max(0.,1.-ratio*ratio)*(b-a);
}
@compute @workgroup_size(64)
fn temporal(@builtin(global_invocation_id) gid:vec3u){
    let sz=cfg[0].xy;
    let i=gid.x;
    if i>=u32(sz.x*sz.y){return;}
    // @count selectPixel(i,3u);
    let at=i*3u;
    let obj=result[at].w;
    if obj==0.{return;}
    let xy=vec2f(vec2u(i%u32(sz.x),i/u32(sz.x)));
    let c=cfg[1];
    let pos=vec3f((xy+0.5-sz*0.5)*vec2f(1.,-1.)*c.x/sz.y,0.);
    let d=normalize(pos*(1.-c.y)+vec3f(0,0,-1));
    let hit=traceTree(pos*c.y,d,c.z/(-d.z),c.w/(-d.z),false,false);
    if hit.index==0xffffffffu{return;}
    let tri=triangleIds(hit.index);
    if f32((tri.w>>2u)+1u)!=obj{return;}
    var p=vec3f(0.);var n=vec3f(0.);
    for(var j=0u;j<3u;j++){
        let v=tri[j]*3u;
        if v+1u>=arrayLength(&oldVerts){return;}
        p+=oldVerts[v].xyz*hit.bary[j];n+=oldVerts[v+1u].xyz*hit.bary[j];
    }
    let prev=cfg[6];
    if -p.z<prev.z || -p.z>prev.w{return;}
    let q=project(p,prev);
    if any(q.xy<vec2f(0.)) || any(q.xy>=sz) || distance(q.xy,xy)>0.12*sz.x{return;}
    // @history-start
    let j=(u32(q.y)*u32(sz.x)+u32(q.x))*3u;
    let depth=prior[j+2u];
    if prior[j].w!=obj || abs(depth.w+p.z)>2.*q.z || dot(n,depth.xyz)<0.91*length(n){return;}
    if cfg[4].z>0.{
        let oldMean=luminance(prior[j].xyz+prior[j+1u].xyz);
        let moment=outputColor[i];
        let trust=0.2*max(0.,1.-abs(oldMean-moment.x)/(0.07+0.64*moment.x));
        outputColor[i]=vec4f(mix(moment.xy,vec2f(oldMean,prior[j+1u].w),trust),moment.zw);
    }
    result[at]=vec4f(blend(result[at].xyz,prior[j].xyz),obj);
    result[at+1u]=vec4f(blend(result[at+1u].xyz,prior[j+1u].xyz),result[at+1u].w);
    // @history-end
}
// Positive fixed-point accumulation is independent of thread scheduling.
// Saturate at ~4096 linear intensity without integer wraparound.
fn deposit(k:u32,value:f32){
    let delta=u32(clamp(round(value*1048576.),0.,4294967040.));
    if delta==0u{return;}
    var old=atomicLoad(&energy[k]);
    loop{
        let next=old+min(delta,0xffffffffu-old);
        let cas=atomicCompareExchangeWeak(&energy[k],old,next);
        if cas.exchanged{break;}
        old=cas.old_value;
    }
}
fn splat(p:vec3f,n:vec3f,obj:u32,radiance:vec3f){
    let c=cfg[1];
    if -p.z<c.z || -p.z>c.w{return;}
    let q=project(p,c);
    let sz=cfg[0].xy;
    if any(q.xy<vec2f(0.)) || any(q.xy>=sz){return;}
    let radius=3.5*q.z;
    let norm=3./(PI*radius*radius);
    let start=max(vec2i(q.xy)-4,vec2i(0));
    let end=min(vec2i(q.xy)+4,vec2i(sz)-1);
    for(var y=start.y;y<=end.y;y++){
        for(var x=start.x;x<=end.x;x++){
            let k=3u*(u32(y)*u32(sz.x)+u32(x));
            if result[k].w!=f32(obj+1u){continue;}
            let z=result[k+2u];
            if dot(z.xyz,n)<0.8{continue;}
            let step=c.x*select(z.w,1.,c.y>0.)/sz.y;
            let receiver=vec3f((vec2f(f32(x),f32(y))+0.5-sz*0.5)*vec2f(1.,-1.)*step,-z.w);
            let dist=distance(receiver,p);
            if dist<radius{
                let flux=radiance*norm*(1.-dist/radius);
                deposit(k,flux.x);deposit(k+1u,flux.y);deposit(k+2u,flux.z);
            }
        }
    }
}
@compute @workgroup_size(64)
fn photons(@builtin(global_invocation_id) gid:vec3u){
    let count=u32(cfg[7].x);
    if gid.x>=count{return;}
    // @count selectPixel(gid.x+count*gid.y,4u);
    let source=cfg[8u+2u*gid.y].xyz;
    let power=cfg[9u+2u*gid.y].xyz;
    state=product(vec2u(gid.x+count*gid.y,0u),vec2u(0xde82ef95u,0xd1342543u))^vec2u(0x731bf90bu,10u);
    let pick=(f32(gid.x)+rand())*cfg[7].y/f32(count);
    var lo=0u;var hi=arrayLength(&cdf)-1u;
    while lo<hi{
        let mid=(lo+hi)/2u;
        if cdf[mid].x<pick{lo=mid+1u;}else{hi=mid;}
    }
    let idx=u32(cdf[lo].y);
    let ids=triangleIds(idx).xyz*3u;
    let g=normalize(cross(bitcast<vec3f>(tris[idx].e.xyz),bitcast<vec3f>(tris[idx].f.xyz)));
    let l=normalize(source+disk(source)*cfg[2].w);
    let cosine=dot(g,l);
    if cosine<=0.{return;}
    let u=sqrt(rand());let v=rand();
    var h=Hit(0.,idx,vec3f(1.-u,u*(1.-v),u*v));
    var o=interp(ids,h.bary,0u);
    let eps=1e-6*max(1.,abs(o.z));
    if occluded(o+eps*g,l,eps){return;}
    var flux=power*(cosine*cfg[7].y/f32(count));
    var absorption=vec3f(0.);
    var d= -l;
    for(var bounce=0u;bounce<u32(cfg[0].w);bounce++){
        let t=triangleIds(h.index);let obj=t.w>>2u;let m=obj*8u;
        let vtx=t.xyz*3u;
        let geom=normalize(cross(bitcast<vec3f>(tris[h.index].e.xyz),bitcast<vec3f>(tris[h.index].f.xyz)));
        let p=o+d*h.t;
        flux*=exp(-absorption*h.t);
        let enter=dot(geom,d)<0.;
        let transmission=mats[m+3u].x;
        let metal=mats[m+1u].w;
        if transmission<=0.{
            if enter && metal<1.{
                splat(p,geom,obj,flux*interp(vtx,h.bary,2u)*((1.-metal)/PI));
            }
            break;
        }
        let face=select(-geom,geom,enter);
        var n=interp(vtx,h.bary,1u);
        if dot(n,n)<1e-18{n=face;}else{n=normalize(n);}
        if dot(n,face)<0.{n= -n;}
        n=normalize(n+disk(n)*mats[m+4u].w);
        let eye= -d;
        if dot(n,eye)<=0.{n=face;}
        let eta=mats[m+2u].w;
        let refr=dielectric(eye,n,select(eta,1./eta,enter));
        d=2.*n*dot(n,eye)-eye;
        if refr.w<1. && rand()>=refr.w{
            d=refr.xyz;
            if dot(d,face)>=0.{break;}
            absorption=select(vec3f(0.),mats[m+2u].xyz,enter);
            flux*=transmission*(1.-metal);
        }else if dot(d,face)<=0.{break;}
        o=p+eps*d;
        h=traceTree(o,d,eps,1e30,true,false);
        if h.index==0xffffffffu{break;}
    }
}
// First merge the photon field. The two filter passes read only immutable neighbours.
@compute @workgroup_size(64)
fn resolve(@builtin(global_invocation_id) gid:vec3u){
    let i=gid.x*3u;
    if i>=arrayLength(&result){return;}
    let add=vec3f(vec3u(atomicLoad(&energy[i]),atomicLoad(&energy[i+1u]),atomicLoad(&energy[i+2u])))/1048576.;
    result[i]=vec4f(result[i].xyz+add,result[i].w);
}
struct Lobes{diff:vec3f,rest:vec3f}
fn readLobes(i:u32,vertical:bool)->Lobes{
    if vertical{return Lobes(scratch[2u*i].xyz,scratch[2u*i+1u].xyz);}
    return Lobes(result[3u*i].xyz,result[3u*i+1u].xyz);
}
fn denoise(i:u32,vertical:bool)->Lobes{
    // After SVGF without diffusion, scratch still contains an earlier scale.
    if cfg[4].w>0.{return readLobes(i,false);}
    let center=readLobes(i,vertical);
    let group=u32(result[i*3u].w);
    if group==0u{return center;}
    let z=result[i*3u+2u];
    let sz=vec2i(cfg[0].xy);
    let step=cfg[1].x*select(z.w,1.,cfg[1].y>0.)/f32(sz.y);
    let radii=diffusion[group-1u].xyz/step;
    if cfg[4].z>0. && peak(radii)==0.{return center;}
    let variance=min(vec3f(64.),radii*radii+vec3f(1.18*1.18));
    let radius=i32(ceil(2.5*sqrt(peak(variance))));
    let pos=select(i32(i)%sz.x,i32(i)/sz.x,vertical);
    let stride=select(1,sz.x,vertical);
    let bound=select(sz.x,sz.y,vertical);
    var accum=center;var sum=ONE;var count=1.;
    for(var j=max(-radius,-pos);j<=min(radius,bound-1-pos);j++){
        if j==0{continue;}
        let k=u32(i32(i)+j*stride);
        if u32(result[k*3u].w)!=group{continue;}
        let q=result[k*3u+2u];
        let dist=f32(abs(j));
        let depth=(z.w-q.w)/(step*(2.+dist));
        let cosine=clamp(dot(z.xyz,q.xyz),0.,1.);
        let factor=pow(cosine,12.)*exp(-depth*depth);
        let weights=factor*exp(vec3f(-0.5*dist*dist)/variance);
        let other=readLobes(k,vertical);
        accum.diff+=weights*other.diff;sum+=weights;
        if dist<=2.{
            let a=peak(center.rest);let b=peak(other.rest);
            let contrast=abs(a-b)/(0.15+0.35*min(a,b));
            let wt=select(0.35,0.8,dist==1.)*factor/(1.+contrast*contrast);
            accum.rest+=other.rest*wt;count+=wt;
        }
    }
    return Lobes(accum.diff/sum,accum.rest/count);
}
@compute @workgroup_size(64)
fn horizontal(@builtin(global_invocation_id) gid:vec3u){
    let i=gid.x;
    if i*3u>=arrayLength(&result){return;}
    let p=denoise(i,false);
    scratch[2u*i]=vec4f(p.diff,0.);scratch[2u*i+1u]=vec4f(p.rest,0.);
}
@compute @workgroup_size(64)
fn verticalPass(@builtin(global_invocation_id) gid:vec3u){
    // The second dispatch binds just the tail. Filter taps still see the full frame.
    let i=gid.x+(arrayLength(&result)/3u-arrayLength(&outputColor));
    if i*3u>=arrayLength(&result){return;}
    let p=denoise(i,true);
    let x=(p.diff+p.rest)*cfg[7].z;
    let y=select(x,ONE-0.3*exp((vec3f(0.7)-x)/0.3),x>=vec3f(0.7));
    outputColor[gid.x]=vec4f(y,1.);
}

// Bounded global wavefront. Each pixel owns its accumulated lobes and path
// state. Only queue indices migrate between lanes, never floating-point sums.
struct WaveJob {
    ray:RayState,
    rng:vec2u, progress:u32, odd:u32,
    mean:vec3f, depth:u32,
    m2:vec3f, even:u32,
}
struct Frontier {
    extra:atomic<u32>, produced:atomic<u32>, live:u32, turn:u32,
    base:u32, nextBase:u32, glassCount:atomic<u32>, ordinary:u32,
    jobs:array<WaveJob>
}
@group(0) @binding(16) var<storage,read_write> wave:Frontier;
fn setDispatch(n:u32){
    indirectArgs[0]=(n+63u)/64u;
    indirectArgs[1]=1u;
    indirectArgs[2]=1u;
}
@compute @workgroup_size(1)
fn waveBegin(){
    wave.turn=0u;
    wave.base=wave.nextBase;
    wave.live=min(arrayLength(&wave.jobs),u32(cfg[0].x*cfg[0].y)-wave.base);
    wave.nextBase=wave.base+wave.live;
    atomicStore(&wave.produced,0u);
    atomicStore(&wave.glassCount,0u);
    setDispatch(wave.live);
}
@compute @workgroup_size(1)
fn waveNext(){
    // Separate dispatch establishes storage visibility before queue exchange.
    wave.ordinary=atomicExchange(&wave.produced,0u);
    wave.live=wave.ordinary+atomicExchange(&wave.glassCount,0u);
    wave.turn++;
    setDispatch(wave.live);
}
@compute @workgroup_size(64)
fn waveStep(@builtin(global_invocation_id) gid:vec3u){
    if gid.x>=wave.live{return;}
    var k=gid.x;
    let turn=wave.turn;
    if turn!=0u{
        // The low end holds air paths and new camera samples. The high
        // end holds dielectric continuations, contiguous within SIMD groups.
        if k>=wave.ordinary{k=arrayLength(&wave.jobs)-1u-(k-wave.ordinary);}
        if (turn&1u)==0u{k=wave.jobs[k].even;}else{k=wave.jobs[k].odd;}
    }
    let i=wave.base+k;
    // @count selectPixel(i,0u);
    let at=3u*i;
    var j=0u;
    var depth=0u;
    var limit=u32(cfg[0].z);
    if turn==0u{
        let seed=vec4u(cfg[5]);
        state=product(vec2u(i,0u),vec2u(0xde82ef95u,0xd1342543u))^(seed.xy|(seed.zw<<vec2u(16u)));
        wave.jobs[k].mean=vec3f(0.);
        wave.jobs[k].m2=vec3f(0.);
    }else{
        j=wave.jobs[k].progress&65535u;
        depth=wave.jobs[k].depth;
        limit=wave.jobs[k].progress>>16u;
        state=wave.jobs[k].rng;
    }
    var ray:RayState;
    if depth==0u{
        let sz=cfg[0].xy;
        let coord=vec2f(vec2u(i%u32(sz.x),i/u32(sz.x)));
        let xy=(coord+jitter(i,j)-sz*0.5)*vec2f(1.,-1.)/sz.y;
        ray=startPath(vec3f(xy*cfg[1].x,0.));
    }else{
        ray=wave.jobs[k].ray;
    }
    // Finish a short tail locally instead of writing a full ray state and
    // scheduling another mostly empty workgroup for every remaining bounce.
    var alive=false;
    loop{
        alive=bounce(&ray,depth);
        if !alive{break;}
        depth++;
        if wave.live>=64u{break;}
    }
    if alive{
        wave.jobs[k].ray=ray;
    }else{
        let p=ray.out;
        var diff=p.diff;
        var rest=p.rest;
        var obj=p.obj;
        if j==0u{
            result[at+2u]=vec4f(p.normal,p.z);
            guide[at+2u]=result[at+2u];
        }else{
            diff=result[at].xyz+diff;
            rest=result[at+1u].xyz+rest;
            if u32(result[at].w)!=obj{obj=0u;}
        }
        j++;
        if j<=4u{
            let l=luminance(p.diff+p.rest);
            if j==1u{guide[at+1u]=vec4f(0.);}
            guide[at+1u].w+=l*l;
        }
        if j==4u{
            guide[at]=vec4f(diff*0.25,f32(obj));
            guide[at+1u]=vec4f(rest*0.25,guide[at+1u].w*0.25);
        }
        if j<=4u && cfg[4].y>0.{
            let rgb=p.diff+p.rest;
            let delta=rgb-wave.jobs[k].mean;
            let mean=wave.jobs[k].mean+delta/f32(j);
            let m2=wave.jobs[k].m2+delta*(rgb-mean);
            wave.jobs[k].mean=mean;
            wave.jobs[k].m2=m2;
            let tol=vec3f(0.009)+0.065*mean;
            if j==4u && any(m2>48.*tol*tol){
                limit+=12u;
                atomicAdd(&wave.extra,1u);
            }
        }
        if j==limit{
            if limit>16u{
                let pd=guide[at].xyz*4.;
                let pr=guide[at+1u].xyz*4.;
                diff=pd/16.+(diff-pd)/32.;
                rest=pr/16.+(rest-pr)/32.;
            }else{
                diff/=f32(limit);
                rest/=f32(limit);
            }
        }
        result[at]=vec4f(diff,f32(obj));
        result[at+1u]=vec4f(rest,f32(limit));
        if j==limit{return;}
        depth=0u;
    }
    // Two 16-bit counters cover the sample budget and adaptive continuation.
    wave.jobs[k].progress=j|(limit<<16u);
    wave.jobs[k].depth=depth;
    wave.jobs[k].rng=state;
    // Each input emits at most one index, so both queues fit in the existing
    // allocation even on a partial final tile. Parity isolates producers.
    var slot=0u;
    if depth!=0u && ray.media.x!=0u{
        slot=arrayLength(&wave.jobs)-1u-atomicAdd(&wave.glassCount,1u);
    }else{
        slot=atomicAdd(&wave.produced,1u);
    }
    if (turn&1u)==0u{wave.jobs[slot].odd=k;}else{wave.jobs[slot].even=k;}
}

// SVGF uses a reproducible one-frame history. Keep raw pilot moments immutable
// for random seeks. outputColor holds temporary moments until the final pass.
@compute @workgroup_size(64)
fn moments(@builtin(global_invocation_id) gid:vec3u){
    let i=gid.x; let at=i*3u;
    if at>=arrayLength(&result){return;}
    let mean=luminance(guide[at].xyz+guide[at+1u].xyz);
    outputColor[i]=vec4f(mean,guide[at+1u].w,result[at+1u].w,result[at].w);
}
fn noise(i:u32,dilation:i32)->f32{
    if dilation==1{
        let m=outputColor[i];
        return max(0.,m.y-m.x*m.x)*(4./3.)/m.z;
    }
    if dilation==4{return result[3u*i+1u].w;}
    return scratch[2u*i].w;
}
fn atrous(i:u32,dilation:i32){
    if i*3u>=arrayLength(&result){return;}
    let fromScratch=dilation==2 || dilation==8;
    let base=readLobes(i,fromScratch);
    let group=outputColor[i].w;
    let var0=noise(i,dilation);
    var diff=base.diff;var rest=base.rest;
    var wsum=1.;var energyVar=var0;
    if group>0.{
        let z=result[3u*i+2u];
        let size=vec2i(cfg[0].xy);
        let p=vec2i(i32(i)%size.x,i32(i)/size.x);
        let footprint=cfg[1].x*select(z.w,1.,cfg[1].y>0.)/f32(size.y);
        let weights=array<f32,3>(1.,0.66666667,0.16666667);
        for(var y=-2;y<=2;y++){
            for(var x=-2;x<=2;x++){
                if x==0 && y==0{continue;}
                let pos=p+vec2i(x,y)*dilation;
                if any(pos<vec2i(0)) || any(pos>=size){continue;}
                let k=u32(pos.y*size.x+pos.x);
                if outputColor[k].w!=group{continue;}
                let q=result[3u*k+2u];
                let normal=pow(clamp(dot(z.xyz,q.xyz),0.,1.),48.);
                let dz=abs(z.w-q.w)/max(1e-6,footprint*f32(dilation*(abs(x)+abs(y))+1));
                let other=readLobes(k,fromScratch);
                let v=noise(k,dilation);
                let dl=abs(luminance(base.diff+base.rest)-luminance(other.diff+other.rest));
                let color=dl/(0.002+2.*sqrt(var0+v));
                let w=weights[abs(x)]*weights[abs(y)]*normal*exp(-dz-color);
                diff+=w*other.diff;rest+=w*other.rest;
                wsum+=w;energyVar+=w*w*v;
            }
        }
    }
    let propagated=energyVar/(wsum*wsum);
    if fromScratch{
        result[3u*i]=vec4f(diff/wsum,group);
        result[3u*i+1u]=vec4f(rest/wsum,propagated);
    }else{
        scratch[2u*i]=vec4f(diff/wsum,propagated);
        scratch[2u*i+1u]=vec4f(rest/wsum,0.);
    }
}
@compute @workgroup_size(64)
fn svgf1(@builtin(global_invocation_id) gid:vec3u){atrous(gid.x,1);}
@compute @workgroup_size(64)
fn svgf2(@builtin(global_invocation_id) gid:vec3u){atrous(gid.x,2);}
@compute @workgroup_size(64)
fn svgf4(@builtin(global_invocation_id) gid:vec3u){atrous(gid.x,4);}
@compute @workgroup_size(64)
fn svgf8(@builtin(global_invocation_id) gid:vec3u){atrous(gid.x,8);}
