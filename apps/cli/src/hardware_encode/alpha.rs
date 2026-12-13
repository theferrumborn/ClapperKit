//! In-process transparent formats. Keep straight alpha separate from the matte.
use super::*;
mod webm;
fn prores(rgba: &[u8], w: u32, h: u32) -> avc::Result<Vec<u8>> {
    use oxideav_core::{VideoFrame, frame::VideoPlane};
    use oxideav_prores::{
        alpha::AlphaChannelType,
        decoder::BitDepth,
        encoder::encode_frame_with_alpha,
        frame::{ChromaFormat, Profile},
    };
    let mut planes: Vec<_> = (0..4)
        .map(|_| VideoPlane {
            stride: w as usize * 2,
            data: Vec::with_capacity(rgba.len() / 2),
        })
        .collect();
    for p in rgba.chunks_exact(4) {
        let [r, g, b] = [p[0], p[1], p[2]].map(|x| f64::from(x) / 255.);
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        for (plane, value) in planes.iter_mut().zip([
            256. + 3504. * y,
            2048. + 3584. * (b - y) / 1.8556,
            2048. + 3584. * (r - y) / 1.5748,
            257. * f64::from(p[3]),
        ]) {
            plane.data.extend((value.round() as u16).to_le_bytes());
        }
    }
    Ok(encode_frame_with_alpha(
        &VideoFrame {
            pts: Some(0),
            planes,
        },
        w,
        h,
        ChromaFormat::Y444,
        BitDepth::Twelve,
        Profile::Prores4444,
        2,
        Some(AlphaChannelType::Sixteen),
    )?)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn export(
    scene: &rve_scene::Scene,
    output: &Path,
    interval: Range<u64>,
    codec: VideoCodecChoice,
    q: usize,
    pcm: Option<&rve_media::PcmAudio>,
    cancel: &AtomicBool,
    mut render: impl FnMut(u64, bool) -> Result<Delivery, Box<dyn Error>>,
    mut progress: impl FnMut(u64, u64),
) -> Result<Encoded, Box<dyn Error>> {
    let tmp = TempFileGuard::new(unique_sibling_temp(
        output,
        "alpha",
        staged_container_ext(codec),
    ));
    let path = tmp.path();
    let (w, h) = (scene.width, scene.height);
    let (rate, tick) = (scene.fps.numerator, scene.fps.denominator);
    let count = interval.end - interval.start;
    let time = |i: u64, scale: u64| {
        ((i as u128 * tick as u128 * scale as u128 + rate as u128 / 2) / rate as u128) as u64
    };
    let mut frame = |i: u64| -> Result<Vec<u8>, Box<dyn Error>> {
        if cancel.load(Ordering::Acquire) {
            return Err("export cancelled".into());
        }
        let data = render(interval.start + i, false)?.wait()?;
        if data.len() != w as usize * h as usize * 4 {
            return Err("invalid alpha frame".into());
        }
        Ok(data)
    };
    let mut writer = WriterProfile::default();
    let encoder = match codec {
        VideoCodecChoice::Gif => {
            let (width, height) = (u16::try_from(w)?, u16::try_from(h)?);
            let mut gif =
                gif::Encoder::new(BufWriter::new(File::create_new(path)?), width, height, &[])?;
            gif.set_repeat(gif::Repeat::Infinite)?;
            for i in 0..count {
                let mut data = frame(i)?;
                for pixel in data.chunks_exact_mut(4) {
                    if pixel[3] < 128 {
                        pixel.fill(0)
                    }
                }
                let mut f = gif::Frame::from_rgba_speed(width, height, &mut data, 1);
                f.dispose = gif::DisposalMethod::Background;
                f.delay = u16::try_from((time(i + 1, 100) - time(i, 100)).max(1))?;
                gif.write_frame(&f)?;
                progress(i + 1, count);
            }
            gif.into_inner()?.flush()?;
            "gif-rust"
        }
        VideoCodecChoice::Prores4444 => {
            let mut mov = avc::Movie::new(
                path,
                avc::Format {
                    codec: *b"ap4h",
                    w,
                    h,
                    rate,
                    tick,
                    quality: None,
                    bitrate: 0,
                },
                count,
                pcm.is_some(),
            )
            .map_err(|e| e.to_string())?;
            for i in 0..count {
                let bytes = prores(&frame(i)?, w, h).map_err(|e| e.to_string())?;
                mov.push(&[], &bytes).map_err(|e| e.to_string())?;
                progress(i + 1, count);
            }
            let audio = pcm
                .map(sound::Track::pcm)
                .transpose()
                .map_err(|e| e.to_string())?;
            mov.finish(audio).map_err(|e| e.to_string())?;
            "oxideav-prores"
        }
        VideoCodecChoice::WebmAlpha => {
            let mut stream = webm::Stream::new(
                path,
                w,
                h,
                q,
                time(1, 1_000_000_000),
                time(count, 1_000_000_000),
                pcm,
                cancel,
            )
            .map_err(|e| e.to_string())?;
            for i in 0..count {
                stream
                    .push(frame(i)?, time(i, 1000), time(i + 1, 1000))
                    .map_err(|e| e.to_string())?;
                progress(i + 1, count);
            }
            writer.audio_clock = stream.finish().map_err(|e| e.to_string())?;
            "rusty-vp9"
        }
        _ => return Err("invalid transparent codec".into()),
    };
    if cancel.load(Ordering::Acquire) {
        return Err("export cancelled".into());
    }
    let bytes = fs::metadata(path)?.len();
    fs::hard_link(path, output)?;
    Ok(Encoded {
        encoder,
        frames: count,
        bytes,
        writer,
    })
}
