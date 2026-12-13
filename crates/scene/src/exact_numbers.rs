//! Linear numeric-token correction for Serde's internally tagged f32 fields.
//!
//! Serde can buffer a tagged field as f64 before narrowing it to f32. We
//! identify the rare decimal tokens where that double rounding differs from
//! direct decimal-to-f32 rounding, perturb all of them once, and merge two
//! typed canonical serializations using actual Serialize numeric types.

use super::{
    Scene, SceneParseError, SceneWire,
    exact_tags::{self, NumberKind},
};
use std::ops::Range;

fn invalid(message: &'static str) -> SceneParseError {
    SceneParseError::Invalid(message.into())
}

// Both inputs are already validated JSON, so escaped strings can be skipped
// without decoding or confusing numeric characters in keys or text.
struct Numbers<'a> {
    data: &'a [u8],
    position: usize,
}
impl<'a> Numbers<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }
}
impl Iterator for Numbers<'_> {
    type Item = Range<usize>;
    fn next(&mut self) -> Option<Self::Item> {
        while self.position < self.data.len() {
            match self.data[self.position] {
                b'"' => {
                    self.position += 1;
                    while self.position < self.data.len() {
                        match self.data[self.position] {
                            b'\\' => self.position = self.position.saturating_add(2),
                            b'"' => {
                                self.position += 1;
                                break;
                            }
                            _ => self.position += 1,
                        }
                    }
                }
                b'-' | b'0'..=b'9' => {
                    let start = self.position;
                    self.position += 1;
                    while self.position < self.data.len()
                        && matches!(
                            self.data[self.position],
                            b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'
                        )
                    {
                        self.position += 1;
                    }
                    return Some(start..self.position);
                }
                _ => self.position += 1,
            }
        }
        None
    }
}

// Bounded by a multiple of admitted input; allocation failures become errors.
fn append(output: &mut Vec<u8>, bytes: &[u8], limit: usize) -> Result<(), SceneParseError> {
    let size = output
        .len()
        .checked_add(bytes.len())
        .ok_or_else(|| invalid("exact numeric work overflow"))?;
    if size > limit {
        return Err(invalid("exact numeric work exceeds byte budget"));
    }
    if size > output.capacity() {
        let target = size.max(output.capacity().saturating_mul(2)).min(limit);
        output
            .try_reserve_exact(target - output.len())
            .map_err(|_| invalid("exact numeric work allocation failed"))?;
        if output.capacity() > limit {
            return Err(invalid("exact numeric work capacity exceeds byte budget"));
        }
    }
    output.extend_from_slice(bytes);
    Ok(())
}

fn perturb(bytes: &[u8], limit: usize) -> Result<Option<Vec<u8>>, SceneParseError> {
    let mut output: Option<Vec<u8>> = None;
    let mut copied = 0;
    for range in Numbers::new(bytes) {
        let token = std::str::from_utf8(&bytes[range.clone()])
            .map_err(|_| invalid("invalid numeric token"))?;
        // Integer tokens preserved by Serde's I64/U64 buffering are never narrowed through f64.
        let integral = if token.starts_with('-') {
            token.parse::<i64>().is_ok()
        } else {
            token.parse::<u64>().is_ok()
        };
        if integral && !token.contains(['.', 'e', 'E']) {
            continue;
        }
        let wide = token
            .parse::<f64>()
            .map_err(|_| invalid("invalid f64 token"))?;
        let narrow = token
            .parse::<f32>()
            .map_err(|_| invalid("invalid f32 token"))?;
        if narrow.to_bits() == (wide as f32).to_bits() {
            continue;
        }
        // An f32 overflow alone does not invalidate an unrelated f64 field.
        if !wide.is_finite() {
            return Err(invalid("ambiguous non-finite numeric token"));
        }
        // A differing direct-f32 result lies on the other side of an f32 midpoint.
        let neighbor = if f64::from(narrow) > wide {
            wide.next_up()
        } else {
            wide.next_down()
        };
        if !neighbor.is_finite() {
            return Err(invalid("numeric perturbation overflow"));
        }
        let buffer = output.get_or_insert_with(Vec::new);
        append(buffer, &bytes[copied..range.start], limit)?;
        append(buffer, neighbor.to_string().as_bytes(), limit)?;
        copied = range.end;
    }
    if let Some(mut buffer) = output {
        append(&mut buffer, &bytes[copied..], limit)?;
        Ok(Some(buffer))
    } else {
        Ok(None)
    }
}

fn decode(bytes: &[u8]) -> Result<Scene, SceneParseError> {
    let wire: SceneWire = serde_json_exact::from_slice(bytes).map_err(SceneParseError::Exact)?;
    wire.into_scene().map_err(SceneParseError::Invalid)
}

fn merge(
    a: &[u8],
    b: &[u8],
    kinds: &[NumberKind],
    limit: usize,
) -> Result<Vec<u8>, SceneParseError> {
    let mut first = Numbers::new(a);
    let mut second = Numbers::new(b);
    let (mut apos, mut bpos) = (0, 0);
    let mut output = Vec::new();
    for kind in kinds {
        let left = first
            .next()
            .ok_or_else(|| invalid("numeric type count mismatch"))?;
        let right = second
            .next()
            .ok_or_else(|| invalid("numeric type count mismatch"))?;
        // Serialize representation changes must never be guessed or silently merged.
        if a[apos..left.start] != b[bpos..right.start] {
            return Err(invalid("numeric correction changed structure"));
        }
        append(&mut output, &a[apos..left.start], limit)?;
        let selected = if *kind == NumberKind::F32 {
            &b[right.clone()]
        } else {
            &a[left.clone()]
        };
        append(&mut output, selected, limit)?;
        apos = left.end;
        bpos = right.end;
    }
    if first.next().is_some() || second.next().is_some() || a[apos..] != b[bpos..] {
        return Err(invalid("numeric correction changed structure"));
    }
    append(&mut output, &a[apos..], limit)?;
    Ok(output)
}

fn decode_with<T: serde::Serialize>(
    bytes: &[u8],
    limit: u64,
    decode: impl Fn(&[u8]) -> Result<T, SceneParseError>,
) -> Result<T, SceneParseError> {
    let scene = decode(bytes)?;
    // Bound extra serialized buffers and type tags together; typed scenes and input are separate.
    // Exhaustive coverage of every maximally admitted scene remains unproven.
    let work_limit = usize::try_from(limit)
        .unwrap_or(usize::MAX)
        .saturating_mul(16)
        .saturating_add(4096)
        .min(256 * 1024 * 1024);
    let Some(changed) = perturb(bytes, work_limit)? else {
        return Ok(scene);
    };
    let remaining = work_limit
        .checked_sub(changed.capacity())
        .ok_or_else(|| invalid("exact numeric work exceeds byte budget"))?;
    let (original, kinds) =
        exact_tags::encode(&scene, remaining).map_err(SceneParseError::Legacy)?;
    drop(scene);
    let alternate = decode(&changed)?;
    drop(changed);
    let used = original
        .capacity()
        .checked_add(kinds.capacity())
        .ok_or_else(|| invalid("exact numeric work overflow"))?;
    let remaining = work_limit
        .checked_sub(used)
        .ok_or_else(|| invalid("exact numeric work exceeds byte budget"))?;
    let (modified, alternate_kinds) =
        exact_tags::encode(&alternate, remaining).map_err(SceneParseError::Legacy)?;
    if kinds != alternate_kinds {
        return Err(invalid("numeric correction changed field types"));
    }
    drop(alternate_kinds);
    drop(alternate);
    let used = used
        .checked_add(modified.capacity())
        .ok_or_else(|| invalid("exact numeric work overflow"))?;
    let remaining = work_limit
        .checked_sub(used)
        .ok_or_else(|| invalid("exact numeric work exceeds byte budget"))?;
    let corrected = merge(&original, &modified, &kinds, remaining)?;
    drop(original);
    drop(modified);
    drop(kinds);
    let result = decode(&corrected)?;
    // Do not return a document whose canonical correction changes upon decoding.
    if !exact_tags::matches(&result, &corrected).map_err(SceneParseError::Legacy)? {
        return Err(invalid("numeric correction is not stable"));
    }
    Ok(result)
}

pub(super) fn decode_exact(bytes: &[u8], limit: u64) -> Result<Scene, SceneParseError> {
    decode_with(bytes, limit, decode)
}

pub(super) fn decode_typed<T: serde::Serialize + serde::de::DeserializeOwned>(
    bytes: &[u8],
    limit: u64,
) -> Result<T, SceneParseError> {
    // Typed editor requests need the same internally tagged f32 correction as scenes.
    decode_with(bytes, limit, |input| {
        serde_json_exact::from_slice(input).map_err(SceneParseError::Exact)
    })
}
