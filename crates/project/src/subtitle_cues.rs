//! Import explicitly authored SRT intervals onto a scene's root sample clock.
use crate::{Project, ProjectError, validate};
use rve_scene::{AudioWordCue, Scene};

const MAX_SRT_BYTES: usize = 1_048_576;
const MAX_CUES: usize = 100_000;

fn invalid(message: &str) -> ProjectError {
    ProjectError::Invalid(message.into())
}

fn shift_boundary(value: u64, offset: i64) -> Result<u64, ProjectError> {
    // Negative or overflowing positions are errors, not clipped cues.
    value
        .checked_add_signed(offset)
        .ok_or_else(|| invalid("subtitle offset moves a cue outside the sample clock"))
}

fn milliseconds(value: &str) -> Result<u64, ProjectError> {
    let (clock, millis) = value
        .split_once(',')
        .ok_or_else(|| invalid("SRT timestamp needs comma milliseconds"))?;
    let mut parts = clock.split(':');
    let (Some(hours), Some(minutes), Some(seconds), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(invalid("SRT timestamp needs hours:minutes:seconds"));
    };
    if hours.len() < 2
        || minutes.len() != 2
        || seconds.len() != 2
        || millis.len() != 3
        || ![hours, minutes, seconds, millis]
            .iter()
            .all(|p| p.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(invalid("invalid SRT timestamp digits"));
    }
    let parse = |p: &str| {
        p.parse::<u64>()
            .map_err(|_| invalid("SRT timestamp overflow"))
    };
    let (hours, minutes, seconds, millis) = (
        parse(hours)?,
        parse(minutes)?,
        parse(seconds)?,
        parse(millis)?,
    );
    if minutes >= 60 || seconds >= 60 {
        return Err(invalid("SRT timestamp minute/second outside range"));
    }
    hours
        .checked_mul(3600)
        .and_then(|x| x.checked_add(minutes * 60 + seconds))
        .and_then(|x| x.checked_mul(1000))
        .and_then(|x| x.checked_add(millis))
        .ok_or_else(|| invalid("SRT timestamp overflow"))
}

/// Parse strict plain-text SRT blocks; each subtitle block remains one cue.
pub fn parse_srt_cues(bytes: &[u8], sample_rate: u32) -> Result<Vec<AudioWordCue>, ProjectError> {
    // Report the actual rejected bound so callers can correct the right input.
    if bytes.len() > MAX_SRT_BYTES {
        return Err(invalid("SRT input exceeds its 1 MiB byte limit"));
    }
    if !(1..=384_000).contains(&sample_rate) {
        return Err(invalid("SRT sample rate must be between 1 and 384000 Hz"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("SRT must be UTF-8"))?;
    let text = text
        .strip_prefix('\u{feff}')
        .unwrap_or(text)
        .replace("\r\n", "\n");
    if text.contains('\r') || text.contains('\0') {
        return Err(invalid("SRT contains an unsupported control character"));
    }
    let mut cues = Vec::new();
    let mut previous_end_ms = 0;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if line.trim().is_empty() {
            continue;
        }
        let index = line
            .parse::<usize>()
            .map_err(|_| invalid("SRT block index must be numeric"))?;
        if index != cues.len() + 1 || cues.len() >= MAX_CUES {
            return Err(invalid(
                "SRT block indices must start at one and increase without gaps",
            ));
        }
        let timing = lines
            .next()
            .ok_or_else(|| invalid("missing SRT timing line"))?;
        let (start, end) = timing
            .split_once(" --> ")
            .ok_or_else(|| invalid("invalid SRT timing line"))?;
        let (start, end) = (milliseconds(start)?, milliseconds(end)?);
        if start >= end || start < previous_end_ms {
            return Err(invalid("SRT intervals must be positive and nonoverlapping"));
        }
        // Ceiling maps each millisecond boundary to the first output sample that is not early.
        let sample = |ms: u64| -> Result<u64, ProjectError> {
            u64::try_from((u128::from(ms) * u128::from(sample_rate)).div_ceil(1000))
                .map_err(|_| invalid("SRT sample boundary overflow"))
        };
        let mut content = String::new();
        while let Some(next) = lines.peek() {
            if next.trim().is_empty() {
                break;
            }
            if !content.is_empty() {
                content.push('\n');
            }
            content.push_str(lines.next().unwrap());
            if content.len() > 1024 {
                return Err(invalid("SRT subtitle text exceeds cue limit"));
            }
        }
        if content.trim().is_empty() {
            return Err(invalid("SRT block has no subtitle text"));
        }
        let (start_sample, end_sample) = (sample(start)?, sample(end)?);
        if start_sample >= end_sample
            || cues
                .last()
                .is_some_and(|cue: &AudioWordCue| cue.end_sample > start_sample)
        {
            return Err(invalid(
                "SRT intervals overlap or collapse on the sample clock",
            ));
        }
        cues.push(AudioWordCue {
            text: content,
            start_sample,
            end_sample,
        });
        previous_end_ms = end;
    }
    if cues.is_empty() {
        return Err(invalid("SRT contains no subtitle blocks"));
    }
    Ok(cues)
}

/// Append SRT cues without changing existing cue indices or modifying the project.
pub fn prepare_subtitle_cues(project: &Project, bytes: &[u8]) -> Result<Scene, ProjectError> {
    prepare_subtitle_cues_with_offset(project, bytes, 0)
}

/// Append authored cues after shifting their boundaries by exact output samples.
pub fn prepare_subtitle_cues_with_offset(
    project: &Project,
    bytes: &[u8],
    offset_samples: i64,
) -> Result<Scene, ProjectError> {
    let audio = project
        .scene
        .audio
        .as_ref()
        .ok_or_else(|| invalid("scene has no root audio timeline"))?;
    let mut cues = parse_srt_cues(bytes, audio.sample_rate)?;
    // Translate only after SRT-to-sample rounding, with no silent clipping.
    for cue in &mut cues {
        cue.start_sample = shift_boundary(cue.start_sample, offset_samples)?;
        cue.end_sample = shift_boundary(cue.end_sample, offset_samples)?;
    }
    if audio
        .word_cues
        .last()
        .is_some_and(|last| last.end_sample > cues[0].start_sample)
    {
        return Err(invalid(
            "imported subtitles must follow existing word cues without overlap",
        ));
    }
    let mut scene = project.scene.clone();
    // Preserve prior indices used by authored rig and karaoke bindings.
    scene.audio.as_mut().unwrap().word_cues.extend(cues);
    validate(&scene)?;
    Ok(scene)
}

/// Subtitle text formats written by [`export_subtitle_cues`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitleFormat {
    Srt,
    Vtt,
}

/// Write the root audio word cues as SRT or WebVTT text.
///
/// Boundaries floor to milliseconds, which returns the authored values for cues imported by
/// [`parse_srt_cues`] at sample rates of 1 kHz and above.
pub fn export_subtitle_cues(scene: &Scene, format: SubtitleFormat) -> Result<String, ProjectError> {
    let audio = scene
        .audio
        .as_ref()
        .ok_or_else(|| invalid("scene has no root audio timeline"))?;
    if audio.word_cues.is_empty() {
        return Err(invalid("scene has no word cues to export"));
    }
    let separator = if format == SubtitleFormat::Srt {
        ','
    } else {
        '.'
    };
    let millis = |sample: u64| u128::from(sample) * 1000 / u128::from(audio.sample_rate.max(1));
    let stamp = |ms: u128| {
        format!(
            "{:02}:{:02}:{:02}{separator}{:03}",
            ms / 3_600_000,
            ms / 60_000 % 60,
            ms / 1000 % 60,
            ms % 1000
        )
    };
    let mut out = String::new();
    if format == SubtitleFormat::Vtt {
        out.push_str("WEBVTT\n\n");
    }
    for (index, cue) in audio.word_cues.iter().enumerate() {
        // A blank line ends a block and `-->` starts a timing line in both formats.
        // `split` (not `lines`) so a trailing newline counts; a bare CR also ends a VTT line.
        if cue.text.contains('\r')
            || cue.text.split('\n').any(|line| line.trim().is_empty())
            || cue.text.contains("-->")
        {
            return Err(invalid(
                "a word cue's text cannot be written as a subtitle block",
            ));
        }
        let start = millis(cue.start_sample);
        let end = millis(cue.end_sample);
        // Extending a collapsed cue would silently change its timing and could overlap the next.
        if end <= start {
            return Err(invalid(&format!(
                "subtitle cue {} (samples {}..{}) has no duration after conversion to milliseconds",
                index + 1,
                cue.start_sample,
                cue.end_sample
            )));
        }
        if format == SubtitleFormat::Srt {
            out.push_str(&format!("{}\n", index + 1));
        }
        out.push_str(&format!(
            "{} --> {}\n{}\n\n",
            stamp(start),
            stamp(end),
            cue.text
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod offset_tests {
    use super::shift_boundary;

    #[test]
    fn offset_clock_boundaries_do_not_wrap_or_clip() {
        assert_eq!(shift_boundary(5, -5).unwrap(), 0);
        assert!(shift_boundary(0, -1).is_err());
        assert!(shift_boundary(u64::MAX, 1).is_err());
        assert!(shift_boundary(0, i64::MIN).is_err());
    }
}
