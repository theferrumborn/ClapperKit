//! Bounded, provider-independent telemetry labels for the orbital HUD recipe.

use super::{MAX_SOURCE_BYTES, RecipeRequest};
use std::{
    collections::BTreeSet,
    io::{self, Write},
};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum OrbitalReadingError {
    #[error("orbital readings require recipe hud-orbital revision 1")]
    WrongRecipe,
    #[error("orbital readings require one to three channels")]
    ChannelCount,
    #[error("channel {index} has an empty or duplicate id, or an empty label")]
    ChannelIdentity { index: usize },
    #[error("channel {index} must have a finite numeric value")]
    ChannelValue { index: usize },
    #[error("request exceeds its bounded source representation")]
    SourceBudget,
}

// Bound work and cloning by measuring the source before allocating the returned copy.
struct Counter(usize);
impl Write for Counter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_add(buf.len())
            .filter(|n| *n <= MAX_SOURCE_BYTES)
            .ok_or_else(|| io::Error::other("orbital source byte budget"))?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Prepare matching orbital bar values and integer percent text without changing Compiler1.
///
/// The result is a new request: each finite value is clamped to `[0, 1]`, then
/// `round(value * 100)` gives its displayed whole percentage (half away from
/// zero). The values after clamping are nonnegative, so ties round upward.
/// Other request fields, including channel labels and positioning, stay intact.
pub fn prepare_orbital_readings(
    request: &RecipeRequest,
) -> Result<RecipeRequest, OrbitalReadingError> {
    if request.recipe.id != "hud-orbital" || request.recipe.revision != 1 {
        return Err(OrbitalReadingError::WrongRecipe);
    }
    let channels = request
        .content
        .items
        .get("channels")
        .ok_or(OrbitalReadingError::ChannelCount)?;
    if !(1..=3).contains(&channels.len()) {
        return Err(OrbitalReadingError::ChannelCount);
    }
    // Do not traverse arbitrarily large direct Rust inputs before the byte bound.
    serde_json::to_writer(Counter(0), request).map_err(|_| OrbitalReadingError::SourceBudget)?;
    let mut ids = BTreeSet::new();
    for (index, channel) in channels.iter().enumerate() {
        if channel.id.is_empty()
            || !ids.insert(channel.id.as_str())
            || channel
                .text
                .get("label")
                .is_none_or(|label| label.trim().is_empty())
        {
            return Err(OrbitalReadingError::ChannelIdentity { index });
        }
        if channel
            .numbers
            .get("value")
            .is_none_or(|value| !value.is_finite())
        {
            return Err(OrbitalReadingError::ChannelValue { index });
        }
    }
    let mut prepared = request.clone();
    // The validated channel collection is present in the cloned request too.
    for channel in prepared
        .content
        .items
        .get_mut("channels")
        .expect("validated channels")
    {
        let value = channel.numbers.get_mut("value").expect("validated value");
        // Canonicalize negative zero too, so equivalent empty bars have one value.
        *value = (*value).clamp(0.0, 1.0);
        if *value == 0.0 {
            *value = 0.0;
        }
        let whole_percent = (*value * 100.0).round() as u32;
        channel
            .text
            .insert("reading".into(), format!("{whole_percent}%"));
    }
    // The derived strings must fit the same source budget before returning them.
    serde_json::to_writer(Counter(0), &prepared).map_err(|_| OrbitalReadingError::SourceBudget)?;
    Ok(prepared)
}
