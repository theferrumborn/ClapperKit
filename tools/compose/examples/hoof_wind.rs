//! Add frame-locked mono hoof impacts and wind to a ten-second gallop project.
#[path = "shared/noise.rs"]
mod noise;
use serde_json::{Value, json};
use std::{f64::consts::TAU, fs, path::Path};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const RATE: u32 = 48000;
const SAMPLES: u32 = RATE * 10;

fn samples() -> impl Iterator<Item = i16> {
    let mut noise = noise::Noise::new(20261103);
    let mut wind = 0.;
    (0..SAMPLES).map(move |n| {
        // Combine 27 and 26 bits before scaling to preserve the original seeded PCM.
        let u = (u64::from(noise.word() >> 5) << 26) | u64::from(noise.word() >> 6);
        let random = u as f64 / (1u64 << 52) as f64 - 1.;
        wind = 0.995 * wind + 0.005 * random;
        let mut value = 0.12 * wind;
        let interval = 9 * RATE / 30;
        let local = n % interval;
        if local < 6720 {
            let t = f64::from(local) / f64::from(RATE);
            let variation = 0.85 + 0.1 * f64::from((n / interval) % 3);
            value += variation
                * (-32. * t).exp()
                * (0.28 * (TAU * (83. * t - 55. * t * t)).sin() + 0.055 * random);
        }
        (value.clamp(-0.95, 0.95) * 32767.).round_ties_even() as i16
    })
}

fn copy_assets(source: &Path, dest: &Path) -> Result<()> {
    fs::create_dir(dest)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let target = dest.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_assets(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), target)?;
        } else {
            return Err("only regular project assets are allowed".into());
        }
    }
    Ok(())
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [source, out] = args.as_slice() else {
        return Err("usage: hoof_wind PROJECT NEW_DIRECTORY".into());
    };
    let source = fs::canonicalize(source)?;
    let output = Path::new(out);
    let mut doc: Value = serde_json::from_slice(&fs::read(source.join("scene.json"))?)?;
    if doc["fps"] != json!({"numerator":30,"denominator":1}) || doc["duration_frames"] != 300 {
        return Err("expected 300 frames at 30 fps".into());
    }
    let frames: Vec<_> = (0..300_u32).step_by(9).collect();
    let cues: Vec<_> = frames
        .iter()
        .map(|frame| {
            let sample = frame * RATE / 30;
            json!({"text":format!("hoof-{frame}"),"start_sample":sample,"end_sample":sample+1})
        })
        .collect();
    doc["audio"] = json!({"sample_rate":RATE,"channels":1,"assets":[{"id":"ambience","path":"assets/hoof-wind.wav"}],
        "tracks":[{"id":"ambience","asset":"ambience","start_frame":0,"end_frame":300,"source_start_sample":0,"source_end_sample":SAMPLES,"channel_map":[[1]]}],"word_cues":cues});
    let bytes = serde_json::to_vec(&doc)?;
    rve_scene::parse_scene_bytes(&bytes)?
        .validate()
        .map_err(|e| format!("{e:?}"))?;
    let assets = source.join("assets").canonicalize()?;
    let parent = output
        .parent()
        .ok_or("expected an output directory name")?
        .join(".");
    fs::create_dir_all(&parent)?;
    if parent.canonicalize()?.starts_with(&assets) || !assets.starts_with(&source) {
        return Err("assets must be inside input and separate from output".into());
    }
    fs::create_dir(output)?;
    copy_assets(&assets, &output.join("assets"))?;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(output.join("assets/hoof-wind.wav"), spec)?;
    for sample in samples() {
        writer.write_sample(sample)?
    }
    writer.finalize()?;
    fs::write(output.join("scene.json"), bytes)?;
    println!(
        "{}",
        json!({"output":output,"sample_rate":RATE,"sample_frames":SAMPLES,"cue_frames":frames,"source":"procedural synthetic audio"})
    );
    Ok(())
}
