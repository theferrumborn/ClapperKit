//! Fast-start MP4/MOV with one display-order video track and optional audio.
use std::{
    fs::File,
    io::{BufWriter, Seek, SeekFrom, Write},
    path::Path,
};
pub(super) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
#[derive(Clone, Copy)]
pub(super) struct Format {
    pub codec: [u8; 4],
    pub w: u32,
    pub h: u32,
    pub rate: u32,
    pub tick: u32,
    pub bitrate: u64,
    pub quality: Option<f64>,
}

pub(super) fn words(data: &[u32]) -> Vec<u8> {
    data.iter().flat_map(|n| n.to_be_bytes()).collect()
}
pub(super) fn atom(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
    // Only bounded metadata uses 32-bit lengths. The media box has a large size.
    [&((body.len() + 8) as u32).to_be_bytes()[..], tag, body].concat()
}
pub(super) fn table(tag: &[u8; 4], fields: &[u32]) -> Vec<u8> {
    atom(tag, &words(fields))
}

// Reject truncated or Annex B payloads. Every independently reusable run starts with IDR.
pub(super) fn idr(mut bytes: &[u8]) -> Result<bool> {
    let mut sync = false;
    let mut picture = false;
    while !bytes.is_empty() {
        let n = u32::from_be_bytes(bytes.get(..4).ok_or("short NAL length")?.try_into()?) as usize;
        bytes = &bytes[4..];
        if n == 0 || n > bytes.len() {
            return Err("invalid AVC NAL size".into());
        }
        match bytes[0] & 31 {
            5 => {
                sync = true;
                picture = true
            }
            1 => picture = true,
            _ => {}
        }
        bytes = &bytes[n..];
    }
    if !picture {
        return Err("missing AVC picture".into());
    }
    Ok(sync)
}

pub(super) struct Movie {
    out: BufWriter<File>,
    fmt: Format,
    expected: u32,
    offset: u64,
    config: Vec<u8>,
    sizes: Vec<u32>,
    sync: Vec<u32>,
}
impl Movie {
    pub fn new(path: &Path, fmt: Format, count: u64, audio: bool) -> Result<Self> {
        let expected = u32::try_from(count)?;
        if expected == 0
            || fmt.tick == 0
            || fmt.rate == 0
            || fmt.w > 65535
            || fmt.h > 65535
            || expected > 2_000_000
        {
            return Err("unsupported AVC track dimensions or length".into());
        }
        // Leave room for fast start metadata without copying the encoded video.
        // Account for every AAC size and the edit list before writing video.
        let offset = 8192
            + 8 * count
            + if audio {
                2048 + 4 * u64::try_from(
                    u128::from(count) * u128::from(fmt.tick) * 48000 / u128::from(fmt.rate) / 1024
                        + 4,
                )?
            } else {
                0
            };
        let mut out = BufWriter::new(File::create_new(path)?);
        out.seek(SeekFrom::Start(offset))?;
        Ok(Self {
            out,
            fmt,
            expected,
            offset,
            config: Vec::new(),
            sizes: vec![],
            sync: vec![],
        })
    }
    pub fn push(&mut self, config: &[u8], bytes: &[u8]) -> Result<()> {
        let sync = match &self.fmt.codec {
            b"ap4h" => bytes.get(4..8) == Some(b"icpf"),
            b"hvc1" => {
                let mut data = bytes;
                let mut key = false;
                let mut picture = false;
                while !data.is_empty() {
                    let len =
                        u32::from_be_bytes(data.get(..4).ok_or("short HEVC packet")?.try_into()?)
                            as usize;
                    let (nal, rest) = data[4..].split_at_checked(len).ok_or("bad HEVC packet")?;
                    if nal.len() < 2 {
                        return Err("short HEVC NAL".into());
                    }
                    let kind = (nal[0] >> 1) & 63;
                    picture |= kind <= 31;
                    key |= (16..=21).contains(&kind);
                    data = rest;
                }
                if !picture {
                    return Err("missing HEVC picture".into());
                }
                key
            }
            _ => idr(bytes)?,
        };
        if self.sizes.is_empty() {
            let valid = match &self.fmt.codec {
                b"ap4h" => config.is_empty(),
                b"hvc1" => config.len() >= 23 && config[0] == 1 && config[21] & 3 == 3,
                _ => config.len() >= 7 && config[0] == 1 && config[4] == 255,
            };
            if !sync || !valid || config.len() > 4096 {
                return Err("invalid initial video configuration".into());
            }
            self.config = config.to_vec();
        } else if config != self.config {
            return Err("incompatible AVC segments".into());
        }
        if self.sizes.len() >= self.expected as usize {
            return Err("extra AVC sample".into());
        }
        self.sizes.push(u32::try_from(bytes.len())?);
        if sync {
            self.sync.push(self.sizes.len() as u32)
        }
        self.out.write_all(bytes)?;
        Ok(())
    }
    pub fn finish(mut self, audio: Option<super::sound::Track>) -> Result<()> {
        if self.sizes.len() != self.expected as usize {
            return Err("missing AVC samples".into());
        }

        let f = self.fmt;
        let n = self.expected;
        let d = u64::from(n) * u64::from(f.tick);
        let mut audio_trak = Vec::new();
        if let Some(a) = audio {
            audio_trak = a.trak(self.out.stream_position()?, d, f.rate)?;
            self.out.write_all(&a.bytes)?;
        }
        let file_end = self.out.stream_position()?;
        let timing = [0x01000000, 0, 0, 0, 0, f.rate, (d >> 32) as u32, d as u32];
        let matrix = [65536, 0, 0, 0, 65536, 0, 0, 0, 1 << 30];
        let mvhd = table(
            b"mvhd",
            &[
                &timing[..],
                &[65536, 0x01000000, 0, 0],
                &matrix,
                &[0, 0, 0, 0, 0, 0, if audio_trak.is_empty() { 2 } else { 3 }],
            ]
            .concat(),
        );
        let tkhd = table(
            b"tkhd",
            &[
                &[
                    0x01000007, 0, 0, 0, 0, 1, 0, timing[6], timing[7], 0, 0, 0, 0,
                ][..],
                &matrix,
                &[f.w << 16, f.h << 16],
            ]
            .concat(),
        );
        let mdhd = table(b"mdhd", &[&timing[..], &[0x55c40000]].concat());
        let hdlr = atom(
            b"hdlr",
            &[&[0u8; 8][..], b"vide", &[0; 12], b"RustVideo\0"].concat(),
        );
        let vmhd = table(b"vmhd", &[1, 0, 0]);
        let dinf = atom(
            b"dinf",
            &atom(b"dref", &[words(&[0, 1]), table(b"url ", &[1])].concat()),
        );
        let mut visual = words(&[0, 1, 0, 0, 0, 0, (f.w << 16) | f.h, 72 << 16, 72 << 16, 0]);
        visual.extend(1u16.to_be_bytes());
        visual.extend([0; 32]);
        visual.extend([0, if &f.codec == b"ap4h" { 32 } else { 24 }, 255, 255]);
        if &f.codec != b"ap4h" {
            visual.extend(atom(
                if &f.codec == b"hvc1" {
                    b"hvcC"
                } else {
                    b"avcC"
                },
                &self.config,
            ));
        }
        visual.extend(atom(b"colr", b"nclx\0\x01\0\x01\0\x01\0"));
        let stsd = atom(b"stsd", &[words(&[0, 1]), atom(&f.codec, &visual)].concat());
        let stts = table(b"stts", &[0, 1, n, f.tick]);
        let stsc = table(b"stsc", &[0, 1, 1, n, 1]);
        let stsz = atom(b"stsz", &[words(&[0, 0, n]), words(&self.sizes)].concat());
        let stss = atom(
            b"stss",
            &[words(&[0, self.sync.len() as u32]), words(&self.sync)].concat(),
        );
        let stco = table(b"stco", &[0, 1, u32::try_from(self.offset)?]);
        let stbl = atom(b"stbl", &[stsd, stts, stsc, stsz, stco, stss].concat());
        let minf = atom(b"minf", &[vmhd, dinf, stbl].concat());
        let mdia = atom(b"mdia", &[mdhd, hdlr, minf].concat());
        let moov = atom(
            b"moov",
            &[mvhd, atom(b"trak", &[tkhd, mdia].concat()), audio_trak].concat(),
        );
        let ftyp = if &f.codec == b"ap4h" {
            atom(b"ftyp", b"qt  \0\0\0\0qt  ")
        } else {
            atom(
                b"ftyp",
                &[&b"isom\0\0\x02\0isomiso2"[..], &f.codec, b"mp41"].concat(),
            )
        };
        let free = self
            .offset
            .checked_sub((ftyp.len() + moov.len() + 16) as u64)
            .filter(|n| *n >= 8)
            .ok_or("MP4 metadata overflow")?;
        self.out.seek(SeekFrom::Start(0))?;
        self.out.write_all(&ftyp)?;
        self.out.write_all(&moov)?;
        self.out.write_all(&u32::try_from(free)?.to_be_bytes())?;
        self.out.write_all(b"free")?;
        self.out.seek(SeekFrom::Start(self.offset - 16))?;
        self.out.write_all(b"\0\0\0\x01mdat")?;
        self.out
            .write_all(&(file_end - self.offset + 16).to_be_bytes())?;
        self.out.flush()?;
        Ok(())
    }
}

// Native desktop APIs emit Annex B. Normalize one access unit per packet to
// length-prefixed AVC and reject mid-stream parameter changes.
#[cfg(any(test, feature = "vendor-h264"))]
#[derive(Default)]
pub(super) struct AnnexB {
    sps: Vec<u8>,
    pps: Vec<u8>,
}
#[cfg(any(test, feature = "vendor-h264"))]
impl AnnexB {
    pub fn packet(&mut self, bytes: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
        let mut frame = Vec::new();
        let mut start = None;
        let mut zeros = 0;
        let mut process = |nal: &[u8]| -> Result<()> {
            let ty = nal.first().ok_or("empty NAL")? & 31;
            if ty == 7 || ty == 8 {
                let slot = if ty == 7 {
                    &mut self.sps
                } else {
                    &mut self.pps
                };
                if !slot.is_empty() && slot != nal {
                    return Err("changed AVC parameters".into());
                }
                if nal.len() > 2048 {
                    return Err("oversized AVC parameters".into());
                }
                *slot = nal.to_vec();
            } else {
                frame.extend(u32::try_from(nal.len())?.to_be_bytes());
                frame.extend(nal);
            }
            Ok(())
        };
        for (i, &byte) in bytes.iter().enumerate() {
            if byte == 0 {
                zeros += 1;
                continue;
            }
            if byte == 1 && zeros >= 2 {
                if let Some(from) = start {
                    process(&bytes[from..i - zeros])?
                } else if i != zeros {
                    return Err("invalid Annex B prefix".into());
                }
                start = Some(i + 1);
            }
            zeros = 0;
        }
        let from = start.ok_or("missing Annex B prefix")?;
        process(&bytes[from..bytes.len() - zeros])?;
        if self.sps.len() < 4 || self.pps.is_empty() {
            return Err("missing AVC parameter sets".into());
        }
        let mut cfg = vec![1, self.sps[1], self.sps[2], self.sps[3], 255, 225];
        cfg.extend((self.sps.len() as u16).to_be_bytes());
        cfg.extend(&self.sps);
        cfg.push(1);
        cfg.extend((self.pps.len() as u16).to_be_bytes());
        cfg.extend(&self.pps);
        Ok((cfg, frame))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn annex_b_checks_configuration_and_picture_boundaries() {
        let mut a = AnnexB::default();
        let (cfg, frame) = a
            .packet(&[
                0, 0, 0, 1, 103, 100, 0, 40, 0, 0, 1, 104, 3, 0, 0, 1, 101, 8,
            ])
            .unwrap();
        assert!(idr(&frame).unwrap());
        let (next, p) = a.packet(&[0, 0, 1, 65, 7]).unwrap();
        assert_eq!(cfg, next);
        assert!(!idr(&p).unwrap());
        assert!(a.packet(&[0, 0, 1, 103, 100, 0, 41]).is_err());
        assert!(idr(&[0, 0, 0, 3, 101]).is_err());
        assert!(a.packet(&[0, 0, 1]).is_err());
    }
}
