//! Build two native grid variants and a stereo cue study using the local Rust CLI.
use serde_json::{Value, json};
use std::{env, fs, path::Path, process::Command};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const CUES: [i64; 4] = [30, 90, 150, 210];
const RATE: i64 = 48000;

fn triangle(i: i64, hz: i64, scale: i64) -> i64 {
    // Euclidean division keeps negative waveform samples rounded down.
    ((2 * (2 * (i * hz % RATE) - RATE).abs() - RATE) * scale).div_euclid(RATE)
}

fn write_score(path: &Path) -> Result<()> {
    let mut writer = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 2,
            sample_rate: RATE as u32,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for i in 0..10 * RATE {
        let local = i % (RATE / 2);
        let bass = [110, 98, 131, 87][(i / (RATE / 2) % 4) as usize];
        let env = local.min(240) * (RATE / 2 - 1 - local).min(2400);
        let click = CUES.iter().any(|f| (0..16).contains(&(i - f * 1600)));
        for ch in 0..2 {
            let note =
                [440, 554, 659, 880, 659, 554, 392, 494][((i / (RATE / 4) + 2 * ch) % 8) as usize];
            let mut v = ((triangle(i, bass, 2500) + triangle(i + 113 * ch, note, 1800)) * env)
                .div_euclid(240 * 2400)
                + triangle(i + 97 * ch, 55, 600);
            if click {
                v += if ch == 0 { 12000 } else { -10000 };
            }
            writer.write_sample(i16::try_from(v)?)?;
        }
    }
    writer.finalize()?;
    Ok(())
}

fn load(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() != 2 {
        return Err("usage: synthwave RVE NEW_DIRECTORY".into());
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/synthwave-recipes");
    let out = Path::new(&args[1]);
    fs::create_dir(out)?;
    fs::create_dir(out.join("assets"))?;
    for file in ["assets/NotoSans-Regular.ttf", "assets/OFL.txt"] {
        fs::copy(root.join(file), out.join(file))?;
    }
    let save = |scene: &Value, name: &str| -> Result<()> {
        let file = out.join(format!("{name}.scene.json"));
        fs::write(&file, serde_json::to_vec_pretty(scene)?)?;
        if !Command::new(&args[0])
            .arg("validate")
            .arg(file)
            .status()?
            .success()
        {
            return Err("validation failed".into());
        }
        Ok(())
    };
    for theme in ["violet", "copper"] {
        let mut scene = load(&root.join(format!("{theme}-tape.scene.json")))?;
        let config = root.join(format!("{theme}-native3d.grid.json"));
        let index = usize::try_from(
            load(&config)?["insert_index"]
                .as_u64()
                .ok_or("missing grid index")?,
        )?;
        let layers = scene["layers"].as_array_mut().ok_or("missing layers")?;
        let old = layers
            .get(index)
            .filter(|l| l["id"] == format!("r.{theme}.grid"))
            .ok_or("unexpected grid position")?
            .clone();
        layers.retain(|l| l["id"] != old["id"] && l["id"] != format!("r.{theme}.moving-grid"));
        scene["compositions"] = json!([]);
        scene["name"] = json!(format!(
            "{} / native perspective grid",
            scene["name"].as_str().ok_or("missing title")?
        ));
        let base = out.join(format!("{theme}-base.scene.json"));
        let raw = out.join(format!("{theme}-raw.scene.json"));
        fs::write(&base, serde_json::to_vec_pretty(&scene)?)?;
        if !Command::new(&args[0])
            .arg("prepare-perspective-grid")
            .arg(base)
            .arg("--config")
            .arg(config)
            .arg("--output")
            .arg(&raw)
            .status()?
            .success()
        {
            return Err("grid preparation failed".into());
        }
        let mut scene = load(&raw)?;
        let offset = scene["height"].as_f64().ok_or("missing height")? * 0.11;
        let grid = &mut scene["layers"][index];
        for key in ["transform", "animations", "effects"] {
            grid[key] = old[key].clone();
        }
        grid["content"]["scene"]["samples"] = json!("fixed4");
        for key in ["scale_x", "scale_y"] {
            grid["transform"][key] = json!(1.0);
        }
        grid["transform"]["y"] = json!(offset);
        save(&scene, &format!("{theme}-native3d"))?;
        if theme == "violet" {
            // Keep editable cue overlays and channel routing in the checked-in score layout.
            let layout = load(&root.join("pulses.layout.json"))?;
            scene["name"] = layout["name"].clone();
            scene["audio"] = layout["audio"].clone();
            scene["layers"]
                .as_array_mut()
                .ok_or("missing grid layers")?
                .extend(
                    layout["layers"]
                        .as_array()
                        .ok_or("missing cues")?
                        .iter()
                        .filter(|l| {
                            l["id"]
                                .as_str()
                                .is_some_and(|s| s.starts_with("audio-cue-"))
                        })
                        .cloned(),
                );
            write_score(&out.join("assets/violet-native3d-sync.wav"))?;
            save(&scene, "violet-native3d-audio")?;
        }
    }
    Ok(())
}
