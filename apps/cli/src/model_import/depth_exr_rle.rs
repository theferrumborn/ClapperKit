//! Lossless OpenEXR scanline RLE. All scratch storage is reused across rows.
use std::io;

pub(super) struct RleRow {
    predicted: Vec<u8>,
    packets: Vec<u8>,
}

impl RleRow {
    pub(super) fn new(bytes: usize) -> io::Result<Self> {
        let mut predicted = Vec::new();
        let mut packets = Vec::new();
        predicted
            .try_reserve_exact(bytes)
            .map_err(io::Error::other)?;
        packets.try_reserve_exact(bytes).map_err(io::Error::other)?;
        Ok(Self { predicted, packets })
    }

    pub(super) fn encode<'a>(&'a mut self, raw: &'a [u8]) -> &'a [u8] {
        self.predicted.clear();
        self.packets.clear();
        // The predictor spans the even byte stream followed by the odd byte stream.
        let mut previous = None;
        for &byte in raw.iter().step_by(2).chain(raw.iter().skip(1).step_by(2)) {
            self.predicted
                .push(previous.map_or(byte, |last| byte.wrapping_sub(last).wrapping_add(128)));
            previous = Some(byte);
        }

        let mut position = 0;
        while position < raw.len() {
            let bytes = &self.predicted[position..];
            let repeated = bytes.starts_with(&[bytes[0]; 3]);
            let count = if repeated {
                let n = bytes
                    .iter()
                    .take(128)
                    .take_while(|&&b| b == bytes[0])
                    .count();
                if self.packets.len() + 2 >= raw.len() {
                    return raw;
                }
                self.packets.extend_from_slice(&[(n - 1) as u8, bytes[0]]);
                n
            } else {
                let mut n = 1;
                while n < bytes.len().min(127) && !bytes[n..].starts_with(&[bytes[n]; 3]) {
                    n += 1;
                }
                // A non-shrinking row is stored verbatim under OpenEXR's compressed-chunk convention.
                if self.packets.len() + 1 + n >= raw.len() {
                    return raw;
                }
                self.packets.push(0_u8.wrapping_sub(n as u8));
                self.packets.extend_from_slice(&bytes[..n]);
                n
            };
            position += count;
        }
        &self.packets
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_fallback_and_long_run_boundaries_reuse_scratch() {
        let mut row = RleRow::new(256).unwrap();
        let noise: Vec<u8> = (0_u8..=255)
            .map(|x| x.wrapping_mul(x).rotate_left(3))
            .collect();
        assert_eq!(row.encode(&noise), noise);
        // Zero bytes yield one literal zero and repeated 128 deltas, crossing a packet boundary.
        assert_eq!(row.encode(&[0; 256]), &[255, 0, 127, 128, 126, 128]);
        assert_eq!(row.encode(&[42]), &[42]);
    }
}
