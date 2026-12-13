//! Map independently aligned speech words onto the assembled audio sample clock.
use clap::{Args, ValueEnum};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    error::Error,
    path::{Path, PathBuf},
};

#[derive(Args)]
pub struct SpeechCaptions {
    /// JSON receipt from speech-assemble.
    pub receipt: PathBuf,
    /// Mapping of take sources to alignment JSON files.
    pub mapping: PathBuf,
    /// New SRT or word JSON destination.
    #[arg(long)]
    pub output: PathBuf,
    /// Output SRT or sample-clock word JSON.
    #[arg(long, value_enum, default_value_t = OutputFormat::Srt)]
    pub format: OutputFormat,
    /// Target audio track ID for sample-clock word cues.
    #[arg(long)]
    pub track: Option<String>,
    /// Maximum words in a cue.
    #[arg(long, default_value_t = 6)]
    pub max_words: usize,
    /// Start a new cue after a pause of this many milliseconds.
    #[arg(long, default_value_t = 400)]
    pub gap_ms: u64,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum OutputFormat {
    Srt,
    Words,
}

#[derive(Deserialize)]
struct Receipt {
    sample_rate: u32,
    sample_frames: u64,
    cues: Vec<Take>,
}
#[derive(Deserialize)]
struct Take {
    source: String,
    text: String,
    start_sample: u64,
    end_sample: u64,
    #[serde(default)]
    take_blake3: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mapping {
    takes: Vec<Alignment>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Alignment {
    source: String,
    alignment: String,
    format: Format,
    #[serde(default)]
    take_blake3: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    Remotion,
    Scribe,
}
struct Word {
    text: String,
    start: u64,
    end: u64,
}

// Preserve word boundaries while allowing punctuation to appear as separate alignment tokens.
fn text_tokens(s: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut word = String::new();
    for c in s.chars() {
        if c.is_alphanumeric() {
            word.push(c);
        } else {
            if !word.is_empty() {
                result.push(std::mem::take(&mut word));
            }
            if !c.is_whitespace() {
                result.push(c.to_string());
            }
        }
    }
    if !word.is_empty() {
        result.push(word);
    }
    result
}

fn read_words(path: &Path, format: &Format, rate: u32) -> Result<Vec<Word>, Box<dyn Error>> {
    let data: Value = serde_json::from_slice(&crate::read_bounded_file(path, 8 * 1024 * 1024)?)?;
    let rows = match format {
        Format::Remotion => data.as_array(),
        Format::Scribe => data.get("words").and_then(Value::as_array),
    }
    .ok_or("alignment JSON has no word array")?;
    if rows.is_empty() || rows.len() > 100_000 {
        return Err("invalid alignment word count".into());
    }
    let mut words = Vec::new();
    for row in rows {
        if matches!(format, Format::Scribe)
            && row
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|v| v == "spacing")
        {
            continue;
        }
        if matches!(format, Format::Scribe)
            && row
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|v| v != "word")
        {
            return Err("scribe audio events need editorial review before captions".into());
        }
        let text = row
            .get("text")
            .and_then(Value::as_str)
            .ok_or("word text missing")?;
        if text.trim().is_empty() || text.chars().any(char::is_control) || text.len() > 4096 {
            return Err("invalid alignment text".into());
        }
        if text.split_whitespace().count() != 1 {
            return Err("each alignment entry must identify one word or punctuation token".into());
        }
        let scale = match format {
            Format::Remotion => 0.001,
            Format::Scribe => 1.0,
        };
        let field = |a: &str| {
            row.get(a)
                .and_then(Value::as_f64)
                .ok_or("missing word timestamp")
        };
        let (a, b) = match format {
            Format::Remotion => (field("startMs")?, field("endMs")?),
            Format::Scribe => (field("start")?, field("end")?),
        };
        if !a.is_finite() || !b.is_finite() || a < 0.0 || b <= a || b * scale > 300_000.0 {
            return Err("invalid alignment time interval".into());
        }
        let start = (a * scale * f64::from(rate)).round() as u64;
        let end = (b * scale * f64::from(rate)).round() as u64;
        if start >= end || words.last().is_some_and(|w: &Word| start < w.end) {
            return Err("word timestamps overlap or collapse at sample precision".into());
        }
        words.push(Word {
            text: text.trim().to_owned(),
            start,
            end,
        });
    }
    if words.is_empty() {
        return Err("no spoken words".into());
    }
    Ok(words)
}

fn timestamp(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}
fn render_group(
    group: &[Word],
    rate: u32,
    index: usize,
    preceding_end: &mut u64,
    output: &mut String,
) -> Result<(), Box<dyn Error>> {
    let start = group[0]
        .start
        .checked_mul(1000)
        .ok_or("timestamp overflow")?
        / u64::from(rate);
    let end = group
        .last()
        .ok_or("empty cue")?
        .end
        .checked_mul(1000)
        .ok_or("timestamp overflow")?
        / u64::from(rate);
    if start < *preceding_end || end <= start {
        return Err("SRT millisecond clock would overlap or collapse cues".into());
    }
    *preceding_end = end;
    let mut lines = vec![String::new()];
    for word in group {
        let current = lines.last_mut().ok_or("empty line")?;
        let no_space = word.text.starts_with([',', '.', '!', '?', ':', ';', '…']);
        let extra = usize::from(!current.is_empty() && !no_space);
        if current.chars().count() + extra + word.text.chars().count() > 42 && !current.is_empty() {
            if lines.len() >= 2 {
                return Err("cue exceeds two 42-character lines; lower --max-words".into());
            }
            lines.push(word.text.clone());
        } else {
            if extra != 0 {
                current.push(' ');
            }
            current.push_str(&word.text);
        }
    }
    if lines.iter().any(|s| s.chars().count() > 42) {
        return Err("word exceeds 42 characters".into());
    }
    output.push_str(&format!(
        "{}\n{} --> {}\n{}\n\n",
        index,
        timestamp(start),
        timestamp(end),
        lines.join("\n")
    ));
    Ok(())
}

pub fn run(args: SpeechCaptions) -> Result<Value, Box<dyn Error>> {
    if !(1..=20).contains(&args.max_words) || args.gap_ms > 10_000 {
        return Err("invalid max-words or gap-ms".into());
    }
    if matches!(args.format, OutputFormat::Words)
        && args
            .track
            .as_deref()
            .is_none_or(|track| track.trim().is_empty() || track.len() > 256)
    {
        return Err("--track is required for word cue output".into());
    }
    let receipt: Receipt =
        serde_json::from_slice(&crate::read_bounded_file(&args.receipt, 1024 * 1024)?)?;
    if receipt.sample_rate == 0
        || receipt.sample_rate > 384_000
        || receipt.cues.is_empty()
        || receipt.cues.len() > 1024
    {
        return Err("invalid speech receipt".into());
    }
    let mapping: Mapping =
        serde_json::from_slice(&crate::read_bounded_file(&args.mapping, 1024 * 1024)?)?;
    let root = args
        .mapping
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let mut paths = BTreeMap::new();
    for entry in mapping.takes {
        if !rve_scene::safe_relative_path(&entry.alignment)
            || paths.insert(entry.source.clone(), entry).is_some()
        {
            return Err("duplicate source or unsafe alignment path".into());
        }
    }
    let sources: std::collections::BTreeSet<_> =
        receipt.cues.iter().map(|t| t.source.as_str()).collect();
    if paths.len() != sources.len() || paths.keys().any(|key| !sources.contains(key.as_str())) {
        return Err("mapping must cover exactly the receipt sources".into());
    }
    let mut output = String::new();
    let mut timed_words = Vec::new();
    let mut count = 0;
    let mut preceding_ms = 0;
    let mut last_take_end = 0;
    for take in receipt.cues {
        if take.start_sample < last_take_end
            || take.end_sample <= take.start_sample
            || take.end_sample > receipt.sample_frames
        {
            return Err("invalid or overlapping receipt take intervals".into());
        }
        last_take_end = take.end_sample;
        let item = paths.get(&take.source).ok_or("missing alignment")?;
        if item
            .take_blake3
            .as_ref()
            .is_some_and(|expected| take.take_blake3.as_ref() != Some(expected))
        {
            return Err(format!(
                "recording digest differs or is unavailable for {}",
                take.source
            )
            .into());
        }
        let path = root.join(&item.alignment).canonicalize()?;
        if !path.starts_with(&root) {
            return Err("alignment resolves outside mapping directory".into());
        }
        let mut words = read_words(&path, &item.format, receipt.sample_rate)?;
        let actual = words
            .iter()
            .flat_map(|w| text_tokens(&w.text))
            .collect::<Vec<_>>();
        if actual != text_tokens(&take.text) {
            return Err(format!("aligned text differs from take {}", take.source).into());
        }
        if words.last().ok_or("missing words")?.end > take.end_sample - take.start_sample {
            return Err("word interval exceeds take length".into());
        }
        // Convert local word boundaries to the exact sample positions in the assembled master.
        if timed_words.len() + words.len() > 100_000 {
            return Err("alignment exceeds total word limit".into());
        }
        for word in &mut words {
            word.start += take.start_sample;
            word.end += take.start_sample;
            timed_words
                .push(json!({"text":word.text, "start_sample":word.start, "end_sample":word.end}));
        }
        if matches!(args.format, OutputFormat::Words) {
            count += words.len();
            continue;
        }
        let mut first = 0;
        for i in 1..=words.len() {
            let split = i == words.len()
                || i - first >= args.max_words
                || words[i - 1].text.ends_with(['.', '!', '?', '…'])
                || (words[i].start - words[i - 1].end).saturating_mul(1000)
                    >= args.gap_ms * u64::from(receipt.sample_rate);
            if split {
                count += 1;
                render_group(
                    &words[first..i],
                    receipt.sample_rate,
                    count,
                    &mut preceding_ms,
                    &mut output,
                )?;
                first = i;
            }
        }
    }
    let bytes = match args.format {
        OutputFormat::Srt => output.into_bytes(),
        OutputFormat::Words => {
            serde_json::to_vec_pretty(&json!({"version":1,"track":args.track,"cues":timed_words}))?
        }
    };
    rve_project::atomic_write_new(&args.output, &bytes)?;
    Ok(
        json!({"output":args.output,"cues":count,"sample_rate":receipt.sample_rate,"scope":"aligned word timestamps mapped to speech-assemble sample clock"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_preserves_word_boundaries() {
        assert_ne!(text_tokens("bir de"), text_tokens("birde"));
        assert_eq!(text_tokens("Duru, gel."), text_tokens("Duru , gel ."));
    }

    #[test]
    fn caption_uses_source_word_intervals() {
        let mut output = String::new();
        let mut last_end = 0;
        render_group(
            &[
                Word {
                    text: "Duru,".into(),
                    start: 21_600,
                    end: 28_800,
                },
                Word {
                    text: "gel.".into(),
                    start: 34_800,
                    end: 40_800,
                },
            ],
            24_000,
            1,
            &mut last_end,
            &mut output,
        )
        .unwrap();
        assert_eq!(output, "1\n00:00:00,900 --> 00:00:01,700\nDuru, gel.\n\n");
    }
}
