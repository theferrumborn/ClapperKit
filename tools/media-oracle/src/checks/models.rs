use super::*;
mod lighting;
pub(super) use lighting::lights; // Animated light pose and shutter checks.
// Rebuild only the JSON chunk, preserving the binary payload and alignment.
fn split(p: &Path) -> Result<(V, Vec<u8>)> {
    let data = fs::read(p)?;
    assert_eq!(&data[16..20], b"JSON");
    let end = 20 + u32::from_le_bytes(data[12..16].try_into()?) as usize;
    assert_eq!(&data[end + 4..end + 8], b"BIN\0");
    Ok((
        serde_json::from_slice(&data[20..end])?,
        data[end + 8..].to_vec(),
    ))
}
fn glb(path: &Path, doc: &V, mut bin: Vec<u8>) -> Result<()> {
    let mut meta = serde_json::to_vec(doc)?;
    while meta.len() % 4 != 0 {
        meta.push(32)
    }
    while bin.len() % 4 != 0 {
        bin.push(0)
    }
    let mut out = b"glTF".to_vec();
    for v in [2, 28 + meta.len() + bin.len(), meta.len()] {
        out.extend((v as u32).to_le_bytes())
    }
    out.extend(b"JSON");
    out.extend(meta);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(bin);
    Ok(fs::write(path, out)?)
}
fn restore(c: &Check, scene: &Path, max: &str) -> Result<PathBuf> {
    let dst = scene.with_extension("rvedecl");
    let folder = scene.with_extension("restored");
    c.call(&[
        "project",
        "package-captured",
        path(scene),
        "--max-bytes",
        max,
        "--output",
        path(&dst),
    ])?;
    c.call(&[
        "project",
        "restore-declared",
        path(&dst),
        "--max-bytes",
        max,
        "--output",
        path(&folder),
    ])?;
    let restored = folder.join("scene.json");
    assert_eq!(
        c.call(&["validate", path(scene)])?["content_hash"],
        c.call(&["validate", path(&restored)])?["content_hash"]
    );
    Ok(restored)
}
pub(super) fn signal(c: &mut Check, backend: &str, hd: bool) -> Result<()> {
    let backends = match backend {
        "cpu" => vec!["cpu"],
        "gpu" => vec!["gpu"],
        "both" => vec!["cpu", "gpu"],
        _ => return Err("invalid backend".into()),
    };
    let src = Path::new("examples/gltf-import/emissive-signal-panel.glb");
    let (mut doc, bin) = split(src)?;
    let mut changed = 0;
    for m in doc["materials"].as_array_mut().unwrap() {
        if m.get("emissiveTexture").is_some() {
            changed += 1;
            m["emissiveFactor"] = json!([0, 0, 0]);
        }
    }
    assert_eq!(changed, 1);
    let zero = c.work.join("zero.glb");
    glb(&zero, &doc, bin)?;
    for (w, h) in [(640, 360), (1920, 1080)]
        .into_iter()
        .take(1 + usize::from(hd))
    {
        let mut scenes = vec![];
        for (label, input) in [("expanded", src), ("linked", src), ("zero", &zero)] {
            let dir = c.work.join(format!("{label}-{w}"));
            fs::create_dir(&dir)?;
            let file = dir.join("scene.json");
            let ww = w.to_string();
            let hh = h.to_string();
            let mut args = vec![
                "model",
                "import",
                path(input),
                "--output",
                path(&file),
                "--width",
                &ww,
                "--height",
                &hh,
                "--fps",
                "30000/1001",
                "--frames",
                "4",
                "--pbr",
                "--scene-lights",
            ];
            if label != "expanded" {
                args.push("--linked")
            }
            let r = c.call(&args)?;
            assert_eq!(r["textures"], 3);
            assert_eq!(r["source_light_count"], 2);
            let mut scene = read(&file)?;
            assert_eq!(scene["duration_frames"], 4);
            scene["layers"][0]["animations"] = json!([{"property":"x","keyframes":[{"frame":0,"value":0},{"frame":3,"value":18}]}]);
            write(&file, &scene)?;
            if label == "linked" {
                assert_eq!(scene["layers"][0]["content"]["type"], "scene3d_asset");
                assert_eq!(scene["assets"].as_array().unwrap().len(), 1);
                assert_eq!(
                    fs::read(dir.join(scene["assets"][0]["path"].as_str().unwrap()))?,
                    fs::read(src)?
                );
            }
            scenes.push(file)
        }
        let zero_path = scenes.pop().unwrap();
        let mut expanded = read(&scenes[0])?;
        let layer = &mut expanded["layers"][0]["content"];
        assert_eq!(layer["type"], "scene3d_textured");
        let t = &layer["textures"];
        let mut ids = std::collections::HashSet::new();
        for key in ["materials", "metallic_roughness", "emissive"] {
            assert_eq!(t[key].as_array().unwrap().len(), 1);
            ids.insert(t[key][0]["asset"].as_str().unwrap());
        }
        assert_eq!(ids.len(), 3);
        if w == 640 {
            scenes.push(restore(c, &scenes[1], "16777216")?)
        }
        let dense = scenes[0].with_file_name("dense.json");
        let plain = scenes[0].with_file_name("plain.json");
        if w == 1920 {
            let screen = layer["scene"]["objects"]
                .as_array()
                .unwrap()
                .iter()
                .find(|o| o["material"] == t["emissive"][0]["material"])
                .unwrap()
                .clone();
            layer["scene"]["objects"] = V::Array(
                (0..12)
                    .map(|i| {
                        let mut o = screen.clone();
                        o["id"] = json!(format!("screen-{i}"));
                        o
                    })
                    .collect(),
            );
            write(&dense, &expanded)?;
            expanded["layers"][0]["content"] =
                json!({"type":"scene3d","scene":expanded["layers"][0]["content"]["scene"]});
            write(&plain, &expanded)?;
        }
        for &b in &backends {
            let first = c.image(&scenes[0], b, 0, (w, h))?;
            let last = c.image(&scenes[0], b, 3, (w, h))?;
            for s in &scenes[1..] {
                assert!(first == c.image(s, b, 0, (w, h))? && last == c.image(s, b, 3, (w, h))?)
            }
            if w == 640 {
                if b == "cpu" {
                    assert!(
                        first
                            == png(
                                Path::new(
                                    "examples/gltf-import/goldens/emissive-signal-panel-pbr-640x360.png"
                                ),
                                w,
                                h
                            )?
                    )
                }
                assert!(
                    diff(&first, &last, 0) > 100
                        && diff(&first, &c.image(&zero_path, b, 0, (w, h))?, 0) > 100
                )
            } else {
                c.image(&plain, b, 0, (w, h))?;
                let bad = c.work.join("rejected.png");
                let error = c.reject(&[
                    "preview",
                    path(&dense),
                    "--backend",
                    b,
                    "--frame",
                    "0",
                    "--no-cache",
                    "--output",
                    path(&bad),
                ])?;
                assert!(
                    !bad.exists()
                        && (error.to_ascii_lowercase().contains("budget")
                            || error.contains("work exceeds limit"))
                );
            }
            let mut prev = None;
            for s in &scenes {
                let data = c.video(s, b, (w, h), 4, (30000, 1001), 80)?.yuv;
                if let Some(ref p) = prev {
                    assert!(p == &data)
                }
                prev = Some(data)
            }
        }
    }
    Ok(())
}
pub(super) fn reflection(
    c: &mut Check,
    before: Option<&str>,
    baseline: Option<&str>,
    video: bool,
    hd: bool,
) -> Result<()> {
    assert!(!(before.is_some() && baseline.is_some()));
    let src = Path::new("examples/native3d-environment");
    let mut doc = read(&src.join("scene.json"))?;
    assert_eq!(doc["fps"], json!({"numerator":30,"denominator":1}));
    assert!(doc["duration_frames"].as_u64().unwrap() >= 60);
    for asset in doc["assets"].as_array().unwrap() {
        let from = src.join(asset["path"].as_str().unwrap()).canonicalize()?;
        let rel = from.strip_prefix(src.canonicalize()?)?;
        let dst = c.work.join(rel);
        fs::create_dir_all(dst.parent().unwrap())?;
        fs::copy(from, dst)?;
    }
    for (w, h, mode) in [(640, 360, "fixed4"), (1920, 1080, "center")]
        .into_iter()
        .take(1 + usize::from(hd))
    {
        for (key, v) in [("width", w), ("height", h)] {
            doc[key] = json!(v);
            doc["layers"][0]["content"]["scene"][key] = json!(v)
        }
        doc["layers"][0]["content"]["scene"]["samples"] = json!(mode);
        let file = c.work.join(format!("receiver-{w}.json"));
        write(&file, &doc)?;
        let dark = c.work.join(format!("dark-{w}.json"));
        let mut off = doc.clone();
        off["layers"][0]["content"]["scene"]
            .as_object_mut()
            .unwrap()
            .remove("environment_asset");
        write(&dark, &off)?;
        let mut refs = vec![];
        for f in [0, 30, 59] {
            let mut pair = vec![];
            for b in ["cpu", "gpu"] {
                let image = c.image(&file, b, f, (w, h))?;
                if w == 640 {
                    assert!(diff(&image, &c.image(&dark, b, f, (w, h))?, 3) >= 100);
                    if let Some(old) = before {
                        let orig = std::mem::replace(&mut c.bin, fs::canonicalize(old)?);
                        let p = c.image(&file, b, f, (w, h))?;
                        c.bin = orig;
                        assert!(diff(&image, &p, 3) >= 100)
                    }
                    if let Some(dir) = baseline {
                        let prefix = if b == "cpu" { "cpu-" } else { "" };
                        assert!(
                            diff(
                                &image,
                                &png(
                                    &Path::new(dir).join(format!("ibl-before-{prefix}{f}.png")),
                                    w,
                                    h
                                )?,
                                3
                            ) >= 100
                        )
                    }
                }
                pair.push(image)
            }
            parity(&pair[0], &pair[1], 3, if w == 640 { 230 } else { 2074 });
            refs.push(pair)
        }
        if w != 640 {
            continue;
        }
        for b in 0..2 {
            assert!(diff(&refs[0][b], &refs[2][b], 3) >= 1000)
        }
        if video {
            let m = c.video(&file, "gpu", (w, h), 60, (30, 1), 40)?;
            assert!(m.limited709);
            let mut decoded = vec![];
            for (i, f) in [0, 30, 59].into_iter().enumerate() {
                let rgb = m.rgb[f * w * h * 3..(f + 1) * w * h * 3]
                    .iter()
                    .map(|&v| {
                        let x = v as f64 / 255.;
                        let l = if x < 0.081 {
                            x / 4.5
                        } else {
                            ((x + 0.099) / 1.099).powf(1. / 0.45)
                        };
                        let s = if l <= 0.0031308 {
                            12.92 * l
                        } else {
                            1.055 * l.powf(1. / 2.4) - 0.055
                        };
                        (255. * s).round() as u8
                    })
                    .collect::<Vec<_>>();
                let err = rgb
                    .iter()
                    .zip(refs[i][1].chunks_exact(4).flat_map(|v| &v[..3]))
                    .map(|(&a, &b)| (a as f64 - b as f64).powi(2))
                    .sum::<f64>();
                let psnr = 10. * (255. * 255. * rgb.len() as f64 / err).log10();
                assert!(psnr >= 35., "frame {f}: {psnr}");
                decoded.push(rgb)
            }
            assert!(
                decoded[0]
                    .chunks_exact(3)
                    .zip(decoded[2].chunks_exact(3))
                    .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 3))
                    .count()
                    >= 100
            )
        }
    }
    Ok(())
}
