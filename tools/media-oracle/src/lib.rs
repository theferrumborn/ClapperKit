//! In-process checks for RustVideo's two MP4 layouts, independent of its writers.
pub mod archive;
use rve_media::clip_decode::{ClipDecodeLimits, decode_av1_mp4_bytes};
use std::{fs, path::Path};
use symphonia_codec_aac::AacDecoder;
use symphonia_core::{
    audio::SampleBuffer,
    codecs::{CODEC_TYPE_AAC, CodecParameters, Decoder, DecoderOptions},
    formats::Packet,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn u32at(b: &[u8], p: usize) -> Result<usize> {
    Ok(u32::from_be_bytes(b.get(p..p + 4).ok_or("short u32")?.try_into()?) as usize)
}
fn u64at(b: &[u8], p: usize) -> Result<usize> {
    Ok(usize::try_from(u64::from_be_bytes(
        b.get(p..p + 8).ok_or("short u64")?.try_into()?,
    ))?)
}
fn short(b: &[u8], p: usize) -> Result<usize> {
    Ok(u16::from_be_bytes(b.get(p..p + 2).ok_or("short u16")?.try_into()?) as usize)
}
fn take<'a>(b: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (a, r) = b.split_at_checked(n).ok_or("truncated packet")?;
    *b = r;
    Ok(a)
}
fn boxes<'a>(mut data: &'a [u8], tag: &[u8; 4]) -> Result<Vec<(usize, &'a [u8])>> {
    let mut out = vec![];
    let len = data.len();
    while !data.is_empty() {
        let start = len - data.len();
        let hdr = take(&mut data, 8)?;
        let (size, n) = match u32at(hdr, 0)? {
            1 => (u64at(take(&mut data, 8)?, 0)?, 16),
            0 => (data.len() + 8, 8),
            s => (s, 8),
        };
        let body = take(&mut data, size.checked_sub(n).ok_or("bad atom")?)?;
        if &hdr[4..] == tag {
            if out.len() >= 65536 {
                return Err("too many boxes".into());
            }
            out.push((start, body))
        }
    }
    Ok(out)
}
fn child<'a>(data: &'a [u8], tag: &[u8; 4]) -> Result<&'a [u8]> {
    let a = boxes(data, tag)?;
    if a.len() != 1 {
        return Err(format!("expected one {:?}", std::str::from_utf8(tag)?).into());
    }
    Ok(a[0].1)
}
#[derive(Default)]
pub struct Media {
    pub codec: String,
    pub yuv: Vec<u8>,
    pub limited709: bool,
    pub duration: f64,
    pub width: usize,
    pub height: usize,
    pub pts: Vec<f64>,
    pub rgb: Vec<u8>,
    pub samples: Vec<i16>,
    pub rate: usize,
    pub channels: usize,
}
impl Media {
    fn picture(
        &mut self,
        w: usize,
        h: usize,
        y: &[u8],
        u: &[u8],
        v: &[u8],
        pts: f64,
    ) -> Result<()> {
        if w == 0
            || h == 0
            || w > 4096
            || h > 4096
            || w % 2 != 0
            || h % 2 != 0
            || y.len() != w * h
            || u.len() != w * h / 4
            || v.len() != u.len()
            || self.rgb.len() + w * h * 3 > 2_000_000_000
        {
            return Err("invalid or oversized 420 image".into());
        }
        if let Some(prev) = self.pts.last() {
            if (w, h) != (self.width, self.height) || *prev >= pts {
                return Err("irregular picture sequence".into());
            }
        }
        self.width = w;
        self.height = h;
        self.pts.push(pts);
        // Limited range BT.709, 8-bit display values.
        self.yuv.extend(y);
        self.yuv.extend(u);
        self.yuv.extend(v);
        self.rgb.reserve(w * h * 3);
        for (i, l) in y.iter().enumerate() {
            let j = i / w / 2 * (w / 2) + i % w / 2;
            let a = (*l as f32 - 16.) * 255. / 219.;
            let b = (u[j] as f32 - 128.) * 255. / 224.;
            let r = (v[j] as f32 - 128.) * 255. / 224.;
            self.rgb.extend(
                [
                    a + 1.5748 * r,
                    a - 0.187324 * b - 0.468124 * r,
                    a + 1.8556 * b,
                ]
                .map(|x| x.round() as u8),
            );
        }
        Ok(())
    }
    pub fn read(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if fs::metadata(path)?.len() > 512 * 1024 * 1024 {
            return Err("oversized verification input".into());
        }
        let file = fs::read(path)?;
        let mut m = Self::default();
        let moov = child(&file, b"moov")?;
        let mut av1 = false;
        let mut edit_duration = None;
        let mvhd = child(moov, b"mvhd")?;
        let movie_rate = u32at(mvhd, if mvhd.first() == Some(&1) { 20 } else { 12 })?;
        if movie_rate == 0 {
            return Err("missing movie clock".into());
        }
        for (_, track) in boxes(moov, b"trak")? {
            let mdia = child(track, b"mdia")?;
            let head = child(mdia, b"mdhd")?;
            let scale = u32at(head, if head.first() == Some(&1) { 20 } else { 12 })?;
            if scale == 0 {
                return Err("invalid timescale".into());
            }
            let table = child(child(mdia, b"minf")?, b"stbl")?;
            let desc = child(table, b"stsd")?;
            let tag = desc.get(12..16).ok_or("no sample entry")?;
            match tag {
                b"av01" => {
                    av1 = true;
                    m.codec = "av1".into();
                    m.limited709 = true;
                    m.duration = av1_duration(&file, scale)?
                }
                b"avc1" => {
                    m.codec = "h264".into();
                    // This writer emits presentation-order video. Reject unhandled offsets.
                    if !boxes(table, b"ctts")?.is_empty() || !boxes(track, b"edts")?.is_empty() {
                        return Err("unsupported video offsets".into());
                    }
                    m.avc(
                        &file,
                        table,
                        child(desc.get(94..).ok_or("short video entry")?, b"avcC")?,
                        scale,
                    )?
                }
                b"ipcm" | b"sowt" | b"mp4a" => {
                    m.rate = scale;
                    m.channels = short(desc, 32)?;
                    if !(1..=2).contains(&m.channels) {
                        return Err("invalid channel count".into());
                    }
                    if tag == b"mp4a" {
                        let edit = child(child(track, b"edts")?, b"elst")?;
                        if u32at(edit, 0)? != 1 << 24
                            || u32at(edit, 4)? != 1
                            || u32at(edit, 24)? != 65536
                        {
                            return Err("unsupported edit".into());
                        }
                        edit_duration = Some(u64at(edit, 8)? as f64 / movie_rate as f64);
                        m.aac(&file, track, table, desc, head)?
                    } else {
                        let tk = child(track, b"tkhd")?;
                        m.pcm(
                            &file,
                            u32at(tk, if tk.first() == Some(&1) { 20 } else { 12 })?,
                        )?;
                    }
                }
                _ => return Err(format!("unsupported sample type {tag:?}").into()),
            }
        }
        if av1 {
            let limits = ClipDecodeLimits {
                max_total_frame_bytes: 1_000_000_000,
                ..Default::default()
            };
            decode_av1_mp4_bytes(file, &limits, |f| {
                use rve_media::clip_color::{Matrix, Range, Transfer};
                m.limited709 &= f.color.transfer == Transfer::Bt709
                    && f.color.matrix == Matrix::Bt709
                    && f.color.range == Range::Limited;
                let t = f.pts.ok_or_else(|| {
                    rve_media::clip_decode::ClipDecodeError::Unsupported("missing pts".into())
                })? as f64
                    * f.time_base_num as f64
                    / f.time_base_den as f64;
                m.picture(
                    f.width as usize,
                    f.height as usize,
                    &f.planes[0],
                    &f.planes[1],
                    &f.planes[2],
                    t,
                )
                .map_err(|e| rve_media::clip_decode::ClipDecodeError::Unsupported(e.to_string()))
            })?;
        }
        if let Some(duration) = edit_duration {
            let audio = m.samples.len() as f64 / m.channels as f64 / m.rate as f64;
            if (duration - m.duration).abs() > 1e-9
                || (duration - audio).abs() * m.rate as f64 > 2.000001
            {
                return Err("audio/video duration mismatch".into());
            }
        }
        if m.pts.is_empty() {
            return Err("no pictures".into());
        }
        Ok(m)
    }
    fn pcm(&mut self, file: &[u8], id: usize) -> Result<()> {
        // Fragment decode times and sample durations must independently cover every PCM group.
        for (off, fragment) in boxes(file, b"moof")? {
            for (_, traf) in boxes(fragment, b"traf")? {
                if u32at(child(traf, b"tfhd")?, 4)? != id {
                    continue;
                }
                if u64at(child(traf, b"tfdt")?, 4)? != self.samples.len() / self.channels {
                    return Err("PCM gap".into());
                }
                let run = child(traf, b"trun")?;
                if u32at(run, 0)? != 0x01000f01 {
                    return Err("unsupported run".into());
                }
                let mut src = file.get(off + u32at(run, 8)?..).ok_or("bad data offset")?;
                for i in 0..u32at(run, 4)? {
                    let pos = 12 + i * 16;
                    let size = u32at(run, pos + 4)?;
                    if size != u32at(run, pos)? * 2 * self.channels || u32at(run, pos + 12)? != 0 {
                        return Err("invalid PCM timestamp".into());
                    }
                    self.samples.extend(
                        take(&mut src, size)?
                            .chunks_exact(2)
                            .map(|x| i16::from_le_bytes([x[0], x[1]])),
                    );
                }
            }
        }
        if self.samples.is_empty() {
            return Err("missing PCM".into());
        }
        Ok(())
    }
    fn avc(&mut self, file: &[u8], table: &[u8], cfg: &[u8], scale: usize) -> Result<()> {
        let sizes = child(table, b"stsz")?;
        let times = child(table, b"stts")?;
        let n = u32at(sizes, 8)?;
        let tick = u32at(times, 12)?;
        if n != u32at(times, 8)? || u32at(times, 4)? != 1 || tick == 0 || cfg.get(4) != Some(&255) {
            return Err("unsupported AVC timing".into());
        }
        let mut src = file
            .get(u32at(child(table, b"stco")?, 8)?..)
            .ok_or("invalid video offset")?;
        let mut config = cfg.get(5..).ok_or("short config")?;
        let mut au = vec![];
        for mask in [31, 255] {
            let count = take(&mut config, 1)?[0] & mask;
            for _ in 0..count {
                let len = short(take(&mut config, 2)?, 0)?;
                au.extend([0, 0, 0, 1]);
                au.extend(take(&mut config, len)?)
            }
        }
        self.duration = n as f64 * tick as f64 / scale as f64;
        let mut dec = rusty_h264_decoder::Decoder::new();
        for i in 0..n {
            let mut frame = take(&mut src, u32at(sizes, 12 + i * 4)?)?;
            while !frame.is_empty() {
                let len = u32at(take(&mut frame, 4)?, 0)?;
                au.extend([0, 0, 0, 1]);
                au.extend(take(&mut frame, len)?)
            }
            let f = dec
                .decode(&au)
                .map_err(|e| format!("{e:?}"))?
                .ok_or("missing picture")?;
            self.picture(
                f.width,
                f.height,
                &f.y,
                &f.u,
                &f.v,
                (i * tick) as f64 / scale as f64,
            )?;
            au.clear()
        }
        Ok(())
    }
    fn aac(
        &mut self,
        file: &[u8],
        track: &[u8],
        table: &[u8],
        desc: &[u8],
        head: &[u8],
    ) -> Result<()> {
        let es = child(desc.get(44..).ok_or("short audio entry")?, b"esds")?;
        let asc = es
            .windows(4)
            .find(|w| w[..2] == [5, 2])
            .ok_or("missing AAC config")?;
        let mut params = CodecParameters::new();
        params
            .for_codec(CODEC_TYPE_AAC)
            .with_extra_data(asc[2..].to_vec().into_boxed_slice());
        let mut dec = AacDecoder::try_new(&params, &DecoderOptions::default())?;
        let sizes = child(table, b"stsz")?;
        let edit = child(child(track, b"edts")?, b"elst")?;
        let skip = u64at(edit, 16)?;
        let end = u64at(head, 24)?;
        let mut src = file
            .get(u64at(child(table, b"co64")?, 8)?..)
            .ok_or("invalid audio offset")?;
        let times = child(table, b"stts")?;
        let mut ticks = 0;
        let mut count = 0;
        for i in 0..u32at(times, 4)? {
            let n = u32at(times, 8 + 8 * i)?;
            count += n;
            let delta = u32at(times, 12 + 8 * i)?;
            if n == 0
                || delta == 0
                || delta > 1024
                || (delta != 1024 && (n != 1 || i + 1 != u32at(times, 4)?))
            {
                return Err("irregular AAC sample durations".into());
            }
            ticks += n * delta;
        }
        if ticks != end || count != u32at(sizes, 8)? || skip >= end {
            return Err("inconsistent audio clock".into());
        }
        for i in 0..count {
            let bytes = take(&mut src, u32at(sizes, 12 + i * 4)?)?;
            let audio = dec.decode(&Packet::new_from_slice(0, (i * 1024) as u64, 1024, bytes))?;
            if audio.spec().rate as usize != self.rate
                || audio.spec().channels.count() != self.channels
            {
                return Err("AAC format mismatch".into());
            }
            let mut buf = SampleBuffer::<i16>::new(audio.capacity() as u64, *audio.spec());
            buf.copy_interleaved_ref(audio);
            self.samples.extend(buf.samples())
        }
        if self.samples.len() / self.channels < end
            || self.samples.len() / self.channels - end >= 1024
        {
            return Err("invalid padding".into());
        }
        self.samples.truncate(end * self.channels);
        self.samples.drain(..skip * self.channels);
        Ok(())
    }
}

// Verify the sum of actual sample durations, including the last frame.
fn av1_duration(file: &[u8], scale: usize) -> Result<f64> {
    let mut ticks = 0;
    for (_, fragment) in boxes(file, b"moof")? {
        for (_, traf) in boxes(fragment, b"traf")? {
            if u32at(child(traf, b"tfhd")?, 4)? != 1 {
                continue;
            }
            if u64at(child(traf, b"tfdt")?, 4)? != ticks {
                return Err("video gap".into());
            }
            let trun = child(traf, b"trun")?;
            if u32at(trun, 0)? != 0x01000f01 {
                return Err("unsupported timing layout".into());
            }
            for i in 0..u32at(trun, 4)? {
                ticks += u32at(trun, 12 + 16 * i)?;
            }
        }
    }
    Ok(ticks as f64 / scale as f64)
}
