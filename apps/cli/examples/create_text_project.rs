//! Author an original multilingual cluster-motion study and exact manual click/cue source.
// Generated scenes and their receipts use the current scene schema.
use rve_audio::{AudioFormat, AudioLimits, PcmBlock, WavSink};
use rve_scene::Scene;
use serde_json::{Value, json};
use std::{error::Error, fs, io::Write, path::PathBuf};

const FRAMES: u64 = 240;
const FPS: u64 = 60;
const RATE: u64 = 48_000;
const WORDS: [&str; 5] = ["I\u{0307}şık", "ritim", "office", "نُور", "שָׁלוֹם"];
const WINDOWS: [(u64, u64); 5] = [(24, 64), (72, 112), (120, 160), (168, 200), (208, 232)];
const LATIN: &str = "I\u{0307}şık ritim office.";
const MINT: [f64; 4] = [0.34, 0.94, 0.79, 1.0];
const IVORY: [f64; 4] = [0.88, 0.93, 0.91, 1.0];
const MUTED: [f64; 4] = [0.37, 0.47, 0.51, 1.0];

fn sample_at(frame: u64) -> u64 {
    // This independent authoring oracle uses integer arithmetic rather than the engine clock helper.
    u64::try_from(u128::from(frame) * u128::from(RATE) / u128::from(FPS))
        .expect("the fixed four-second source fits u64")
}

fn rect(id: &str, x: f64, y: f64, width: f64, height: f64, radius: f64, color: [f64; 4]) -> Value {
    json!({"id":id,"content":{"type":"rect","width":width,"height":height,"radius":radius},
        "transform":{"x":x,"y":y},"color":color})
}

#[expect(
    clippy::too_many_arguments,
    reason = "authored text helper keeps content, placement and paint explicit"
)]
fn text(
    id: &str,
    value: &str,
    font: &str,
    x: f64,
    y: f64,
    size: f64,
    width: f64,
    color: [f64; 4],
) -> Value {
    json!({"id":id,"content":{"type":"text","text":value,"font":font,"size":size,"max_width":width},
        "transform":{"x":x,"y":y},"color":color})
}

fn binding(cue: usize, start: usize, end: usize) -> Value {
    json!({"cue_index":cue,"byte_start":start,"byte_end":end})
}

fn karaoke(bindings: Vec<Value>, mode: &str) -> Value {
    json!({"clock":{"type":"root_audio_word_cues"},"bindings":bindings,"mode":mode,
        "before_color":MUTED,"active_color":MINT,"after_color":MINT})
}

fn rise(order: &str, stagger: u64, offset: f64) -> Value {
    json!({"unit":"shaped_cluster","order":order,"anchor":"baseline_center",
        "start_frame":0,"stagger_frames":stagger,"tracks":[
            {"property":"y","keyframes":[{"frame":0,"value":offset,
                "easing":{"type":"cubic_bezier","x1":0.16,"y1":0.8,"x2":0.2,"y2":1}},
                {"frame":16,"value":0}]}]})
}

fn instance(id: &str, definition: &str, x: f64, y: f64, direction: &str) -> Value {
    json!({"id":id,"content":{"type":"composition","composition":definition},
        "color":[1,1,1,1],"transform":{"x":x,"y":y},
        "timeline":{"stages":[{"mapping":{"start_frame":0,"delay_frames":0,
            "stagger_frames":0,"duration_frames":60,"iterations":4,"direction":direction},
            "stagger_index":0}]}})
}

fn clock_definition(id: &str, order: &str) -> Value {
    let mut label = text("word", "office", "sans", 16.0, 2.0, 25.0, 236.0, IVORY);
    label["text_motion"] = rise(order, 3, 9.0);
    // Three instances follow the same root word cue even when a parent reverses local motion.
    label["karaoke"] = karaoke(vec![binding(2, 0, 6)], "step");
    json!({"id":id,"width":268,"height":44,"duration_frames":60,
        "background":[0,0,0,0],"layers":[label]})
}

fn authored_scene() -> Result<Scene, Box<dyn Error>> {
    let mut main_line = text("latin-line", LATIN, "sans", 28.0, 20.0, 49.0, 816.0, IVORY);
    main_line["text_motion"] = rise("logical", 1, 16.0);
    // Serialized UTF-8 byte ranges are explicit; decomposed I+dot and the ffi cluster stay whole.
    let latin_ranges = [(0usize, 8usize), (9, 14), (15, 21)];
    for (index, (start, end)) in latin_ranges.into_iter().enumerate() {
        assert_eq!(LATIN.get(start..end), Some(WORDS[index]));
    }
    main_line["karaoke"] = karaoke(
        latin_ranges
            .into_iter()
            .enumerate()
            .map(|(cue, (start, end))| binding(cue, start, end))
            .collect(),
        "cluster_sweep",
    );

    let arabic_text = "نُور / I\u{0307}şık";
    let mut arabic = text(
        "arabic-line",
        arabic_text,
        "arabic",
        62.0,
        364.0,
        34.0,
        389.0,
        IVORY,
    );
    arabic["text_motion"] = rise("visual_right_to_left", 1, 8.0);
    arabic["karaoke"] = karaoke(vec![binding(3, 0, WORDS[3].len())], "step");
    let hebrew_text = "שָׁלוֹם / 02";
    let mut hebrew = text(
        "hebrew-line",
        hebrew_text,
        "hebrew",
        508.0,
        367.0,
        32.0,
        389.0,
        IVORY,
    );
    hebrew["text_motion"] = rise("visual_left_to_right", 1, 8.0);
    hebrew["karaoke"] = karaoke(vec![binding(4, 0, WORDS[4].len())], "step");

    let mut layers = vec![
        rect(
            "top-rule",
            44.0,
            16.0,
            872.0,
            1.0,
            0.0,
            [0.20, 0.32, 0.33, 1.0],
        ),
        text(
            "eyebrow",
            "RVE  /  TEXT LAB 07",
            "sans",
            44.0,
            26.0,
            11.0,
            760.0,
            MINT,
        ),
        text(
            "headline",
            "A voice. Many forms.",
            "sans",
            42.0,
            47.0,
            38.0,
            840.0,
            IVORY,
        ),
        text(
            "deck",
            "Whole clusters move. Root cues keep time.",
            "sans",
            44.0,
            104.0,
            14.0,
            840.0,
            MUTED,
        ),
        rect(
            "latin-card",
            44.0,
            147.0,
            872.0,
            169.0,
            16.0,
            [0.055, 0.095, 0.117, 1.0],
        ),
        text(
            "latin-label",
            "01 / TURKISH + LATIN",
            "sans",
            64.0,
            159.0,
            10.0,
            740.0,
            MINT,
        ),
        json!({"id":"primary-text","content":{"type":"composition","composition":"primary"},
            "transform":{"x":50,"y":165},"color":[1,1,1,1]}),
        text(
            "main-caption",
            "CLUSTER SWEEP   /   I + COMBINING DOT   /   OFFICE LIGATURE",
            "sans",
            64.0,
            292.0,
            10.0,
            780.0,
            MUTED,
        ),
        rect(
            "arabic-card",
            44.0,
            332.0,
            426.0,
            104.0,
            12.0,
            [0.055, 0.079, 0.102, 1.0],
        ),
        rect(
            "hebrew-card",
            490.0,
            332.0,
            426.0,
            104.0,
            12.0,
            [0.055, 0.079, 0.102, 1.0],
        ),
        text(
            "arabic-label",
            "02 / ARABIC   /   VISUAL RTL",
            "sans",
            62.0,
            341.0,
            10.0,
            390.0,
            MINT,
        ),
        text(
            "hebrew-label",
            "03 / HEBREW   /   VISUAL LTR",
            "sans",
            508.0,
            341.0,
            10.0,
            390.0,
            MINT,
        ),
        arabic,
        hebrew,
    ];
    for (index, x) in [44.0, 346.0, 648.0].into_iter().enumerate() {
        layers.push(rect(
            &format!("clock-card-{index}"),
            x,
            450.0,
            268.0,
            58.0,
            8.0,
            [0.039, 0.064, 0.08, 1.0],
        ));
    }
    for (id, label, x) in [
        ("logical-caption", "LOGICAL / LOCAL FORWARD", 60.0),
        ("visual-caption", "VISUAL RTL / LOCAL FORWARD", 362.0),
        ("reverse-caption", "LOGICAL / LOCAL REVERSE", 664.0),
    ] {
        layers.push(text(id, label, "sans", x, 456.0, 9.0, 242.0, MUTED));
    }
    layers.extend([
        instance("logical-clock", "clock-logical", 44.0, 472.0, "normal"),
        instance("visual-clock", "clock-visual", 346.0, 472.0, "normal"),
        instance("reverse-clock", "clock-logical", 648.0, 472.0, "reverse"),
        text(
            "footer",
            "4 SECONDS   /   240 FRAMES   /   48 kHz MANUAL CUES   /   ORIGINAL STUDY",
            "sans",
            44.0,
            522.0,
            9.0,
            870.0,
            MUTED,
        ),
        // A dedicated root-center patch stays independent of text, cameras and local clocks.
        rect(
            "cue-indicator-idle",
            464.0,
            258.0,
            32.0,
            24.0,
            0.0,
            [0, 0, 0, 1].map(f64::from),
        ),
        text(
            "indicator-caption",
            "ROOT CUE",
            "sans",
            448.0,
            282.0,
            8.0,
            90.0,
            MUTED,
        ),
    ]);
    for (index, (start, _)) in WINDOWS.into_iter().enumerate() {
        let mut flash = rect(
            &format!("cue-flash-{index}"),
            464.0,
            258.0,
            32.0,
            24.0,
            0.0,
            [1.0; 4],
        );
        flash["start_frame"] = json!(start);
        flash["end_frame"] = json!(start + 1);
        layers.push(flash);
    }
    let cues: Vec<_> = WINDOWS.into_iter().zip(WORDS).map(|((start,end),word)|
        json!({"text":word,"start_sample":sample_at(start),"end_sample":sample_at(end)})).collect();
    let value = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"Many forms — original cluster and root-cue study",
    "width":960,"height":540,"fps":{"numerator":FPS,"denominator":1},"duration_frames":FRAMES,
    "seed":20261030,"background":[0.022,0.043,0.058,1.0],
    "fonts":[{"id":"sans","path":"assets/fonts/NotoSans-Regular.ttf","family":"Noto Sans"},
        {"id":"arabic","path":"assets/fonts/NotoNaskhArabic-Regular.ttf","family":"Noto Naskh Arabic"},
        {"id":"hebrew","path":"assets/fonts/NotoSansHebrew-Regular.ttf","family":"Noto Sans Hebrew"}],
    "audio":{"sample_rate":RATE,"channels":1,"assets":[{"id":"clicks","path":"assets/clicks.wav"}],
        "tracks":[{"id":"manual-clicks","asset":"clicks","start_frame":0,"end_frame":FRAMES,
            "source_start_sample":0,"source_end_sample":sample_at(FRAMES),"gain":1,
            "channel_map":[[1]],"fade_in_samples":0,"fade_out_samples":0,"loop":false}],"word_cues":cues},
    "layers":layers,"compositions":[
        {"id":"primary","width":860,"height":128,"duration_frames":FRAMES,
            "background":[0,0,0,0],"layers":[main_line],
            "camera":{"position":[430,64,-1000],"projection":{"type":"perspective","focal_length_px":1000},
                "near":1,"far":10000,"animations":[{"property":"zoom","keyframes":[
                    {"frame":0,"value":1},{"frame":239,"value":1.025}]}]}},
        clock_definition("clock-logical", "logical"),clock_definition("clock-visual", "visual_right_to_left")
    ]});
    let scene: Scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&value)?)?;
    scene
        .validate()
        .map_err(|errors| format!("invalid original text study: {errors:?}"))?;
    Ok(scene)
}

fn expectations() -> Value {
    json!({"authorship":"original typography, layout, simple geometry and manually authored cue intervals",
        "width":960,"height":540,"fps":{"numerator":FPS,"denominator":1},"duration_frames":FRAMES,
        "sample_rate":RATE,"channels":1,"sample_frames":sample_at(FRAMES),
        "sample_oracle":"floor(frame * 48000 / 60), checked u128 authoring arithmetic, no engine helper",
        "center_indicator":{"pixel_xy":[480,270],"idle_rgba":[0,0,0,255],"flash_rgba":[255,255,255,255],
            "flash_frames":WINDOWS.map(|(start,_)|start),"single_frame_flashes":true},
        "source_audio":{"path":"assets/clicks.wav","type":"mono PCM16 WAV","pulse_value":0.5,
            "pulse_pcm16":16384,"pulse_length_samples":4,"pulse_starts":WINDOWS.map(|(start,_)|sample_at(start)),
            "silence_elsewhere":true,"no_resampling_no_fades_no_loop":true},
        "cues":WINDOWS.into_iter().zip(WORDS).enumerate().map(|(index,((start,end),word))|
            json!({"cue_index":index,"text":word,"start_frame":start,"end_frame":end,
                "start_sample":sample_at(start),"end_sample":sample_at(end),
                "step_first_active_frame":start,"step_first_after_frame":end,
                "cluster_sweep_at_start":"zero whole clusters active; after_color retains mint at cue end"})).collect::<Vec<_>>(),
        "latin_text_exact":LATIN,"latin_utf8_bindings":[[0,0,8],[1,9,14],[2,15,21]],
        "clock_controls":{"native_duration_frames":60,"parent_iterations":4,
            "forward_local_oracle":"root_frame % 60","reverse_local_oracle":"59 - (root_frame % 60)",
            "all_three_office_chips_root_step_window":[120,160],"palette_same_at_equal_root_time":true},
        "camera":{"model":"fixed-axis perspective billboard","native_size":[860,128],
            "position":[430,64,-1000],"focal_length_px":1000,"zoom_start":1,"zoom_last":1.025,
            "root_hud_unaffected":true,"outline_or_full_3d_claim":false},
        "recommended_boundary_frames":[0,23,24,44,63,64,71,72,91,111,112,119,120,140,159,160,167,168,199,200,207,208,231,232,239],
        "font_sha256":{
            "NotoSans-Regular.ttf":"b85c38ecea8a7cfb39c24e395a4007474fa5a4fc864f6ee33309eb4948d232d5",
            "NotoNaskhArabic-Regular.ttf":"2f4b88e6ee50fa82c617e2d1d4ba18281cb1c6cd71c3af3ec64970c23995db4b",
            "NotoSansHebrew-Regular.ttf":"a7fa16fffb27bedb060a0866267c29e9859aeb9c21cc33f5b3aaf6eb062eca85"},
        "limits":"Authored scene and independent schedule only. No ASR, continuous pixel wipe, human review, cross-device playback or real-time performance claim. Sync verification requires the verifier's optional strict --spec sync-spec.json; its legacy default fixture is different."})
}

fn sync_spec() -> Value {
    json!({"fps_num":FPS,"fps_den":1,"frame_count":FRAMES,"sample_rate":RATE,
        "pulses":WINDOWS.into_iter().zip(WORDS).map(|((start,end),word)|
            json!({"frame":start,"text":word,"cue_end_frame":end})).collect::<Vec<_>>()})
}

const README: &str = r#"# Many forms / original text study

An independently authored 960 × 540, 60/1 FPS, 240-frame scene-v7 study (four seconds). A quiet slate-and-mint layout holds Turkish/Latin, Arabic and Hebrew text. The principal line contains decomposed `I + U+0307`, Turkish letters and an `office` ligature. Explicit UTF-8 byte ranges bind the three words to root audio cues. Whole shaped clusters rise into place and acquire mint paint progressively; spaces retain their layout and motion ranks. This is atomic cluster sweep, not a continuous pixel wipe.

The Arabic and Hebrew panels use step highlights, joining/marks, mixed Latin or digits and pinned project-local fallback fonts. Three small `office` chips compare logical versus visual-right-to-left stagger and a reversed local parent clock. All three use the same root cue from frame120 inclusive to160 exclusive: reversing local motion never reverses the lyric clock. Their 60-frame motion repeats four times. A modest 1→1.025 camera zoom affects only the native860×128 primary visual. Bitmaps can soften under enlargement; no outline-text or arbitrary3D implementation is claimed.

Five original four-sample clicks begin at frames24/72/120/168/208, with one root-center white flash on each start frame. The center pixel is black otherwise. The mono48kHz source has192,000sample frames, no other sound, no fades or resampling. These are verification clicks, not a music performance. Manually authored cue windows last longer than the clicks so text highlight state is visible. `expectations.json` records exact byte ranges, integer sample/frame tables and camera/clock controls. The source oracle uses `floor(frame*48000/60)` with integeru128 arithmetic and calls no engine clock or projection helper.

Generate into a new destination (the generator refuses an existing directory):

```sh
cargo run --locked -p rve-cli --example create_text_project -- artifacts/text-study-new
.target/debug/rve validate artifacts/text-study-new/scene.json
```

Preview or export with a separately built current application:

```sh
cargo build --release --locked -p rve-cli --features gpu
.target/release/rve preview examples/karaoke-study/scene.json --frame 140 --backend cpu --output artifacts/text-cpu-140.png
.target/release/rve preview examples/karaoke-study/scene.json --frame 140 --backend gpu --output artifacts/text-metal-140.png
.target/release/rve render examples/karaoke-study/scene.json --backend gpu --output artifacts/text-study.mp4 --audio-output artifacts/text-study.wav --sync-manifest artifacts/text-study.sync.json --speed 10 --quantizer 120 --threads 2 --fragment-frames 30
artifacts/v3-release-bin/rve-verify-media artifacts/text-study.mp4 --expected-frames 240 --width 960 --height 540 --fps-num 60 --fps-den 1 --sample-stride 1 > artifacts/text-study.video.verify.json
.target/release/rve-verify-sync artifacts/text-study.wav artifacts/text-study.video.verify.json --scene examples/karaoke-study/scene.json --spec examples/karaoke-study/sync-spec.json
```

These commands are reproduction instructions, not evidence that final release export/independent decode has run. MP4 remains silent; audio is a synchronized separate WAV with a completion manifest. The verifier's legacy default is the older300-frame fractional fixture; use its optional strict `--spec examples/karaoke-study/sync-spec.json` with `--scene examples/karaoke-study/scene.json` for this study. A passing read-only check must inspect all finalized WAV samples and all240decoded center pixels against that independently authored spec before claiming synchronization. Video/audio terminal duration should be exactly4seconds; individual decoded sample-duration metadata remains separately reported by the media verifier.

Fonts are unmodified local Noto Sans Regular, Noto Naskh Arabic Regular and Noto Sans Hebrew Regular. The three SHA-256 values are in `expectations.json`; `assets/fonts/README.md`, `ARABIC_HEBREW_PROVENANCE.md` and accompanying SIL OFL1.1 texts retain upstream provenance and rights. All wording, geometric layout, click samples and timing were authored for this engine; no reference artwork, music, character or source code was copied.

Useful inspection frames include23/24,63/64,119/120,140,159/160,167/168,207/208 and231/232. Full Unicode coverage, named-client interoperability, all-device behavior, encoded-video quality, human visual review and real-time throughput remain separate gates. Numeric or AI inspection does not substitute for human review.
"#;

fn write_new(path: &std::path::Path, bytes: &[u8]) -> Result<(), Box<dyn Error>> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let directory = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("examples/karaoke-study"));
    let scene = authored_scene()?;
    fs::create_dir(&directory)?;
    fs::create_dir(directory.join("assets"))?;
    fs::create_dir(directory.join("assets/fonts"))?;
    for (name, bytes) in [
        (
            "NotoSans-Regular.ttf",
            &include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")[..],
        ),
        (
            "NotoNaskhArabic-Regular.ttf",
            &include_bytes!("../../../assets/fonts/NotoNaskhArabic-Regular.ttf")[..],
        ),
        (
            "NotoSansHebrew-Regular.ttf",
            &include_bytes!("../../../assets/fonts/NotoSansHebrew-Regular.ttf")[..],
        ),
        (
            "OFL.txt",
            &include_bytes!("../../../assets/fonts/OFL.txt")[..],
        ),
        (
            "OFL-ArabicHebrew.txt",
            &include_bytes!("../../../assets/fonts/OFL-ArabicHebrew.txt")[..],
        ),
        (
            "README.md",
            &include_bytes!("../../../assets/fonts/README.md")[..],
        ),
        (
            "ARABIC_HEBREW_PROVENANCE.md",
            &include_bytes!("../../../assets/fonts/ARABIC_HEBREW_PROVENANCE.md")[..],
        ),
    ] {
        write_new(&directory.join("assets/fonts").join(name), bytes)?;
    }
    let format = AudioFormat {
        sample_rate: RATE as u32,
        channels: 1,
    };
    let limits = AudioLimits::default();
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join("assets/clicks.wav"))?;
    let mut sink = WavSink::new(file, format, &limits)?;
    let total = sample_at(FRAMES);
    let mut first = 0;
    while first < total {
        let count = (total - first).min(4093);
        let samples = (first..first + count)
            .map(|sample| {
                if WINDOWS
                    .iter()
                    .any(|(frame, _)| (sample_at(*frame)..sample_at(*frame) + 4).contains(&sample))
                {
                    0.5
                } else {
                    0.0
                }
            })
            .collect();
        sink.write_block(&PcmBlock::new(first, format, samples, &limits)?)?;
        first += count;
    }
    let audio = sink.finalize()?;
    write_new(
        &directory.join("scene.json"),
        &serde_json::to_vec_pretty(&scene)?,
    )?;
    let expected = expectations();
    write_new(
        &directory.join("expectations.json"),
        &serde_json::to_vec_pretty(&expected)?,
    )?;
    write_new(
        &directory.join("sync-spec.json"),
        &serde_json::to_vec_pretty(&sync_spec())?,
    )?;
    write_new(&directory.join("README.md"), README.as_bytes())?;
    // Opening uses the same immutable font-aware binding admission as every real client.
    let project = rve_project::Project::open(&directory.join("scene.json"))?;
    println!(
        "{}",
        json!({"scene":project.scene_path,"schema_version":rve_scene::SCHEMA_VERSION,"frames":FRAMES,
        "width":960,"height":540,"fps":FPS,"audio_samples":audio.sample_frames,
        "content_hash":project.content_hash,"font_snapshot_blake3":project.asset_hashes,
        "authorship":"original multilingual cluster/motion/manual-cue study; no external media or ASR"})
    );
    Ok(())
}
