// A shadow needs only one accepted occluder. Inject the common leaf test
// here so the tuned query and the default pipeline use identical edges.
fn occluded(o:vec3f,d:vec3f,near:f32)->bool{
    // @count recordRay(rayKind);
    if near>=1e30{return false;}
    var visibility:ray_query;
    rayQueryInitialize(&visibility,acceleration,RayDesc(0u,2u,near,1e30,o,d));
    while rayQueryProceed(&visibility){
        // @count recordRay(5u+rayKind);
        let j=rayQueryGetCandidateIntersection(&visibility).primitive_index;
        let shadow=true;
        // @leaf
        if t>=near && t<1e30{
            // @count recordRay(10u+rayKind);
            return true;
        }
    }
    return false;
}
