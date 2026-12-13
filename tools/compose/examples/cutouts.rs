//! Bake independent cutout angle schedules into a shared RVE pose timeline.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, env, fs, io::Write, path::PathBuf};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Layout {
    version: u32,
    cutouts: Vec<Cutout>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cutout {
    layer: String,
    pivot: [f64; 2],
    angles: Vec<Key>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    frame: u64,
    degrees: f64,
}
fn angle(keys: &[Key], frame: u64) -> f64 {
    // A key on another bone must not change this bone's interpolation.
    for pair in keys.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if frame <= b.frame {
            let t = (frame - a.frame) as f64 / (b.frame - a.frame) as f64;
            return a.degrees * (1. - t) + b.degrees * t;
        }
    }
    keys.last().map_or(0., |k| k.degrees)
}
fn prepare(source: &[u8], config: &[u8]) -> Result<Vec<u8>> {
    let layout: Layout = serde_json::from_slice(config)?;
    let mut scene: Value = serde_json::from_slice(source)?;
    if layout.version != 1
        || !(1..=8).contains(&layout.cutouts.len())
        || !scene["rig"].is_null()
        || ["authoring", "authoring_instances"]
            .iter()
            .any(|k| !scene[*k].is_null() && scene[*k] != json!([]))
    {
        return Err("expected layout v1 with 1–8 cutouts and an unrigged, expanded scene".into());
    }
    let duration = scene["duration_frames"]
        .as_u64()
        .ok_or("missing duration")?;
    let layers = scene["layers"].as_array_mut().ok_or("missing layers")?;
    let mut frames = BTreeSet::new();
    let mut bones = Vec::new();
    for (index, item) in layout.cutouts.iter().enumerate() {
        let keys = &item.angles;
        if !item.pivot.iter().all(|p| (0.0..=4096.0).contains(p))
            || !(2..=32).contains(&keys.len())
            || keys[0].frame != 0
            || keys
                .iter()
                .any(|k| k.frame >= duration || k.degrees.abs() > 3600.)
            || keys.windows(2).any(|w| w[0].frame >= w[1].frame)
        {
            return Err(format!("invalid pivot or angle keys for {}", item.layer).into());
        }
        let layer = layers
            .iter_mut()
            .find(|v| v["id"] == item.layer)
            .ok_or("missing layer")?;
        if layer["content"]["type"] != "composition"
            || ["rig_attachment", "mask", "motion_path", "timeline"]
                .iter()
                .any(|k| !layer[*k].is_null())
        {
            return Err(format!("expected an unattached composition for {}", item.layer).into());
        }
        let transform = &mut layer["transform"];
        if ["scale_x", "scale_y"]
            .iter()
            .any(|a| transform[*a].as_f64().unwrap_or(1.) != 1.)
            || transform["rotation_degrees"].as_f64().unwrap_or(0.) != 0.
        {
            return Err("expected unscaled, unrotated cutout".into());
        }
        let [x, y] = item.pivot;
        let bone = format!("cutout-pivot-{index}");
        bones.push(json!({"id":bone,"rest":{"x":transform["x"].as_f64().ok_or("missing x")?+x,"y":transform["y"].as_f64().ok_or("missing y")?+y}}));
        transform["x"] = json!(-x);
        transform["y"] = json!(-y);
        transform["rotation_degrees"] = json!(0);
        layer["animations"]
            .as_array_mut()
            .ok_or("missing animations")?
            .retain(|v| !matches!(v["property"].as_str(), Some("x" | "y" | "rotation_degrees")));
        layer["rig_attachment"] = json!({"bone":bone,"mask_space":"owner"});
        frames.extend(keys.iter().map(|k| k.frame));
    }
    let mut poses = Vec::new();
    let mut playback = Vec::new();
    for frame in frames {
        let name = format!("continuous-{frame}");
        let delta=layout.cutouts.iter().zip(&bones).map(|(item,bone)|json!({"bone":bone["id"],"delta":{"rotation_degrees":angle(&item.angles,frame)}})).collect::<Vec<_>>();
        poses.push(json!({"id":name,"bones":delta}));
        playback.push(json!({"frame":frame,"value":name,"easing":{"type":"linear"}}));
    }
    scene["rig"] = json!({"bones":bones,"poses":poses,"expressions":[],"playback":{"poses":playback,"expressions":[]}});
    scene["name"] = json!(format!(
        "{} / CONTINUOUS PIVOTS",
        scene["name"].as_str().ok_or("missing name")?
    ));
    let bytes = serde_json::to_vec_pretty(&scene)?;
    rve_scene::parse_scene_bytes(&bytes)?
        .validate()
        .map_err(|errors| format!("{errors:?}"))?;
    Ok(bytes)
}
fn main() -> Result<()> {
    let args = env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let [source, config, out] = args.as_slice() else {
        return Err("usage: cutouts SOURCE LAYOUT NEW_SCENE".into());
    };
    let cwd = env::current_dir()?;
    if cwd
        .join(source)
        .parent()
        .ok_or("missing source parent")?
        .canonicalize()?
        != cwd
            .join(out)
            .parent()
            .ok_or("missing output parent")?
            .canonicalize()?
    {
        return Err("output must stay beside the source to preserve asset paths".into());
    }
    let bytes = prepare(&fs::read(source)?, &fs::read(config)?)?;
    fs::File::create_new(out)?.write_all(&bytes)?;
    Ok(())
}
#[test]
fn paired_layouts_preserve_pose_curves() -> Result<()> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/collage-recipes");
    for name in ["field", "signal"] {
        let generated: Value = serde_json::from_slice(&prepare(
            &fs::read(dir.join(format!("{name}.scene.json")))?,
            &fs::read(dir.join(format!("{name}-continuous.layout.json")))?,
        )?)?;
        let expected: Value = serde_json::from_slice(&fs::read(
            dir.join(format!("{name}-continuous.scene.json")),
        )?)?;
        assert_eq!(generated["rig"]["poses"], expected["rig"]["poses"]);
        assert_eq!(generated["rig"]["playback"], expected["rig"]["playback"]);
    }
    Ok(())
}
