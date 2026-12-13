//! Sequential scene-independent audio scheduling with source-domain trim/loop and bounded DSP.
use crate::{
    AudioError, AudioFormat, AudioLimits, AudioSource, ChannelMap, Fade, MixInput, PcmBlock,
    ResampledSource, Rounding, SampleClock, TransitionFade, WavSource,
};
use rve_core::FrameRate;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Seek, SeekFrom},
    sync::Arc,
};

pub trait AudioReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> AudioReadSeek for T {}
pub type TimelineReader = Box<dyn AudioReadSeek>;
#[derive(Clone)]
pub struct TimelineAsset {
    // The provider owns immutable admitted bytes and must return a fresh independent logical cursor.
    factory: Arc<dyn Fn() -> Result<TimelineReader, AudioError> + Send + Sync>,
    // Opt-in is carried with the captured asset, not inferred from the file extension.
    allow_rf64: bool,
}
impl TimelineAsset {
    pub fn new(
        factory: impl Fn() -> Result<TimelineReader, AudioError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            factory: Arc::new(factory),
            allow_rf64: false,
        }
    }
    /// Permit the bounded PCM16 RF64 subset for this explicitly admitted asset.
    pub fn new_with_rf64(
        factory: impl Fn() -> Result<TimelineReader, AudioError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            factory: Arc::new(factory),
            allow_rf64: true,
        }
    }
    pub fn open_reader(&self) -> Result<TimelineReader, AudioError> {
        (self.factory)()
    }
    fn open_wav(
        &self,
        reader: TimelineReader,
        limits: &AudioLimits,
    ) -> Result<WavSource<TimelineReader>, AudioError> {
        if self.allow_rf64 {
            WavSource::new_with_rf64(reader, limits)
        } else {
            WavSource::new(reader, limits)
        }
    }
}
#[derive(Debug, Clone)]
pub struct TimelineTrack {
    pub id: String,
    pub asset: String,
    pub start_sample: u64,
    pub end_sample: u64,
    pub source_start_sample: u64,
    pub source_end_sample: Option<u64>,
    /// Positive source playback speed; the source and output sample formats stay unchanged.
    pub playback_rate: FrameRate,
    pub transition: Option<TransitionFade>,
    pub gain: f32,
    pub channel_map: ChannelMap,
    pub fade_in_samples: u64,
    pub fade_out_samples: u64,
    pub looped: bool,
}
#[derive(Debug, Clone)]
pub struct TimelinePlan {
    pub format: AudioFormat,
    pub total_samples: u64,
    pub tracks: Vec<TimelineTrack>,
}
impl TimelinePlan {
    pub fn for_scene(
        format: AudioFormat,
        fps: FrameRate,
        duration_frames: u64,
        tracks: Vec<TimelineTrack>,
    ) -> Result<Self, AudioError> {
        let total_samples = SampleClock::new(format.sample_rate)?.frame_to_sample(
            fps,
            duration_frames,
            Rounding::Floor,
        )?;
        Ok(Self {
            format,
            total_samples,
            tracks,
        })
    }
}
#[derive(Debug, Clone)]
pub struct TimelineLimits {
    pub audio: AudioLimits,
    pub max_assets: usize,
    pub max_tracks: usize,
    pub max_active_tracks: usize,
    pub max_total_input_bytes: u64,
}
impl Default for TimelineLimits {
    fn default() -> Self {
        Self {
            audio: AudioLimits::default(),
            max_assets: 32,
            max_tracks: 64,
            max_active_tracks: 16,
            max_total_input_bytes: 16 * 1024 * 1024 * 1024,
        }
    }
}
#[derive(Clone)]
struct AdmittedAsset {
    input: TimelineAsset,
    format: AudioFormat,
    total: u64,
    bytes: u64,
    #[cfg(feature = "decode")]
    compressed: bool,
}

// Replaying from a fresh immutable input preserves exact sample positions without codec seek guesses.
enum SeekableSource {
    Wav(WavSource<TimelineReader>),
    #[cfg(feature = "decode")]
    Compressed {
        input: TimelineAsset,
        decoder: crate::SymphoniaSource,
        format: AudioFormat,
        bytes: u64,
        position: u64,
        limits: AudioLimits,
    },
}
impl SeekableSource {
    fn seek_sample(
        &mut self,
        position: u64,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(), AudioError> {
        if cancelled() {
            return Err(AudioError::Cancelled);
        }
        match self {
            Self::Wav(source) => source.seek_sample(position),
            #[cfg(feature = "decode")]
            Self::Compressed {
                input,
                decoder,
                format,
                bytes,
                position: current,
                limits,
            } => {
                if position < *current {
                    let mut reader = input.open_reader()?;
                    if reader.seek(SeekFrom::End(0))? != *bytes {
                        return Err(AudioError::Invalid(
                            "audio snapshot byte length changed".into(),
                        ));
                    }
                    *decoder = crate::SymphoniaSource::open_reader(reader, limits)?;
                    if decoder.format() != *format {
                        return Err(AudioError::Invalid("audio snapshot format changed".into()));
                    }
                    *current = 0;
                }
                while *current < position {
                    let count = (position - *current).min(limits.max_block_frames as u64) as usize;
                    let block = decoder
                        .read_block_cancellable(count, cancelled)?
                        .ok_or_else(|| {
                            AudioError::Invalid("audio ended before source trim".into())
                        })?;
                    *current = current
                        .checked_add(block.frames() as u64)
                        .ok_or(AudioError::Overflow)?;
                }
                Ok(())
            }
        }
    }
}
impl AudioSource for SeekableSource {
    fn format(&self) -> AudioFormat {
        match self {
            Self::Wav(source) => source.format(),
            #[cfg(feature = "decode")]
            Self::Compressed { format, .. } => *format,
        }
    }
    fn read_block(&mut self, max_frames: usize) -> Result<Option<PcmBlock>, AudioError> {
        self.read_block_cancellable(max_frames, &mut || false)
    }
    fn read_block_cancellable(
        &mut self,
        max_frames: usize,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Option<PcmBlock>, AudioError> {
        if cancelled() {
            return Err(AudioError::Cancelled);
        }
        match self {
            Self::Wav(source) => source.read_block_cancellable(max_frames, cancelled),
            #[cfg(feature = "decode")]
            Self::Compressed {
                decoder, position, ..
            } => {
                let block = decoder.read_block_cancellable(max_frames, cancelled)?;
                if let Some(block) = &block {
                    *position = position
                        .checked_add(block.frames() as u64)
                        .ok_or(AudioError::Overflow)?;
                }
                Ok(block)
            }
        }
    }
}
struct ActiveTrack {
    source: Box<dyn AudioSource + Send>,
    next: u64,
    exhausted: bool,
}
pub struct TimelineSource {
    plan: TimelinePlan,
    assets: BTreeMap<String, AdmittedAsset>,
    active: Vec<Option<ActiveTrack>>,
    next: u64,
    limits: TimelineLimits,
    failed: bool,
}
impl TimelineSource {
    pub fn new(
        plan: TimelinePlan,
        inputs: BTreeMap<String, TimelineAsset>,
        limits: &TimelineLimits,
    ) -> Result<Self, AudioError> {
        Self::new_cancellable(plan, inputs, limits, || false)
    }
    pub fn new_cancellable(
        plan: TimelinePlan,
        inputs: BTreeMap<String, TimelineAsset>,
        limits: &TimelineLimits,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Self, AudioError> {
        if cancelled() {
            return Err(AudioError::Cancelled);
        }
        plan.format.validate(&limits.audio)?;
        if !matches!(plan.format.channels, 1 | 2) || plan.total_samples == 0 {
            return Err(AudioError::Invalid(
                "timeline requires mono/stereo and a nonempty sample interval".into(),
            ));
        }
        if inputs.len() > limits.max_assets || plan.tracks.len() > limits.max_tracks {
            return Err(AudioError::Limit(
                "timeline asset/track count exceeded".into(),
            ));
        }
        let mut assets = BTreeMap::new();
        let mut aggregate = 0u64;
        for (id, input) in inputs {
            if cancelled() {
                return Err(AudioError::Cancelled);
            }
            validate_id(&id)?;
            let mut reader = input.open_reader()?;
            let bytes = reader.seek(SeekFrom::End(0))?;
            reader.seek(SeekFrom::Start(0))?;
            aggregate = aggregate.checked_add(bytes).ok_or(AudioError::Overflow)?;
            if aggregate > limits.max_total_input_bytes {
                return Err(AudioError::Limit(
                    "timeline aggregate input byte budget exceeded".into(),
                ));
            }
            #[cfg(feature = "decode")]
            let (format, total, compressed) = {
                let mut signature = [0u8; 12];
                if bytes >= 12 {
                    reader.read_exact(&mut signature)?;
                }
                reader.seek(SeekFrom::Start(0))?;
                if (&signature[..4] == b"RIFF" || (input.allow_rf64 && &signature[..4] == b"RF64"))
                    && &signature[8..] == b"WAVE"
                {
                    let source = input.open_wav(reader, &limits.audio)?;
                    (source.format(), source.total_samples(), false)
                } else {
                    let mut source = crate::SymphoniaSource::open_reader(reader, &limits.audio)?;
                    let format = source.format();
                    let mut total = 0u64;
                    // Determine actual decoded length rather than trusting estimated compressed duration.
                    loop {
                        if cancelled() {
                            return Err(AudioError::Cancelled);
                        }
                        let Some(block) = source.read_block_cancellable(
                            limits.audio.max_block_frames,
                            &mut cancelled,
                        )?
                        else {
                            break;
                        };
                        total = total
                            .checked_add(block.frames() as u64)
                            .ok_or(AudioError::Overflow)?;
                    }
                    (format, total, true)
                }
            };
            #[cfg(not(feature = "decode"))]
            let (format, total) = {
                let source = input.open_wav(reader, &limits.audio)?;
                (source.format(), source.total_samples())
            };
            assets.insert(
                id,
                AdmittedAsset {
                    input,
                    format,
                    total,
                    bytes,
                    #[cfg(feature = "decode")]
                    compressed,
                },
            );
        }
        let mut ids = BTreeSet::new();
        let mut events = Vec::new();
        for track in &plan.tracks {
            validate_id(&track.id)?;
            if !ids.insert(&track.id) {
                return Err(AudioError::Invalid("duplicate audio track ID".into()));
            }
            let asset = assets.get(&track.asset).ok_or_else(|| {
                AudioError::Invalid(format!("unknown audio asset {}", track.asset))
            })?;
            let end = track.source_end_sample.unwrap_or(asset.total);
            if track.start_sample >= track.end_sample
                || track.end_sample > plan.total_samples
                || track.source_start_sample >= end
                || end > asset.total
                || !track.gain.is_finite()
                || track.gain.abs() > 16.0
            {
                return Err(AudioError::Invalid(format!(
                    "invalid audio interval/source trim/gain for {}",
                    track.id
                )));
            }
            track
                .channel_map
                .validate(asset.format.channels, plan.format.channels)?;
            track_fade(track).validate()?;
            if let Some(transition) = track.transition {
                transition.validate()?;
            }
            track
                .playback_rate
                .validate()
                .map_err(|error| AudioError::Invalid(error.to_string()))?;
            if asset.format.sample_rate != plan.format.sample_rate
                || track.playback_rate.numerator != track.playback_rate.denominator
            {
                crate::BlockResampler::validate_configuration_with_playback_rate(
                    asset.format,
                    plan.format.sample_rate,
                    track.playback_rate,
                    1024.min(limits.audio.max_block_frames),
                    &limits.audio,
                )?;
            }
            // Validate seek support before publishing a plan; padded PCM must never silently mis-seek.
            #[cfg(feature = "decode")]
            if !asset.compressed {
                let mut source = asset
                    .input
                    .open_wav(asset.input.open_reader()?, &limits.audio)?;
                source.seek_sample(track.source_start_sample)?;
            }
            #[cfg(not(feature = "decode"))]
            {
                let mut source = asset
                    .input
                    .open_wav(asset.input.open_reader()?, &limits.audio)?;
                source.seek_sample(track.source_start_sample)?;
            }
            events.push((track.start_sample, 1i32));
            events.push((track.end_sample, -1));
        }
        events.sort_unstable();
        let mut active = 0usize;
        for (_, delta) in events {
            if delta < 0 {
                active -= 1;
            } else {
                active = active.checked_add(1).ok_or(AudioError::Overflow)?;
                if active > limits.max_active_tracks || active > 256 {
                    return Err(AudioError::Limit(
                        "simultaneous audio track budget exceeded".into(),
                    ));
                }
            }
        }
        let active = (0..plan.tracks.len()).map(|_| None).collect();
        Ok(Self {
            plan,
            assets,
            active,
            next: 0,
            limits: limits.clone(),
            failed: false,
        })
    }
    pub fn total_samples(&self) -> u64 {
        self.plan.total_samples
    }
    pub fn position(&self) -> u64 {
        self.next
    }
    /// Project source-domain word metadata through an admitted track's trim,
    /// loop and resampling clock into absolute output sample intervals.
    ///
    /// Both boundaries use exact ceiling and are clipped to the track window
    /// and the nearest-rounded finite source output length (before EOF padding).
    /// Words cut by a trim retain their text; intervals shorter than one output
    /// sample can collapse and are omitted. This maps authored metadata, not FIR
    /// transient arrival, speech recognition or a promise of audible word onset.
    /// Candidate cue visits (including collapsed intervals) and cumulative UTF-8
    /// bytes are bounded by the admitted audio limits. This operation does not
    /// advance playback or reopen the source; unknown track IDs are errors.
    pub fn map_word_cues(
        &self,
        track_id: &str,
        source_cues: &[crate::WordCue],
    ) -> Result<Vec<crate::WordCue>, AudioError> {
        let track = self
            .plan
            .tracks
            .iter()
            .find(|track| track.id == track_id)
            .ok_or_else(|| AudioError::Invalid("cue projection track not found".into()))?;
        let asset = &self.assets[&track.asset];
        crate::cue_map::map_track_cues(
            track,
            asset.format.sample_rate,
            asset.total,
            self.plan.format.sample_rate,
            source_cues,
            &self.limits.audio,
        )
    }
    fn activate(
        &self,
        index: usize,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ActiveTrack, AudioError> {
        if cancelled() {
            return Err(AudioError::Cancelled);
        }
        let track = &self.plan.tracks[index];
        let admitted = &self.assets[&track.asset];
        let mut reader = admitted.input.open_reader()?;
        if reader.seek(SeekFrom::End(0))? != admitted.bytes {
            return Err(AudioError::Invalid(
                "audio snapshot byte length changed".into(),
            ));
        }
        reader.seek(SeekFrom::Start(0))?;
        #[cfg(feature = "decode")]
        let source = if admitted.compressed {
            let decoder = crate::SymphoniaSource::open_reader(reader, &self.limits.audio)?;
            if decoder.format() != admitted.format {
                return Err(AudioError::Invalid("audio snapshot format changed".into()));
            }
            SeekableSource::Compressed {
                input: admitted.input.clone(),
                decoder,
                format: admitted.format,
                bytes: admitted.bytes,
                position: 0,
                limits: self.limits.audio.clone(),
            }
        } else {
            let source = admitted.input.open_wav(reader, &self.limits.audio)?;
            if source.format() != admitted.format || source.total_samples() != admitted.total {
                return Err(AudioError::Invalid(
                    "audio snapshot format/length changed".into(),
                ));
            }
            SeekableSource::Wav(source)
        };
        #[cfg(not(feature = "decode"))]
        let source = {
            let source = admitted.input.open_wav(reader, &self.limits.audio)?;
            if source.format() != admitted.format || source.total_samples() != admitted.total {
                return Err(AudioError::Invalid(
                    "audio snapshot format/length changed".into(),
                ));
            }
            SeekableSource::Wav(source)
        };
        let trimmed = TrimLoopSource::new(
            source,
            track.source_start_sample,
            track.source_end_sample.unwrap_or(admitted.total),
            track.looped,
            &self.limits.audio,
            cancelled,
        )?;
        let source: Box<dyn AudioSource + Send> = if admitted.format.sample_rate
            == self.plan.format.sample_rate
            && track.playback_rate.numerator == track.playback_rate.denominator
        {
            Box::new(trimmed)
        } else {
            Box::new(ResampledSource::new_with_playback_rate(
                trimmed,
                self.plan.format.sample_rate,
                track.playback_rate,
                1024.min(self.limits.audio.max_block_frames),
                &self.limits.audio,
            )?)
        };
        Ok(ActiveTrack {
            source,
            next: 0,
            exhausted: false,
        })
    }
    fn read_inner(
        &mut self,
        max_frames: usize,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Option<PcmBlock>, AudioError> {
        if cancelled() {
            return Err(AudioError::Cancelled);
        }
        if max_frames == 0 || max_frames > self.limits.audio.max_block_frames {
            return Err(AudioError::Limit(
                "timeline block frame budget invalid".into(),
            ));
        }
        if self.next == self.plan.total_samples {
            return Ok(None);
        }
        let requested = (self.plan.total_samples - self.next).min(max_frames as u64) as usize;
        let mut end = self
            .next
            .checked_add(requested as u64)
            .ok_or(AudioError::Overflow)?;
        // A short block at every event boundary keeps simultaneously retained DSP/PCM within
        // the active-track budget, even when one caller pull spans many disjoint short tracks.
        for track in &self.plan.tracks {
            for boundary in [track.start_sample, track.end_sample] {
                if boundary > self.next && boundary < end {
                    end = boundary;
                }
            }
        }
        let frames = usize::try_from(end - self.next).map_err(|_| AudioError::Overflow)?;
        let mut buffers = Vec::new();
        for index in 0..self.plan.tracks.len() {
            let track = &self.plan.tracks[index];
            if track.start_sample >= end || track.end_sample <= self.next {
                continue;
            }
            if self.active[index].is_none() {
                self.active[index] = Some(self.activate(index, cancelled)?);
            }
            let track = &self.plan.tracks[index];
            let active = self.active[index]
                .as_mut()
                .ok_or_else(|| AudioError::Invalid("missing active audio track".into()))?;
            let format = AudioFormat {
                sample_rate: self.plan.format.sample_rate,
                channels: self.assets[&track.asset].format.channels,
            };
            let channels = usize::from(format.channels);
            let mut samples = vec![0.0; frames.checked_mul(channels).ok_or(AudioError::Overflow)?];
            let first = track.start_sample.max(self.next);
            let last = track.end_sample.min(end);
            let mut filled = 0usize;
            let needed = (last - first) as usize;
            if active.next != first - track.start_sample {
                return Err(AudioError::Invalid(
                    "track sample cursor diverged from timeline".into(),
                ));
            }
            while filled < needed && !active.exhausted {
                if active.source.format() != format {
                    return Err(AudioError::Invalid(
                        "audio source changed pinned format".into(),
                    ));
                }
                let Some(block) = active
                    .source
                    .read_block_cancellable(needed - filled, cancelled)?
                else {
                    active.exhausted = true;
                    break;
                };
                block.validate(&self.limits.audio)?;
                if block.format != format
                    || block.start_sample != active.next + filled as u64
                    || block.frames() == 0
                    || block.frames() > needed - filled
                {
                    return Err(AudioError::Invalid(
                        "audio source returned invalid scheduled block".into(),
                    ));
                }
                let offset = usize::try_from(first - self.next)
                    .map_err(|_| AudioError::Overflow)?
                    .checked_add(filled)
                    .and_then(|value| value.checked_mul(channels))
                    .ok_or(AudioError::Overflow)?;
                samples[offset..offset + block.samples.len()].copy_from_slice(&block.samples);
                filled += block.frames();
            }
            active.next = active
                .next
                .checked_add(needed as u64)
                .ok_or(AudioError::Overflow)?;
            buffers.push((
                index,
                PcmBlock::new(self.next, format, samples, &self.limits.audio)?,
            ));
        }
        let inputs: Vec<_> = buffers
            .iter()
            .map(|(index, block)| {
                let track = &self.plan.tracks[*index];
                MixInput {
                    block,
                    gain: track.gain,
                    fade: track_fade(track),
                    channel_map: &track.channel_map,
                }
            })
            .collect();
        let transitions = buffers
            .iter()
            .any(|(index, _)| self.plan.tracks[*index].transition.is_some())
            .then(|| {
                buffers
                    .iter()
                    .map(|(index, _)| self.plan.tracks[*index].transition)
                    .collect::<Vec<_>>()
            });
        let mixed = crate::mix::mix_block_with_transitions(
            self.plan.format,
            self.next,
            frames,
            &inputs,
            transitions.as_deref(),
            &self.limits.audio,
        )?;
        self.next = end;
        for (index, _) in buffers {
            if self.plan.tracks[index].end_sample <= end {
                self.active[index] = None;
            }
        }
        Ok(Some(mixed))
    }
}
impl AudioSource for TimelineSource {
    fn format(&self) -> AudioFormat {
        self.plan.format
    }
    fn read_block(&mut self, max_frames: usize) -> Result<Option<PcmBlock>, AudioError> {
        self.read_block_cancellable(max_frames, &mut || false)
    }
    fn read_block_cancellable(
        &mut self,
        max_frames: usize,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Option<PcmBlock>, AudioError> {
        if self.failed {
            return Err(AudioError::Invalid(
                "timeline source cannot resume after failure".into(),
            ));
        }
        // Reader and cancellation callbacks can unwind after a track has advanced.
        // Keep the timeline terminal until the entire pull completes successfully.
        self.failed = true;
        let result = self.read_inner(max_frames, cancelled);
        self.failed = result.is_err();
        result
    }
}
fn validate_id(id: &str) -> Result<(), AudioError> {
    if id.trim().is_empty() || id.len() > 128 || id.contains('\0') {
        return Err(AudioError::Invalid(
            "audio IDs must be nonblank and at most128UTF-8 bytes".into(),
        ));
    }
    Ok(())
}
fn track_fade(track: &TimelineTrack) -> Fade {
    Fade {
        start_sample: track.start_sample,
        end_sample: track.end_sample,
        fade_in_samples: track.fade_in_samples,
        fade_out_samples: track.fade_out_samples,
    }
}

struct TrimLoopSource {
    source: SeekableSource,
    start: u64,
    end: u64,
    looped: bool,
    next: u64,
    source_next: u64,
    cache: Option<Vec<f32>>,
    limits: AudioLimits,
}
impl TrimLoopSource {
    fn new(
        mut source: SeekableSource,
        start: u64,
        end: u64,
        looped: bool,
        limits: &AudioLimits,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Self, AudioError> {
        source.seek_sample(start, cancelled)?;
        // Cache only a short repeated source period, never a duration-sized track buffer.
        let cache = if looped && end - start <= limits.max_block_frames as u64 {
            let frames = (end - start) as usize;
            let mut samples = Vec::with_capacity(
                frames
                    .checked_mul(usize::from(source.format().channels))
                    .ok_or(AudioError::Overflow)?,
            );
            while samples.len() / usize::from(source.format().channels) < frames {
                let block = source
                    .read_block_cancellable(
                        frames - samples.len() / usize::from(source.format().channels),
                        cancelled,
                    )?
                    .ok_or_else(|| AudioError::Invalid("source trim ended unexpectedly".into()))?;
                samples.extend_from_slice(&block.samples);
            }
            Some(samples)
        } else {
            None
        };
        Ok(Self {
            source,
            start,
            end,
            looped,
            next: 0,
            source_next: start,
            cache,
            limits: limits.clone(),
        })
    }
}
impl AudioSource for TrimLoopSource {
    fn format(&self) -> AudioFormat {
        self.source.format()
    }
    fn read_block(&mut self, max_frames: usize) -> Result<Option<PcmBlock>, AudioError> {
        self.read_block_cancellable(max_frames, &mut || false)
    }
    fn read_block_cancellable(
        &mut self,
        max_frames: usize,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Option<PcmBlock>, AudioError> {
        if cancelled() {
            return Err(AudioError::Cancelled);
        }
        if max_frames == 0 || max_frames > self.limits.max_block_frames {
            return Err(AudioError::Limit("trim/loop block budget invalid".into()));
        }
        if !self.looped && self.source_next == self.end {
            return Ok(None);
        }
        let channels = usize::from(self.format().channels);
        let mut samples = Vec::with_capacity(
            max_frames
                .checked_mul(channels)
                .ok_or(AudioError::Overflow)?,
        );
        if let Some(cache) = &self.cache {
            let period = self.end - self.start;
            for frame in 0..max_frames {
                let position = self
                    .next
                    .checked_add(frame as u64)
                    .ok_or(AudioError::Overflow)?
                    % period;
                let offset = usize::try_from(position)
                    .map_err(|_| AudioError::Overflow)?
                    .checked_mul(channels)
                    .ok_or(AudioError::Overflow)?;
                samples.extend_from_slice(&cache[offset..offset + channels]);
            }
        } else {
            while samples.len() / channels < max_frames {
                if self.source_next == self.end {
                    if !self.looped {
                        break;
                    }
                    self.source.seek_sample(self.start, cancelled)?;
                    self.source_next = self.start;
                }
                let count = (self.end - self.source_next)
                    .min((max_frames - samples.len() / channels) as u64)
                    as usize;
                let block = self
                    .source
                    .read_block_cancellable(count, cancelled)?
                    .ok_or_else(|| AudioError::Invalid("audio ended before source trim".into()))?;
                self.source_next = self
                    .source_next
                    .checked_add(block.frames() as u64)
                    .ok_or(AudioError::Overflow)?;
                samples.extend_from_slice(&block.samples);
            }
        }
        let block = PcmBlock::new(self.next, self.format(), samples, &self.limits)?;
        self.next = self
            .next
            .checked_add(block.frames() as u64)
            .ok_or(AudioError::Overflow)?;
        Ok(Some(block))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    fn asset(rate: u32, channels: u16, samples: &[f32]) -> TimelineAsset {
        let mut cursor = Cursor::new(Vec::new());
        let mut writer = hound::WavWriter::new(
            &mut cursor,
            hound::WavSpec {
                channels,
                sample_rate: rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )
        .unwrap();
        for sample in samples {
            writer.write_sample(*sample).unwrap();
        }
        writer.finalize().unwrap();
        let bytes: Arc<[u8]> = cursor.into_inner().into();
        TimelineAsset::new(move || Ok(Box::new(Cursor::new(bytes.clone()))))
    }
    fn track(
        id: &str,
        asset: &str,
        start: u64,
        end: u64,
        inputs: u16,
        outputs: u16,
    ) -> TimelineTrack {
        TimelineTrack {
            id: id.into(),
            asset: asset.into(),
            start_sample: start,
            end_sample: end,
            source_start_sample: 0,
            source_end_sample: None,
            playback_rate: FrameRate {
                numerator: 1,
                denominator: 1,
            },
            transition: None,
            gain: 1.0,
            channel_map: ChannelMap {
                weights: (0..outputs)
                    .map(|_| vec![1.0; usize::from(inputs)])
                    .collect(),
            },
            fade_in_samples: 0,
            fade_out_samples: 0,
            looped: false,
        }
    }
    fn collect(
        plan: TimelinePlan,
        assets: BTreeMap<String, TimelineAsset>,
        pull: usize,
    ) -> Vec<f32> {
        let mut source = TimelineSource::new(plan, assets, &Default::default()).unwrap();
        let mut output = Vec::new();
        let mut next = 0;
        while let Some(block) = source.read_block(pull).unwrap() {
            assert_eq!(block.start_sample, next);
            next += block.frames() as u64;
            output.extend_from_slice(&block.samples);
        }
        assert_eq!(next, source.total_samples());
        output
    }

    #[test]
    fn speed_adjusted_trimmed_loop_is_pull_independent_and_tracks_source_phase() {
        let samples: Vec<f32> = (0..9_600)
            .map(|n| (std::f64::consts::TAU * 440.0 * f64::from(n) / 48_000.0).sin() as f32)
            .collect();
        let mut track = track("music", "source", 7, 7207, 1, 1);
        track.source_start_sample = 2400;
        track.source_end_sample = Some(7200);
        track.looped = true;
        track.playback_rate = FrameRate::new(2, 1).unwrap();
        let plan = TimelinePlan {
            format: AudioFormat {
                sample_rate: 48_000,
                channels: 1,
            },
            total_samples: 7210,
            tracks: vec![track],
        };
        let inputs = BTreeMap::from([("source".into(), asset(48_000, 1, &samples))]);
        let small = collect(plan.clone(), inputs.clone(), 37);
        let large = collect(plan, inputs, 4096);
        assert_eq!(small, large);
        // The trim begins on a complete cycle and 2x playback doubles the tone frequency.
        let mut error = 0.0f64;
        for n in 800..7000 {
            let expected = (std::f64::consts::TAU * 880.0 * n as f64 / 48_000.0).sin();
            error += (f64::from(small[n + 7]) - expected).powi(2);
        }
        assert!((error / 6200.0).sqrt() < 0.01);
        assert_eq!(&small[..7], &[0.0; 7]);
        assert_eq!(&small[7207..], &[0.0; 3]);
    }

    #[test]
    fn timeline_unwind_after_first_track_consumption_is_terminal() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let source_asset = asset(48_000, 1, &[0.25; 8]);
        let armed = Arc::new(AtomicBool::new(false));
        let opens = Arc::new(AtomicUsize::new(0));
        let input = TimelineAsset::new({
            let armed = armed.clone();
            let opens = opens.clone();
            move || {
                // Fail while opening the second track, after the first track was consumed.
                if armed.load(Ordering::SeqCst) && opens.fetch_add(1, Ordering::SeqCst) == 1 {
                    panic!("injected second-track open panic");
                }
                source_asset.open_reader()
            }
        });
        let plan = TimelinePlan {
            format: AudioFormat {
                sample_rate: 48_000,
                channels: 1,
            },
            total_samples: 8,
            tracks: vec![
                track("a", "source", 0, 8, 1, 1),
                track("b", "source", 0, 8, 1, 1),
            ],
        };
        let mut source = TimelineSource::new(
            plan,
            BTreeMap::from([("source".into(), input)]),
            &TimelineLimits::default(),
        )
        .unwrap();
        armed.store(true, Ordering::SeqCst);
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| source.read_block(4)));
        assert!(result.is_err());
        assert_eq!(source.position(), 0);
        assert_eq!(source.active[0].as_ref().unwrap().next, 4);
        // A caught unwind must never re-enter partially advanced track state.
        assert!(
            matches!(source.read_block(1), Err(AudioError::Invalid(message))
            if message == "timeline source cannot resume after failure")
        );
    }

    #[test]
    fn timeline_unwind_from_cancellation_callback_is_terminal() {
        let plan = TimelinePlan {
            format: AudioFormat {
                sample_rate: 48_000,
                channels: 1,
            },
            total_samples: 8,
            tracks: vec![track("a", "source", 0, 8, 1, 1)],
        };
        let mut source = TimelineSource::new(
            plan,
            BTreeMap::from([("source".into(), asset(48_000, 1, &[0.25; 8]))]),
            &TimelineLimits::default(),
        )
        .unwrap();
        assert_eq!(source.read_block(2).unwrap().unwrap().frames(), 2);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            source.read_block_cancellable(2, &mut || panic!("injected cancellation panic"))
        }));
        assert!(result.is_err());
        // Even a panic at the start of a later pull keeps the failure contract consistent.
        assert!(
            matches!(source.read_block(1), Err(AudioError::Invalid(message))
            if message == "timeline source cannot resume after failure")
        );
    }

    #[cfg(feature = "decode")]
    #[test]
    fn compressed_flac_trim_and_loop_match_wav_for_cached_and_replayed_periods() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compressed");
        let file_asset = |name: &str| {
            let data: Arc<[u8]> = std::fs::read(root.join(name)).unwrap().into();
            TimelineAsset::new(move || Ok(Box::new(Cursor::new(data.clone()))))
        };
        for (end, speed) in [(107, 1), (500, 1), (107, 2), (500, 2)] {
            let mut item = track("track", "source", 10, 1510, 2, 2);
            item.channel_map.weights = vec![vec![1.0, 0.0], vec![0.0, 1.0]];
            item.source_start_sample = 100;
            item.source_end_sample = Some(end);
            item.looped = true;
            // The compressed replay and PCM paths must also agree under retiming.
            item.playback_rate = FrameRate::new(speed, 1).unwrap();
            let plan = TimelinePlan {
                format: AudioFormat {
                    sample_rate: 48_000,
                    channels: 2,
                },
                total_samples: 1520,
                tracks: vec![item],
            };
            let limits = TimelineLimits {
                audio: AudioLimits {
                    max_block_frames: 64,
                    ..Default::default()
                },
                ..Default::default()
            };
            let render = |name| {
                let mut source = TimelineSource::new(
                    plan.clone(),
                    BTreeMap::from([("source".into(), file_asset(name))]),
                    &limits,
                )
                .unwrap();
                let mut output = Vec::new();
                while let Some(block) = source.read_block(53).unwrap() {
                    output.extend(block.samples);
                }
                output
            };
            // Both the short in-memory period and longer replay path must reproduce PCM WAV exactly.
            assert_eq!(render("source.wav"), render("tone.flac"));
        }
    }

    #[cfg(feature = "decode")]
    #[test]
    fn compressed_length_scan_observes_cancellation() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/compressed/tone.flac");
        let data: Arc<[u8]> = std::fs::read(path).unwrap().into();
        let input = TimelineAsset::new(move || Ok(Box::new(Cursor::new(data.clone()))));
        let plan = TimelinePlan {
            format: AudioFormat {
                sample_rate: 48_000,
                channels: 2,
            },
            total_samples: 1000,
            tracks: vec![track("track", "source", 0, 1000, 2, 2)],
        };
        let mut checks = 0;
        let result = TimelineSource::new_cancellable(
            plan,
            BTreeMap::from([("source".into(), input)]),
            &TimelineLimits::default(),
            || {
                checks += 1;
                checks >= 3
            },
        );
        assert!(matches!(result, Err(AudioError::Cancelled)));
    }

    #[cfg(feature = "decode")]
    #[test]
    fn compressed_trim_replay_cancels_for_both_output_rates() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/compressed/tone.flac");
        let data: Arc<[u8]> = std::fs::read(path).unwrap().into();
        for rate in [48_000, 24_000] {
            let copy = data.clone();
            let input = TimelineAsset::new(move || Ok(Box::new(Cursor::new(copy.clone()))));
            let mut item = track("track", "source", 0, 1000, 2, 2);
            item.source_start_sample = 10_000;
            item.source_end_sample = Some(11_900);
            let plan = TimelinePlan {
                format: AudioFormat {
                    sample_rate: rate,
                    channels: 2,
                },
                total_samples: 1000,
                tracks: vec![item],
            };
            let limits = TimelineLimits {
                audio: AudioLimits {
                    max_block_frames: 256,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut source =
                TimelineSource::new(plan, BTreeMap::from([("source".into(), input)]), &limits)
                    .unwrap();
            let mut checks = 0;
            // Trigger after entering the lengthy source-domain replay, not at the first outer check.
            let result = source.read_block_cancellable(1, &mut || {
                checks += 1;
                checks >= 30
            });
            assert!(
                matches!(result, Err(AudioError::Cancelled)),
                "rate {rate}: {checks} checks"
            );
            assert!(matches!(source.read_block(1), Err(AudioError::Invalid(_))));
        }
    }

    #[cfg(feature = "decode")]
    #[test]
    fn compressed_backward_loop_replay_observes_cancellation() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/compressed/tone.flac");
        let data: Arc<[u8]> = std::fs::read(path).unwrap().into();
        let input = TimelineAsset::new(move || Ok(Box::new(Cursor::new(data.clone()))));
        let mut item = track("track", "source", 0, 2000, 2, 2);
        item.source_start_sample = 9000;
        item.source_end_sample = Some(10_000);
        item.looped = true;
        let plan = TimelinePlan {
            format: AudioFormat {
                sample_rate: 48_000,
                channels: 2,
            },
            total_samples: 2000,
            tracks: vec![item],
        };
        let limits = TimelineLimits {
            audio: AudioLimits {
                max_block_frames: 256,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut source =
            TimelineSource::new(plan, BTreeMap::from([("source".into(), input)]), &limits).unwrap();
        for _ in 0..3 {
            assert_eq!(source.read_block(256).unwrap().unwrap().frames(), 256);
        }
        let mut checks = 0;
        // This pull reaches the loop boundary, reopens the source and starts the long replay.
        let result = source.read_block_cancellable(256, &mut || {
            checks += 1;
            checks >= 20
        });
        assert!(
            matches!(result, Err(AudioError::Cancelled)),
            "{checks} checks"
        );
        assert!(matches!(source.read_block(1), Err(AudioError::Invalid(_))));
    }

    #[cfg(feature = "decode")]
    #[test]
    fn resampled_compressed_loop_propagates_cancellation_to_replay() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/compressed/tone.flac");
        let data: Arc<[u8]> = std::fs::read(path).unwrap().into();
        let input = TimelineAsset::new(move || Ok(Box::new(Cursor::new(data.clone()))));
        let mut item = track("track", "source", 0, 5000, 2, 2);
        item.source_start_sample = 9000;
        item.source_end_sample = Some(10_000);
        item.looped = true;
        let plan = TimelinePlan {
            format: AudioFormat {
                sample_rate: 24_000,
                channels: 2,
            },
            total_samples: 5000,
            tracks: vec![item],
        };
        let limits = TimelineLimits {
            audio: AudioLimits {
                max_block_frames: 256,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut source =
            TimelineSource::new(plan, BTreeMap::from([("source".into(), input)]), &limits).unwrap();
        // First pull activates the source and resampler without cancellation.
        assert!(source.read_block(256).unwrap().is_some());
        let mut checks = 0;
        let mut stopped = false;
        for _ in 0..10 {
            let result = source.read_block_cancellable(256, &mut || {
                checks += 1;
                checks >= 30
            });
            if matches!(result, Err(AudioError::Cancelled)) {
                stopped = true;
                break;
            }
            assert!(matches!(result, Ok(Some(_))));
        }
        assert!(
            stopped,
            "resampled loop did not propagate cancellation after {checks} checks"
        );
    }

    #[cfg(feature = "decode")]
    #[test]
    fn cancelling_compressed_loop_replay_removes_partial_wav() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/compressed/tone.flac");
        let data: Arc<[u8]> = std::fs::read(path).unwrap().into();
        let cancel = Arc::new(AtomicBool::new(false));
        let opens = Arc::new(AtomicUsize::new(0));
        let input = {
            let cancel = cancel.clone();
            let opens = opens.clone();
            TimelineAsset::new(move || {
                // Admission and activation use the first two readers; the third is loop replay.
                if opens.fetch_add(1, Ordering::SeqCst) == 2 {
                    cancel.store(true, Ordering::Release);
                }
                Ok(Box::new(Cursor::new(data.clone())))
            })
        };
        let mut item = track("track", "source", 0, 2000, 2, 2);
        item.source_start_sample = 9000;
        item.source_end_sample = Some(10_000);
        item.looped = true;
        let plan = TimelinePlan {
            format: AudioFormat {
                sample_rate: 48_000,
                channels: 2,
            },
            total_samples: 2000,
            tracks: vec![item],
        };
        let limits = TimelineLimits {
            audio: AudioLimits {
                max_block_frames: 256,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut source =
            TimelineSource::new(plan, BTreeMap::from([("source".into(), input)]), &limits).unwrap();
        let directory =
            std::env::temp_dir().join(format!("rve-loop-cancel-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let output = directory.join("audio.wav");
        let result = crate::export_wav(&output, &mut source, 256, &cancel, &limits.audio);
        assert!(matches!(result, Err(AudioError::Cancelled)));
        assert!(opens.load(Ordering::SeqCst) >= 3);
        assert!(!output.exists());
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 0);
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn streamed_envelope_uses_actual_mixed_timeline_samples() {
        use crate::envelope::{EnvelopeMeasure, EnvelopeReader, EnvelopeSpec, write_source};
        let mut first = track("first", "source", 0, 4, 1, 1);
        first.gain = 0.5;
        let mut second = track("second", "source", 2, 4, 1, 1);
        second.gain = 0.5;
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        };
        let plan = TimelinePlan {
            format,
            total_samples: 4,
            tracks: vec![first, second],
        };
        let assets = BTreeMap::from([("source".into(), asset(48_000, 1, &[0.2, 0.4, 0.6, 0.8]))]);
        let mut source = TimelineSource::new(plan, assets, &Default::default()).unwrap();
        let spec = EnvelopeSpec {
            format,
            total_samples: 4,
            window_samples: 2,
            measure: EnvelopeMeasure::Peak,
        };
        let limits = AudioLimits::default();
        let encoded = write_source(Vec::new(), spec, &mut source, &limits, 1024).unwrap();
        let mut reader = EnvelopeReader::open(Cursor::new(encoded), &limits, 1024).unwrap();
        // The second window contains the sum of both active tracks, not either source alone.
        assert!((reader.sample(0, 1).unwrap() - 0.2).abs() < 1e-6);
        assert!((reader.sample(2, 1).unwrap() - 0.6).abs() < 1e-6);
    }
    #[test]
    fn exact_schedule_trim_loop_matrix_fades_and_silence_ignore_pull_size() {
        let mut a = track("a", "source", 2, 10, 1, 2);
        a.source_start_sample = 1;
        a.source_end_sample = Some(3);
        a.looped = true;
        a.gain = 0.5;
        a.fade_in_samples = 2;
        a.fade_out_samples = 2;
        a.channel_map.weights = vec![vec![1.0], vec![-0.5]];
        let mut b = track("b", "source", 5, 12, 1, 2);
        b.source_start_sample = 3;
        b.source_end_sample = Some(5);
        b.gain = 2.0;
        b.channel_map.weights = vec![vec![0.25], vec![1.0]];
        let plan = TimelinePlan {
            format: AudioFormat {
                sample_rate: 48_000,
                channels: 2,
            },
            total_samples: 15,
            tracks: vec![a, b],
        };
        let inputs = BTreeMap::from([(
            "source".into(),
            asset(48_000, 1, &[0.125, 0.25, 0.5, 0.75, 1.0]),
        )]);
        let full = collect(plan.clone(), inputs.clone(), 15);
        for pull in [1, 3, 7] {
            assert_eq!(full, collect(plan.clone(), inputs.clone(), pull));
        }
        let mut reference = vec![];
        for sample in 0..15 {
            let base = if (2..10).contains(&sample) {
                [0.25, 0.5][(sample - 2) % 2]
                    * 0.5
                    * ((sample - 2) as f64 / 2.0).min(1.0)
                    * ((9 - sample) as f64 / 2.0).min(1.0)
            } else {
                0.0
            };
            let second = match sample {
                5 => 1.5,
                6 => 2.0,
                _ => 0.0,
            };
            reference.push((base + second * 0.25) as f32);
            reference.push((-base * 0.5 + second) as f32);
        }
        assert_eq!(full, reference);
    }
    #[test]
    fn continuous_source_loop_resampling_matches_one_long_repeated_input() {
        let period = [0.25, -0.5, 0.75, -1.0, 0.5, -0.25, 0.125];
        let mut trimmed = vec![99.0];
        trimmed.extend(period);
        trimmed.push(99.0);
        let long: Vec<f32> = period.into_iter().cycle().take(16_000).collect();
        let mut looped = track("looped", "short", 0, 3000, 1, 1);
        looped.source_start_sample = 1;
        looped.source_end_sample = Some(8);
        looped.looped = true;
        let straight = track("long", "long", 0, 3000, 1, 1);
        let format = AudioFormat {
            sample_rate: 44_100,
            channels: 1,
        };
        let inputs = BTreeMap::from([
            ("short".into(), asset(48_000, 1, &trimmed)),
            ("long".into(), asset(48_000, 1, &long)),
        ]);
        let a = collect(
            TimelinePlan {
                format,
                total_samples: 3000,
                tracks: vec![looped],
            },
            inputs.clone(),
            17,
        );
        let b = collect(
            TimelinePlan {
                format,
                total_samples: 3000,
                tracks: vec![straight],
            },
            inputs,
            777,
        );
        assert_eq!(
            a, b,
            "fractional loop phase must never reset or round per period"
        );
    }
    #[test]
    fn overlapping_resampled_tracks_keep_independent_clocks_at_fractional_frame_boundaries() {
        let fps = FrameRate::new(30_000, 1001).unwrap();
        let clock = SampleClock::new(44_100).unwrap();
        let boundary = clock.frame_to_sample(fps, 3, Rounding::Floor).unwrap();
        let end = clock.frame_to_sample(fps, 8, Rounding::Floor).unwrap();
        let total = clock.frame_to_sample(fps, 10, Rounding::Floor).unwrap();
        let format = AudioFormat {
            sample_rate: 44_100,
            channels: 1,
        };
        let source: Vec<f32> = (0..30_000)
            .map(|n| ((n % 37) as f32 - 18.0) / 64.0)
            .collect();
        let inputs = BTreeMap::from([("source".into(), asset(48_000, 1, &source))]);
        let first = track("first", "source", 0, end, 1, 1);
        let second = track("second", "source", boundary, total, 1, 1);
        let plan = TimelinePlan {
            format,
            total_samples: total,
            tracks: vec![first.clone(), second.clone()],
        };
        let first_only = collect(
            TimelinePlan {
                format,
                total_samples: total,
                tracks: vec![first],
            },
            inputs.clone(),
            257,
        );
        let second_only = collect(
            TimelinePlan {
                format,
                total_samples: total,
                tracks: vec![second],
            },
            inputs.clone(),
            509,
        );
        let mixed = collect(plan.clone(), inputs.clone(), 8192);
        // Independent source clocks restart at their authored scene boundaries, even when pulls split an overlap.
        assert_eq!(
            &first_only[..(total - boundary) as usize],
            &second_only[boundary as usize..]
        );
        for index in 0..total as usize {
            let expected = (f64::from(first_only[index]) + f64::from(second_only[index])) as f32;
            assert_eq!(mixed[index], expected, "sample {index}");
        }
        for pull in [1, 31, 1024] {
            assert_eq!(mixed, collect(plan.clone(), inputs.clone(), pull));
        }
    }
    #[test]
    fn plan_counts_source_ranges_and_simultaneous_work_are_bounded() {
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        };
        let base = track("a", "source", 0, 8, 1, 1);
        let inputs = BTreeMap::from([("source".into(), asset(48_000, 1, &[0.0; 8]))]);
        let plan = |tracks| TimelinePlan {
            format,
            total_samples: 8,
            tracks,
        };
        let limits = TimelineLimits {
            max_active_tracks: 1,
            ..Default::default()
        };
        let b = track("b", "source", 1, 8, 1, 1);
        assert!(TimelineSource::new(plan(vec![base.clone(), b]), inputs.clone(), &limits).is_err());
        let mut invalid = base.clone();
        invalid.source_start_sample = 8;
        assert!(
            TimelineSource::new(plan(vec![invalid]), inputs.clone(), &Default::default()).is_err()
        );
        let mut invalid = base.clone();
        invalid.channel_map.weights = vec![vec![f32::NAN]];
        assert!(
            TimelineSource::new(plan(vec![invalid]), inputs.clone(), &Default::default()).is_err()
        );
        let mut invalid = base.clone();
        invalid.fade_in_samples = 9;
        assert!(
            TimelineSource::new(plan(vec![invalid]), inputs.clone(), &Default::default()).is_err()
        );
        let limits = TimelineLimits {
            max_total_input_bytes: 1,
            ..Default::default()
        };
        assert!(TimelineSource::new(plan(vec![base]), inputs, &limits).is_err());
        let mut a = track("a", "source", 0, 4, 1, 1);
        let mut b = a.clone();
        b.id = "b".into();
        b.start_sample = 4;
        b.end_sample = 8;
        a.end_sample = 4;
        assert!(
            TimelineSource::new(
                plan(vec![a, b]),
                BTreeMap::from([("source".into(), asset(48_000, 1, &[0.0; 8]))]),
                &TimelineLimits {
                    max_active_tracks: 1,
                    ..Default::default()
                }
            )
            .is_ok(),
            "exclusive ends must allow adjacent tracks"
        );
    }
    #[test]
    fn huge_timeline_allocates_only_requested_blocks_and_uses_exact_floor_clock() {
        let mut looping = track("a", "source", 0, u64::MAX, 1, 1);
        looping.looped = true;
        let inputs = BTreeMap::from([("source".into(), asset(48_000, 1, &[0.125, 0.25]))]);
        let plan = TimelinePlan {
            format: AudioFormat {
                sample_rate: 48_000,
                channels: 1,
            },
            total_samples: u64::MAX,
            tracks: vec![looping],
        };
        let mut source = TimelineSource::new(plan, inputs, &Default::default()).unwrap();
        assert_eq!(source.read_block(37).unwrap().unwrap().frames(), 37);
        assert_eq!(source.position(), 37);
        let plan = TimelinePlan::for_scene(
            AudioFormat {
                sample_rate: 48_000,
                channels: 1,
            },
            FrameRate {
                numerator: 60000,
                denominator: 1001,
            },
            17,
            vec![],
        )
        .unwrap();
        assert_eq!(plan.total_samples, 13_613);
        assert!(source.read_block(0).is_err());
        assert!(
            source.read_block(1).is_err(),
            "failed timeline sources are poisoned"
        );
    }
    #[test]
    fn event_boundaries_keep_readers_within_the_simultaneous_track_budget() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Tracked {
            inner: TimelineReader,
            live: Arc<AtomicUsize>,
        }
        impl Read for Tracked {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                self.inner.read(out)
            }
        }
        impl Seek for Tracked {
            fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
                self.inner.seek(from)
            }
        }
        impl Drop for Tracked {
            fn drop(&mut self) {
                self.live.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let original = asset(48_000, 1, &[0.25]);
        let live = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let counted = TimelineAsset::new({
            let live = live.clone();
            let peak = peak.clone();
            move || {
                let count = live.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(count, Ordering::SeqCst);
                Ok(Box::new(Tracked {
                    inner: original.open_reader()?,
                    live: live.clone(),
                }))
            }
        });
        let plan = TimelinePlan {
            format: AudioFormat {
                sample_rate: 48_000,
                channels: 1,
            },
            total_samples: 32,
            tracks: (0..32)
                .map(|index| track(&format!("t{index}"), "source", index, index + 1, 1, 1))
                .collect(),
        };
        let mut source = TimelineSource::new(
            plan,
            BTreeMap::from([("source".into(), counted)]),
            &TimelineLimits {
                max_active_tracks: 1,
                ..Default::default()
            },
        )
        .unwrap();
        peak.store(0, Ordering::SeqCst);
        for sample in 0..32 {
            let block = source.read_block(16_384).unwrap().unwrap();
            assert_eq!(block.start_sample, sample);
            assert_eq!(block.frames(), 1);
            assert_eq!(live.load(Ordering::SeqCst), 0);
        }
        assert!(source.read_block(1).unwrap().is_none());
        assert_eq!(peak.load(Ordering::SeqCst), 1);
    }
}
