// Research-only composition of the unchanged binary64 arithmetic experiments.
struct EdgeCase { words: array<vec2<u32>,6> }
@group(0) @binding(0) var<storage,read> input: array<EdgeCase>;
@group(0) @binding(1) var<storage,read_write> output: array<vec2<u32>>;
fn minus(a:vec2<u32>,b:vec2<u32>)->vec2<u32> {
    return fadd(vec4<u32>(a,b.x,b.y^0x80000000u));
}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id:vec3<u32>) {
    let i=id.x;
    if i>=arrayLength(&input) { return; }
    let c=input[i];
    // Match the CPU's separately rounded differences, products, and subtraction.
    let dx=minus(c.words[2],c.words[0]);
    let py=minus(c.words[5],c.words[1]);
    let dy=minus(c.words[3],c.words[1]);
    let px=minus(c.words[4],c.words[0]);
    output[i]=minus(fmul(vec4<u32>(dx,py)),fmul(vec4<u32>(dy,px)));
}
