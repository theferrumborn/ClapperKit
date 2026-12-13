//! Native x86-64 driver sessions. The worker owns every driver handle.
use super::{
    Delivery, WriterProfile,
    avc::{AnnexB, Format, Result},
    segments::Sink,
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::Receiver,
    },
    time::{Duration, Instant},
};
mod intel;

struct Stream<'a> {
    rx: Receiver<Delivery>,
    sink: Sink,
    profile: WriterProfile,
    fmt: Format,
    cancel: &'a AtomicBool,
    parser: AnnexB,
    frames: u64,
    start: Instant,
}
impl Stream<'_> {
    fn ready(&mut self) {
        let now = Instant::now();
        self.profile.setup_seconds = now.duration_since(self.start).as_secs_f64();
        self.profile.native_setup = Some((self.start, now));
    }
    fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::Acquire) {
            return Err("hardware export cancelled".into());
        }
        Ok(())
    }
    fn input(&mut self) -> Result<Vec<u8>> {
        self.check()?;
        let t = Instant::now();
        let d = self.rx.recv()?;
        self.profile.receive_seconds += t.elapsed().as_secs_f64();
        let start = Instant::now();
        let (w, h) = (self.fmt.w as usize, self.fmt.h as usize);
        let n = w * h;
        let mut out = vec![0; n + n / 2];
        let planar = match d {
            #[cfg(feature = "gpu")]
            Delivery::Planar(ticket) => ticket.wait_shared()?,
            other => {
                let mut buf = vec![0; out.len()];
                super::rgba_to_yuv420p_bt709(other.wait()?, w, h, &mut buf)?;
                std::sync::Arc::new(buf)
            }
        };
        if planar.len() != out.len() {
            return Err("encoder received invalid YUV length".into());
        }
        out[..n].copy_from_slice(&planar[..n]);
        let (u, v) = planar[n..].split_at(n / 4);
        for ((pair, &cb), &cr) in out[n..].chunks_exact_mut(2).zip(u).zip(v) {
            pair.copy_from_slice(&[cb, cr]);
        }
        self.profile.resolve_seconds += start.elapsed().as_secs_f64();
        Ok(out)
    }
    fn packet(&mut self, bytes: &[u8]) -> Result<()> {
        let (cfg, data) = self.parser.packet(bytes)?;
        self.sink.push(&cfg, &data)?;
        self.frames += 1;
        Ok(())
    }
}
pub(super) fn run(
    name: &str,
    fmt: Format,
    count: u64,
    rx: Receiver<Delivery>,
    sink: Sink,
    cancel: &AtomicBool,
) -> Result<(Sink, WriterProfile)> {
    let mut stream = Stream {
        rx,
        sink,
        fmt,
        cancel,
        parser: Default::default(),
        profile: Default::default(),
        frames: 0,
        start: Instant::now(),
    };
    match name {
        "h264_nvenc_native" => nvenc(&mut stream, count)?,
        "h264_amf_native" => amd(&mut stream, count)?,
        "h264_qsv_native" => intel::encode(&mut stream, count)?,
        _ => return Err("unknown desktop AVC driver".into()),
    }
    if stream.frames != count {
        return Err("incomplete hardware output".into());
    }
    Ok((stream.sink, stream.profile))
}
fn nvenc(s: &mut Stream<'_>, count: u64) -> Result<()> {
    use rusty_nvenc::{Config, Encoder, Frame, RateControl};
    let f = s.fmt;
    let mut cfg = Config::h264(f.w, f.h);
    cfg.frame_rate = (f.rate, f.tick);
    cfg.b_frames = Some(0);
    cfg.rate_control = RateControl::vbr(f.bitrate.try_into()?, (2 * f.bitrate).try_into()?);
    let mut encoder = Encoder::new(&cfg)?;
    s.ready();
    for i in 0..count {
        let bytes = s.input()?;
        let start = Instant::now();
        if let Some(pkt) = encoder.encode(&Frame::from_nv12(&bytes, f.w, f.h, i)?)? {
            if pkt.pts != s.frames {
                return Err("NVENC reordered frame".into());
            }
            s.packet(&pkt.data)?;
        }
        s.profile.append_seconds += start.elapsed().as_secs_f64();
    }
    let finish = Instant::now();
    encoder.finish()?;
    while let Some(pkt) = encoder.receive_packet()? {
        if pkt.pts != s.frames {
            return Err("NVENC reordered tail".into());
        }
        s.packet(&pkt.data)?;
    }
    s.profile.finish_seconds += finish.elapsed().as_secs_f64();
    Ok(())
}
fn amd(s: &mut Stream<'_>, count: u64) -> Result<()> {
    use amffi::{
        components::video_encoder_vce::*,
        core::{
            buffer::AMFBuffer,
            context::AMFContext1,
            data::AMFMemoryType,
            interface::Interface,
            platform::{AMFRate, AMFSize},
            result::AMFError,
            surface::AMFSurfaceFormat,
        },
    };
    let lib = amffi::amf_init()?;
    let version = lib
        .query_version()
        .map_err(|e| format!("AMF version {e:?}"))?;
    let factory = lib
        .init_factory(version)
        .map_err(|e| format!("AMF factory {e:?}"))?;
    let ctx = factory.create_context()?.cast::<AMFContext1>()?;
    #[cfg(windows)]
    ctx.init_dx11(None, amffi::core::data::AMFDXVersion::DX11_0)?;
    #[cfg(not(windows))]
    ctx.init_vulkan(None)?;
    let enc = factory.create_component(&ctx, AMF_VIDEO_ENCODER_VCE_AVC)?;
    let f = s.fmt;
    let (w, h) = (i32::try_from(f.w)?, i32::try_from(f.h)?);
    enc.set_property(
        AMF_VIDEO_ENCODER_USAGE,
        AMFVideoEncoderUsage::Transcoding as i64,
    )?;
    enc.set_property(AMF_VIDEO_ENCODER_TARGET_BITRATE, f.bitrate as i64)?;
    enc.set_property(AMF_VIDEO_ENCODER_B_PIC_PATTERN, 0i64)?;
    enc.set_property(AMF_VIDEO_ENCODER_FRAMESIZE, AMFSize::new(w, h))?;
    enc.set_property(AMF_VIDEO_ENCODER_FRAMERATE, AMFRate::new(f.rate, f.tick))?;
    enc.init(AMFSurfaceFormat::Nv12, w, h)?;
    s.ready();
    let pts = |i: u64| (i as u128 * 10_000_000 * f.tick as u128 / f.rate as u128) as i64;
    let poll = |s: &mut Stream<'_>, deadline: Instant| -> Result<bool> {
        s.check()?;
        if Instant::now() > deadline {
            return Err("AMF output timeout".into());
        }
        match enc.query_output() {
            Ok(data) => {
                if data.get_pts() != pts(s.frames) {
                    return Err("AMF reordered frame".into());
                }
                let buf = data.cast::<AMFBuffer>()?;
                let len = usize::try_from(buf.get_size())?;
                let p = buf.get_native().cast::<u8>();
                if p.is_null() || !(1..=64 * 1024 * 1024).contains(&len) {
                    return Err("invalid AMF packet".into());
                }
                // The host AMF buffer owns this exact span through packet conversion.
                s.packet(unsafe { std::slice::from_raw_parts(p, len) })?;
            }
            Err(AMFError::Eof) => return Ok(true),
            Err(AMFError::Repeat) => std::thread::sleep(Duration::from_millis(1)),
            Err(e) => return Err(e.into()),
        }
        Ok(false)
    };
    for i in 0..count {
        let bytes = s.input()?;
        let start = Instant::now();
        let surface = ctx.alloc_surface(AMFMemoryType::Host, AMFSurfaceFormat::Nv12, w, h)?;
        if surface.get_plane_count() != 2 {
            return Err("AMF NV12 plane count".into());
        }
        for (idx, src) in [&bytes[..(w * h) as usize], &bytes[(w * h) as usize..]]
            .into_iter()
            .enumerate()
        {
            let plane = surface.get_plane_at(idx as isize);
            let base = plane.get_native().cast::<u8>();
            let pitch = usize::try_from(plane.get_h_pitch())?;
            if base.is_null()
                || pitch < w as usize
                || usize::try_from(plane.get_height())? < src.len() / w as usize
            {
                return Err("AMF NV12 pitch".into());
            }
            for (j, row) in src.chunks_exact(w as usize).enumerate() {
                // Each destination row belongs to a fresh, unsubmitted host plane.
                unsafe {
                    std::ptr::copy_nonoverlapping(row.as_ptr(), base.add(j * pitch), row.len())
                }
            }
        }
        surface.set_pts(pts(i));
        surface.set_duration(pts(i + 1) - pts(i));
        if i == 0 {
            surface.set_property(AMF_VIDEO_ENCODER_INSERT_SPS, true)?;
            surface.set_property(AMF_VIDEO_ENCODER_INSERT_PPS, true)?;
        }
        loop {
            match enc.submit_input(&surface) {
                Ok(()) => break,
                Err(AMFError::InputFull) => {
                    if poll(s, start + Duration::from_secs(15))? {
                        return Err("AMF early EOF".into());
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        s.profile.append_seconds += start.elapsed().as_secs_f64();
    }
    let finish = Instant::now();
    let deadline = finish + Duration::from_secs(30);
    loop {
        match enc.drain() {
            Ok(()) => break,
            Err(AMFError::InputFull) => {
                if poll(s, deadline)? {
                    break;
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    while !poll(s, deadline)? {}
    s.profile.finish_seconds += finish.elapsed().as_secs_f64();
    Ok(())
}
