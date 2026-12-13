//! Trusted, historical validation fixtures. Never mutate the archived results.
use super::*;
use oxideav_core::{Decoder, Demuxer, Error, Frame, Packet, RuntimeContext};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{io::Write, path::PathBuf};
fn drain(
    dec: &mut dyn Decoder,
    pixels: &mut Vec<u8>,
    w: usize,
    h: usize,
    full: bool,
) -> Result<()> {
    loop {
        match dec.receive_frame() {
            Ok(Frame::Video(frame)) => {
                if frame.planes.len() != 3 {
                    return Err("expected three planes".into());
                }
                for (i, p) in frame.planes.iter().enumerate() {
                    let div = if i == 0 || full { 1 } else { 2 };
                    for row in 0..h / div {
                        pixels.extend(
                            p.data
                                .get(row * p.stride..row * p.stride + w / div)
                                .ok_or("short plane")?,
                        )
                    }
                }
            }
            Err(Error::NeedMore | Error::Eof) => return Ok(()),
            Err(e) => return Err(e.into()),
            _ => return Err("unexpected audio".into()),
        }
    }
}
fn decode(file: &Path, w: usize, h: usize, full: bool, n: usize) -> Result<(Vec<Packet>, Vec<u8>)> {
    let ctx = RuntimeContext::new();
    let mut dm = oxideav_mp4::demux::open_typed(Box::new(fs::File::open(file)?), &ctx.codecs)?;
    let s = dm
        .streams()
        .iter()
        .find(|s| s.params.codec_id.as_str() == "av1")
        .ok_or("missing AV1")?
        .clone();
    if (s.params.width, s.params.height) != (Some(w as u32), Some(h as u32)) {
        return Err("dimensions".into());
    }
    let mut dec = oxideav_av1::registry::make_decoder(&s.params)?;
    let mut pixels = vec![];
    let mut packets = vec![];
    loop {
        match dm.next_packet() {
            Ok(p) if p.stream_index == s.index => {
                if packets.len() >= n {
                    return Err("extra packet".into());
                }
                dec.send_packet(&p)?;
                drain(&mut *dec, &mut pixels, w, h, full)?;
                packets.push(p)
            }
            Ok(_) => {}
            Err(Error::Eof) => break,
            Err(e) => return Err(e.into()),
        }
    }
    dec.flush()?;
    drain(&mut *dec, &mut pixels, w, h, full)?;
    if pixels.len() != w * h * n * 3 / if full { 1 } else { 2 } || packets.len() != n {
        return Err("incomplete AV1 stream".into());
    }
    Ok((packets, pixels))
}
fn matrix(dir: &Path) -> Result<Value> {
    let mut records = vec![];
    for (w, h) in [
        (32, 32),
        (32, 64),
        (64, 32),
        (48, 48),
        (64, 48),
        (48, 64),
        (32, 96),
        (96, 32),
        (62, 64),
        (64, 62),
        (64, 64),
        (64, 66),
        (66, 64),
    ] {
        let (name, report) = if w == h && (w == 32 || w == 64) {
            (format!("svt{w}"), format!("svt{w}-native"))
        } else {
            (format!("svt-{w}x{h}"), format!("svt-{w}x{h}.native"))
        };
        let (packets, _) = decode(&dir.join(format!("{name}.mp4")), w, h, false, 30)?;
        let error = fs::read_to_string(dir.join(format!("{report}.stderr")))?;
        if error.trim().is_empty() {
            let v: Value = serde_json::from_slice(&fs::read(dir.join(format!("{report}.json")))?)?;
            assert_eq!(v["frames"], 30);
            assert_eq!(v["all_expected_pts_exact"], true)
        } else {
            assert!(error.contains("-11821") && error.contains("Cannot Decode"))
        }
        records.push(json!({"size":[w,h],"decoded":packets.len(),"native_error":error}));
    }
    Ok(json!(records))
}
// Independent 128-tap, phase-normalised windowed-sinc reference for looped stereo WAV.
fn resample(base: &Path) -> Result<Value> {
    let root = base.join("project");
    let scene: Value = serde_json::from_slice(&fs::read(root.join("scene.json"))?)?;
    let rate = scene["audio"]["sample_rate"].as_u64().ok_or("rate")?;
    let num = scene["fps"]["numerator"].as_u64().ok_or("fps")?;
    let den = scene["fps"]["denominator"].as_u64().ok_or("fps")?;
    let mut files = vec![];
    for tr in scene["audio"]["tracks"].as_array().ok_or("tracks")? {
        let id = tr["asset"].as_str().ok_or("asset")?;
        if id.contains(['/', '\\']) || tr["loop"] != true || rate != 48000 || num == 0 {
            return Err("invalid looping track".into());
        }
        let mut wav = hound::WavReader::open(root.join(format!("{id}.wav")))?;
        let spec = wav.spec();
        assert_eq!((spec.channels, spec.bits_per_sample), (2, 16));
        let input = wav
            .samples::<i16>()
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let field = |k: &str| tr[k].as_u64().ok_or("missing sample boundary");
        let source = input
            .get(
                field("source_start_sample")? as usize * 2
                    ..field("source_end_sample")? as usize * 2,
            )
            .filter(|x| !x.is_empty())
            .ok_or("bad trim")?;
        let tick = |i: u64| i * den * rate / num;
        let n = tick(field("end_frame")?) - tick(field("start_frame")?) + 16;
        let hz = spec.sample_rate as u64;
        let file = base.join(format!("{id}-reference.f32"));
        let mut out = std::io::BufWriter::new(fs::File::create_new(&file)?);
        let cutoff = 0.95 * (rate as f64 / hz as f64).min(1.);
        let mut bank = std::collections::HashMap::new();
        for i in 0..n {
            let center = (i * hz / rate) as i64;
            let phase = i * hz % rate;
            let taps = bank.entry(phase).or_insert_with(|| {
                let mut taps = [0.; 128];
                for (j, k) in taps.iter_mut().enumerate() {
                    let t = j as f64 - 63. - phase as f64 / rate as f64;
                    let x = std::f64::consts::PI * t;
                    let win = 0.42 + 0.5 * (x / 64.).cos() + 0.08 * (x / 32.).cos();
                    *k = if t == 0. {
                        cutoff
                    } else {
                        win * (cutoff * x).sin() / x
                    };
                }
                let norm = taps.iter().sum::<f64>();
                taps.map(|k| k / norm)
            });
            let mut lr = [0., 0.];
            for (j, &k) in taps.iter().enumerate() {
                let p = (center + j as i64 - 63).unsigned_abs() as usize * 2 % source.len();
                for c in 0..2 {
                    lr[c] += source[p + c] as f64 * k / 32768.
                }
            }
            for x in lr {
                out.write_all(&(x as f32).to_le_bytes())?
            }
        }
        out.flush()?;
        files.push(json!({"path":file,"frames":n}));
    }
    Ok(json!(files))
}
fn atom(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [&((body.len() + 8) as u32).to_be_bytes()[..], tag, body].concat()
}
fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}
// Convert the single-track fragmented fixture into a single fast-start chunk.
fn flat(src: &[u8], packets: &[Packet]) -> Result<Vec<u8>> {
    let moov = child(src, b"moov")?;
    let track = child(moov, b"trak")?;
    let mdia = child(track, b"mdia")?;
    let minf = child(mdia, b"minf")?;
    let desc = child(child(minf, b"stbl")?, b"stsd")?;
    let mut mv = child(moov, b"mvhd")?.to_vec();
    let mut tk = child(track, b"tkhd")?.to_vec();
    let mut md = child(mdia, b"mdhd")?.to_vec();
    if mv[0] != 0 || md[0] != 0 || tk[0] != 0 {
        return Err("unexpected fixture header version".into());
    }
    let n = packets.len() as u32;
    for b in [&mut md, &mut mv] {
        b[12..20].copy_from_slice(&words(&[30, n]))
    }
    tk[20..24].copy_from_slice(&n.to_be_bytes());
    let mut sz = words(&[0, 0, n]);
    let mut sync = vec![];
    let mut payload = vec![];
    for (i, p) in packets.iter().enumerate() {
        if p.flags.keyframe {
            sync.push(i as u32 + 1)
        }
        let bytes = p.data.strip_prefix(&[18, 0]).unwrap_or(&p.data);
        sz.extend((bytes.len() as u32).to_be_bytes());
        payload.extend(bytes)
    }
    let header = atom(b"ftyp", child(src, b"ftyp")?);
    let build = |offset| -> Result<Vec<u8>> {
        let st = atom(
            b"stbl",
            &[
                atom(b"stsd", desc),
                atom(b"stts", &words(&[0, 1, n, 1])),
                atom(b"stsc", &words(&[0, 1, 1, n, 1])),
                atom(b"stsz", &sz),
                atom(b"stco", &words(&[0, 1, offset])),
                atom(
                    b"stss",
                    &[words(&[0, sync.len() as u32]), words(&sync)].concat(),
                ),
            ]
            .concat(),
        );
        let mi = atom(
            b"minf",
            &[
                atom(b"vmhd", child(minf, b"vmhd")?),
                atom(b"dinf", child(minf, b"dinf")?),
                st,
            ]
            .concat(),
        );
        let media = atom(
            b"mdia",
            &[atom(b"mdhd", &md), atom(b"hdlr", child(mdia, b"hdlr")?), mi].concat(),
        );
        Ok(atom(
            b"moov",
            &[
                atom(b"mvhd", &mv),
                atom(b"trak", &[atom(b"tkhd", &tk), media].concat()),
            ]
            .concat(),
        ))
    };
    let off = u32::try_from(header.len() + build(0)?.len() + 8)?;
    Ok([header, build(off)?, atom(b"mdat", &payload)].concat())
}
fn timing(packets: &[Packet]) -> Result<()> {
    for (i, p) in packets.iter().enumerate() {
        let k = 30 * i64::from(p.time_base.num());
        let den = i64::from(p.time_base.den());
        if p.pts.ok_or("pts")? * k != i as i64 * den
            || p.dts != p.pts
            || p.duration.ok_or("duration")? * k != den
        {
            return Err("wrong AV1 packet timing".into());
        }
    }
    Ok(())
}
fn remux(root: &Path, action: &str) -> Result<Value> {
    let base = root.join("av1-444-remux-v1");
    fs::create_dir_all(&base)?;
    let mut records = vec![];
    for (mode, source, refdir, hash) in [
        (
            "420",
            "storyboard-eased-slide-v1/export",
            "storyboard-eased-yuv-native-v1",
            "d7fe5e3f53e13fa754ea3fdcedd43e3ed7d7ec610f8f04c4fdc39aa75fd9ddbf",
        ),
        (
            "444",
            "av1-444-probe-v1/production",
            "av1-444-probe-v1/decoded",
            "f8fef69c4433c35ed728a0131c27d3bc2e5c3443b399c74c643479af97a09ac5",
        ),
    ] {
        let original = root.join(source).join("video.mp4");
        let bytes = fs::read(&original)?;
        assert_eq!(format!("{:x}", Sha256::digest(&bytes)), hash);
        let (before, yuv) = decode(&original, 64, 64, mode == "444", 55)?;
        timing(&before)?;
        let dest = base.join(format!("{mode}-remux.mp4"));
        if action == "remux" {
            fs::File::create_new(&dest)?.write_all(&flat(&bytes, &before)?)?;
        }
        let (after, decoded) = decode(&dest, 64, 64, mode == "444", 55)?;
        timing(&after)?;
        assert!(decoded == yuv);
        if action != "timing" {
            let src = root.join(refdir);
            let data = fs::read(src.join("video.ivf"))?;
            let mut packets = &data[32..];
            let mut ivf = data[..32].to_vec();
            for (i, p) in after.iter().enumerate() {
                let h = take(&mut packets, 12)?;
                let len = u32::from_le_bytes(h[..4].try_into()?) as usize;
                assert_eq!(u64::from_le_bytes(h[4..].try_into()?), i as u64);
                let orig = take(&mut packets, len)?;
                assert_eq!(orig.strip_prefix(&[18, 0]), Some(p.data.as_slice()));
                ivf.extend(h);
                ivf.extend([18, 0]);
                ivf.extend(&p.data)
            }
            assert!(packets.is_empty() && ivf == data);
            let out = base.join(format!("{mode}-remux.ivf"));
            if action == "remux" {
                fs::File::create_new(&out)?.write_all(&ivf)?
            } else {
                assert!(fs::read(out)? == ivf)
            }
            let reference = fs::read(src.join("decoded.y4m"))?;
            let mut y4m = reference
                .splitn(2, |&b| b == 10)
                .nth(1)
                .ok_or("missing y4m")?;
            for frame in decoded.chunks_exact(decoded.len() / 55) {
                let line = y4m.iter().position(|&b| b == 10).ok_or("missing frame")?;
                assert!(take(&mut y4m, line + 1)?.starts_with(b"FRAME"));
                assert!(take(&mut y4m, frame.len())? == frame)
            }
            assert!(y4m.is_empty());
            let config = |data: &[u8]| -> Result<Vec<u8>> {
                let offset = data.windows(4).position(|w| w == b"av1C").ok_or("av1C")? - 4;
                Ok(data[offset..offset + u32at(data, offset)?].to_vec())
            };
            assert_eq!(config(&bytes)?, config(&fs::read(&dest)?)?);
        }
        records.push(json!({"mode":mode,"frames":after.len(),"output":dest}));
    }
    Ok(json!(records))
}
pub fn run(action: &str, dir: PathBuf) -> Result<Value> {
    match action {
        "audio" | "audio-after" | "audio-shift" | "audio-corrupt" => compare_audio(&dir, action),
        "resample" => resample(&dir),
        "matrix" => matrix(&dir),
        "remux" | "timing" | "packets" => remux(&dir, action),
        _ => Err("unrecognised archive check".into()),
    }
}

// Evaluate gain, fades, channel matrix and the PCM16 rounding rule separately.
fn compare_audio(base: &Path, mode: &str) -> Result<Value> {
    let after = mode != "audio";
    let revised = after && base.join("after-project").is_dir();
    let root = base.join(if revised { "after-project" } else { "project" });
    let get = |p: PathBuf| -> Result<Value> { Ok(serde_json::from_slice(&fs::read(p)?)?) };
    let scene = get(root.join("scene.json"))?;
    let video = get(base.join(if revised {
        "after-video.verify.json"
    } else {
        "video.verify.json"
    }))?;
    let integer = |v: &Value| v.as_u64().expect("integer in archived project") as usize;
    let num = integer(&scene["fps"]["numerator"]);
    let den = integer(&scene["fps"]["denominator"]);
    let rate = integer(&scene["audio"]["sample_rate"]);
    let tick = |v: &Value| integer(v) * den * rate / num;
    let n = (integer(&scene["duration_frames"]) * den * rate).div_ceil(num);
    assert_eq!(scene["duration_frames"], video["frames"]);
    assert_eq!(video["all_expected_pts_exact"], true);
    let d = &video["container_duration"];
    assert_eq!(integer(&d["value"]) * rate, n * integer(&d["timescale"]));
    let mut reference = vec![0f64; n * 2];
    let shift = if mode == "audio-shift" { 16 } else { 0 };
    for t in scene["audio"]["tracks"].as_array().unwrap() {
        let start = tick(&t["start_frame"]);
        let end = tick(&t["end_frame"]);
        let id = t["asset"].as_str().ok_or("asset")?;
        if id.contains(['/', '\\']) {
            return Err("asset path".into());
        }
        let bytes = fs::read(base.join(format!("{id}-reference.f32")))?;
        let f = |v: &Value| v.as_f64().unwrap() as f32 as f64;
        for i in start..end {
            let fade =
                |pos: usize, key: &str| (pos as f64 / integer(&t[key]).max(1) as f64).min(1.);
            let gain = f(&t["gain"])
                * fade(i - start, "fade_in_samples")
                * fade(end - i - 1, "fade_out_samples");
            for c in 0..2 {
                for j in 0..2 {
                    let p = ((i - start + shift) * 2 + j) * 4;
                    reference[2 * i + c] += gain
                        * f(&t["channel_map"][c][j])
                        * f32::from_le_bytes(bytes[p..p + 4].try_into()?) as f64;
                }
            }
        }
    }
    let reference = reference
        .into_iter()
        .map(|x| {
            if x as f32 <= -1. {
                i16::MIN
            } else {
                (x as f32 * 32767.).round() as i16
            }
        })
        .collect::<Vec<_>>();
    let mut wav = hound::WavReader::open(root.join("mixed.wav"))?;
    let spec = wav.spec();
    assert_eq!(
        (
            spec.channels,
            spec.bits_per_sample,
            spec.sample_rate as usize
        ),
        (2, 16, rate)
    );
    let mut samples = wav
        .samples::<i16>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(samples.len(), n * 2);
    if mode == "audio-corrupt" {
        samples[58 * rate * 2 + 1] = 32767
    }
    let mut errors = samples
        .iter()
        .zip(&reference)
        .map(|(x, y)| x.abs_diff(*y))
        .collect::<Vec<_>>();
    errors.sort_unstable();
    let max = *errors.last().unwrap();
    let mut lags = vec![];
    for sec in 2..59 {
        let start = sec * rate * 2;
        let best = (-32..=32isize)
            .map(|lag| {
                let j = start.checked_add_signed(2 * lag).unwrap();
                let sse = samples[start..start + 2048]
                    .iter()
                    .zip(&reference[j..j + 2048])
                    .map(|(&x, &y)| (x as i64 - y as i64).pow(2))
                    .sum::<i64>();
                (sse, lag)
            })
            .min()
            .unwrap();
        lags.push(best.1)
    }
    let report = json!({"sample_frames":n,"channels":2,"max_absolute_error_pcm16_codes":max,"local_lags":lags,"rmse":(errors.iter().map(|&x|(x as f64).powi(2)).sum::<f64>()/errors.len()as f64).sqrt(),"p99":errors[errors.len()*99/100]});
    if lags.iter().any(|&x| x != 0) || (after && max > 8) {
        return Err(format!("audio mismatch {report}").into());
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn av1_roundtrip() -> Result<()> {
        let Some(file) = std::env::var_os("RVE_ORACLE_AV1_60") else {
            return Ok(());
        };
        let file = PathBuf::from(file);
        let (packets, y) = decode(&file, 640, 360, false, 60)?;
        timing(&packets)?;
        let out = file.with_extension(format!("{}.flat.mp4", std::process::id()));
        fs::File::create_new(&out)?.write_all(&flat(&fs::read(&file)?, &packets)?)?;
        let (copy, pixels) = decode(&out, 640, 360, false, 60)?;
        timing(&copy)?;
        assert!(pixels == y);
        Ok(())
    }
    #[test]
    fn resample_keeps_stereo_and_dc() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "oracle-loop-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        let root = dir.join("project");
        fs::create_dir_all(&root)?;
        let mut writer = hound::WavWriter::create(
            root.join("s.wav"),
            hound::WavSpec {
                channels: 2,
                sample_rate: 44100,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for _ in 0..441 {
            writer.write_sample(8192i16)?;
            writer.write_sample(-16384i16)?
        }
        writer.finalize()?;
        fs::write(root.join("scene.json"),json!({"fps":{"numerator":30,"denominator":1},"audio":{"sample_rate":48000,"tracks":[{"asset":"s","loop":true,"source_start_sample":1,"source_end_sample":440,"start_frame":0,"end_frame":3}]}}).to_string())?;
        resample(&dir)?;
        let raw = fs::read(dir.join("s-reference.f32"))?;
        assert_eq!(raw.len(), 4816 * 8);
        for pair in raw.chunks_exact(8) {
            assert_eq!(f32::from_le_bytes(pair[..4].try_into()?), 0.25);
            assert_eq!(f32::from_le_bytes(pair[4..].try_into()?), -0.5)
        }
        Ok(())
    }
}
