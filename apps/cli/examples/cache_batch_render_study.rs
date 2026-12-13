//! Repeated cold-cache CLI study; keep all outputs in a new SSD-owned directory.
// Generated scenes and their receipts use the current scene schema.
use serde_json::{Value, json};
use std::{collections::BTreeMap, error::Error, fs, path::Path, process::Command, time::Instant};

type BoxView<'a> = ([u8; 4], &'a [u8]);

fn boxes(data: &[u8]) -> Result<Vec<BoxView<'_>>, Box<dyn Error>> {
    let mut remaining = data;
    let mut result = Vec::new();
    while !remaining.is_empty() {
        if remaining.len() < 8 {
            return Err("short MP4 box".into());
        }
        let size = u32::from_be_bytes(remaining[..4].try_into()?) as usize;
        if size < 8 || size > remaining.len() {
            return Err("invalid MP4 box length".into());
        }
        result.push((remaining[4..8].try_into()?, &remaining[8..size]));
        remaining = &remaining[size..];
    }
    Ok(result)
}

fn verify_movie(path: &Path, expected: u64) -> Result<Value, Box<dyn Error>> {
    let data = fs::read(path)?;
    let top = boxes(&data)?;
    if top.first().map(|b| b.0) != Some(*b"ftyp") || !top.iter().any(|b| b.0 == *b"moov") {
        return Err("MP4 headers missing".into());
    }
    let mut samples = 0_u64;
    let mut fragments = 0_u64;
    for (_, moof) in top.iter().filter(|b| b.0 == *b"moof") {
        let children = boxes(moof)?;
        let traf = children
            .iter()
            .find(|b| b.0 == *b"traf")
            .ok_or("missing traf")?
            .1;
        let children = boxes(traf)?;
        let tfdt = children
            .iter()
            .find(|b| b.0 == *b"tfdt")
            .ok_or("missing tfdt")?
            .1;
        if tfdt.len() < 12 || tfdt[0] != 1 || u64::from_be_bytes(tfdt[4..12].try_into()?) != samples
        {
            return Err("invalid fragment timestamp".into());
        }
        let trun = children
            .iter()
            .find(|b| b.0 == *b"trun")
            .ok_or("missing trun")?
            .1;
        if trun.len() < 12 {
            return Err("short trun".into());
        }
        let count = u32::from_be_bytes(trun[4..8].try_into()?) as usize;
        if trun.len() != 12 + count * 16 {
            return Err("trun sample length mismatch".into());
        }
        for sample in trun[12..].chunks_exact(16) {
            if u32::from_be_bytes(sample[..4].try_into()?) != 1
                || u32::from_be_bytes(sample[4..8].try_into()?) == 0
            {
                return Err("invalid sample duration/length".into());
            }
        }
        samples += count as u64;
        fragments += 1;
    }
    if samples != expected {
        return Err("unexpected encoded sample count".into());
    }
    Ok(
        json!({"bytes":data.len(),"blake3":blake3::hash(&data).to_hex().to_string(),"samples":samples,"fragments":fragments,"timestamps_contiguous":true}),
    )
}

fn verify_cache(
    root: &Path,
    width: u32,
    height: u32,
    expected: u64,
) -> Result<Value, Box<dyn Error>> {
    let mut payloads = BTreeMap::new();
    for entry in fs::read_dir(root.join(".rve/cache"))? {
        let entry = entry?;
        if entry.path().extension().is_some_and(|v| v == "rgba") {
            let data = fs::read(entry.path())?;
            if data.len() != width as usize * height as usize * 4 + 48
                || &data[..8] != b"RVEFRM01"
                || data[8..12] != width.to_le_bytes()
                || data[12..16] != height.to_le_bytes()
                || blake3::hash(&data[48..]).as_bytes() != &data[16..48]
            {
                return Err("invalid frame cache record".into());
            }
            payloads.insert(
                entry.file_name().to_string_lossy().to_string(),
                blake3::hash(&data).to_hex().to_string(),
            );
        }
    }
    if payloads.len() as u64 != expected {
        return Err(format!(
            "expected {expected} distinct cache frames, got {}",
            payloads.len()
        )
        .into());
    }
    Ok(
        json!({"entries":payloads.len(),"all_payload_checksums_valid":true,"ordered_records_blake3":blake3::hash(&serde_json::to_vec(&payloads)?).to_hex().to_string()}),
    )
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().collect();
    let source_binary = fs::canonicalize(args.get(1).ok_or("binary argument")?)?;
    let study = Path::new(args.get(2).ok_or("new output directory argument")?);
    // Never reuse or remove an existing cache directory during a timing study.
    fs::create_dir(study)?;
    // Freeze the exact executable so parallel builds cannot change a later timed run.
    let binary = study.join("measured-rve");
    fs::copy(&source_binary, &binary)?;
    let binary = fs::canonicalize(binary)?;
    let mut runs = Vec::new();
    for (label, width, height, count) in [
        ("small-cache", 64_u32, 64_u32, 300_u64),
        ("render-encode", 320, 180, 90),
    ] {
        let scene = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"cache batch end-to-end study","width":width,"height":height,"fps":{"numerator":30,"denominator":1},"duration_frames":count,"seed":42,"background":[0.02,0.04,0.08,1],"fonts":[],"layers":[
            {"id":"moving","content":{"type":"circle","radius":height as f64*0.15},"transform":{"x":width as f64*0.2,"y":height as f64*0.5},"color":[0.1,0.7,0.9,1],"animations":[{"property":"x","keyframes":[{"frame":0,"value":width as f64*0.2},{"frame":count-1,"value":width as f64*0.8}]}]},
            {"id":"bar","content":{"type":"rect","width":width as f64*0.45,"height":height as f64*0.08,"radius":2},"transform":{"x":width as f64*0.1,"y":height as f64*0.8},"color":[0.9,0.2,0.1,0.6]}
        ]});
        let mut movie_hash = None;
        let mut cache_hash = None;
        for (index, batch) in [1_usize, 32, 32, 1].into_iter().enumerate() {
            let root = study.join(format!("{label}-{}-batch-{batch}", index + 1));
            fs::create_dir(&root)?;
            let path = root.join("scene.json");
            fs::write(&path, serde_json::to_vec_pretty(&scene)?)?;
            let output = root.join("movie.mp4");
            let began = Instant::now();
            let result = Command::new(&binary)
                .args([
                    "render",
                    path.to_str().ok_or("scene path UTF8")?,
                    "--output",
                    output.to_str().ok_or("movie path UTF8")?,
                    "--cache-batch-size",
                    &batch.to_string(),
                    "--speed",
                    "10",
                    "--threads",
                    "2",
                    "--fragment-frames",
                    "30",
                ])
                .output()?;
            let wall = began.elapsed().as_secs_f64();
            fs::write(root.join("stdout.json"), &result.stdout)?;
            fs::write(root.join("stderr.log"), &result.stderr)?;
            if !result.status.success() {
                return Err(
                    format!("CLI failed: {}", String::from_utf8_lossy(&result.stderr)).into(),
                );
            }
            let response: Value = serde_json::from_slice(&result.stdout)?;
            let movie = verify_movie(&output, count)?;
            let cache = verify_cache(&root, width, height, count)?;
            let current_movie = movie["blake3"].as_str().ok_or("movie hash")?.to_owned();
            let current_cache = cache["ordered_records_blake3"]
                .as_str()
                .ok_or("cache hash")?
                .to_owned();
            if movie_hash
                .as_ref()
                .is_some_and(|value| value != &current_movie)
                || cache_hash
                    .as_ref()
                    .is_some_and(|value| value != &current_cache)
            {
                return Err("batch/default output mismatch".into());
            }
            movie_hash = Some(current_movie);
            cache_hash = Some(current_cache);
            let run = json!({"workload":label,"width":width,"height":height,"frames":count,"batch_size":batch,"order":index+1,"wall_seconds":wall,"cli_response":response,"movie":movie,"cache":cache});
            fs::write(
                root.join("verification.json"),
                serde_json::to_vec_pretty(&run)?,
            )?;
            println!("{label} order={} batch={batch} wall={wall:.6}s", index + 1);
            runs.push(run);
            fs::write(
                study.join("report.json"),
                serde_json::to_vec_pretty(
                    &json!({"runs":runs,"binary":binary,"binary_blake3":blake3::hash(&fs::read(&binary)?).to_hex().to_string(),"method":"debug binary; CPU; cold independent project cache per run; sequential 1/32/32/1 per workload; two encoder threads; external wall includes process, validation, render, AV1 and mux; successful movie bytes and checksummed cache record identities equal within workload","limits":"One uncontrolled machine, two repeats per mode, tiny scenes, no audio, no GPU, no decode/perceptual validation, no large/long-form throughput conclusion"}),
                )?,
            )?;
        }
    }
    Ok(())
}
