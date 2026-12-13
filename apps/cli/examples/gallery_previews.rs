//! Build small README loops by sampling verified movie frames, preserving duration.
use gif::{Encoder, Frame, Repeat};
use rve_media_oracle::Media;
use std::{
    env,
    fs::{self, File},
    io::BufWriter,
    path::PathBuf,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(env::args_os().nth(1).ok_or("expected gallery directory")?);
    let output = PathBuf::from(
        env::args_os()
            .nth(2)
            .ok_or("expected new preview directory")?,
    );
    fs::create_dir(&output)?;
    for name in ["motion", "cinema", "hud", "sky-steps", "vector-study"] {
        let m = Media::read(dir.join(format!("{name}.mp4")))?;
        let (w, h) = (m.width / 3, m.height / 3);
        if (w * 3, h * 3) != (m.width, m.height) || !matches!((w, h), (640, 360) | (360, 640)) {
            return Err("expected Full HD".into());
        }
        let count = (m.duration * 15.).round() as usize;
        if count == 0 || m.pts.len() % count != 0 {
            return Err("unexpected movie clock".into());
        }
        let path = output.join(format!("{name}.gif"));
        {
            let mut enc = Encoder::new(
                BufWriter::new(File::create_new(&path)?),
                w as u16,
                h as u16,
                &[],
            )?;
            enc.set_repeat(Repeat::Infinite)?;
            let mut rgb = vec![0; w * h * 3];
            for (i, src) in m
                .rgb
                .chunks_exact(m.width * m.height * 3)
                .step_by(m.pts.len() / count)
                .enumerate()
            {
                // Exact area average, with no cropping or geometric distortion.
                for y in 0..h {
                    for x in 0..w {
                        let mut sum = [0u16; 3];
                        for row in 0..3 {
                            let start = ((y * 3 + row) * m.width + x * 3) * 3;
                            for px in src[start..start + 9].chunks_exact(3) {
                                for c in 0..3 {
                                    sum[c] += u16::from(px[c]);
                                }
                            }
                        }
                        for c in 0..3 {
                            rgb[(y * w + x) * 3 + c] = ((sum[c] + 4) / 9) as u8;
                        }
                    }
                }
                let mut frame = Frame::from_rgb_speed(w as u16, h as u16, &rgb, 5);
                // Quantize cumulative times to centiseconds to prevent drift.
                let clock = |n: usize| (100 * n + 7) / 15;
                frame.delay = (clock(i + 1) - clock(i)) as u16;
                enc.write_frame(&frame)?;
            }
            enc.into_inner()?.into_inner()?;
        }
        let mut decoder = gif::DecodeOptions::new().read_info(File::open(&path)?)?;
        let (mut decoded, mut ticks) = (0usize, 0u32);
        while let Some(f) = decoder.read_next_frame()? {
            decoded += 1;
            ticks += u32::from(f.delay);
        }
        if decoded != count || ticks != (100. * m.duration).round() as u32 {
            return Err("preview timing mismatch".into());
        }
        println!("{name} {decoded} frames {ticks} cs");
    }
    Ok(())
}
