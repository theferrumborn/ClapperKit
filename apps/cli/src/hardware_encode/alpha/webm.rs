//! WebM with a second VP9 payload in BlockAdditional for straight alpha.
use super::*;
use avc::Result;
use oxideav_opus::{Application, OpusEncoder};
use rusty_vp9::{Vp9Encoder, Vp9EncoderConfig};

fn be(x: u64) -> Vec<u8> {
    x.to_be_bytes()[((x.leading_zeros() / 8).min(7)) as usize..].to_vec()
}
fn el(id: u64, body: &[u8]) -> Vec<u8> {
    let mut v = be(id);
    let n = body.len() as u64;
    let k = (1..=8)
        .find(|k| n < (1u64 << (7 * k)) - 1)
        .expect("bounded EBML element");
    v.extend(be((1u64 << (7 * k)) | n));
    v.extend(body);
    v
}
fn num(id: u64, x: u64) -> Vec<u8> {
    el(id, &be(x))
}
pub(super) struct Stream {
    out: BufWriter<File>,
    w: u32,
    h: u32,
    color: Vp9Encoder,
    mask: Vp9Encoder,
    last: u64,
    audio: std::collections::VecDeque<Vec<u8>>,
    at: u64,
    clock: Option<(u32, u32, u32, u32)>,
}
impl Stream {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        path: &Path,
        w: u32,
        h: u32,
        q: usize,
        step: u64,
        duration: u64,
        pcm: Option<&rve_media::PcmAudio>,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        if w % 2 != 0 || h % 2 != 0 {
            return Err("VP9 requires even dimensions".into());
        }
        let mut out = BufWriter::new(File::create_new(path)?);
        out.write_all(&el(
            0x1a45dfa3,
            &[
                num(0x4286, 1),
                num(0x42f7, 1),
                num(0x42f2, 4),
                num(0x42f3, 8),
                el(0x4282, b"webm"),
                num(0x4287, 4),
                num(0x4285, 2),
            ]
            .concat(),
        ))?;
        out.write_all(&[0x18, 0x53, 0x80, 0x67, 1, 255, 255, 255, 255, 255, 255, 255])?;
        out.write_all(&el(
            0x1549a966,
            &[
                num(0x2ad7b1, 1_000_000),
                el(0x4489, &(duration as f64 / 1e6).to_be_bytes()),
                el(0x4d80, b"RustVideo"),
                el(0x5741, b"RustVideo"),
            ]
            .concat(),
        ))?;
        let video = el(
            0xe0,
            &[
                num(0xb0, w.into()),
                num(0xba, h.into()),
                num(0x53c0, 1),
                el(
                    0x55b0,
                    &[
                        num(0x55b1, 1),
                        num(0x55b9, 1),
                        num(0x55ba, 1),
                        num(0x55bb, 1),
                    ]
                    .concat(),
                ),
            ]
            .concat(),
        );
        let mut tracks = el(
            0xae,
            &[
                num(0xd7, 1),
                num(0x73c5, 1),
                num(0x83, 1),
                el(0x86, b"V_VP9"),
                num(0x23e383, step),
                video,
            ]
            .concat(),
        );
        let mut audio = std::collections::VecDeque::new();
        let mut clock = None;
        if let Some(p) = pcm {
            // Restricted CELT has 2.5 ms overlap. Carry its pre-skip in both headers.
            let c = p.channels as usize;
            let mut enc = OpusEncoder::new(c, Application::RestrictedLowDelay, 128000)?;
            let mut head = b"OpusHead".to_vec();
            head.extend([1, c as u8, 120, 0, 128, 187, 0, 0, 0, 0, 0]);
            tracks.extend(el(
                0xae,
                &[
                    num(0xd7, 2),
                    num(0x73c5, 2),
                    num(0x83, 2),
                    el(0x86, b"A_OPUS"),
                    el(0x63a2, &head),
                    num(0x56aa, 2500000),
                    num(0x56bb, 80000000),
                    el(
                        0xe1,
                        &[el(0xb5, &48000f64.to_be_bytes()), num(0x9f, c as u64)].concat(),
                    ),
                ]
                .concat(),
            ));
            let mut buf = Vec::new();
            let samples = sound::blocks(p, 48000, cancel, |block| {
                buf.extend_from_slice(block);
                for chunk in buf.chunks_exact(960 * c) {
                    audio.push_back(enc.encode_frame_f32(chunk)?)
                }
                buf.drain(..buf.len() / (960 * c) * (960 * c));
                Ok(())
            })?;
            let pad = (960 - (samples + 120) % 960) % 960;
            buf.resize(buf.len() + (120 + pad as usize) * c, 0.);
            for chunk in buf.chunks_exact(960 * c) {
                audio.push_back(enc.encode_frame_f32(chunk)?)
            }
            clock = Some((48000, samples.try_into()?, 120, pad as u32));
        }
        out.write_all(&el(0x1654ae6b, &tracks))?;
        let mut color = Vp9Encoder::default();
        let mut mask = Vp9Encoder::default();
        for (enc, crf) in [(&mut color, (q / 4).min(63) as u32), (&mut mask, 0)] {
            enc.configure(&Vp9EncoderConfig {
                crf: Some(crf),
                lag: Some(0),
                speed: Some(3),
                keyframe_interval: Some(120),
                ..Default::default()
            })?;
        }
        Ok(Self {
            out,
            w,
            h,
            color,
            mask,
            audio,
            clock,
            at: 0,
            last: 0,
        })
    }
    pub fn push(&mut self, mut rgba: Vec<u8>, ms: u64, next: u64) -> Result<()> {
        let w = self.w as usize;
        let n = w * self.h as usize;
        let mut a = vec![128; n + n / 2];
        for (v, p) in a.iter_mut().zip(rgba.chunks_exact_mut(4)) {
            *v = p[3];
            p[3] = 255
        }
        let mut yuv = vec![0; n + n / 2];
        rgba_to_yuv420p_bt709(rgba, w, self.h as usize, &mut yuv)?;
        let mut key = true;
        let mut block = vec![0x81, 0, 0, 0];
        let mut extra = num(0xee, 1);
        for (e, p, alpha) in [(&mut self.color, yuv, false), (&mut self.mask, a, true)] {
            e.push_frame(
                [&p[..n], &p[n..n + n / 4], &p[n + n / 4..]],
                [w, w / 2, w / 2],
                self.w,
                self.h,
            )?;
            let packet = e.next_packet()?;
            key &= packet.keyframe;
            if alpha {
                extra.extend(el(0xa5, &packet.data))
            } else {
                block.extend_from_slice(&packet.data)
            }
        }
        let mut group = el(0xa1, &block);
        group.extend(el(0x75a1, &el(0xa6, &extra)));
        if !key {
            group.extend(el(0xfb, &((self.last as i64) - (ms as i64)).to_be_bytes()))
        }
        self.last = ms;
        let mut cluster = num(0xe7, ms);
        cluster.extend(el(0xa0, &group));
        // Emit the final pre-skip tail even when it starts on the end boundary.
        while self.at < next
            || (self.audio.len() == 1
                && self
                    .clock
                    .is_some_and(|(_, n, _, _)| next * 48 + 24 >= u64::from(n)))
        {
            let Some(bytes) = self.audio.pop_front() else {
                break;
            };
            let mut b = vec![0x82];
            b.extend(i16::try_from(self.at - ms)?.to_be_bytes());
            b.push(0);
            b.extend(bytes);
            let mut a = el(0xa1, &b);
            if self.audio.is_empty() {
                let pad = self.clock.unwrap().3;
                a.extend(el(
                    0x75a2,
                    &(i64::from(pad) * 1_000_000_000 / 48000).to_be_bytes(),
                ))
            }
            cluster.extend(el(0xa0, &a));
            self.at += 20;
        }
        self.out.write_all(&el(0x1f43b675, &cluster))?;
        Ok(())
    }
    pub fn finish(mut self) -> Result<Option<(u32, u32, u32, u32)>> {
        if !self.audio.is_empty() {
            return Err("unwritten Opus tail".into());
        }
        self.out.flush()?;
        Ok(self.clock)
    }
}
