//! SMPTE frame labels adapted from EffectCraft's MIT-licensed time module.
//! See `docs/THIRD_PARTY_EFFECTCRAFT.md` for the source and license notice.

fn parameters(numerator: u32, denominator: u32, drop_frame: bool) -> Result<(u128, u128), String> {
    if numerator == 0 || denominator == 0 {
        return Err("frame rate must be positive".into());
    }
    let (n, d) = (u128::from(numerator), u128::from(denominator));
    // Ceiling division avoids an intermediate numerator addition.
    let base = n.div_ceil(d);
    if base == 0 || base > 240 {
        return Err("timecode supports frame rates up to 240 fps".into());
    }
    let drop = if drop_frame {
        // Drop-frame labels apply only to these exact NTSC rational rates.
        if n * 1001 != 30000 * d && n * 1001 != 60000 * d && n * 1001 != 120000 * d {
            return Err("drop-frame requires 30000/1001, 60000/1001, or 120000/1001 fps".into());
        }
        base / 15
    } else {
        0
    };
    Ok((base, drop))
}

/// Format a nonnegative frame index as an unbounded-hour SMPTE label.
pub fn format_timecode(
    frame: u64,
    numerator: u32,
    denominator: u32,
    drop_frame: bool,
) -> Result<String, String> {
    let (base, drop) = parameters(numerator, denominator, drop_frame)?;
    let mut label = u128::from(frame);
    if drop != 0 {
        let per_minute = base * 60 - drop;
        let per_ten_minutes = per_minute * 10 + drop;
        let ten_minute_blocks = label / per_ten_minutes;
        let remaining = label % per_ten_minutes;
        // Only timecode labels are skipped; source frames are never removed.
        label += drop * 9 * ten_minute_blocks;
        if remaining > drop {
            label += drop * ((remaining - drop) / per_minute);
        }
    }
    let hours = label / (base * 3600);
    let minutes = (label / (base * 60)) % 60;
    let seconds = (label / base) % 60;
    let frames = label % base;
    let separator = if drop_frame { ';' } else { ':' };
    let width = if base >= 100 { 3 } else { 2 };
    Ok(format!(
        "{hours:02}:{minutes:02}:{seconds:02}{separator}{frames:0width$}"
    ))
}

/// Parse a strict SMPTE label and reject labels skipped by drop-frame counting.
pub fn parse_timecode(
    label: &str,
    numerator: u32,
    denominator: u32,
    drop_frame: bool,
) -> Result<u64, String> {
    let (base, drop) = parameters(numerator, denominator, drop_frame)?;
    let separator = if drop_frame { ';' } else { ':' };
    let (clock, frames) = label
        .rsplit_once(separator)
        .ok_or("invalid timecode separator")?;
    let mut parts = clock.split(':');
    let hours = parts.next().ok_or("missing timecode hours")?;
    let minutes = parts.next().ok_or("missing timecode minutes")?;
    let seconds = parts.next().ok_or("missing timecode seconds")?;
    if parts.next().is_some()
        || [hours, minutes, seconds, frames]
            .iter()
            .any(|s| s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()))
    {
        return Err("timecode must have four numeric fields".into());
    }
    let parse = |s: &str| {
        s.parse::<u128>()
            .map_err(|_| "timecode field exceeds supported range".to_string())
    };
    let (h, m, s, f) = (
        parse(hours)?,
        parse(minutes)?,
        parse(seconds)?,
        parse(frames)?,
    );
    if m >= 60 || s >= 60 || f >= base {
        return Err("timecode field outside range".into());
    }
    if drop != 0 && m % 10 != 0 && s == 0 && f < drop {
        return Err("timecode label is skipped by drop-frame counting".into());
    }
    let total_minutes = h
        .checked_mul(60)
        .and_then(|v| v.checked_add(m))
        .ok_or("timecode exceeds supported range")?;
    let nominal = total_minutes
        .checked_mul(60)
        .and_then(|v| v.checked_add(s))
        .and_then(|v| v.checked_mul(base))
        .and_then(|v| v.checked_add(f))
        .ok_or("timecode exceeds supported range")?;
    // Even an unbounded-hour label must fail cleanly rather than overflow arithmetic.
    let skipped = drop
        .checked_mul(total_minutes - total_minutes / 10)
        .ok_or("timecode exceeds supported range")?;
    let frame = nominal
        .checked_sub(skipped)
        .ok_or("invalid drop-frame timecode")?;
    u64::try_from(frame).map_err(|_| "timecode frame exceeds supported range".into())
}
