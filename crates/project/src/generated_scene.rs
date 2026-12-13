//! Re-enter the version-aware scene decoder for JSON produced by native builders.
//!
//! Original user JSON must go directly to parse_scene_bytes, without a Value round trip.

use std::io::{self, Write};

pub(crate) fn parse_generated_scene(value: &serde_json::Value) -> Result<rve_scene::Scene, String> {
    struct Bounded {
        bytes: Vec<u8>,
        limit: usize,
    }
    impl Write for Bounded {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let end = self
                .bytes
                .len()
                .checked_add(bytes.len())
                .filter(|end| *end <= self.limit)
                .ok_or_else(|| io::Error::other("generated scene exceeds its byte budget"))?;
            if end > self.bytes.capacity() {
                // Grow geometrically within the cap; JSON punctuation must not trigger one realloc per byte.
                let target = end
                    .max(self.bytes.capacity().max(1024).saturating_mul(2))
                    .min(self.limit);
                self.bytes
                    .try_reserve_exact(target - self.bytes.len())
                    .map_err(|_| io::Error::other("generated scene allocation failed"))?;
                if self.bytes.capacity() > self.limit {
                    return Err(io::Error::other(
                        "generated scene capacity exceeds its byte budget",
                    ));
                }
            }
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let limit = rve_scene::ResourceLimits::default().max_scene_bytes;
    let capacity =
        usize::try_from(limit).map_err(|_| "generated scene byte budget exceeds this platform")?;
    let mut output = Bounded {
        bytes: Vec::new(),
        limit: capacity,
    };
    // A generic Scene deserializer deliberately rejects modern exact-number wire versions.
    serde_json::to_writer(&mut output, value).map_err(|error| error.to_string())?;
    rve_scene::parse_scene_bytes_with_limit(&output.bytes, limit).map_err(|error| error.to_string())
}
