//! Checked presentation-time indexing and scene-to-clip time mapping.
//!
//! This module does not demux, decode, composite, snapshot assets, interpret
//! edit lists, or decide which decoder outputs should be discarded. Callers
//! must supply presentation-ordered, displayable frame intervals after applying
//! those policies. In particular, packet/DTS order is not presentation order.

use crate::{FrameRate, FrameSample};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ClipTimelineError {
    #[error("clip timebase, speed and scene FPS must be positive")]
    InvalidRate,
    #[error("clip scene window and source trim must be nonempty")]
    InvalidWindow,
    #[error("presentation frame duration must be positive")]
    EmptyFrame,
    #[error("presentation frames must be ordered and nonoverlapping")]
    AmbiguousPresentation,
    #[error("presentation index exceeds the caller's span-storage budget")]
    IndexBudget,
    #[error("presentation index and clip map use different source timebases")]
    TimebaseMismatch,
    #[error("clip time arithmetic overflow")]
    Overflow,
}

/// One displayable frame's interval, in integer ticks of a common source clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresentationFrame {
    pub pts: i64,
    pub duration: u64,
}

/// An already-decoded presentation index; this does not own pixel data.
#[derive(Debug)]
pub struct PresentationIndex {
    frames: Box<[PresentationFrame]>,
    source_timescale: u32,
}

impl PresentationIndex {
    /// Validate display order and retained span bytes before accepting the index.
    ///
    /// The budget covers the boxed span array, not the caller's input allocation,
    /// decoder state, allocator overhead, or decoded frame storage.
    pub fn new(
        frames: Box<[PresentationFrame]>,
        source_timescale: u32,
        max_span_storage_bytes: u64,
    ) -> Result<Self, ClipTimelineError> {
        if source_timescale == 0 {
            return Err(ClipTimelineError::InvalidRate);
        }
        let count = u64::try_from(frames.len()).map_err(|_| ClipTimelineError::IndexBudget)?;
        let bytes = count
            .checked_mul(std::mem::size_of::<PresentationFrame>() as u64)
            .ok_or(ClipTimelineError::IndexBudget)?;
        if bytes > max_span_storage_bytes {
            return Err(ClipTimelineError::IndexBudget);
        }
        let mut prior_end = None;
        for frame in &frames {
            if frame.duration == 0 {
                return Err(ClipTimelineError::EmptyFrame);
            }
            let start = i128::from(frame.pts);
            if prior_end.is_some_and(|end| start < end) {
                return Err(ClipTimelineError::AmbiguousPresentation);
            }
            // i64 PTS plus u64 duration always fits i128, including a negative PTS.
            prior_end = Some(start + i128::from(frame.duration));
        }
        Ok(Self {
            frames,
            source_timescale,
        })
    }

    pub fn frames(&self) -> &[PresentationFrame] {
        &self.frames
    }

    pub fn source_timescale(&self) -> u32 {
        self.source_timescale
    }

    fn frame_at(&self, tick: i128) -> Option<usize> {
        let insertion = self
            .frames
            .partition_point(|frame| i128::from(frame.pts) <= tick);
        let index = insertion.checked_sub(1)?;
        let frame = self.frames[index];
        (tick < i128::from(frame.pts) + i128::from(frame.duration)).then_some(index)
    }
}

/// Where an exact scene sample maps in the source presentation timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipSelection {
    OutsideScene,
    AfterTrim,
    Gap,
    Frame { index: usize, pts: i64 },
}

/// Maps an owner-local scene window to a half-open source trim at positive speed.
#[derive(Debug, Clone, Copy)]
pub struct ClipTimeMap {
    scene_start: u64,
    scene_end: u64,
    source_start: i64,
    source_end: i64,
    source_timescale: u32,
    scene_fps: FrameRate,
    speed_num: u32,
    speed_den: u32,
}

impl ClipTimeMap {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        scene_start: u64,
        scene_end: u64,
        source_start: i64,
        source_end: i64,
        source_timescale: u32,
        scene_fps: FrameRate,
        speed_num: u32,
        speed_den: u32,
    ) -> Result<Self, ClipTimelineError> {
        if source_timescale == 0
            || scene_fps.validate().is_err()
            || speed_num == 0
            || speed_den == 0
        {
            return Err(ClipTimelineError::InvalidRate);
        }
        if scene_start >= scene_end || source_start >= source_end {
            return Err(ClipTimelineError::InvalidWindow);
        }
        Ok(Self {
            scene_start,
            scene_end,
            source_start,
            source_end,
            source_timescale,
            scene_fps,
            speed_num,
            speed_den,
        })
    }

    pub fn select(
        &self,
        sample: FrameSample,
        index: &PresentationIndex,
    ) -> Result<ClipSelection, ClipTimelineError> {
        // Comparing integer PTS from different clocks would silently select the wrong frame.
        if index.source_timescale != self.source_timescale {
            return Err(ClipTimelineError::TimebaseMismatch);
        }
        // A FrameSample's whole part determines membership in integer frame windows.
        if sample.whole() < self.scene_start || sample.whole() >= self.scene_end {
            return Ok(ClipSelection::OutsideScene);
        }
        let relative = sample
            .checked_sub_integer(self.scene_start)
            .map_err(|_| ClipTimelineError::Overflow)?;
        let base = u128::from(relative.whole())
            .checked_mul(u128::from(relative.denominator()))
            .and_then(|value| value.checked_add(u128::from(relative.numerator())))
            .ok_or(ClipTimelineError::Overflow)?;
        let mut numerator = [
            base,
            u128::from(self.scene_fps.denominator),
            u128::from(self.source_timescale),
            u128::from(self.speed_num),
        ];
        let mut denominator = [
            u128::from(relative.denominator()),
            u128::from(self.scene_fps.numerator),
            u128::from(self.speed_den),
        ];
        // Cancel common factors before multiplying; remaining overflow is explicit.
        for n in &mut numerator {
            for d in &mut denominator {
                let divisor = gcd(*n, *d);
                *n /= divisor;
                *d /= divisor;
            }
        }
        let d = denominator
            .into_iter()
            .try_fold(1u128, |a, b| a.checked_mul(b))
            .ok_or(ClipTimelineError::Overflow)?;
        let trim_length = (i128::from(self.source_end) - i128::from(self.source_start)) as u128;
        let delta_ticks = if let Some(n) =
            numerator.iter().try_fold(1u128, |a, &b| a.checked_mul(b))
        {
            n / d
        } else {
            // Valid u64/u32 inputs can need 192 numerator bits even if the
            // quotient is representable. Use bounded exact wide arithmetic.
            let mut wide = Wide::from_u128(numerator[0]);
            for &factor in &numerator[1..] {
                wide.multiply_u64(u64::try_from(factor).map_err(|_| ClipTimelineError::Overflow)?)?;
            }
            let limit = u64::try_from(trim_length).map_err(|_| ClipTimelineError::Overflow)?;
            match wide.floor_div_below(d, limit)? {
                Some(value) => u128::from(value),
                None => return Ok(ClipSelection::AfterTrim),
            }
        };
        if delta_ticks >= trim_length {
            return Ok(ClipSelection::AfterTrim);
        }
        // All source boundaries are integer ticks, so flooring the positive delta
        // preserves exact half-open interval membership even for fractional samples.
        let tick = i128::from(self.source_start)
            + i128::try_from(delta_ticks).map_err(|_| ClipTimelineError::Overflow)?;
        Ok(match index.frame_at(tick) {
            Some(i) => ClipSelection::Frame {
                index: i,
                pts: index.frames[i].pts,
            },
            None => ClipSelection::Gap,
        })
    }
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

// Little-endian limbs with checked multiplication; input factors require at
// most 192 bits, leaving the fourth limb as an explicit overflow guard.
#[derive(Clone, Copy)]
struct Wide([u64; 4]);

impl Wide {
    fn from_u128(value: u128) -> Self {
        Self([value as u64, (value >> 64) as u64, 0, 0])
    }

    fn multiply_u64(&mut self, factor: u64) -> Result<(), ClipTimelineError> {
        let mut carry = 0u128;
        for limb in &mut self.0 {
            let product = u128::from(*limb) * u128::from(factor) + carry;
            *limb = product as u64;
            carry = product >> 64;
        }
        if carry != 0 {
            return Err(ClipTimelineError::Overflow);
        }
        Ok(())
    }

    fn compare(self, other: Self) -> std::cmp::Ordering {
        // Limbs are stored least significant first; compare from the top.
        for i in (0..self.0.len()).rev() {
            match self.0[i].cmp(&other.0[i]) {
                std::cmp::Ordering::Equal => {}
                order => return order,
            }
        }
        std::cmp::Ordering::Equal
    }

    fn floor_div_below(self, divisor: u128, limit: u64) -> Result<Option<u64>, ClipTimelineError> {
        let product = |factor| {
            let mut wide = Self::from_u128(divisor);
            wide.multiply_u64(factor)?;
            Ok::<_, ClipTimelineError>(wide)
        };
        if self.compare(product(limit)?) != std::cmp::Ordering::Less {
            return Ok(None);
        }
        // The quotient is now < limit and fits u64; binary search exact products.
        let (mut low, mut high) = (0u64, limit - 1);
        while low < high {
            let difference = high - low;
            let middle = low + difference / 2 + difference % 2;
            if self.compare(product(middle)?) == std::cmp::Ordering::Less {
                high = middle - 1;
            } else {
                low = middle;
            }
        }
        Ok(Some(low))
    }
}
