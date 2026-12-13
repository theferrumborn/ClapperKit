//! Controlled comparison of actual resampler pull sizes, not an export benchmark.
use rve_audio::{AudioError, AudioFormat, AudioLimits, AudioSource, PcmBlock, ResampledSource};
use std::{
    env,
    fs::File,
    io::{BufWriter, Write},
    time::Instant,
};

struct Signal {
    next: u64,
    end: u64,
}
impl AudioSource for Signal {
    fn format(&self) -> AudioFormat {
        AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        }
    }
    fn read_block(&mut self, max: usize) -> Result<Option<PcmBlock>, AudioError> {
        if self.next == self.end {
            return Ok(None);
        }
        let frames = max.min((self.end - self.next) as usize);
        let start = self.next;
        let mut samples = Vec::with_capacity(frames * 2);
        for n in start..start + frames as u64 {
            // Integer-derived stereo avoids random input and platform math differences.
            samples.push(((n % 251) as f32 - 125.0) / 128.0);
            samples.push(((n % 199) as f32 - 99.0) / 128.0);
        }
        self.next += frames as u64;
        Ok(Some(PcmBlock::new(
            start,
            self.format(),
            samples,
            &AudioLimits::default(),
        )?))
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let pull: usize = args.next().ok_or("missing pull size")?.parse()?;
    let path = args.next().ok_or("missing output path")?;
    if args.next().is_some() {
        return Err("unexpected argument".into());
    }
    let mut output = BufWriter::new(File::create(path)?);
    let limits = AudioLimits::default();
    let start = Instant::now();
    let mut source = ResampledSource::new(
        Signal {
            next: 0,
            end: 192_000,
        },
        44_100,
        16_000,
        &limits,
    )?;
    let mut frames = 0u64;
    while let Some(block) = source.read_block(pull)? {
        if block.start_sample != frames {
            return Err("non-contiguous output".into());
        }
        frames += block.frames() as u64;
        for value in block.samples {
            output.write_all(&value.to_bits().to_le_bytes())?;
        }
    }
    output.flush()?;
    println!(
        "frames={frames} elapsed_seconds={:.6}",
        start.elapsed().as_secs_f64()
    );
    Ok(())
}
