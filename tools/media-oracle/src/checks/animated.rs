use super::*;
// Compose GIF disposal directly from the raw frame rectangles.
fn gif_frames(p: &Path) -> Result<Vec<Vec<u8>>> {
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::RGBA);
    let mut reader = opts.read_info(fs::File::open(p)?)?;
    let mut pixels = vec![0; 24 * 24 * 4];
    let mut out = vec![];
    while let Some(f) = reader.read_next_frame()? {
        let old = pixels.clone();
        for (i, v) in f.buffer.chunks_exact(4).enumerate() {
            let at = ((f.top as usize + i / f.width as usize) * 24
                + f.left as usize
                + i % f.width as usize)
                * 4;
            if v[3] != 0 {
                pixels[at..at + 4].copy_from_slice(v)
            }
        }
        out.push(pixels.clone());
        match f.dispose {
            gif::DisposalMethod::Previous => pixels = old,
            gif::DisposalMethod::Background => {
                for y in f.top..f.top + f.height {
                    let at = (y as usize * 24 + f.left as usize) * 4;
                    pixels[at..at + 4 * f.width as usize].fill(0)
                }
            }
            _ => {}
        }
    }
    Ok(out)
}
pub(super) fn run(c: &mut Check, gpu: bool, video: bool) -> Result<()> {
    let root = c.work.clone();
    let mut sheet = vec![37u8; 480 * 435 * 3];
    let mut labels = Vec::new();
    for entry in fs::read_dir("examples/handoff-visual/animated-media")? {
        let e = entry?;
        if e.file_type()?.is_file() {
            fs::copy(e.path(), root.join(e.file_name()))?;
        }
    }
    let pack = |c: &Check, files: [usize; 3], dest: &str| -> Result<()> {
        let mut args = vec!["media", "pack-png-sequence", "--fps", "30000/1001"];
        let sources = files.map(|i| root.join(format!("sequence-{i}.png")));
        for s in &sources {
            args.extend(["--frame", path(s)])
        }
        c.call(&[args.as_slice(), &["--output", path(&root.join(dest))]].concat())?;
        Ok(())
    };
    pack(c, [2, 0, 1], "sequence.rvepng")?;
    let gif = gif_frames(&root.join("disposal.gif"))?;
    for (name, src, count, fps, review) in [
        ("gif", "disposal.gif", 100, (100, 1), &[0, 10, 30, 99][..]),
        ("sequence", "sequence.rvepng", 3, (30000, 1001), &[0, 1, 2]),
        ("lottie", "overlap.lottie.json", 8, (10, 1), &[0, 2, 4, 7]),
        ("path", "path.lottie.json", 3, (0, 0), &[0]),
    ] {
        let scene = root.join(format!("{name}.json"));
        let r = c.call(&[
            "media",
            "scene",
            path(&root.join(src)),
            "--output",
            path(&scene),
        ])?;
        assert_eq!(r["source_width"], 24);
        assert_eq!(r["source_height"], 24);
        let mut doc = read(&scene)?;
        assert_eq!(doc["duration_frames"], count);
        if name != "path" {
            assert_eq!(doc["fps"], json!({"numerator":fps.0,"denominator":fps.1}))
        }
        for b in ["cpu", "gpu"].into_iter().take(if gpu { 2 } else { 1 }) {
            let tol = if b == "cpu" { 2 } else { 4 };
            let poses = match name {
                "gif" => vec![0, 9, 10, 29, 30, 59, 60, 99],
                "sequence" => vec![2, 0, 1, 0],
                _ => review.to_vec(),
            };
            for f in poses {
                let image = c.preview(&scene, b, f, (24, 24), false, false)?.0;
                let pixel = |x: usize, y: usize, want: [u8; 4]| {
                    let i = 4 * (y * 24 + x);
                    assert_eq!(diff(&image[i..i + 4], &want, tol), 0, "{name} {x} {y}")
                };
                match name {
                    "gif" => assert_eq!(
                        diff(&image, &gif[[10, 30, 60].partition_point(|&x| x <= f)], tol),
                        0
                    ),
                    "sequence" => assert_eq!(
                        diff(
                            &image,
                            &png(&root.join(format!("sequence-{}.png", [2, 0, 1][f])), 24, 24)?,
                            tol
                        ),
                        0
                    ),
                    "path" => {
                        pixel(16, 8, [128, 64, 191, 255]);
                        pixel(4, 20, [0; 4])
                    }
                    _ => {
                        for x in [5, 8, 10, 13, 15, 18, 21, 23] {
                            let left = 4 + 2 * f.min(4);
                            pixel(
                                x,
                                8,
                                match ((2..12).contains(&x), (left..left + 10).contains(&x)) {
                                    (true, true) => [188, 0, 188, 255],
                                    (true, false) => [255, 0, 0, 255],
                                    (false, true) => [0, 0, 255, 128],
                                    _ => [0; 4],
                                },
                            )
                        }
                    }
                }
            }
        }
        let dir = format!("examples/handoff-visual/goldens/animated-media/{name}");
        let mut args = vec![
            "snapshot",
            path(&scene),
            "--dir",
            &dir,
            "--backend",
            "cpu",
            "--tolerance",
            "0",
        ];
        let ids = review.iter().map(|v| v.to_string()).collect::<Vec<_>>();
        for id in &ids {
            assert!(
                Path::new(&dir)
                    .join(format!("frame-{:06}.png", id.parse::<usize>()?))
                    .is_file()
            );
            args.extend(["--frame", id])
        }
        let report = c.call(&args)?;
        assert_eq!(report["passed"], true);
        assert!(
            report["frames"]
                .as_array()
                .unwrap()
                .iter()
                .all(|f| f["status"] == "match")
        );
        // Keep the original 4x3 contact sheet and a machine-readable tile index.
        for f in [0, count / 2, count - 1] {
            let pixels = c.preview(&scene, "cpu", f, (24, 24), false, false)?.0;
            let x = labels.len() % 4 * 120 + 2;
            let y = labels.len() / 4 * 145 + 22;
            labels.push(json!({"asset":name,"frame":f,"x":x,"y":y}));
            for j in 0..96 {
                for i in 0..96 {
                    let src = 4 * ((j / 4) * 24 + i / 4);
                    let dst = 3 * ((y + j) * 480 + x + i);
                    for k in 0..3 {
                        sheet[dst + k] = ((u16::from(pixels[src + k]) * u16::from(pixels[src + 3])
                            + 127)
                            / 255) as u8
                    }
                }
            }
        }
        if video && name != "path" {
            for field in ["height", "width"] {
                doc[field] = json!(96);
                doc["layers"][0]["content"][field] = json!(96)
            }
            doc["background"] = json!([0, 0, 0, 1]);
            let op = root.join(format!("{name}-opaque.json"));
            write(&op, &doc)?;
            let m = c.video(&op, "cpu", (96, 96), count, fps, 40)?;
            let mut refs = std::collections::BTreeMap::new();
            for i in 0..count {
                let at = if name == "gif" {
                    [0, 10, 30, 60][[10, 30, 60].partition_point(|&x| x <= i)]
                } else {
                    i
                };
                if let std::collections::btree_map::Entry::Vacant(e) = refs.entry(at) {
                    e.insert(c.preview(&op, "cpu", at, (96, 96), false, false)?.0);
                }
            }
            for (i, frame) in m.rgb.chunks_exact(96 * 96 * 3).enumerate() {
                let mut best = usize::MAX;
                let mut own = usize::MAX;
                for (&at, pixels) in &refs {
                    let mut total = 0;
                    let mut over = 0;
                    for (x, y) in frame.chunks_exact(3).zip(pixels.chunks_exact(4)) {
                        let d = [0, 1, 2].map(|k| x[k].abs_diff(y[k]) as usize);
                        total += d.iter().sum::<usize>();
                        over += usize::from(*d.iter().max().unwrap() > 48)
                    }
                    if at == *refs.range(..=i).next_back().unwrap().0 {
                        own = total;
                        assert!(over <= 96 * 96 / 4 && total <= 25 * 96 * 96 * 3)
                    }
                    best = best.min(total)
                }
                assert_eq!(own, best)
            }
        }
    }
    let seq = root.join("sequence.json");
    let (a, first) = c.preview(&seq, "cpu", 0, (24, 24), true, false)?;
    let (b, second) = c.preview(&seq, "cpu", 0, (24, 24), true, false)?;
    assert_eq!(a, b);
    pack(c, [1, 0, 2], "new.rvepng")?;
    fs::rename(root.join("new.rvepng"), root.join("sequence.rvepng"))?;
    let (d, third) = c.preview(&seq, "cpu", 0, (24, 24), true, false)?;
    assert_eq!(diff(&d, &png(&root.join("sequence-1.png"), 24, 24)?, 2), 0);
    assert_ne!(a, d);
    assert_ne!(first["cache_key"], third["cache_key"]);
    assert_eq!(second["cache_hit"], true);
    assert_eq!(third["cache_hit"], false);
    let mut encoder = png::Encoder::new(
        fs::File::create_new(root.join("contact-sheet.png"))?,
        480,
        435,
    );
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&sheet)?;
    writer.finish()?;
    write(&root.join("contact-sheet.json"), &json!(labels))?;
    Ok(())
}
