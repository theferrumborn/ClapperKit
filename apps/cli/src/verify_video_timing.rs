//! Bounded inspection of one supported fragmented-MP4 layout; no AV1 decoding.
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Seek, SeekFrom},
    path::Path,
};

#[derive(Clone, Copy, Debug)]
pub(super) struct TimingLimits {
    pub max_file_bytes: u64,
    pub max_boxes: u64,
    pub max_metadata_bytes: u64,
    pub max_samples: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct TimingSummary {
    pub track_id: u32,
    pub timescale: u32,
    pub samples: u64,
    pub fragments: u64,
    pub duration_ticks: u64,
}

#[derive(Clone, Copy)]
struct Atom {
    kind: [u8; 4],
    start: u64,
    payload: u64,
    end: u64,
}

struct Scanner<R> {
    reader: R,
    len: u64,
    boxes: u64,
    bytes: u64,
    limits: TimingLimits,
}
impl<R: Read + Seek> Scanner<R> {
    fn read<const N: usize>(&mut self, at: u64, end: u64) -> Result<[u8; N], String> {
        let finish = at.checked_add(N as u64).ok_or("read offset overflow")?;
        if finish > end || end > self.len {
            return Err("field outside parent".into());
        }
        self.bytes = self
            .bytes
            .checked_add(N as u64)
            .ok_or("metadata count overflow")?;
        if self.bytes > self.limits.max_metadata_bytes {
            return Err("metadata byte budget exceeded".into());
        }
        let mut bytes = [0; N];
        self.reader
            .seek(SeekFrom::Start(at))
            .map_err(|e| e.to_string())?;
        self.reader
            .read_exact(&mut bytes)
            .map_err(|e| e.to_string())?;
        Ok(bytes)
    }
    fn atom(&mut self, at: u64, end: u64) -> Result<Atom, String> {
        self.boxes = self.boxes.checked_add(1).ok_or("box count overflow")?;
        if self.boxes > self.limits.max_boxes {
            return Err("box budget exceeded".into());
        }
        let head = self.read::<8>(at, end)?;
        let short = u32::from_be_bytes(head[..4].try_into().unwrap());
        let kind = head[4..8].try_into().unwrap();
        let (size, header) = match short {
            0 => (end.checked_sub(at).ok_or("invalid box range")?, 8u64),
            1 => (
                u64::from_be_bytes(
                    self.read::<8>(at.checked_add(8).ok_or("box offset overflow")?, end)?,
                ),
                16,
            ),
            n => (u64::from(n), 8),
        };
        let finish = at.checked_add(size).ok_or("box end overflow")?;
        if size < header || finish > end {
            return Err("box outside parent".into());
        }
        Ok(Atom {
            kind,
            start: at,
            payload: at + header,
            end: finish,
        })
    }
    fn children(&mut self, start: u64, end: u64) -> Result<Vec<Atom>, String> {
        let mut out = Vec::new();
        let mut at = start;
        while at < end {
            let atom = self.atom(at, end)?;
            at = atom.end;
            out.push(atom);
        }
        Ok(out)
    }
    fn field(&mut self, atom: Atom, offset: u64) -> Result<u32, String> {
        let at = atom
            .payload
            .checked_add(offset)
            .ok_or("field offset overflow")?;
        Ok(u32::from_be_bytes(self.read::<4>(at, atom.end)?))
    }
    fn wide(&mut self, atom: Atom, offset: u64) -> Result<u64, String> {
        let at = atom
            .payload
            .checked_add(offset)
            .ok_or("field offset overflow")?;
        Ok(u64::from_be_bytes(self.read::<8>(at, atom.end)?))
    }
}
fn one(list: &[Atom], kind: &[u8; 4]) -> Result<Atom, String> {
    let mut it = list.iter().filter(|a| &a.kind == kind);
    let value = *it.next().ok_or("required box missing")?;
    if it.next().is_some() {
        return Err("duplicate required box".into());
    }
    Ok(value)
}

fn verify<R: Read + Seek>(
    reader: R,
    len: u64,
    fps_num: u32,
    fps_den: u32,
    expected: u64,
    limits: TimingLimits,
) -> Result<TimingSummary, String> {
    validate_limits(fps_num, fps_den, expected, limits)?;
    if len > limits.max_file_bytes {
        return Err("input exceeds file byte budget".into());
    }
    verify_reader_inner(reader, len, fps_num, fps_den, expected, limits)
}

pub(super) fn validate_limits(
    fps_num: u32,
    fps_den: u32,
    expected: u64,
    limits: TimingLimits,
) -> Result<(), String> {
    if fps_num == 0
        || fps_den == 0
        || expected == 0
        || limits.max_boxes == 0
        || limits.max_metadata_bytes == 0
        || limits.max_samples == 0
        || limits.max_boxes > 1_000_000
        || limits.max_metadata_bytes > 256 * 1024 * 1024
        || limits.max_samples > 100_000_000
        || expected > limits.max_samples
        || limits.max_file_bytes == 0
    {
        return Err("invalid timing or resource limit".into());
    }
    Ok(())
}

/// Inspect an already captured descriptor; callers retain its owning stage.
pub(super) fn verify_reader(
    reader: impl Read + Seek,
    len: u64,
    fps_num: u32,
    fps_den: u32,
    expected: u64,
    limits: TimingLimits,
) -> Result<TimingSummary, String> {
    verify(reader, len, fps_num, fps_den, expected, limits)
}

fn verify_reader_inner<R: Read + Seek>(
    reader: R,
    len: u64,
    fps_num: u32,
    fps_den: u32,
    expected: u64,
    limits: TimingLimits,
) -> Result<TimingSummary, String> {
    let mut scan = Scanner {
        reader,
        len,
        boxes: 0,
        bytes: 0,
        limits,
    };
    // Never load media payloads; the caller bounds both metadata reads and total boxes.
    let first = scan.atom(0, len)?;
    if first.kind != *b"ftyp" {
        return Err("unsupported top-level layout".into());
    }
    let movie = scan.atom(first.end, len)?;
    if movie.kind != *b"moov" {
        return Err("unsupported top-level layout".into());
    }
    let movie_children = scan.children(movie.payload, movie.end)?;
    let track = one(&movie_children, b"trak")?;
    let trak = scan.children(track.payload, track.end)?;
    if trak.iter().any(|a| a.kind == *b"edts") {
        return Err("edit lists unsupported".into());
    }
    let tkhd = one(&trak, b"tkhd")?;
    let track_id = match scan.field(tkhd, 0)? >> 24 {
        0 => scan.field(tkhd, 12)?,
        1 => scan.field(tkhd, 20)?,
        _ => return Err("unsupported track header".into()),
    };
    if track_id == 0 {
        return Err("zero track id".into());
    }
    let mdia_atom = one(&trak, b"mdia")?;
    let mdia = scan.children(mdia_atom.payload, mdia_atom.end)?;
    let mdhd = one(&mdia, b"mdhd")?;
    let timescale = match scan.field(mdhd, 0)? >> 24 {
        0 => scan.field(mdhd, 12)?,
        1 => scan.field(mdhd, 20)?,
        _ => return Err("unsupported media header".into()),
    };
    if timescale == 0 || scan.field(one(&mdia, b"hdlr")?, 8)? != u32::from_be_bytes(*b"vide") {
        return Err("not a timed video track".into());
    }
    let minf_atom = one(&mdia, b"minf")?;
    let minf = scan.children(minf_atom.payload, minf_atom.end)?;
    let stbl_atom = one(&minf, b"stbl")?;
    let stbl = scan.children(stbl_atom.payload, stbl_atom.end)?;
    if stbl.len() != 5 {
        return Err("unsupported sample table layout".into());
    }
    for kind in [b"stts", b"stsc", b"stco"] {
        let a = one(&stbl, kind)?;
        if a.end - a.payload != 8 || scan.field(a, 0)? != 0 || scan.field(a, 4)? != 0 {
            return Err("nonempty initialization table".into());
        }
    }
    let stsz = one(&stbl, b"stsz")?;
    if stsz.end - stsz.payload != 12
        || scan.field(stsz, 0)? != 0
        || scan.field(stsz, 4)? != 0
        || scan.field(stsz, 8)? != 0
    {
        return Err("nonempty sample sizes".into());
    }
    let stsd = one(&stbl, b"stsd")?;
    if scan.field(stsd, 0)? != 0 || scan.field(stsd, 4)? != 1 {
        return Err("unsupported sample description".into());
    }
    let entries = scan.children(
        stsd.payload.checked_add(8).ok_or("entry overflow")?,
        stsd.end,
    )?;
    if entries.len() != 1 || entries[0].kind != *b"av01" {
        return Err("not one AV1 sample entry".into());
    }
    let mut samples = 0u64;
    let mut ticks = 0u64;
    let mut fragments = 0u64;
    let mut at = movie.end;
    while at < len {
        let moof = scan.atom(at, len)?;
        if moof.kind != *b"moof" {
            return Err("expected moof".into());
        }
        let mdat = scan.atom(moof.end, len)?;
        if mdat.kind != *b"mdat" {
            return Err("expected mdat".into());
        }
        let children = scan.children(moof.payload, moof.end)?;
        let mfhd = one(&children, b"mfhd")?;
        fragments = fragments.checked_add(1).ok_or("fragment overflow")?;
        if scan.field(mfhd, 0)? != 0 || u64::from(scan.field(mfhd, 4)?) != fragments {
            return Err("fragment sequence mismatch".into());
        }
        let traf_atom = one(&children, b"traf")?;
        let traf = scan.children(traf_atom.payload, traf_atom.end)?;
        let tfhd = one(&traf, b"tfhd")?;
        if tfhd.end - tfhd.payload != 8
            || scan.field(tfhd, 0)? != 0x0002_0000
            || scan.field(tfhd, 4)? != track_id
        {
            return Err("unsupported track fragment header".into());
        }
        let tfdt = one(&traf, b"tfdt")?;
        if tfdt.end - tfdt.payload != 12
            || scan.field(tfdt, 0)? != 0x0100_0000
            || scan.wide(tfdt, 4)? != ticks
        {
            return Err("fragment decode-time discontinuity".into());
        }
        let trun = one(&traf, b"trun")?;
        if scan.field(trun, 0)? != 0x0100_0f01 {
            return Err("unsupported track-run flags".into());
        }
        let count = u64::from(scan.field(trun, 4)?);
        let size = count
            .checked_mul(16)
            .and_then(|v| v.checked_add(12))
            .ok_or("track-run size overflow")?;
        if count == 0
            || size != trun.end - trun.payload
            || count > limits.max_samples.saturating_sub(samples)
        {
            return Err("track-run length or sample budget exceeded".into());
        }
        let offset = i32::from_be_bytes(scan.field(trun, 8)?.to_be_bytes());
        if i128::from(moof.start) + i128::from(offset) != i128::from(mdat.payload) {
            return Err("track-run data offset mismatch".into());
        }
        let mut payload = 0u64;
        for index in 0..count {
            let pos = index
                .checked_mul(16)
                .and_then(|v| v.checked_add(12))
                .ok_or("sample offset overflow")?;
            // One atomic 16-byte read bounds I/O per declared sample.
            let sample = scan.read::<16>(
                trun.payload
                    .checked_add(pos)
                    .ok_or("sample offset overflow")?,
                trun.end,
            )?;
            let duration = u32::from_be_bytes(sample[0..4].try_into().unwrap());
            let size = u32::from_be_bytes(sample[4..8].try_into().unwrap());
            let cto = u32::from_be_bytes(sample[12..16].try_into().unwrap());
            if duration == 0
                || u64::from(duration) * u64::from(fps_num)
                    != u64::from(timescale) * u64::from(fps_den)
            {
                return Err("sample duration mismatch".into());
            }
            if size == 0 || cto != 0 {
                return Err("unsupported sample size or composition offset".into());
            }
            payload = payload
                .checked_add(u64::from(size))
                .ok_or("payload overflow")?;
            ticks = ticks
                .checked_add(u64::from(duration))
                .ok_or("duration overflow")?;
        }
        if payload != mdat.end - mdat.payload {
            return Err("media payload size mismatch".into());
        }
        samples = samples.checked_add(count).ok_or("sample count overflow")?;
        at = mdat.end;
    }
    if fragments == 0 || samples != expected {
        return Err("sample count mismatch".into());
    }
    Ok(TimingSummary {
        track_id,
        timescale,
        samples,
        fragments,
        duration_ticks: ticks,
    })
}

fn same_identity(a: &Metadata, b: &Metadata) -> bool {
    if a.len() != b.len() || a.modified().ok() != b.modified().ok() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        a.dev() == b.dev() && a.ino() == b.ino()
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub(super) fn verify_path(
    path: &Path,
    fps_num: u32,
    fps_den: u32,
    expected: u64,
    limits: TimingLimits,
) -> Result<TimingSummary, String> {
    let before = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !before.is_file() || before.file_type().is_symlink() || before.len() > limits.max_file_bytes
    {
        return Err("input is not a bounded regular file".into());
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A final-component swap to a FIFO must not block the open call.
        opts.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let mut file: File = opts.open(path).map_err(|e| e.to_string())?;
    let opened = file.metadata().map_err(|e| e.to_string())?;
    if !opened.is_file() || !same_identity(&before, &opened) {
        return Err("file changed while opening".into());
    }
    let summary = verify(&mut file, opened.len(), fps_num, fps_den, expected, limits)?;
    let after = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !after.is_file()
        || after.file_type().is_symlink()
        || !same_identity(&opened, &file.metadata().map_err(|e| e.to_string())?)
        || !same_identity(&opened, &after)
    {
        return Err("file changed during verification".into());
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut output = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        output.extend_from_slice(kind);
        output.extend_from_slice(payload);
        output
    }

    fn word(value: u32) -> Vec<u8> {
        value.to_be_bytes().to_vec()
    }

    fn fixture() -> Vec<u8> {
        // Two one-sample fragments exercise exact fractional-FPS continuity.
        let mut tkhd = vec![0; 12];
        tkhd.extend_from_slice(&word(1));
        let mut mdhd = vec![0; 12];
        mdhd.extend_from_slice(&word(30000));
        let mut hdlr = vec![0; 8];
        hdlr.extend_from_slice(b"vide");
        let mut stsd = vec![0; 4];
        stsd.extend_from_slice(&word(1));
        stsd.extend_from_slice(&atom(b"av01", &[]));
        let mut stbl = atom(b"stsd", &stsd);
        for name in [b"stts", b"stsc", b"stco"] {
            stbl.extend_from_slice(&atom(name, &[0; 8]));
        }
        stbl.extend_from_slice(&atom(b"stsz", &[0; 12]));
        let mut mdia = atom(b"mdhd", &mdhd);
        mdia.extend_from_slice(&atom(b"hdlr", &hdlr));
        mdia.extend_from_slice(&atom(b"minf", &atom(b"stbl", &stbl)));
        let mut trak = atom(b"tkhd", &tkhd);
        trak.extend_from_slice(&atom(b"mdia", &mdia));
        let mut result = atom(b"ftyp", b"isom");
        result.extend_from_slice(&atom(b"moov", &atom(b"trak", &trak)));
        for (sequence, base) in [(1u32, 0u64), (2, 1001)] {
            let mut mfhd = word(0);
            mfhd.extend_from_slice(&word(sequence));
            let mut tfhd = word(0x0002_0000);
            tfhd.extend_from_slice(&word(1));
            let mut tfdt = word(0x0100_0000);
            tfdt.extend_from_slice(&base.to_be_bytes());
            let mut trun = word(0x0100_0f01);
            trun.extend_from_slice(&word(1));
            trun.extend_from_slice(&word(0));
            trun.extend_from_slice(&word(1001));
            trun.extend_from_slice(&word(1));
            trun.extend_from_slice(&word(0));
            trun.extend_from_slice(&word(0));
            let mut traf = atom(b"tfhd", &tfhd);
            traf.extend_from_slice(&atom(b"tfdt", &tfdt));
            traf.extend_from_slice(&atom(b"trun", &trun));
            let mut moof_payload = atom(b"mfhd", &mfhd);
            moof_payload.extend_from_slice(&atom(b"traf", &traf));
            let mut moof = atom(b"moof", &moof_payload);
            let offset = (moof.len() + 8) as u32;
            let trun_type = moof.windows(4).position(|x| x == b"trun").unwrap();
            moof[trun_type + 12..trun_type + 16].copy_from_slice(&offset.to_be_bytes());
            result.extend_from_slice(&moof);
            result.extend_from_slice(&atom(b"mdat", &[7]));
        }
        result
    }

    fn limits() -> TimingLimits {
        TimingLimits {
            max_file_bytes: 16 * 1024 * 1024,
            max_boxes: 10000,
            max_metadata_bytes: 1_000_000,
            max_samples: 1000,
        }
    }
    fn check(bytes: &[u8], limit: TimingLimits) -> Result<TimingSummary, String> {
        verify(
            Cursor::new(bytes),
            bytes.len() as u64,
            30000,
            1001,
            2,
            limit,
        )
    }
    #[test]
    fn exact_timing_and_rejections() {
        let data = fixture();
        assert_eq!(
            check(&data, limits()).unwrap(),
            TimingSummary {
                track_id: 1,
                timescale: 30000,
                samples: 2,
                fragments: 2,
                duration_ticks: 2002
            }
        );
        for end in 0..data.len() {
            assert!(check(&data[..end], limits()).is_err());
        }
        let trun = data.windows(4).position(|x| x == b"trun").unwrap();
        for (offset, value) in [(trun + 12, 1u32), (trun + 16, 1000), (trun + 28, 1)] {
            let mut broken = data.clone();
            broken[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
            assert!(check(&broken, limits()).is_err());
        }
        let mut bound = limits();
        bound.max_samples = 1;
        assert!(check(&data, bound).is_err());
        bound = limits();
        bound.max_boxes = 2;
        assert!(check(&data, bound).is_err());
        bound = limits();
        bound.max_metadata_bytes = 8;
        assert!(check(&data, bound).is_err());
        let mut overflow = data.clone();
        overflow[0..4].copy_from_slice(&1u32.to_be_bytes());
        overflow[8..16].copy_from_slice(&u64::MAX.to_be_bytes());
        assert!(check(&overflow, limits()).is_err());
    }
    #[test]
    fn real_export_matches_fractional_clock() {
        let relative = "fixtures/skill-audio-current-v1/project-sync/video.mp4";
        // The module is tested both in the workspace crate and an isolated harness.
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .find(|candidate| candidate.join(relative).is_file())
            .expect("retained fixture is present in a parent workspace");
        let path = root.join(relative);
        let summary = verify_path(
            &path,
            30000,
            1001,
            150,
            TimingLimits {
                max_file_bytes: 100_000_000,
                max_boxes: 10000,
                max_metadata_bytes: 1_000_000,
                max_samples: 1000,
            },
        )
        .unwrap();
        assert_eq!(summary.samples, 150);
        assert_eq!(summary.timescale, 30000);
        assert_eq!(summary.duration_ticks, 150150);
        let hd = root.join("fixtures/skill-create-current-v1/project/probe.mp4");
        let summary = verify_path(
            &hd,
            60,
            1,
            12,
            TimingLimits {
                max_file_bytes: 100_000_000,
                max_boxes: 10000,
                max_metadata_bytes: 1_000_000,
                max_samples: 1000,
            },
        )
        .unwrap();
        assert_eq!(summary.samples, 12);
    }
    #[test]
    fn media_payload_is_not_read() {
        struct Guard {
            cursor: Cursor<Vec<u8>>,
            forbidden: (u64, u64),
        }
        impl Read for Guard {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let pos = self.cursor.position();
                if pos >= self.forbidden.0 && pos < self.forbidden.1 {
                    return Err(std::io::Error::other("payload read"));
                }
                self.cursor.read(buf)
            }
        }
        impl Seek for Guard {
            fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
                self.cursor.seek(pos)
            }
        }
        let bytes = fixture();
        let mdat = bytes.windows(4).position(|x| x == b"mdat").unwrap() as u64;
        let len = bytes.len() as u64;
        let guard = Guard {
            cursor: Cursor::new(bytes),
            forbidden: (mdat + 4, mdat + 5),
        };
        assert_eq!(
            verify(guard, len, 30000, 1001, 2, limits())
                .unwrap()
                .samples,
            2
        );
    }

    #[test]
    fn huge_sparse_media_extent_needs_no_payload_reads() {
        // A virtual sparse extent is not an encoded video and consumes no disk.
        struct Sparse {
            bytes: Vec<u8>,
            pos: u64,
            len: u64,
        }
        impl Read for Sparse {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let at = usize::try_from(self.pos).map_err(std::io::Error::other)?;
                if at >= self.bytes.len() {
                    return Err(std::io::Error::other("sparse payload accessed"));
                }
                let n = buf.len().min(self.bytes.len() - at);
                buf[..n].copy_from_slice(&self.bytes[at..at + n]);
                self.pos += n as u64;
                Ok(n)
            }
        }
        impl Seek for Sparse {
            fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
                let pos = match from {
                    SeekFrom::Start(x) => i128::from(x),
                    SeekFrom::End(x) => i128::from(self.len) + i128::from(x),
                    SeekFrom::Current(x) => i128::from(self.pos) + i128::from(x),
                };
                self.pos = u64::try_from(pos).map_err(std::io::Error::other)?;
                Ok(self.pos)
            }
        }
        let mut bytes = fixture();
        let trun = bytes.windows(4).position(|x| x == b"trun").unwrap();
        let mdat = bytes.windows(4).position(|x| x == b"mdat").unwrap();
        let payload_size = 1_073_741_824u32;
        bytes[trun + 20..trun + 24].copy_from_slice(&payload_size.to_be_bytes());
        bytes[mdat - 4..mdat].copy_from_slice(&(payload_size + 8).to_be_bytes());
        bytes.truncate(mdat + 4);
        let len = bytes.len() as u64 + u64::from(payload_size);
        let sparse = Sparse { bytes, pos: 0, len };
        let mut bound = limits();
        bound.max_file_bytes = len;
        assert_eq!(
            verify(sparse, len, 30000, 1001, 1, bound).unwrap().samples,
            1
        );
    }
}
