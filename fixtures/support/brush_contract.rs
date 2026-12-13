//! Original small brush handoff data shared by adapter tests, with no renderer fixture branch.

use serde_json::{Value, json};

pub fn stroke() -> Value {
    json!({"type":"brush_stroke","stroke":{
        "source":{"type":"inline","path":{"commands":[
            {"type":"move","to":[4,12]},{"type":"line","to":[28,12]}]}},
        "width":7,"spacing":3,"tip":{"aspect":1.4,"angle_deg":15,"hardness":0.5},
        "opacity":0.45,"pigment_variation":0.2,"jitter":0.1,
        "grain":{"amount":0.25,"cell_size":2},"seed":73}})
}

pub fn document() -> Value {
    // Source and mask have independent deposition; both must survive a typed edit handoff.
    json!({"schema_version":13,"name":"Original portable brush study","width":32,"height":24,
        "fps":{"numerator":30,"denominator":1},"duration_frames":20,"seed":19,
        "background":[0,0,0,0],"fonts":[],"layers":[{"id":"paint",
        "color":[0.2,0.6,0.9,0.8],"content":stroke(),
        "mask":{"content":stroke(),"invert":false}}]})
}
