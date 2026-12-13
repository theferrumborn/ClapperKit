// Stable pixel sampling independent of RNG streams and queue order.
@group(0) @binding(18) var<storage,read_write> counters:array<atomic<u32>,32>;
var<private> counted:bool;
var<private> rayKind:u32;
fn selectPixel(index:u32,kind:u32){
    counted=((index*0x9e3779b9u)>>24u)==0u;
    rayKind=kind;
}
fn recordRay(slot:u32){
    if counted{
        let priorValue=atomicAdd(&counters[slot],1u);
        if priorValue==0xffffffffu{atomicStore(&counters[31],1u);}
    }
}
