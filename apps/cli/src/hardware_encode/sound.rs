//! AAC access units and sample-accurate MP4 edits. No intermediate audio files.
use super::avc::{Result, atom, table, words};
use rusty_aac::{AacEncoder, AacEncoderConfig};
use rve_audio::{AudioError, AudioFormat, AudioLimits, AudioSource, PcmBlock, ResampledSource};
use rve_media::PcmAudio;
use std::sync::atomic::{AtomicBool, Ordering};

struct Input<'a>(&'a PcmAudio, usize);
impl AudioSource for Input<'_> {
    fn format(&self) -> AudioFormat {
        AudioFormat {
            sample_rate: self.0.sample_rate,
            channels: self.0.channels,
        }
    }
    fn read_block(&mut self, max: usize) -> std::result::Result<Option<PcmBlock>, AudioError> {
        let c = usize::from(self.0.channels);
        let end = self.0.samples.len().min(self.1 + max * c);
        if end == self.1 {
            return Ok(None);
        }
        let block = PcmBlock {
            format: self.format(),
            start_sample: (self.1 / c) as u64,
            samples: self.0.samples[self.1..end]
                .iter()
                .map(|&s| f32::from(s) / 32768.)
                .collect(),
        };
        self.1 = end;
        Ok(Some(block))
    }
}
pub(super) fn blocks(
    pcm: &PcmAudio,
    rate: u32,
    cancel: &AtomicBool,
    mut emit: impl FnMut(&[f32]) -> Result<()>,
) -> Result<u64> {
    if !(1..=2).contains(&pcm.channels) || !pcm.samples.len().is_multiple_of(pcm.channels as usize)
    {
        return Err("invalid PCM layout".into());
    }
    let mut input: Box<dyn AudioSource + '_> = if rate == pcm.sample_rate {
        Box::new(Input(pcm, 0))
    } else {
        Box::new(ResampledSource::new(
            Input(pcm, 0),
            rate,
            4096,
            &AudioLimits::default(),
        )?)
    };
    let mut n = 0;
    while let Some(block) =
        input.read_block_cancellable(4096, &mut || cancel.load(Ordering::Acquire))?
    {
        n += block.frames() as u64;
        emit(&block.samples)?;
    }
    Ok(n)
}
pub(super) fn rate(r: u32) -> u32 {
    match r {
        8000 | 11025 | 12000 | 16000 | 22050 | 24000 | 32000 | 44100 | 48000 => r,
        _ => 48000,
    }
}
pub(super) struct Track {
    pub bytes: Vec<u8>,
    sizes: Vec<u32>,
    freq: u32,
    channels: u16,
    samples: u32,
    delay: u32,
    padding: u32,
    bitrate: u32,
}
fn drain(enc: &mut AacEncoder, a: &mut Track) -> Result<()> {
    loop {
        match enc.next_packet() {
            Ok(p) => {
                if p.pts != a.sizes.len() as i64 * 1024 || p.duration != 1024 || p.data.is_empty() {
                    return Err("non-contiguous AAC".into());
                }
                a.sizes.push(p.data.len().try_into()?);
                a.bytes.extend(p.data);
            }
            Err(rusty_aac::Error::Again | rusty_aac::Error::Eof) => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
}
pub(super) fn encode(pcm: &PcmAudio, cancel: &AtomicBool) -> Result<Track> {
    let freq = rate(pcm.sample_rate);
    let channels = pcm.channels;
    let bitrate = 256000.min(freq * 5 * u32::from(channels));
    let mut encoder = AacEncoder::new(AacEncoderConfig {
        bitrate_bps: bitrate,
        ..Default::default()
    });
    encoder.set_streaming(true);
    let mut a = Track {
        bytes: vec![],
        sizes: vec![],
        freq,
        channels,
        samples: 0,
        delay: encoder.priming_samples(),
        padding: 0,
        bitrate,
    };
    a.samples = blocks(pcm, freq, cancel, |data| {
        encoder.push_pcm(data, channels, freq)?;
        drain(&mut encoder, &mut a)
    })?
    .try_into()?;
    encoder.finish();
    drain(&mut encoder, &mut a)?;
    a.padding = encoder.padding_samples().ok_or("missing AAC tail")?;
    if a.samples == 0
        || a.padding >= 1024
        || a.sizes.len() as u64 * 1024 != u64::from(a.samples + a.delay + a.padding)
    {
        return Err("AAC sample coverage mismatch".into());
    }
    Ok(a)
}
fn descriptor(tag: u8, data: &[u8]) -> Vec<u8> {
    // AAC-LC AudioSpecificConfig and its parents fit the one-byte ISO descriptor length.
    let mut out = vec![tag, data.len() as u8];
    out.extend(data);
    out
}
impl Track {
    // PCM in a QuickTime track uses one fixed-size sample per channel group.
    pub fn pcm(p: &PcmAudio) -> Result<Self> {
        if p.sample_rate > 65535 || !(1..=2).contains(&p.channels) {
            return Err("unsupported MOV PCM format".into());
        }
        Ok(Self {
            bytes: p.samples.iter().flat_map(|x| x.to_le_bytes()).collect(),
            sizes: vec![],
            freq: p.sample_rate,
            channels: p.channels,
            samples: u32::try_from(p.samples.len() / p.channels as usize)?,
            delay: 0,
            padding: 0,
            bitrate: 0,
        })
    }
    pub fn clock(&self) -> (u32, u32, u32, u32) {
        (self.freq, self.samples, self.delay, self.padding)
    }
    pub fn trak(&self, offset: u64, d: u64, movie_rate: u32) -> Result<Vec<u8>> {
        let expected = u128::from(d) * u128::from(self.freq);
        let actual = u128::from(self.samples) * u128::from(movie_rate);
        if actual.abs_diff(expected) > u128::from(movie_rate) * 2 {
            return Err("audio/video clock mismatch".into());
        }
        let c = self.channels;
        let timing = [
            0x01000000,
            0,
            0,
            0,
            0,
            self.freq,
            0,
            self.samples + self.delay,
        ];
        let tkhd = table(
            b"tkhd",
            &[
                0x01000007,
                0,
                0,
                0,
                0,
                2,
                0,
                (d >> 32) as u32,
                d as u32,
                0,
                0,
                0,
                0x01000000,
                65536,
                0,
                0,
                0,
                65536,
                0,
                0,
                0,
                1 << 30,
                0,
                0,
            ],
        );
        // Movie duration uses video ticks. Media start is measured in audio samples.
        let edts = atom(
            b"edts",
            &table(
                b"elst",
                &[1 << 24, 1, (d >> 32) as u32, d as u32, 0, self.delay, 65536],
            ),
        );
        let mdhd = table(b"mdhd", &[&timing[..], &[0x55c40000]].concat());
        let hdlr = atom(
            b"hdlr",
            &[&[0u8; 8][..], b"soun", &[0; 12], b"RustVideo audio\0"].concat(),
        );
        let dinf = atom(
            b"dinf",
            &atom(b"dref", &[words(&[0, 1]), table(b"url ", &[1])].concat()),
        );
        let (stsd, stts, stsc, stsz) = if self.bitrate == 0 {
            let sample = words(&[0, 1, 0, 0, (u32::from(c) << 16) | 16, 0, self.freq << 16]);
            (
                atom(b"stsd", &[words(&[0, 1]), atom(b"sowt", &sample)].concat()),
                table(b"stts", &[0, 1, self.samples, 1]),
                table(b"stsc", &[0, 1, 1, self.samples, 1]),
                table(b"stsz", &[0, 2 * u32::from(c), self.samples]),
            )
        } else {
            let asc = rusty_aac::audio_specific_config_bytes(self.freq, c);
            let mut decoder = vec![0x40, 0x15, 0, 0x20, 0];
            decoder.extend(words(&[self.bitrate, self.bitrate]));
            decoder.extend(descriptor(5, &asc));
            let es = descriptor(
                3,
                &[vec![0, 2, 0], descriptor(4, &decoder), descriptor(6, &[2])].concat(),
            );
            let mut sample = words(&[0, 1, 0, 0, (u32::from(c) << 16) | 16, 0, self.freq << 16]);
            sample.extend(atom(b"esds", &[vec![0; 4], es].concat()));
            let stsd = atom(b"stsd", &[words(&[0, 1]), atom(b"mp4a", &sample)].concat());
            let n = u32::try_from(self.sizes.len())?;
            let stts = if self.padding == 0 {
                table(b"stts", &[0, 1, n, 1024])
            } else {
                table(b"stts", &[0, 2, n - 1, 1024, 1, 1024 - self.padding])
            };
            let stsc = table(b"stsc", &[0, 1, 1, n, 1]);
            let stsz = atom(b"stsz", &[words(&[0, 0, n]), words(&self.sizes)].concat());
            (stsd, stts, stsc, stsz)
        };
        let co64 = table(b"co64", &[0, 1, (offset >> 32) as u32, offset as u32]);
        let stbl = atom(b"stbl", &[stsd, stts, stsc, stsz, co64].concat());
        let minf = atom(b"minf", &[table(b"smhd", &[0, 0]), dinf, stbl].concat());
        let mdia = atom(b"mdia", &[mdhd, hdlr, minf].concat());
        Ok(atom(b"trak", &[tkhd, edts, mdia].concat()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aac_sample_clock_survives_partial_blocks_and_resampling() -> Result<()> {
        for (rate, channels, n) in [
            (44100, 1, 17657),
            (48000, 2, 16384),
            (96000, 2, 31360),
            (8000, 1, 267),
        ] {
            let input = PcmAudio {
                sample_rate: rate,
                channels,
                samples: (0..n)
                    .flat_map(|i| {
                        let x = ((i as f32 * 0.071).sin() * 12000.) as i16;
                        [x, -x].into_iter().take(channels as usize)
                    })
                    .collect(),
            };
            let track = encode(&input, &AtomicBool::new(false))?;
            let (freq, frames, delay, pad) = track.clock();
            assert_eq!(freq, super::rate(rate));
            assert!((frames as f64 - n as f64 * freq as f64 / rate as f64).abs() <= 1.);
            // Decode individual raw access units and apply the same edit as the player.
            let mut dec = rusty_aac::AacDecoder::with_config_bytes(
                &rusty_aac::audio_specific_config_bytes(freq, channels),
            )?;
            let mut bytes = track.bytes.as_slice();
            let mut samples = Vec::new();
            for size in &track.sizes {
                let (packet, rest) = bytes.split_at(*size as usize);
                samples.extend(dec.decode(packet, None)?.samples);
                bytes = rest;
            }
            assert!(bytes.is_empty());
            assert_eq!(
                samples.len(),
                (delay + frames + pad) as usize * channels as usize
            );
            if freq == rate && n > 1000 {
                let out = &samples[delay as usize * channels as usize..][..input.samples.len()];
                let err = out
                    .iter()
                    .zip(&input.samples)
                    .map(|(x, y)| (x - *y as f32 / 32768.).powi(2))
                    .sum::<f32>()
                    / out.len() as f32;
                assert!(err < 0.001, "alignment or channel error {err}");
            }
            assert!(track.trak(4096, frames.into(), freq).is_ok());
            assert!(track.trak(4096, frames as u64 + 100, freq).is_err());
        }
        Ok(())
    }
    #[test]
    fn aac_rejects_cancellation_and_partial_channel_groups() {
        let mut p = PcmAudio {
            sample_rate: 48000,
            channels: 2,
            samples: vec![0; 5000],
        };
        assert!(encode(&p, &AtomicBool::new(true)).is_err());
        p.samples.pop();
        assert!(encode(&p, &AtomicBool::new(false)).is_err());
    }
}
