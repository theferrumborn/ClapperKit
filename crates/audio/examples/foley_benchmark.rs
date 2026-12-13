// Keep the same 15 baseline presets when the catalogue grows.
use rve_audio::sfx::{SfxCueSheet, synthesize_cue_sheet_audio};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;
    let path = std::env::args_os()
        .nth(1)
        .ok_or("foley_benchmark NEW_FLOAT32_LE")?;
    let presets = [
        "footstep",
        "tick",
        "keystroke",
        "impact",
        "pop",
        "click",
        "chime",
        "riser",
        "sub_impact",
        "whoosh",
        "creak",
        "wind",
        "fire",
        "water",
        "retro",
    ];
    let cues: Vec<_> = (0..96)
        .map(|i| {
            serde_json::json!({
                "frame": i*3, "preset": presets[i%presets.len()],
                "repeat": 8, "repeat_gap_ms": 57, "duration_ms": 270,
                "gain": 0.06, "pan": (i%7) as f64/4.-0.75,
                "reverb": if i%5==0 {0.2} else {0.}
            })
        })
        .collect();
    let sheet: SfxCueSheet = serde_json::from_value(
        serde_json::json!({"fps":30,"sample_rate":48000,"total_frames":330,"cues":cues}),
    )
    .unwrap();
    let now = std::time::Instant::now();
    let (_, samples) = synthesize_cue_sheet_audio(&sheet).unwrap();
    let us = now.elapsed().as_micros();
    let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    std::fs::File::create_new(path)?.write_all(&bytes)?;
    println!("{us}");
    Ok(())
}
