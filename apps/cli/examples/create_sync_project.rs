//! An original fractional-FPS flash/click fixture; every source sample is synthesized here.
// Generated scenes and their receipts use the current scene schema.
use rve_scene::Scene;
use serde_json::json;
use std::{
    error::Error,
    fs,
    io::{BufWriter, Write},
    path::PathBuf,
};
const FLASHES: [u64; 4] = [17, 60, 150, 299];
const SAMPLE_RATE: u64 = 48_000;
const TOTAL_FRAMES: u64 = 300;
fn sample_at(frame: u64) -> u64 {
    frame * 1001 * SAMPLE_RATE / 30_000
}
fn main() -> Result<(), Box<dyn Error>> {
    let directory = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("examples/sync-study"));
    let total = sample_at(TOTAL_FRAMES);
    let words = ["ışık", "ritim", "eşleşme", "bitiş"];
    let layers:Vec<_>=FLASHES.iter().map(|frame|json!({"id":format!("flash-{frame}"),"content":{"type":"rect","width":320,"height":180},"color":[1,1,1,1],"start_frame":frame,"end_frame":frame+1})).collect();
    let cues:Vec<_>=FLASHES.iter().zip(words).map(|(frame,text)|json!({"text":text,"start_sample":sample_at(*frame),"end_sample":sample_at(*frame)+4})).collect();
    let scene: Scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(
        &json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"Original fractional flash and click study","width":320,"height":180,"fps":{"numerator":30000,"denominator":1001},"duration_frames":TOTAL_FRAMES,"seed":20261030,"background":[0,0,0,1],"fonts":[],"layers":layers,"audio":{"sample_rate":48000,"channels":1,"assets":[{"id":"clicks","path":"assets/clicks.wav"}],"tracks":[{"id":"synchronized-clicks","asset":"clicks","start_frame":0,"end_frame":TOTAL_FRAMES,"source_start_sample":0,"source_end_sample":total,"gain":1,"channel_map":[[1]],"fade_in_samples":0,"fade_out_samples":0,"loop":false}],"word_cues":cues}}),
    )?)?;
    scene
        .validate()
        .map_err(|errors| format!("invalid original fixture: {errors:?}"))?;
    fs::create_dir(&directory)?;
    fs::create_dir(directory.join("assets"))?;
    let mut wav = BufWriter::new(
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(directory.join("assets/clicks.wav"))?,
    );
    // The tiny independent PCM16 writer makes source pulse locations directly inspectable.
    let data_bytes = u32::try_from(total.checked_mul(2).ok_or("source byte overflow")?)?;
    wav.write_all(b"RIFF")?;
    wav.write_all(&(data_bytes + 36).to_le_bytes())?;
    wav.write_all(b"WAVEfmt ")?;
    wav.write_all(&16u32.to_le_bytes())?;
    wav.write_all(&1u16.to_le_bytes())?;
    wav.write_all(&1u16.to_le_bytes())?;
    wav.write_all(&48000u32.to_le_bytes())?;
    wav.write_all(&96000u32.to_le_bytes())?;
    wav.write_all(&2u16.to_le_bytes())?;
    wav.write_all(&16u16.to_le_bytes())?;
    wav.write_all(b"data")?;
    wav.write_all(&data_bytes.to_le_bytes())?;
    for sample in 0..total {
        let active = FLASHES.iter().any(|frame| {
            let start = sample_at(*frame);
            (start..start + 4).contains(&sample)
        });
        wav.write_all(&(if active { 16384i16 } else { 0 }).to_le_bytes())?;
    }
    wav.flush()?;
    wav.get_ref().sync_all()?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join("scene.json"))?;
    file.write_all(&serde_json::to_vec_pretty(&scene)?)?;
    file.sync_all()?;
    let report = json!({"authorship":"original Rust-generated four-sample pulses and solid flashes; manual Turkish cues","scene":directory.join("scene.json"),"source_wav":directory.join("assets/clicks.wav"),"fps":{"numerator":30000,"denominator":1001},"duration_frames":TOTAL_FRAMES,"sample_rate":SAMPLE_RATE,"sample_frames":total,"flash_frames":FLASHES,"pulse_starts":FLASHES.map(sample_at),"pulse_length":4,"pulse_pcm16":16384,"width":320,"height":180});
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join("expectations.json"))?;
    file.write_all(&serde_json::to_vec_pretty(&report)?)?;
    file.sync_all()?;
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}
