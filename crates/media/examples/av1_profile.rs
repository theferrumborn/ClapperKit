//! Controlled AV1 export using a fixed pair or an in-memory sequence.
//! Sequence mode reads PREFIX-0.rgba through PREFIX-(N-1).rgba at 24 fps,
//! speed 9, Q65. It moves each frame once and caps the input at 256 MiB.
use rve_core::FrameRate;
use rve_media::{
    ExportOptions, ExportTuning, FrameSource, MediaError, export_mp4_with_source_pipelined_tuned,
    export_mp4_with_source_tuned,
};
use rve_render::Frame;
use rve_scene::Scene;
use std::{env, fs, path::Path, sync::atomic::AtomicBool};

struct FixedFrames {
    pair: Option<[Frame; 2]>,
    sequence: std::vec::IntoIter<Frame>,
    calls: u64,
}

impl FrameSource for FixedFrames {
    fn frame(&mut self, _scene: &Scene, index: u64) -> Result<Frame, MediaError> {
        // A flash every thirty frames makes the input order observable after decoding.
        self.calls += 1;
        if let Some(pair) = &self.pair {
            return Ok(pair[usize::from(!index.is_multiple_of(30))].clone());
        }
        if index + 1 != self.calls {
            return Err(MediaError::Render("capture order mismatch".into()));
        }
        self.sequence
            .next()
            .ok_or_else(|| MediaError::Render("capture exhausted".into()))
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    if !matches!(args.len(), 7 | 8 | 10) {
        return Err(
            "usage: av1_profile (FLASH.rgba PLAIN.rgba | --sequence PREFIX) OUTPUT.mp4 FRAMES THREADS serial|pipeline [TILES [WIDTH HEIGHT]]"
                .into(),
        );
    }
    let sequence = args[1] == "--sequence";
    let frames: u64 = args[4].parse()?;
    let threads: usize = args[5].parse()?;
    // The optional tile request leaves the codec default unchanged when omitted.
    let tiles = args.get(7).map_or(Ok(0), |value| value.parse())?;
    let tuning = ExportTuning::default().with_tile_target(tiles)?;
    // Explicit dimensions allow the same fixed-frame harness to profile small sources.
    let (width, height): (u32, u32) = if args.len() == 10 {
        (args[8].parse()?, args[9].parse()?)
    } else {
        (1920, 1080)
    };
    if width == 0 || height == 0 || width > 8192 || height > 8192 {
        return Err("invalid input dimensions".into());
    }
    let input_bytes = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or("input dimensions overflow")?;
    // Bound every video to at most 300 seconds at the chosen rational frame rate.
    if frames == 0
        || frames > if sequence { 7200 } else { 8_991 }
        || !matches!(args[6].as_str(), "serial" | "pipeline")
    {
        return Err("invalid duration or export mode".into());
    }
    let load = |path: &str| -> Result<Frame, Box<dyn std::error::Error>> {
        let rgba = fs::read(path)?;
        if rgba.len() != input_bytes {
            return Err("invalid RGBA frame length".into());
        }
        Ok(Frame {
            width,
            height,
            rgba,
        })
    };
    let mut captured = Vec::new();
    let pair = if sequence {
        if input_bytes > (256 << 20) / frames as usize {
            return Err("capture exceeds 256 MiB".into());
        }
        for i in 0..frames {
            let file = format!("{}-{i}.rgba", args[2]);
            if fs::metadata(&file)?.len() != input_bytes as u64 {
                return Err("invalid sequence frame size".into());
            }
            captured.push(load(&file)?);
        }
        None
    } else {
        Some([load(&args[1])?, load(&args[2])?])
    };
    let mut source = FixedFrames {
        pair,
        sequence: captured.into_iter(),
        calls: 0,
    };
    let scene = Scene {
        authoring: None,
        authoring_instances: vec![],
        schema_version: 1,
        name: "AV1 fixed-frame profile".into(),
        width,
        height,
        fps: if sequence {
            FrameRate::new(24, 1)?
        } else {
            FrameRate::new(30_000, 1001)?
        },
        duration_frames: frames,
        seed: 0,
        background: [0.0, 0.0, 0.0, 1.0],
        fonts: vec![],
        font_scope: None,
        assets: vec![],
        audio: None,
        camera: None,
        rig: None,
        output: None,
        compositions: vec![],
        layers: vec![],
    };
    let options = ExportOptions {
        speed: if sequence { 9 } else { 10 },
        quantizer: if sequence { 65 } else { 120 },
        threads,
        fragment_frames: 30,
    };
    let cancel = AtomicBool::new(false);
    let output = Path::new(&args[3]);
    if output.exists() {
        return Err("refusing to replace an output".into());
    }
    let stats = if args[6] == "pipeline" {
        export_mp4_with_source_pipelined_tuned(
            &scene,
            &mut source,
            output,
            &options,
            &tuning,
            &cancel,
            |_| {},
        )?
    } else {
        export_mp4_with_source_tuned(
            &scene,
            &mut source,
            output,
            &options,
            &tuning,
            &cancel,
            |_| {},
        )?
    };
    if source.calls != frames {
        return Err("unexpected input frame count".into());
    }
    println!("{}", serde_json::to_string_pretty(&stats)?);
    Ok(())
}
