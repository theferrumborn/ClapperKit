use super::*;
mod animated;
mod models;
pub(super) fn run(name: &str, args: &[String]) -> Result<()> {
    let option = |k: &str| args.windows(2).find(|x| x[0] == k).map(|x| x[1].as_str());
    let flag = |k: &str| args.iter().any(|a| a == k);
    let bin = fs::canonicalize(option("--rve").unwrap_or(".target/release/rve"))?;
    let work = env::current_dir()?.join(".tmp").join(format!(
        "{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir_all(&work)?;
    eprintln!("{}", work.display());
    let mut c = Check {
        bin,
        work: work.clone(),
        n: 0,
        raster: match option("--expected-raster").unwrap_or("hardware") {
            "hardware" => "hardware-triangles-v1",
            "canonical" => "canonical-binary64-v1",
            _ => return Err("invalid raster".into()),
        },
    };
    match name {
        "check-animated-media" => animated::run(&mut c, flag("--gpu"), flag("--video"))?,
        "check-native3d-signal-panel" => models::signal(
            &mut c,
            option("--backends").unwrap_or("both"),
            flag("--hd-budget"),
        )?,
        "check-native3d-reflection-receiver" => models::reflection(
            &mut c,
            option("--before-rve"),
            option("--baseline-dir"),
            flag("--video"),
            flag("--hd-center"),
        )?,
        "check-gltf-animated-lights" => {
            models::lights(&mut c, flag("--baseline"), flag("--step-shutter"))?
        }
        _ => return Err("unknown test".into()),
    }
    let result = json!({"check":name,"passed":true,"directory":work,"previews":c.n});
    write(&work.join("result.json"), &result)?;
    println!("{result}");
    Ok(())
}
struct Check {
    bin: PathBuf,
    work: PathBuf,
    n: usize,
    raster: &'static str,
}
fn path(p: &Path) -> &str {
    p.to_str().expect("UTF-8 test directory")
}
fn read(p: &Path) -> Result<V> {
    Ok(serde_json::from_slice(&fs::read(p)?)?)
}
fn write(p: &Path, v: &V) -> Result<()> {
    Ok(fs::write(p, serde_json::to_vec(v)?)?)
}
fn png(p: &Path, w: usize, h: usize) -> Result<Vec<u8>> {
    let mut dec = png::Decoder::new(std::io::BufReader::new(fs::File::open(p)?));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = dec.read_info()?;
    let mut buf = vec![0; r.output_buffer_size().ok_or("invalid image")?];
    let info = r.next_frame(&mut buf)?;
    assert_eq!((info.width as usize, info.height as usize), (w, h));
    buf.truncate(info.buffer_size());
    if info.color_type == png::ColorType::Rgb {
        buf = buf
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect()
    }
    assert_eq!(buf.len(), 4 * w * h);
    Ok(buf)
}
fn diff(a: &[u8], b: &[u8], limit: u8) -> usize {
    assert_eq!(a.len(), b.len());
    a.chunks_exact(4)
        .zip(b.chunks_exact(4))
        .filter(|(x, y)| x.iter().zip(*y).any(|(p, q)| p.abs_diff(*q) > limit))
        .count()
}
fn parity(a: &[u8], b: &[u8], limit: u8, allowed: usize) {
    assert!(a.iter().skip(3).step_by(4).eq(b.iter().skip(3).step_by(4)));
    let count = diff(a, b, limit);
    assert!(
        count <= allowed,
        "{count} pixels above {limit} (allowed {allowed})"
    )
}
impl Check {
    fn call(&self, args: &[&str]) -> Result<V> {
        let out = Command::new(&self.bin)
            .args(args)
            .env("PATH", self.work.join("empty"))
            .output()?;
        if !out.status.success() {
            return Err(format!("{args:?} {}", String::from_utf8_lossy(&out.stderr)).into());
        }
        Ok(serde_json::from_slice(&out.stdout)?)
    }
    fn reject(&self, args: &[&str]) -> Result<String> {
        let out = Command::new(&self.bin)
            .args(args)
            .env("PATH", self.work.join("empty"))
            .output()?;
        assert!(!out.status.success());
        Ok(String::from_utf8(out.stderr)?)
    }
    fn preview(
        &mut self,
        scene: &Path,
        b: &str,
        f: usize,
        size: (usize, usize),
        cached: bool,
        native: bool,
    ) -> Result<(Vec<u8>, V)> {
        self.n += 1;
        let dst = self.work.join(format!("preview-{}-{b}-{f}.png", self.n));
        let frame = f.to_string();
        let mut args = vec![
            "preview",
            path(scene),
            "--frame",
            &frame,
            "--backend",
            b,
            "--output",
            path(&dst),
        ];
        if !cached {
            args.push("--no-cache")
        }
        let report = self.call(&args)?;
        if b == "gpu" {
            assert!(
                report["gpu_adapter"]
                    .to_string()
                    .to_lowercase()
                    .contains("metal")
            );
            if native {
                assert_eq!(report["native_3d_gpu_raster_mode"], self.raster)
            }
        }
        Ok((png(&dst, size.0, size.1)?, report))
    }
    fn image(&mut self, scene: &Path, b: &str, f: usize, size: (usize, usize)) -> Result<Vec<u8>> {
        Ok(self.preview(scene, b, f, size, false, true)?.0)
    }
    fn video(
        &mut self,
        scene: &Path,
        b: &str,
        size: (usize, usize),
        count: usize,
        fps: (usize, usize),
        q: usize,
    ) -> Result<Media> {
        let step = fps.1 as f64 / fps.0 as f64;
        assert!(count as f64 * step <= 300.);
        let dst = scene.with_extension(format!("{b}.mp4"));
        self.call(&[
            "render",
            path(scene),
            "--range",
            &format!("0..{count}"),
            "--video-codec",
            "av1",
            "--backend",
            b,
            "--output",
            path(&dst),
            "--speed",
            if size.0 == 96 { "10" } else { "8" },
            "--quantizer",
            &q.to_string(),
            "--no-frame-cache",
        ])?;
        let m = Media::read(&dst)?;
        assert_eq!(m.codec, "av1");
        assert_eq!((m.width, m.height), size);
        assert_eq!(m.pts.len(), count);
        for (i, p) in m.pts.iter().enumerate() {
            assert!((p - i as f64 * step).abs() < 1e-10)
        }
        assert!((m.duration - count as f64 * step).abs() < 1e-10);
        let n = size.0 * size.1 * 3 / 2;
        assert_eq!(m.yuv.len(), count * n);
        assert_ne!(&m.yuv[..n], &m.yuv[(count - 1) * n..], "no motion");
        Ok(m)
    }
}
