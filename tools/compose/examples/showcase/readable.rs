use super::*;

fn copy_assets(input: &Path, output: &Path) -> Result<()> {
    fs::create_dir(output)?;
    for item in fs::read_dir(input)? {
        let item = item?;
        let target = output.join(item.file_name());
        let kind = item.file_type()?;
        if kind.is_dir() {
            copy_assets(&item.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(item.path(), target)?;
        } else {
            return Err("only regular files and folders are allowed".into());
        }
    }
    Ok(())
}

pub(super) fn edit(input: &Path, output: &Path, size: u64, gain: f64) -> Result<()> {
    if !(15..=28).contains(&size) || !(1.0..=1.6).contains(&gain) {
        return Err("expected size 15..28 and gain 1..1.6".into());
    }
    let source = input.canonicalize()?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    if parent.starts_with(&source) {
        return Err("output must be outside the source tree".into());
    }
    let mut scene: Value = serde_json::from_slice(&fs::read(source.join("scene.json"))?)?;
    if scene["width"] != 1920 || scene["height"] != 1080 {
        return Err("expected a 1920×1080 HUD".into());
    }
    let layers = scene["layers"].as_array_mut().ok_or("missing layers")?;
    for id in ["l3", "l4", "r3", "r4", "c1", "c2", "footer"] {
        let layer = layers
            .iter_mut()
            .find(|l| l["id"] == id && l["content"]["type"] == "text")
            .ok_or_else(|| format!("missing {id}"))?;
        let previous = layer["content"]["size"]
            .as_f64()
            .ok_or("invalid font size")?;
        if previous < size as f64 {
            layer["content"]["size"] = json!(size);
        }
        for i in 0..3 {
            layer["color"][i] =
                json!((layer["color"][i].as_f64().ok_or("invalid color")? * gain).min(1.));
        }
        if let Some(y) = match id {
            "l3" => Some(494),
            "c1" => Some(180),
            "c2" => Some(905),
            _ => None,
        } {
            layer["transform"]["y"] = json!(y);
        }
    }
    let bytes = checked(&scene)?;
    let svg = fs::read_to_string(source.join("assets/plate.svg"))?;
    if !svg.contains("stroke-width=\"1\"") {
        return Err("expected HUD hairlines".into());
    }
    fs::create_dir(output)?;
    copy_assets(&source.join("assets"), &output.join("assets"))?;
    fs::write(
        output.join("assets/plate.svg"),
        svg.replace("stroke-width=\"1\"", "stroke-width=\"1.5\""),
    )?;
    fs::write(output.join("scene.json"), bytes)?;
    Ok(())
}

pub(super) fn measure(root: &Path) -> Result<()> {
    let mut result = json!({});
    for (name, folder, y) in [
        ("baseline", "decoded-baseline", 270),
        ("readable", "decoded-v3", 180),
    ] {
        let bytes = fs::read(root.join(folder).join("frame-00000000000000000060.rgba8"))?;
        if bytes.len() != 1920 * 1080 * 4 {
            return Err("incorrect RGBA frame length".into());
        }
        let mut values = Vec::new();
        for row in y..y + 35 {
            for x in 715..960 {
                let i = 4 * (row * 1920 + x);
                values.push(
                    0.2126 * f64::from(bytes[i])
                        + 0.7152 * f64::from(bytes[i + 1])
                        + 0.0722 * f64::from(bytes[i + 2]),
                );
            }
        }
        values.sort_by(f64::total_cmp);
        // Linear interpolation between adjacent order statistics matches the source study.
        let percentile = |p: f64| {
            let index = (values.len() - 1) as f64 * p;
            let i = index.floor() as usize;
            values[i] + (values[i + 1] - values[i]) * index.fract()
        };
        let median = percentile(0.5);
        let p99 = percentile(0.99);
        result[name] = json!({"box":[715,y,960,y+35],"median_luma_code":median,"p99_luma_code":p99,"p99_minus_median":p99-median});
    }
    println!(
        "{}",
        json!({"frame":60,"measurement":"decoded 709-weighted code values; not WCAG or OCR","results":result})
    );
    Ok(())
}
