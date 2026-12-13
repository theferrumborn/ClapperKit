//! Decoder-independent, immutable clip frame snapshots.
//!
//! Snapshots preserve captured frame identities and can retain an explicit
//! logical reservation for native decoded pixels. Decoder heaps and external
//! providers require separate admission and are not bounded by this module.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

// This hard ceiling applies even when a host requests a larger local limit.
const MAX_FRAME_BYTES: u64 = 256 * 1024 * 1024;
const MAX_FRAME_DIMENSION: u32 = 16_384;

/// Shared logical byte pool for explicitly reserved clip allocations.
///
/// This pool accounts only for allocations whose callers reserve beforehand;
/// it does not cap decoder internals, allocator overhead, or foreign providers.
#[derive(Clone, Debug)]
pub struct ClipFrameMemoryBudget {
    state: Arc<ClipFrameMemoryBudgetState>,
}

#[derive(Debug)]
struct ClipFrameMemoryBudgetState {
    limit: u64,
    used: AtomicU64,
}

/// A unique reservation that returns its bytes when dropped.
#[derive(Debug)]
pub struct ClipFrameMemoryLease {
    state: Arc<ClipFrameMemoryBudgetState>,
    bytes: u64,
}

impl ClipFrameMemoryBudget {
    pub fn new(limit_bytes: u64) -> Self {
        Self {
            state: Arc::new(ClipFrameMemoryBudgetState {
                limit: limit_bytes,
                used: AtomicU64::new(0),
            }),
        }
    }

    pub fn limit_bytes(&self) -> u64 {
        self.state.limit
    }

    pub fn used_bytes(&self) -> u64 {
        self.state.used.load(Ordering::Acquire)
    }

    pub fn same_pool(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.state, &other.state)
    }

    pub fn try_reserve(&self, bytes: u64) -> Result<ClipFrameMemoryLease, &'static str> {
        // The shared atomic gate admits concurrent providers against one limit.
        self.state
            .used
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes)
                    .filter(|total| *total <= self.state.limit)
            })
            .map_err(|_| "clip frame memory budget exceeded")?;
        Ok(ClipFrameMemoryLease {
            state: self.state.clone(),
            bytes,
        })
    }
}

impl ClipFrameMemoryLease {
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn belongs_to(&self, budget: &ClipFrameMemoryBudget) -> bool {
        Arc::ptr_eq(&self.state, &budget.state)
    }

    pub fn shrink_to(&mut self, bytes: u64) -> Result<(), &'static str> {
        let released = self
            .bytes
            .checked_sub(bytes)
            .ok_or("clip frame lease cannot grow")?;
        // Only this unique lease can release its reservation.
        self.state
            .used
            // Private unique leases release no more than their outstanding reservation.
            .fetch_sub(released, Ordering::AcqRel);
        self.bytes = bytes;
        Ok(())
    }
}

impl Drop for ClipFrameMemoryLease {
    fn drop(&mut self) {
        self.state
            .used
            // Shrink updates this private count; each lease is dropped exactly once.
            .fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

/// A provider represents one immutable source and its decoding configuration.
///
/// Identity must change with source bytes, decoding configuration or color
/// conversion. Hosts must snapshot frames before rendering; a provider's own
/// identity is not proof of its behavior or a substitute for frame identity.
pub trait ClipFrameProvider: Send + Sync {
    fn identity(&self) -> blake3::Hash;
    fn resident_bytes(&self) -> u64;
    /// The shared logical pool used by participating providers, if any.
    /// A provider declaration does not prove that its internal allocations are bounded.
    fn frame_memory_budget(&self) -> Option<ClipFrameMemoryBudget> {
        None
    }
    /// Separate pool for decoder-owned reference pixels, when the codec participates.
    /// Scratch, metadata and queued output still need their own admission.
    fn decoder_reference_memory_budget(&self) -> Option<ClipFrameMemoryBudget> {
        None
    }
    fn frame_at(
        &self,
        pts: i64,
        timescale: NonZeroU32,
    ) -> Result<Option<ClipFrameSnapshot>, String>;
}

/// A bounded, tightly packed straight-alpha sRGB RGBA8 frame and its source PTS.
#[derive(Clone, Debug)]
pub struct ClipFrameSnapshot {
    width: u32,
    height: u32,
    pts: i64,
    timescale: NonZeroU32,
    rgba: ClipFramePixels,
    identity: blake3::Hash,
}

#[derive(Clone, Debug)]
enum ClipFramePixels {
    External(Arc<[u8]>),
    Reserved(Arc<ReservedClipFramePixels>),
}

#[derive(Debug)]
struct ReservedClipFramePixels {
    rgba: Vec<u8>,
    // Cache eviction cannot release this lease while any snapshot still holds the pixels.
    _lease: ClipFrameMemoryLease,
}

impl ClipFrameSnapshot {
    /// Validate dimensions and the maximum packed RGBA storage before decoding.
    pub fn validate_storage(width: u32, height: u32, max_bytes: u64) -> Result<u64, &'static str> {
        if width == 0 || height == 0 || width > MAX_FRAME_DIMENSION || height > MAX_FRAME_DIMENSION
        {
            return Err("clip frame dimensions exceed the supported bounds");
        }
        let bytes = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or("clip frame size overflow")?;
        if bytes > max_bytes.min(MAX_FRAME_BYTES) {
            return Err("clip frame byte length exceeds its limit or does not match dimensions");
        }
        Ok(bytes)
    }

    /// Validate an externally allocated frame; its memory is not pool-accounted.
    pub fn new(
        width: u32,
        height: u32,
        pts: i64,
        timescale: NonZeroU32,
        rgba: Arc<[u8]>,
        max_bytes: u64,
    ) -> Result<Self, &'static str> {
        // Keep pre-decode admission and final snapshot validation identical.
        let bytes = Self::validate_storage(width, height, max_bytes)?;
        if u64::try_from(rgba.len()).ok() != Some(bytes) {
            return Err("clip frame byte length exceeds its limit or does not match dimensions");
        }
        let identity = Self::pixel_identity(width, height, pts, timescale, &rgba);
        Ok(Self {
            width,
            height,
            pts,
            timescale,
            rgba: ClipFramePixels::External(rgba),
            identity,
        })
    }

    /// Adopt a pre-reserved native allocation without copying its pixel buffer.
    ///
    /// The caller must obtain the lease before allocating the vector and include
    /// any overlapping conversion scratch in its initial reservation. Scratch
    /// covered by this lease must be dropped before calling this method because
    /// it reduces the reservation to the retained vector capacity.
    pub fn from_reserved_rgba(
        width: u32,
        height: u32,
        pts: i64,
        timescale: NonZeroU32,
        rgba: Vec<u8>,
        lease: ClipFrameMemoryLease,
        max_bytes: u64,
    ) -> Result<Self, &'static str> {
        // Own both before fallible validation. Fields drop in declaration order,
        // so pixels are freed before their lease even on an error return.
        let mut payload = ReservedClipFramePixels {
            rgba,
            _lease: lease,
        };
        let bytes = Self::validate_storage(width, height, max_bytes)?;
        if u64::try_from(payload.rgba.len()).ok() != Some(bytes) {
            return Err("clip frame byte length exceeds its limit or does not match dimensions");
        }
        // Capacity, rather than length, remains allocated until the last clone drops.
        let capacity =
            u64::try_from(payload.rgba.capacity()).map_err(|_| "clip frame capacity overflow")?;
        payload._lease.shrink_to(capacity)?;
        let identity = Self::pixel_identity(width, height, pts, timescale, &payload.rgba);
        Ok(Self {
            width,
            height,
            pts,
            timescale,
            rgba: ClipFramePixels::Reserved(Arc::new(payload)),
            identity,
        })
    }

    fn pixel_identity(
        width: u32,
        height: u32,
        pts: i64,
        timescale: NonZeroU32,
        rgba: &[u8],
    ) -> blake3::Hash {
        // Preserve the existing identity domain for both storage paths.
        let mut hash = blake3::Hasher::new();
        hash.update(b"rve-clip-frame-rgba8-srgb-straight-v1");
        hash.update(&width.to_le_bytes());
        hash.update(&height.to_le_bytes());
        hash.update(&pts.to_le_bytes());
        hash.update(&timescale.get().to_le_bytes());
        hash.update(rgba);
        hash.finalize()
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn pts(&self) -> i64 {
        self.pts
    }
    pub fn timescale(&self) -> NonZeroU32 {
        self.timescale
    }
    pub fn rgba(&self) -> &[u8] {
        match &self.rgba {
            ClipFramePixels::External(rgba) => rgba,
            ClipFramePixels::Reserved(payload) => &payload.rgba,
        }
    }
    pub fn identity(&self) -> blake3::Hash {
        self.identity
    }

    /// Participating storage retains its own reservation independently of provider caches.
    pub fn frame_memory_budget(&self) -> Option<ClipFrameMemoryBudget> {
        match &self.rgba {
            ClipFramePixels::External(_) => None,
            ClipFramePixels::Reserved(payload) => Some(ClipFrameMemoryBudget {
                state: payload._lease.state.clone(),
            }),
        }
    }

    // Compared snapshots remain alive, so addresses cannot be reused during deduplication.
    // Equal hashes alone cannot identify a shared allocation.
    pub(crate) fn pixel_storage_key(&self) -> usize {
        match &self.rgba {
            ClipFramePixels::External(rgba) => rgba.as_ptr() as usize,
            ClipFramePixels::Reserved(payload) => payload.rgba.as_ptr() as usize,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_identity_tracks_pixels_and_source_time() {
        let scale = NonZeroU32::new(30).unwrap();
        let frame = |pts, bytes: [u8; 4]| {
            ClipFrameSnapshot::new(1, 1, pts, scale, Arc::from(bytes), 4).unwrap()
        };
        let first = frame(0, [1, 2, 3, 255]);
        assert_eq!(first.identity(), frame(0, [1, 2, 3, 255]).identity());
        assert_ne!(first.identity(), frame(1, [1, 2, 3, 255]).identity());
        assert_ne!(first.identity(), frame(0, [1, 2, 4, 255]).identity());
    }

    #[test]
    fn frame_rejects_invalid_dimensions_lengths_and_budgets() {
        let scale = NonZeroU32::new(1).unwrap();
        assert!(ClipFrameSnapshot::new(0, 1, 0, scale, Arc::from([]), 4).is_err());
        assert!(ClipFrameSnapshot::new(1, 1, 0, scale, Arc::from([0_u8; 3]), 4).is_err());
        assert!(ClipFrameSnapshot::new(1, 1, 0, scale, Arc::from([0_u8; 4]), 3).is_err());
        assert!(ClipFrameSnapshot::new(16_385, 1, 0, scale, Arc::from([]), u64::MAX).is_err());
    }

    #[test]
    fn captured_frame_bridge_preserves_alpha_and_enforces_linear_budget() {
        let frame = ClipFrameSnapshot::new(
            2,
            1,
            0,
            NonZeroU32::new(30).unwrap(),
            Arc::from([255, 0, 0, 128, 0, 255, 0, 0]),
            8,
        )
        .unwrap();
        assert!(crate::paint::linear_image_from_clip_snapshot("clip", &frame, 31).is_err());
        assert!(crate::paint::linear_image_from_clip_snapshot("", &frame, 32).is_err());
        let linear = crate::paint::linear_image_from_clip_snapshot("clip", &frame, 32).unwrap();
        let alpha = 128.0 / 255.0;
        assert_eq!(linear.pixels, vec![[alpha, 0.0, 0.0, alpha], [0.0; 4]]);
    }
}
