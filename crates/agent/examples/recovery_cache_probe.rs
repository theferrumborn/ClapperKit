//! Compare the opt-in recovery hint with ordinary cache behavior across process loss.
use rve_agent::export_cache::{CachedFrameSource, EXPORT_CACHE_BYTES};
use rve_media::FrameSource;
use rve_project::Project;
use rve_render::Backend;
use std::{
    env,
    error::Error,
    io::{self, Write},
    path::Path,
};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args().collect();
    if args.len() != 4 {
        return Err("expected scene path, default|protected, and stop count".into());
    }
    let project = Project::open(Path::new(&args[1]))?;
    let mut source = match args[2].as_str() {
        "default" => CachedFrameSource::new(&project, Backend::Cpu, EXPORT_CACHE_BYTES)?,
        "protected" => CachedFrameSource::with_recovery_preservation(
            &project,
            Backend::Cpu,
            EXPORT_CACHE_BYTES,
        )?,
        _ => return Err("unknown mode".into()),
    };
    let stop: u64 = args[3].parse()?;
    for index in 0..project.scene.duration_frames {
        let frame = source.frame(&project.scene, index)?;
        println!("frame {index} {}", blake3::hash(&frame.rgba).to_hex());
        if stop != 0 && index + 1 == stop {
            // The supervisor waits for this flush before it delivers SIGKILL.
            println!(
                "READY {} {}",
                source.source_stats().cache_hits,
                source.source_stats().cache_misses
            );
            io::stdout().flush()?;
            loop {
                std::thread::park();
            }
        }
    }
    println!(
        "DONE {} {}",
        source.source_stats().cache_hits,
        source.source_stats().cache_misses
    );
    Ok(())
}
