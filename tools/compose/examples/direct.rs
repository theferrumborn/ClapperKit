//! Preview a scoped text edit, or save it to an explicitly new neighbouring scene.
use rve_scene::{Property, Scene};
use std::{io::Write, path::Path};
fn edit(mut scene: Scene, text: &str) -> Result<(Scene, Vec<String>), String> {
    let fields: Vec<_> = text.split_whitespace().collect();
    let mut changes = vec![];
    if fields == ["opaklıkları", "düzelt"] || fields == ["fix", "opacity"] {
        // Repair only unambiguous numeric range violations. Validate everything after repair.
        for layer in &mut scene.layers {
            if !(0.0..=1.).contains(&layer.transform.opacity) {
                changes.push(format!("{} opacity {}", layer.id, layer.transform.opacity));
                layer.transform.opacity = layer.transform.opacity.clamp(0., 1.);
            }
            for track in &mut layer.animations {
                if track.property == Property::Opacity {
                    for key in &mut track.keyframes {
                        if !(0.0..=1.).contains(&key.value) {
                            changes.push(format!(
                                "{} opacity frame {} {}",
                                layer.id, key.frame, key.value
                            ));
                            key.value = key.value.clamp(0., 1.);
                        }
                    }
                }
            }
        }
    } else {
        let (id, word, num) = match fields.as_slice() {
            [id, num, "piksel", direction, "taşı"]
            | [id, num, "derece", direction]
            | [id, direction, num] => (*id, *direction, *num),
            ["move", id, num, direction] => (*id, *direction, *num),
            _ => {
                return Err("expected ID 12 piksel sağa taşı, ID opacity 0.5 or fix opacity".into());
            }
        };
        let n = num.parse::<f64>().map_err(|_| "expected number")?;
        if !n.is_finite() {
            return Err("nonfinite edit".into());
        }
        let (prop, value, relative) = match word {
            "sağa" | "right" => (Property::X, n, true),
            "sola" | "left" => (Property::X, -n, true),
            "yukarı" | "up" => (Property::Y, -n, true),
            "aşağı" | "down" => (Property::Y, n, true),
            "döndür" | "rotate" => (Property::RotationDegrees, n, true),
            "opacity" | "opaklık" if (0.0..=1.).contains(&n) => (Property::Opacity, n, false),
            _ => return Err("unknown action or invalid opacity".into()),
        };
        let layer = scene
            .layers
            .iter_mut()
            .find(|l| l.id == id)
            .ok_or("unknown root layer")?;
        let t = &mut layer.transform;
        let target = match prop {
            Property::X => &mut t.x,
            Property::Y => &mut t.y,
            Property::RotationDegrees => &mut t.rotation_degrees,
            _ => &mut t.opacity,
        };
        let before = *target;
        if let Some(track) = layer.animations.iter_mut().find(|t| t.property == prop) {
            if !relative {
                return Err("animated opacity needs explicit key edits".into());
            }
            for k in &mut track.keyframes {
                k.value += value
            }
        }
        *target = if relative { before + value } else { value };
        changes.push(format!("{id} {prop:?} {before} -> {target}"));
    }
    scene.validate().map_err(|e| format!("{e:?}"))?;
    Ok((scene, changes))
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if !(2..=3).contains(&args.len()) {
        return Err("direct SCENE REQUEST [NEW_SCENE]".into());
    }
    let path = Path::new(&args[0]);
    let input = std::fs::read(path)?;
    let scene = rve_scene::parse_scene_bytes(&input)?;
    let (next, changes) = edit(scene, &args[1])?;
    if let Some(file) = args.get(2) {
        let parent = |p: &Path| {
            p.parent()
                .filter(|s| !s.as_os_str().is_empty())
                .unwrap_or(Path::new("."))
                .canonicalize()
        };
        if parent(Path::new(file))? != parent(path)? {
            return Err("keep output beside source".into());
        }
        let bytes = serde_json::to_vec_pretty(&next)?;
        rve_scene::parse_scene_bytes(&bytes)?
            .validate()
            .map_err(|e| format!("{e:?}"))?;
        std::fs::File::create_new(file)?.write_all(&bytes)?;
    }
    println!(
        "{}",
        serde_json::json!({"changes":changes,"output":args.get(2)})
    );
    Ok(())
}

#[test]
fn request_preserves_tracks_and_repairs_only_opacity() -> Result<(), String> {
    use rve_compose::{Animation, Color, Film, Layer};
    let scene = Film::new(120, 80, 30, 10)
        .add(
            Layer::rect("kapi", 15., 10., 16., 32., Color::rgb(0.3, 0.6, 0.9))
                .animate(Animation::linear("x", [(0, 15.), (9, 31.)])),
        )
        .validated_scene()?;
    let (mut scene, _) = edit(scene, "kapi 12 piksel sağa taşı")?;
    assert_eq!(scene.layers[0].animations[0].keyframes[1].value, 43.);
    scene.layers[0].transform.opacity = 1.7;
    let (scene, changes) = edit(scene, "opaklıkları düzelt")?;
    assert_eq!(changes.len(), 1);
    assert_eq!(scene.layers[0].transform.opacity, 1.);
    assert!(edit(scene, "missing 3 piksel sola taşı").is_err());
    Ok(())
}
