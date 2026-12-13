// Hardware walks the BLAS. Evaluate accepted triangles with the same
// arithmetic and flags as the compute path to keep secondary rays stable.
@group(0) @binding(17) var acceleration: acceleration_structure;
fn traceTree(o:vec3f,d:vec3f,near:f32,far:f32,shadow:bool,anyHit:bool)->Hit{
    // @count recordRay(rayKind);
    var h=Hit(far,0xffffffffu,vec3f(0.));
    if near>=far{return h;}
    // Keep driver tMax fixed: committing a candidate can prune an equal or
    // slightly nearer hit before our shared f32 test sees it. Visit all
    // candidates and resolve ties by triangle id. Shadows may return early.
    var query:ray_query;
    rayQueryInitialize(&query,acceleration,RayDesc(0u,select(255u,2u,shadow),near,far,o,d));
    while rayQueryProceed(&query){
        let j=rayQueryGetCandidateIntersection(&query).primitive_index;
