//! Verify the patched hound chunk parser independently of the WavSource wrapper.
use std::io::Cursor;

fn chunk(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    if !payload.len().is_multiple_of(2) {
        out.push(0); // RIFF padding is not part of the declared payload.
    }
    out
}

fn pcm_format(channels: u16, alignment: u16) -> Vec<u8> {
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&1_u16.to_le_bytes());
    fmt.extend_from_slice(&channels.to_le_bytes());
    fmt.extend_from_slice(&48_000_u32.to_le_bytes());
    fmt.extend_from_slice(&(48_000_u32 * u32::from(alignment)).to_le_bytes());
    fmt.extend_from_slice(&alignment.to_le_bytes());
    fmt.extend_from_slice(&16_u16.to_le_bytes());
    fmt
}

fn wave(chunks: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"RIFF\0\0\0\0WAVE".to_vec();
    for item in chunks {
        out.extend_from_slice(item);
    }
    let size = (out.len() - 8) as u32;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    out
}

#[test]
fn extended_fact_and_odd_metadata_cannot_impersonate_data() {
    let mut fact = vec![0; 4];
    fact.extend_from_slice(b"data\x04\0\0\0\x11\x22\x33\x44");
    let bytes = wave(&[
        chunk(b"fmt ", &pcm_format(1, 2)),
        chunk(b"JUNK", b"abc"),
        chunk(b"fact", &fact),
        chunk(b"data", &[0x34, 0x12, 0xcc, 0xed]),
    ]);
    let samples = hound::WavReader::new(Cursor::new(bytes))
        .unwrap()
        .samples::<i16>()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(samples, [0x1234, -0x1234]);
    // Extended fact payloads may themselves require a RIFF padding byte.
    let odd_fact = wave(&[
        chunk(b"fmt ", &pcm_format(1, 2)),
        chunk(b"fact", &[0, 0, 0, 0, 7]),
        chunk(b"data", &[0x34, 0x12]),
    ]);
    let samples = hound::WavReader::new(Cursor::new(odd_fact))
        .unwrap()
        .samples::<i16>()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(samples, [0x1234]);
}

#[test]
fn extensible_fmt_skips_declared_extra_bytes() {
    let mut fmt = pcm_format(1, 2);
    fmt[..2].copy_from_slice(&0xfffe_u16.to_le_bytes());
    fmt.extend_from_slice(&26_u16.to_le_bytes());
    fmt.extend_from_slice(&16_u16.to_le_bytes());
    fmt.extend_from_slice(&0_u32.to_le_bytes());
    fmt.extend_from_slice(&[1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
    fmt.extend_from_slice(&[0xaa, 0xbb, 0xcc, 0xdd]);
    assert_eq!(fmt.len(), 44);
    let bytes = wave(&[chunk(b"fmt ", &fmt), chunk(b"data", &[0x34, 0x12])]);
    let samples = hound::WavReader::new(Cursor::new(bytes))
        .unwrap()
        .samples::<i16>()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(samples, [0x1234]);
}

#[test]
fn invalid_alignment_and_short_fact_are_rejected() {
    let bad_align = wave(&[chunk(b"fmt ", &pcm_format(2, 5)), chunk(b"data", &[0; 4])]);
    assert!(hound::WavReader::new(Cursor::new(bad_align)).is_err());
    let short_fact = wave(&[
        chunk(b"fmt ", &pcm_format(1, 2)),
        chunk(b"fact", &[0; 3]),
        chunk(b"data", &[0; 2]),
    ]);
    assert!(hound::WavReader::new(Cursor::new(short_fact)).is_err());

    // A missing odd-chunk pad must not shift the following data header into place.
    let mut missing_pad = wave(&[
        chunk(b"fmt ", &pcm_format(1, 2)),
        chunk(b"JUNK", b"x"),
        chunk(b"data", &[0; 2]),
    ]);
    missing_pad.remove(45);
    let size = (missing_pad.len() - 8) as u32;
    missing_pad[4..8].copy_from_slice(&size.to_le_bytes());
    assert!(hound::WavReader::new(Cursor::new(missing_pad)).is_err());
}
