//! Independent AVC segments use evaluated visual dependencies, not source file timestamps.
use super::{
    avc::{self, Format, Movie},
    *,
};
use std::io::Read;
const CAP: usize = 128 * 1024 * 1024;
#[derive(Clone, Copy)]
pub(super) struct Options {
    pub chunk: u64,
    pub encoder: &'static str,
    sessions: usize,
    depth: usize,
}
impl Options {
    pub fn read(
        codec: VideoCodecChoice,
        scene: &rve_scene::Scene,
        has_audio: bool,
    ) -> Result<Option<Self>, Box<dyn Error>> {
        if !matches!(codec, VideoCodecChoice::H264Hw | VideoCodecChoice::HevcHw) {
            return Ok(None);
        }
        if (scene.width | scene.height) & 1 != 0 {
            return Err("native 4:2:0 export needs even dimensions".into());
        }
        if codec == VideoCodecChoice::HevcHw {
            #[cfg(target_os = "macos")]
            if native_enabled() {
                if !has_audio {
                    return Ok(None);
                }
                return Ok(Some(Self {
                    chunk: 0,
                    encoder: "hevc_videotoolbox_native",
                    sessions: 1,
                    depth: 2,
                }));
            }
            return Err("HEVC requires the Apple native writer on this build".into());
        }
        let mode = std::env::var("RVE_H264_MODE").unwrap_or_else(|_| "direct".into());
        let chunk = match mode.as_str() {
            "" | "system" if !has_audio && cfg!(target_os = "macos") => return Ok(None),
            "" | "system" => 0,
            "direct" => 0,
            "segments" => {
                let default = (2 * u64::from(scene.fps.numerator))
                    .div_ceil(u64::from(scene.fps.denominator))
                    .clamp(1, 240);
                let n =
                    std::env::var("RVE_H264_SEGMENT_FRAMES").map_or(Ok(default), |v| v.parse())?;
                if !(1..=240).contains(&n) {
                    return Err("segment length requires 1..240 frames".into());
                }
                n
            }
            _ => return Err("expected RVE_H264_MODE system, direct or segments".into()),
        };
        let driver = std::env::var("RVE_H264_DRIVER").unwrap_or_else(|_| {
            match std::env::var("RVE_GPU_VENDOR").as_deref() {
                Ok("nvidia") => "nvenc".into(),
                Ok("amd") => "amf".into(),
                Ok("intel") => "qsv".into(),
                _ => String::new(),
            }
        });
        let encoder = match driver.as_str() {
            #[cfg(target_os = "macos")]
            "" | "videotoolbox" if native_enabled() => "h264_videotoolbox_native",
            #[cfg(all(
                feature = "vendor-h264",
                target_arch = "x86_64",
                any(target_os = "linux", target_os = "windows")
            ))]
            "nvenc" => "h264_nvenc_native",
            #[cfg(all(
                feature = "vendor-h264",
                target_arch = "x86_64",
                any(target_os = "linux", target_os = "windows")
            ))]
            "amf" => "h264_amf_native",
            #[cfg(all(
                feature = "vendor-h264",
                target_arch = "x86_64",
                any(target_os = "linux", target_os = "windows")
            ))]
            "qsv" => "h264_qsv_native",
            _ => return Err(
                "requested native H264 driver unavailable in this build; select an enabled driver"
                    .into(),
            ),
        };
        let sessions = std::env::var("RVE_H264_SESSIONS").map_or(Ok(1usize), |v| v.parse())?;
        if !(1..=2).contains(&sessions) || (chunk == 0 && sessions != 1) {
            return Err("use one session or two in segments mode".into());
        }
        // Bound queued NV12 by resolution and active sessions. No change to rate control.
        let bytes = (scene.width as usize * scene.height as usize * 3 / 2).max(1);
        let depth = (24 * 1024 * 1024 / bytes / sessions).clamp(1, 4);
        Ok(Some(Self {
            chunk,
            encoder,
            sessions,
            depth,
        }))
    }
}
pub(super) struct Plan {
    dir: PathBuf,
    keys: Vec<String>,
}
#[allow(clippy::too_many_arguments)]
pub(super) fn plan(
    project: &Project,
    renderer: &mut Renderer,
    validated: &ValidatedScene<'_>,
    identity: &str,
    interval: &Range<u64>,
    encoder: &str,
    chunk: u64,
    q: usize,
    cancel: &AtomicBool,
) -> Result<Plan, Box<dyn Error>> {
    let cache = FrameCache::new(&project.root, 512 * 1024 * 1024)?;
    let dir = project.root.join(".rve/avc-v1");
    match fs::create_dir(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
        _ => {}
    }
    if !fs::symlink_metadata(&dir)?.is_dir()
        || !dir
            .canonicalize()?
            .starts_with(project.root.canonicalize()?)
    {
        return Err("unsafe AVC cache directory".into());
    }
    let scene = &project.scene;
    let mut base = blake3::Hasher::new();
    base.update(
        format!(
            "avc-v3:{encoder}:{identity}:{}:{}:{}:{}:{q}:{}:{:?}",
            scene.width,
            scene.height,
            scene.fps.numerator,
            scene.fps.denominator,
            target_kbps(scene, q),
            std::env::var_os("RVE_GPU_NV12")
        )
        .as_bytes(),
    );
    let mut keys = Vec::new();
    for start in interval.clone().step_by(chunk as usize) {
        let mut h = base.clone();
        for i in start..start.saturating_add(chunk).min(interval.end) {
            if cancel.load(Ordering::Acquire) {
                return Err("segment planning cancelled".into());
            }
            let prepared = renderer.prepare_frame_validated(validated, i)?;
            h.update(
                cache
                    .key_with_prepared(project, &prepared, identity)?
                    .as_bytes(),
            );
        }
        keys.push(h.finalize().to_hex().to_string());
    }
    Ok(Plan { dir, keys })
}

pub(super) enum Sink {
    Direct(Movie),
    Part(Vec<u8>),
}
impl Sink {
    pub fn push(&mut self, cfg: &[u8], data: &[u8]) -> avc::Result<()> {
        match self {
            Self::Direct(movie) => movie.push(cfg, data),
            Self::Part(buf) => {
                if buf.len() + cfg.len() + data.len() + 8 > CAP {
                    return Err("AVC segment exceeds 128 MiB".into());
                }
                for v in [cfg, data] {
                    buf.extend(u32::try_from(v.len())?.to_be_bytes());
                    buf.extend(v);
                }
                Ok(())
            }
        }
    }
}
fn take<'a>(src: &mut &'a [u8]) -> avc::Result<&'a [u8]> {
    let n = u32::from_be_bytes(src.get(..4).ok_or("short AVC segment")?.try_into()?) as usize;
    let (data, rest) = src[4..]
        .split_at_checked(n)
        .ok_or("truncated AVC segment")?;
    *src = rest;
    Ok(data)
}
fn visit(mut src: &[u8], count: u64, mut movie: Option<&mut Movie>) -> avc::Result<()> {
    let mut first = None;
    for i in 0..count {
        let cfg = take(&mut src)?;
        let bytes = take(&mut src)?;
        if cfg.len() < 7
            || cfg.len() > 4096
            || cfg[0] != 1
            || cfg[4] != 255
            || *first.get_or_insert(cfg) != cfg
        {
            return Err("invalid AVC parameter sets".into());
        }
        if !avc::idr(bytes)? && i == 0 {
            return Err("segment must start with IDR".into());
        }
        if let Some(m) = movie.as_deref_mut() {
            m.push(cfg, bytes)?
        }
    }
    if !src.is_empty() {
        return Err("extra AVC packets".into());
    }
    Ok(())
}
fn digest(key: &str, data: &[u8]) -> blake3::Hash {
    let mut h = blake3::Hasher::new();
    h.update(key.as_bytes()).update(data).finalize()
}
fn cache_options() -> std::fs::OpenOptions {
    let mut options = File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // Open the reparse point itself.
    }
    options
}
impl Plan {
    fn path(&self, index: usize) -> PathBuf {
        self.dir.join(format!("{}.avc", self.keys[index]))
    }
    fn load(&self, index: usize, count: u64) -> Option<Vec<u8>> {
        let file = cache_options().read(true).open(self.path(index)).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() > (CAP + 32) as u64 {
            return None;
        }
        let mut buf = Vec::new();
        file.take((CAP + 33) as u64).read_to_end(&mut buf).ok()?;
        let n = buf.len().checked_sub(32)?;
        if n > CAP || digest(&self.keys[index], &buf[..n]).as_bytes() != &buf[n..] {
            return None;
        }
        buf.truncate(n);
        visit(&buf, count, None).ok()?;
        Some(buf)
    }
    fn store(&self, index: usize, data: &[u8]) -> std::io::Result<()> {
        // Cache writes are optional. Never evict existing user files to make room.
        let guard = cache_options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.dir.join(".lock"))?;
        if !guard.metadata()?.is_file() || guard.try_lock().is_err() {
            return Ok(());
        }
        let mut total = data.len() as u64 + 32;
        for item in fs::read_dir(&self.dir)? {
            total = total.saturating_add(fs::symlink_metadata(item?.path())?.len());
            if total > 512 * 1024 * 1024 {
                return Ok(());
            }
        }
        let dest = self.path(index);
        let path = unique_sibling_temp(&dest, "part", "tmp");
        let mut out = File::create_new(&path)?;
        let mut stage = TempFileGuard::new(path);
        out.write_all(data)?;
        out.write_all(digest(&self.keys[index], data).as_bytes())?;
        out.flush()?;
        fs::hard_link(stage.path(), dest)?;
        fs::remove_file(stage.path())?;
        stage.disarm();
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn export(
    scene: &rve_scene::Scene,
    path: &Path,
    interval: Range<u64>,
    q: usize,
    cancel: &AtomicBool,
    mut render: impl FnMut(u64, bool) -> Result<Delivery, Box<dyn Error>>,
    progress: &mut impl FnMut(u64, u64),
    opts: Options,
    plan: Option<Plan>,
    pcm: Option<&rve_media::PcmAudio>,
) -> Result<Encoded, Box<dyn Error>> {
    let fmt = Format {
        codec: if opts.encoder == "hevc_videotoolbox_native" {
            *b"hvc1"
        } else {
            *b"avc1"
        },
        w: scene.width,
        h: scene.height,
        rate: scene.fps.numerator,
        tick: scene.fps.denominator,
        bitrate: target_kbps(scene, q) * 1000,
        // A fresh rate controller at every edit boundary can reduce detail.
        // Quality-based encoding keeps the first frames out of bitrate warmup.
        quality: ((opts.chunk != 0 || pcm.is_some()) && opts.encoder == "h264_videotoolbox_native")
            .then_some(0.99 - q.min(255) as f64 / 2000.0),
    };
    let total = interval.end - interval.start;
    let chunk = if opts.chunk == 0 { total } else { opts.chunk };
    let tmp = unique_sibling_temp(path, "avc", "mp4");
    let mut movie = Some(Movie::new(&tmp, fmt, total, pcm.is_some()).map_err(|e| e.to_string())?);
    let stage = TempFileGuard::new(tmp);
    let mut writer = WriterProfile {
        queue_depth: opts.depth,
        segment_frames: opts.chunk,
        target_bitrate: fmt.quality.is_none().then_some(fmt.bitrate),
        quality: fmt.quality,
        ..Default::default()
    };
    let mut done = 0;
    let audio = thread::scope(
        |scope| -> Result<Option<super::sound::Track>, Box<dyn Error>> {
            // Audio is independent of the video segment cache, even on a full hit.
            let audio_job = pcm.map(|data| {
                scope.spawn(move || {
                    let started = Instant::now();
                    super::sound::encode(data, cancel)
                        .map(|track| (track, started.elapsed().as_secs_f64()))
                })
            });
            let mut jobs = std::collections::VecDeque::new();
            let num = total.div_ceil(chunk) as usize;
            for index in 0..num {
                if cancel.load(Ordering::Acquire) {
                    return Err("AVC export cancelled".into());
                }
                let start = interval.start + index as u64 * chunk;
                let count = chunk.min(interval.end - start);
                let cached = plan.as_ref().and_then(|p| p.load(index, count));
                let worker = if cached.is_none() {
                    let sink = if opts.chunk == 0 {
                        Sink::Direct(movie.take().ok_or("missing AVC movie")?)
                    } else {
                        Sink::Part(Vec::new())
                    };
                    let (tx, rx) = mpsc::sync_channel(opts.depth);
                    let job =
                        scope.spawn(move || drive(opts.encoder, fmt, count, rx, sink, cancel));
                    for i in start..start + count {
                        if cancel.load(Ordering::Acquire) {
                            return Err("AVC export cancelled".into());
                        }
                        let d = render(i, opts.encoder.ends_with("_videotoolbox_native"))?;
                        let t = Instant::now();
                        let sent = tx.send(d);
                        writer.send_seconds += t.elapsed().as_secs_f64();
                        if sent.is_err() {
                            break;
                        }
                        done += 1;
                        progress(done, total);
                    }
                    drop(tx);
                    writer.max_sessions = writer.max_sessions.max(
                        jobs.iter()
                            .filter(|(_, _, _, handle): &&(_, _, _, Option<_>)| handle.is_some())
                            .count()
                            + 1,
                    );
                    Some(job)
                } else {
                    done += count;
                    progress(done, total);
                    None
                };
                jobs.push_back((index, count, cached, worker));
                // Producer remains ordered. Up to two independent sessions can drain
                // concurrently, while publication and muxing stay in timeline order.
                while jobs.len() >= opts.sessions || (index + 1 == num && !jobs.is_empty()) {
                    let (id, frames, hit, worker) = jobs.pop_front().ok_or("missing AVC job")?;
                    if cancel.load(Ordering::Acquire) {
                        return Err("AVC export cancelled".into());
                    }
                    if let Some(handle) = worker {
                        let (sink, p) = handle
                            .join()
                            .map_err(|_| "AVC thread panicked")?
                            .map_err(|e| e.to_string())?;
                        writer.encoded_segments += 1;
                        writer.setup_seconds += p.setup_seconds;
                        writer.native_setup = writer.native_setup.or(p.native_setup);
                        writer.append_seconds += p.append_seconds;
                        writer.finish_seconds += p.finish_seconds;
                        writer.receive_seconds += p.receive_seconds;
                        writer.resolve_seconds += p.resolve_seconds;
                        writer.repeated_surfaces += p.repeated_surfaces;
                        match sink {
                            Sink::Direct(m) => movie = Some(m),
                            Sink::Part(data) => {
                                visit(&data, frames, movie.as_mut()).map_err(|e| e.to_string())?;
                                if let Some(p) = plan.as_ref() {
                                    let _ = p.store(id, &data);
                                }
                            }
                        }
                    } else {
                        visit(&hit.ok_or("missing segment")?, frames, movie.as_mut())
                            .map_err(|e| e.to_string())?;
                        writer.reused_segments += 1;
                        writer.reused_encoded_frames += frames;
                    }
                }
            }
            if let Some(job) = audio_job {
                let (track, seconds) = job
                    .join()
                    .map_err(|_| "AAC worker panicked")?
                    .map_err(|e| e.to_string())?;
                writer.audio_encode_seconds = seconds;
                writer.audio_clock = Some(track.clock());
                Ok(Some(track))
            } else {
                Ok(None)
            }
        },
    )?;
    let end = Instant::now();
    movie
        .ok_or("missing AVC track")?
        .finish(audio)
        .map_err(|e| e.to_string())?;
    if cancel.load(Ordering::Acquire) {
        return Err("AVC export cancelled".into());
    }
    let bytes = fs::metadata(stage.path())?.len();
    fs::hard_link(stage.path(), path)?;
    writer.finish_seconds += end.elapsed().as_secs_f64();
    Ok(Encoded {
        encoder: opts.encoder,
        frames: total,
        bytes,
        writer,
    })
}

#[allow(unused_variables)]
fn drive(
    name: &str,
    fmt: Format,
    count: u64,
    rx: mpsc::Receiver<Delivery>,
    sink: Sink,
    cancel: &AtomicBool,
) -> avc::Result<(Sink, WriterProfile)> {
    #[cfg(target_os = "macos")]
    if name.ends_with("_videotoolbox_native") {
        return objc2::rc::autoreleasepool(|_| super::vt::run(fmt, count, rx, sink, cancel));
    }
    #[cfg(all(
        feature = "vendor-h264",
        target_arch = "x86_64",
        any(target_os = "linux", target_os = "windows")
    ))]
    return super::desktop::run(name, fmt, count, rx, sink, cancel);
    #[cfg(not(all(
        feature = "vendor-h264",
        target_arch = "x86_64",
        any(target_os = "linux", target_os = "windows")
    )))]
    Err("missing native encoder".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn segments_require_exact_count_random_access_and_same_configuration() {
        let cfg = [1, 100, 0, 40, 255, 225, 0];
        let mut sink = Sink::Part(vec![]);
        sink.push(&cfg, &[0, 0, 0, 2, 101, 3]).unwrap();
        sink.push(&cfg, &[0, 0, 0, 2, 65, 4]).unwrap();
        let Sink::Part(mut data) = sink else {
            unreachable!()
        };
        assert!(visit(&data, 2, None).is_ok());
        for n in [0, 1, 3] {
            assert!(visit(&data, n, None).is_err());
        }
        for cut in 0..data.len() {
            assert!(visit(&data[..cut], 2, None).is_err());
        }
        let size = data.len() / 2;
        assert!(visit(&data[size..], 1, None).is_err());
        data[size + 5] ^= 1;
        assert!(visit(&data, 2, None).is_err());
    }
    #[test]
    fn cache_digest_binds_packet_and_key() {
        assert_ne!(digest("a", &[1, 2]), digest("a", &[1, 3]));
        assert_ne!(digest("a", &[1, 2]), digest("b", &[1, 2]));
    }
}
