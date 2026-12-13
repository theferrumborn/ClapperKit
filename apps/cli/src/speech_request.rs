//! Build a reproducible speech request from an editable cast and script.
use clap::{Args, ValueEnum};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    path::PathBuf,
};

#[derive(Args)]
pub struct SpeechRequest {
    /// UTF-8 cast and dialogue manifest.
    pub manifest: PathBuf,
    /// Select one turn by ID. Without this option the full exchange is selected.
    #[arg(long)]
    pub turn: Option<String>,
    /// Choose a provider-specific request body.
    #[arg(long, value_enum, default_value_t = Provider::Openrouter)]
    pub provider: Provider,
    /// Select a comparison model explicitly without changing the manifest.
    #[arg(long)]
    pub model: Option<String>,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Provider {
    Openrouter,
    Elevenlabs,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    model: String,
    language: Option<String>,
    eleven_language_code: Option<String>,
    cast: Vec<Cast>,
    turns: Vec<Turn>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cast {
    id: String,
    voice: String,
    eleven_voice_id: Option<String>,
    direction: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Turn {
    id: String,
    speaker: String,
    text: String,
    direction: Option<String>,
    #[serde(default)]
    audio_tags: Vec<String>,
}

fn valid(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}

pub fn run(args: SpeechRequest) -> Result<Value, Box<dyn Error>> {
    let bytes = crate::read_bounded_file(&args.manifest, 1024 * 1024)?;
    let manifest: Manifest = serde_json::from_slice(&bytes)?;
    if manifest.version != 1
        || manifest.cast.is_empty()
        || manifest.cast.len() > 128
        || manifest.turns.is_empty()
        || manifest.turns.len() > 1024
    {
        return Err("manifest needs version 1, 1..=128 cast members and 1..=1024 turns".into());
    }
    let model = match args.provider {
        Provider::Openrouter => args.model.as_deref().unwrap_or(&manifest.model),
        // A provider change always selects a known v4 model explicitly in the request.
        Provider::Elevenlabs => args.model.as_deref().unwrap_or("eleven_v4"),
    };
    match args.provider {
        Provider::Openrouter
            if !valid(model, 256)
                || !model.starts_with("google/gemini-")
                || !model.contains("tts") =>
        {
            return Err("select an explicit Google Gemini TTS model".into());
        }
        Provider::Elevenlabs if model != "eleven_v4" => {
            return Err("ElevenLabs dialogue requires eleven_v4".into());
        }
        _ => {}
    }
    if !valid(&manifest.model, 256)
        || manifest.language.as_ref().is_some_and(|s| !valid(s, 128))
        || manifest
            .eleven_language_code
            .as_ref()
            .is_some_and(|s| s.len() != 2 || !s.bytes().all(|b| b.is_ascii_lowercase()))
    {
        return Err("invalid baseline model or language".into());
    }
    let mut cast = BTreeMap::new();
    for member in &manifest.cast {
        if !valid(&member.id, 128)
            || !valid(&member.voice, 256)
            || member
                .eleven_voice_id
                .as_ref()
                .is_some_and(|s| !valid(s, 256))
            || member.direction.as_ref().is_some_and(|s| !valid(s, 2048))
            || cast.insert(member.id.as_str(), member).is_some()
        {
            return Err("invalid or duplicate cast member".into());
        }
    }
    let mut ids = BTreeSet::new();
    for turn in &manifest.turns {
        if !valid(&turn.id, 128)
            || !ids.insert(turn.id.as_str())
            || !valid(&turn.text, 8192)
            || turn.audio_tags.len() > 8
            || turn
                .audio_tags
                .iter()
                .any(|s| !valid(s, 100) || s.contains(['[', ']']))
            || turn.direction.as_ref().is_some_and(|s| !valid(s, 2048))
            || !cast.contains_key(turn.speaker.as_str())
        {
            return Err("invalid turn, duplicate turn ID or unknown speaker".into());
        }
    }

    // Validate the entire manifest before selecting a turn for an audition.
    let turns: Vec<&Turn> = manifest
        .turns
        .iter()
        .filter(|turn| args.turn.as_ref().is_none_or(|id| *id == turn.id))
        .collect();
    if turns.is_empty() {
        return Err("selected turn was not found".into());
    }
    if matches!(args.provider, Provider::Elevenlabs) {
        let mut voices = BTreeSet::new();
        let mut inputs = Vec::new();
        for turn in &turns {
            let member = cast[turn.speaker.as_str()];
            let voice = member
                .eleven_voice_id
                .as_deref()
                .ok_or("selected speaker has no explicit eleven_voice_id")?;
            voices.insert(voice);
            let prefix = turn
                .audio_tags
                .iter()
                .map(|tag| format!("[{tag}]"))
                .collect::<Vec<_>>()
                .join(" ");
            let spoken = if prefix.is_empty() {
                turn.text.clone()
            } else {
                format!("{prefix} {}", turn.text)
            };
            inputs.push(json!({"text":spoken, "voice_id":voice}));
        }
        if voices.len() > 10 {
            return Err("ElevenLabs dialogue supports at most ten voices".into());
        }
        let mut request = json!({"model_id":model, "inputs":inputs});
        if let Some(language) = &manifest.eleven_language_code {
            request["language_code"] = json!(language);
        }
        return Ok(request);
    }
    let voices: BTreeSet<&str> = turns
        .iter()
        .map(|turn| cast[turn.speaker.as_str()].voice.as_str())
        .collect();
    if voices.len() > 2 {
        return Err("Gemini multi-speaker requests support at most two distinct voices".into());
    }
    let to_input = |turn: &Turn| {
        let member = cast[turn.speaker.as_str()];
        let mut notes = Vec::new();
        if let Some(language) = &manifest.language {
            notes.push(format!("Language: {language}."));
        }
        if let Some(direction) = &member.direction {
            notes.push(direction.clone());
        }
        if let Some(direction) = &turn.direction {
            notes.push(direction.clone());
        }
        let mut value = json!({"text":turn.text, "voice":member.voice});
        if !notes.is_empty() {
            value["instructions"] = json!(notes.join(" "));
        }
        value
    };
    if turns.len() == 1 {
        let turn = to_input(turns[0]);
        let mut request = json!({
            "model":model, "response_format":"pcm",
            "input":turn["text"], "voice":turn["voice"]
        });
        if let Some(instructions) = turn.get("instructions") {
            request["instructions"] = instructions.clone();
        }
        Ok(request)
    } else {
        Ok(json!({
            "model":model, "response_format":"pcm",
            "input":turns.into_iter().map(to_input).collect::<Vec<_>>()
        }))
    }
}
