//! Original small glyph-field handoff data, shared by adapter tests without renderer special cases.

use serde_json::{Value, json};

pub fn glyph_field() -> Value {
    json!({"type":"glyph_field","field":{
        "glyph":{"text":"Bİ","font":"sans","size":20,"max_width":80,
            "alpha_threshold":128,"texel_size":1,"distance_range":12},
        "blobs":[{"center":[24,16],"radius":8,"animations":[
            {"property":"x","keyframes":[{"frame":0,"value":24},{"frame":19,"value":24}]}]}],
        "operation":"union","smoothness":3,"soft_edge":2}})
}

pub fn document() -> Value {
    let mut mask = glyph_field();
    // The mask owns a different glyph threshold and circle, preserving both independent inputs.
    mask["field"]["glyph"]["text"] = json!("OO");
    mask["field"]["glyph"]["alpha_threshold"] = json!(160);
    mask["field"]["blobs"][0]["radius"] = json!(32);
    json!({"schema_version":14,"name":"Original portable glyph interaction","width":96,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":20,"seed":19,
        "background":[0.04,0.06,0.1,1],
        "fonts":[{"id":"sans","path":"sans.ttf","family":"Noto Sans"}],
        "layers":[{"id":"glyph","transform":{"x":8,"y":8},"color":[0.2,0.7,0.9,0.8],
            "content":glyph_field(),"mask":{"content":mask,"invert":false}}]})
}
