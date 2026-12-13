//! Run from the workspace root: cargo-ssd run -p rve-render --features gpu --example procedural_preview -- gpu .tmp/procedural.png 48
use rve_render::{Backend, Renderer, RendererInputs};
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let backend = match args.next().as_deref() {
        Some("cpu") => Backend::Cpu,
        Some("gpu") => Backend::Gpu,
        _ => return Err("usage: procedural_preview cpu|gpu OUTPUT.png [FRAME]".into()),
    };
    let output = args.next().ok_or("missing OUTPUT.png")?;
    let frame = args.next().map_or(Ok(48), |value| value.parse::<u64>())?;
    if args.next().is_some() {
        return Err("unexpected extra argument".into());
    }
    // This example contains only original vector configuration and needs no host fonts or assets.
    let document = json!({
    "schema_version":rve_scene::SCHEMA_VERSION,"name":"Procedural reference","width":256,"height":144,
    "fps":{"numerator":60,"denominator":1},"duration_frames":120,"seed":2026,
    "background":[0.035,0.055,0.09,1.0],"fonts":[],"layers":[
        {"id":"particles","content":{"type":"particles","radius":3.5,"emitter":{
            "seed":42,"start_frame":0,"interval_frames":3,"burst_count":2,"lifetime_frames":40,
            "emissions":null,"origin":[35.0,104.0],"position_spread":[24.0,8.0],
            "velocity_min":[0.3,-1.3],"velocity_max":[2.5,-0.15],"acceleration":[0.01,0.004]}},
            "color":[1.0,1.0,1.0,0.7],"gradient":{"type":"linear","start":[10.0,0.0],"end":[150.0,0.0],
                "stops":[{"offset":0.0,"color":[0.05,0.6,1.0,1.0]},{"offset":1.0,"color":[1.0,0.4,0.1,1.0]}]},
            "effects":[{"type":"glow","sigma":1.25,"color":[0.1,0.6,1.0,0.5],"intensity":0.75}],
            "mask":{"content":{"type":"rect","width":256.0,"height":144.0,"radius":12.0},"transform":{"opacity":0.9}}},
        {"id":"traveler","content":{"type":"rect","width":18.0,"height":6.0,"radius":3.0},
            "color":[1.0,0.75,0.2,1.0],"motion_path":{"path":{"segments":[{"type":"cubic_bezier",
                "start":[12.0,80.0],"control1":[100.0,5.0],"control2":[140.0,130.0],"end":[230.0,60.0]}]},
                "start_frame":0,"end_frame":119,"orient_to_path":true}}
    ]});
    let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&document)?)?;
    let mut renderer = Renderer::new_with_inputs(&scene, RendererInputs::default(), backend)?;
    let start = std::time::Instant::now();
    let image = renderer.render(&scene, frame)?;
    let render_time = start.elapsed();
    image.save_png(&output)?;
    eprintln!("backend={backend:?} frame={frame} render={render_time:?} output={output}");
    if let Some(adapter) = renderer.gpu_adapter_info() {
        eprintln!("{adapter}");
    }
    Ok(())
}
