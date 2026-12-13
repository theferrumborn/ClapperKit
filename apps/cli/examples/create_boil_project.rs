//! Author current-schema data with held vector drawings and continuous placement.

// Generated scenes and their receipts use the current scene schema.
use rve_scene::{FrameRate, Scene};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{error::Error, fs, io::Read, path::PathBuf};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct MotionKey {
    frame: u64,
    bob_y: f64,
    rotation: f64,
    travel_x: f64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StudyPack {
    id: String,
    name: String,
    title: String,
    subtitle: String,
    width: u32,
    height: u32,
    fps: FrameRate,
    duration_frames: u64,
    seed: u64,
    source_rate: FrameRate,
    mask_rate: FrameRate,
    amplitude: f64,
    source_loop_frames: u64,
    motion: Vec<MotionKey>,
    background: [f64; 4],
    panel: [f64; 4],
    primary: [f64; 4],
    accent: [f64; 4],
    ink: [f64; 4],
    muted: [f64; 4],
}

fn rect(id: &str, at: [f64; 2], size: [f64; 2], radius: f64, color: [f64; 4]) -> Value {
    json!({"id":id,"content":{"type":"rect","width":size[0],"height":size[1],"radius":radius},
        "transform":{"x":at[0],"y":at[1]},"color":color})
}

fn label(id: &str, text: &str, at: [f64; 2], size: f64, width: f64, color: [f64; 4]) -> Value {
    json!({"id":id,"content":{"type":"text","text":text,"font":"sans","size":size,"max_width":width},
        "transform":{"x":at[0],"y":at[1]},"color":color})
}

fn track(property: &str, keys: impl Iterator<Item = (u64, f64)>) -> Value {
    json!({"property":property,"keyframes":keys.map(|(frame,value)|
        json!({"frame":frame,"value":value,"easing":{"type":"linear"}})).collect::<Vec<_>>()})
}

fn inline(commands: Value, fill_rule: &str) -> Value {
    json!({"type":"inline","path":{"commands":commands,"fill_rule":fill_rule}})
}

fn shape(source: Value, fill: bool, stroke_width: Option<f64>) -> Value {
    let mut value = json!({"source":source,"fill":fill});
    if let Some(width) = stroke_width {
        value["stroke"] = json!({"width":width,"line_cap":"round","line_join":"round"});
    }
    value
}

fn boil(path_id: &str, rate: FrameRate, amplitude: f64, seed: u64, point_ids: &[&str]) -> Value {
    // Point IDs are persisted authoring data. Command positions only address those saved slots.
    json!({"path_id":path_id,"drawing_rate_hz":rate,"amplitude":[amplitude,amplitude],
        "seed":seed,"point_ids":point_ids})
}

fn vector_layer(id: &str, vector: Value, color: [f64; 4], boil: Value) -> Value {
    json!({"id":id,"content":{"type":"vector","shape":vector},"color":color,
        "geometry":{"source_boil":boil}})
}

fn buoy(pack: &StudyPack) -> Value {
    // Both explicit closing endpoints repeat their Move anchor IDs exactly; Close has no slot.
    let shell_source = inline(
        json!([
            {"type":"move","to":[-45,-21]},
            {"type":"cubic","control1":[-41,-50],"control2":[-14,-57],"to":[0,-45]},
            {"type":"cubic","control1":[14,-57],"control2":[41,-50],"to":[45,-21]},
            {"type":"cubic","control1":[63,29],"control2":[36,57],"to":[0,53]},
            {"type":"cubic","control1":[-36,57],"control2":[-63,29],"to":[-45,-21]},
            {"type":"close"},
            {"type":"move","to":[14,-3]},
            {"type":"cubic","control1":[14,15],"control2":[-14,15],"to":[-14,-3]},
            {"type":"cubic","control1":[-14,-21],"control2":[14,-21],"to":[14,-3]},
            {"type":"close"}
        ]),
        "even_odd",
    );
    let mut shell = vector_layer(
        "buoy-shell",
        shape(shell_source, true, Some(2.0)),
        pack.primary,
        boil(
            "buoy-shell",
            pack.source_rate,
            pack.amplitude,
            pack.seed ^ 0x5011,
            &[
                "outer.start",
                "outer.left.upper",
                "outer.left.neck",
                "outer.tip",
                "outer.right.neck",
                "outer.right.upper",
                "outer.right.shoulder",
                "outer.right.lower",
                "outer.right.base",
                "outer.bottom",
                "outer.left.base",
                "outer.left.lower",
                "outer.start",
                "hole.start",
                "hole.bottom.right",
                "hole.bottom.left",
                "hole.left",
                "hole.top.left",
                "hole.top.right",
                "hole.start",
            ],
        ),
    );
    shell["rig_attachment"] = json!({"bone":"bob","mask_space":"owner"});
    let mut flag = vector_layer(
        "signal-mast",
        shape(
            inline(
                json!([
                    {"type":"move","to":[0,-40]}, {"type":"line","to":[0,-64]},
                    {"type":"line","to":[28,-57]}, {"type":"line","to":[0,-50]}
                ]),
                "non_zero",
            ),
            false,
            Some(3.0),
        ),
        pack.accent,
        boil(
            "signal-mast",
            pack.source_rate,
            pack.amplitude * 0.8,
            pack.seed ^ 0x5022,
            &["mast.foot", "mast.tip", "flag.tip", "flag.heel"],
        ),
    );
    flag["rig_attachment"] = json!({"bone":"bob","mask_space":"owner"});
    let wake = vector_layer(
        "held-wake",
        shape(
            inline(
                json!([
                    {"type":"move","to":[20,148]},
                    {"type":"cubic","control1":[56,127],"control2":[82,159],"to":[118,147]},
                    {"type":"cubic","control1":[154,128],"control2":[181,158],"to":[220,144]}
                ]),
                "non_zero",
            ),
            false,
            Some(3.0),
        ),
        pack.ink,
        boil(
            "held-wake",
            pack.source_rate,
            pack.amplitude * 0.8,
            pack.seed ^ 0x5033,
            &[
                "wake.start",
                "wake.left.up",
                "wake.left.down",
                "wake.middle",
                "wake.right.up",
                "wake.right.down",
                "wake.end",
            ],
        ),
    );
    let poses = pack
        .motion
        .iter()
        .enumerate()
        .map(|(index, key)| {
            json!({
        "id":format!("float-{index}"),"bones":[{"bone":"bob","delta":{
            "y":key.bob_y,"rotation_degrees":key.rotation}}]})
        })
        .collect::<Vec<_>>();
    let playback = pack
        .motion
        .iter()
        .enumerate()
        .map(|(index, key)| {
            json!({
        "frame":key.frame,"value":format!("float-{index}"),"easing":{"type":"linear"}})
        })
        .collect::<Vec<_>>();
    json!({"id":"signal-buoy","width":240,"height":168,"duration_frames":pack.duration_frames,
        "seed":0x5100,"background":[0,0,0,0],"layers":[wake,shell,flag],
        "rig":{"bones":[{"id":"bob","rest":{"x":120,"y":80}}],
            "poses":poses,"playback":{"poses":playback}}})
}

fn weather_window(pack: &StudyPack) -> Value {
    let source = inline(
        json!([
            {"type":"move","to":[24,30]},
            {"type":"cubic","control1":[64,4],"control2":[144,70],"to":[180,32]},
            {"type":"line","to":[180,92]},
            {"type":"cubic","control1":[128,68],"control2":[72,104],"to":[24,82]},
            {"type":"line","to":[24,30]}, {"type":"close"}
        ]),
        "non_zero",
    );
    let mask = inline(
        json!([
            {"type":"move","to":[142,57]},
            {"type":"cubic","control1":[142,80],"control2":[123,99],"to":[100,99]},
            {"type":"cubic","control1":[77,99],"control2":[58,80],"to":[58,57]},
            {"type":"cubic","control1":[58,34],"control2":[77,15],"to":[100,15]},
            {"type":"cubic","control1":[123,15],"control2":[142,34],"to":[142,57]},
            {"type":"close"},
            {"type":"move","to":[117,57]},
            {"type":"cubic","control1":[117,66.4],"control2":[109.4,74],"to":[100,74]},
            {"type":"cubic","control1":[90.6,74],"control2":[83,66.4],"to":[83,57]},
            {"type":"cubic","control1":[83,47.6],"control2":[90.6,40],"to":[100,40]},
            {"type":"cubic","control1":[109.4,40],"control2":[117,47.6],"to":[117,57]},
            {"type":"close"}
        ]),
        "even_odd",
    );
    let mut window = vector_layer(
        "weather-band",
        shape(source, true, None),
        pack.accent,
        boil(
            "weather-band",
            pack.source_rate,
            pack.amplitude,
            pack.seed ^ 0x6011,
            &[
                "band.start",
                "band.top.left",
                "band.top.right",
                "band.right.top",
                "band.right.bottom",
                "band.bottom.right",
                "band.bottom.left",
                "band.left.bottom",
                "band.start",
            ],
        ),
    );
    window["mask"] = json!({"content":{"type":"vector","shape":shape(mask,true,None)}});
    window["geometry"]["mask_boil"] = boil(
        "weather-window",
        pack.mask_rate,
        pack.amplitude * 0.8,
        pack.seed ^ 0x6022,
        &[
            "window.start",
            "window.lower.right",
            "window.bottom.right",
            "window.bottom",
            "window.bottom.left",
            "window.lower.left",
            "window.left",
            "window.upper.left",
            "window.top.left",
            "window.top",
            "window.top.right",
            "window.upper.right",
            "window.start",
            "aperture.start",
            "aperture.lower.right",
            "aperture.bottom.right",
            "aperture.bottom",
            "aperture.bottom.left",
            "aperture.lower.left",
            "aperture.left",
            "aperture.upper.left",
            "aperture.top.left",
            "aperture.top",
            "aperture.top.right",
            "aperture.upper.right",
            "aperture.start",
        ],
    );
    // Source geometry follows this alternate local clock. Its mask keeps the owning visual clock.
    window["timeline"] = json!({"stages":[{"stagger_index":0,"mapping":{
        "start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":pack.source_loop_frames,
        "iterations":null,"direction":"alternate"}}]});
    json!({"id":"weather-window","width":200,"height":112,"duration_frames":pack.duration_frames,
        "seed":0x6100,"background":[0,0,0,0],"layers":[window]})
}

fn authored_scene(pack: &StudyPack) -> Result<Scene, Box<dyn Error>> {
    if pack.motion.len() < 2 || pack.motion.len() > 32 || pack.source_loop_frames == 0 {
        return Err("study requires 2–32 motion keys and a positive source loop".into());
    }
    let w = f64::from(pack.width);
    let h = f64::from(pack.height);
    let scale = (w / 640.0).min(h / 360.0);
    let mut actor = json!({"id":"main-buoy","content":{"type":"composition","composition":"signal-buoy"},
        "color":[1,1,1,1],"transform":{"x":w*0.1,"y":h*0.35,"scale_x":scale,"scale_y":scale}});
    actor["animations"] = json!([track(
        "x",
        pack.motion
            .iter()
            .map(|key| (key.frame, w * 0.1 + key.travel_x * scale))
    )]);
    let miniature = json!({"id":"reused-buoy","content":{"type":"composition","composition":"signal-buoy"},
        "color":[1,1,1,1],"transform":{"x":w*0.47,"y":h*0.61,"scale_x":scale*0.3,"scale_y":scale*0.3,"opacity":0.6},
        "timeline":{"stages":[{"stagger_index":0,"mapping":{"start_frame":0,"delay_frames":0,
            "stagger_frames":0,"duration_frames":pack.source_loop_frames,"iterations":null,"direction":"alternate"}}]}});
    let rate_note = format!(
        "SOURCE {}/{} HZ / MASK {}/{} HZ",
        pack.source_rate.numerator,
        pack.source_rate.denominator,
        pack.mask_rate.numerator,
        pack.mask_rate.denominator
    );
    let fps_note = format!(
        "{}/{} FPS / SILENT / ORIGINAL SCENE11",
        pack.fps.numerator, pack.fps.denominator
    );
    let layers = vec![
        label(
            "issue",
            "DRAWING LAB / 011",
            [w * 0.047, h * 0.033],
            10.0 * scale,
            w * 0.9,
            pack.primary,
        ),
        label(
            "headline",
            &pack.title,
            [w * 0.044, h * 0.08],
            27.0 * scale,
            w * 0.91,
            pack.ink,
        ),
        label(
            "subtitle",
            &pack.subtitle,
            [w * 0.047, h * 0.205],
            11.5 * scale,
            w * 0.9,
            pack.muted,
        ),
        rect(
            "buoy-card",
            [w * 0.0375, h * 0.31],
            [w * 0.55, h * 0.54],
            12.0 * scale,
            pack.panel,
        ),
        rect(
            "window-card",
            [w * 0.625, h * 0.31],
            [w * 0.3375, h * 0.54],
            12.0 * scale,
            pack.panel,
        ),
        label(
            "buoy-kicker",
            "01 / A DRAWN SIGNAL BUOY",
            [w * 0.06, h * 0.34],
            9.0 * scale,
            w * 0.50,
            pack.ink,
        ),
        actor,
        miniature,
        label(
            "reuse-note",
            "SAME CHILD",
            [w * 0.455, h * 0.79],
            8.0 * scale,
            w * 0.12,
            pack.muted,
        ),
        label(
            "buoy-note",
            "CONTINUOUS BOB / HELD DRAWINGS",
            [w * 0.06, h * 0.815],
            8.0 * scale,
            w * 0.51,
            pack.muted,
        ),
        label(
            "window-kicker",
            "02 / WEATHER WINDOW",
            [w * 0.647, h * 0.34],
            9.0 * scale,
            w * 0.29,
            pack.ink,
        ),
        json!({"id":"window-instance","content":{"type":"composition","composition":"weather-window"},
            "color":[1,1,1,1],"transform":{"x":w*0.638,"y":h*0.445,"scale_x":scale*0.9,"scale_y":scale*0.9}}),
        label(
            "window-note",
            "ALT SOURCE / OWNER MASK",
            [w * 0.647, h * 0.77],
            8.0 * scale,
            w * 0.29,
            pack.muted,
        ),
        label(
            "cadence-note",
            &rate_note,
            [w * 0.047, h * 0.89],
            9.0 * scale,
            w * 0.9,
            pack.primary,
        ),
        label(
            "footer",
            &fps_note,
            [w * 0.047, h * 0.946],
            8.5 * scale,
            w * 0.9,
            pack.muted,
        ),
    ];
    let scene: Scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(
        &json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":pack.name,
        "width":pack.width,"height":pack.height,"fps":pack.fps,"duration_frames":pack.duration_frames,
        "seed":pack.seed,"background":pack.background,
        "fonts":[{"id":"sans","family":"Noto Sans","path":"assets/fonts/NotoSans-Regular.ttf"}],
        "compositions":[buoy(pack),weather_window(pack)],"layers":layers}),
    )?)?;
    scene
        .validate()
        .map_err(|errors| format!("invalid study {}: {errors:?}", pack.id))?;
    Ok(scene)
}

fn phase(pack: &StudyPack, frame: u64, rate: FrameRate) -> Result<u128, Box<dyn Error>> {
    // This finite fixture oracle uses integer products directly and never calls an engine clock.
    let numerator = u128::from(frame)
        .checked_mul(u128::from(pack.fps.denominator))
        .and_then(|value| value.checked_mul(u128::from(rate.numerator)))
        .ok_or("phase numerator overflow")?;
    let denominator = u128::from(pack.fps.numerator)
        .checked_mul(u128::from(rate.denominator))
        .filter(|value| *value != 0)
        .ok_or("invalid phase denominator")?;
    Ok(numerator / denominator)
}

fn expectations(pack: &StudyPack) -> Result<Value, Box<dyn Error>> {
    let frames = [
        0, 1, 2, 3, 4, 5, 9, 10, 29, 30, 44, 45, 59, 60, 89, 90, 119, 120, 179, 180, 239,
    ]
    .into_iter()
    .filter(|frame| *frame < pack.duration_frames)
    .collect::<Vec<_>>();
    let rows = frames.iter().map(|frame| {
        let cycle = frame / pack.source_loop_frames;
        let offset = frame % pack.source_loop_frames;
        let local = if cycle.is_multiple_of(2) { offset } else { pack.source_loop_frames-1-offset };
        Ok(json!({"frame":frame,"buoy_source_phase":phase(pack,*frame,pack.source_rate)?.to_string(),
            "window_source_local_frame":local,"window_source_phase":phase(pack,local,pack.source_rate)?.to_string(),
            "window_mask_owner_phase":phase(pack,*frame,pack.mask_rate)?.to_string()}))
    }).collect::<Result<Vec<_>,Box<dyn Error>>>()?;
    Ok(
        json!({"schema_version":rve_scene::SCHEMA_VERSION,"size":[pack.width,pack.height],"fps":pack.fps,"frames":pack.duration_frames,
        "audio":false,"source_rate_hz":pack.source_rate,"mask_rate_hz":pack.mask_rate,
        "amplitude_source_local":[pack.amplitude,pack.amplitude],"native_buoy_size":[240,168],
        "native_window_size":[200,112],"source_loop_frames":pack.source_loop_frames,
        "control_slots":{"shell":20,"mast":4,"wake":7,"weather_source":9,"weather_mask":26},
        "explicit_closing_aliases":{"shell":["outer.start","hole.start"],"weather_source":["band.start"],
            "weather_mask":["window.start","aperture.start"]},"integer_phase_oracle":rows,
        "oracle_scope":"Finite authored integer times derived by direct rational arithmetic; phase strings avoid a JSON u128 assumption. This does not predict random offsets, prepared contours or rendered pixels.",
        "recommended_frames":frames,"shuffled_seek_order":[30,0,10,30],
        "font_sha256":"b85c38ecea8a7cfb39c24e395a4007474fa5a4fc864f6ee33309eb4948d232d5",
        "authorship":"Original buoy, weather aperture, geometry, text, palette and motion. No reference art, prompt, music or code copied.",
        "limits":"Held local geometry coexists with continuously changing affine placement, so equal drawing phases do not imply identical full frames. This short silent fixture is not 1080p throughput, all-style completion, perfect tangent/topology preservation or human review."}),
    )
}

fn packs() -> Result<Vec<StudyPack>, Box<dyn Error>> {
    let bytes = if let Some(path) = std::env::args_os().nth(2) {
        let file = fs::File::open(path)?;
        let mut bytes = Vec::new();
        file.take(65_537).read_to_end(&mut bytes)?;
        if bytes.len() > 65_536 {
            return Err("study packs exceed 64 KiB".into());
        }
        bytes
    } else {
        include_bytes!("../../../examples/line-boil-study/packs.json").to_vec()
    };
    let packs: Vec<StudyPack> = serde_json::from_slice(&bytes)?;
    if packs.is_empty() || packs.len() > 8 {
        return Err("provide 1–8 study packs".into());
    }
    let mut ids = std::collections::BTreeSet::new();
    for pack in &packs {
        if pack.id.is_empty()
            || pack.id.len() > 64
            || !pack
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            || !ids.insert(pack.id.as_str())
        {
            return Err("study IDs must be unique 1–64 ASCII letters/digits/hyphens".into());
        }
    }
    if packs[0].id != "scene" {
        return Err("first study ID must be scene for the exclusive project helper".into());
    }
    Ok(packs)
}

fn main() -> Result<(), Box<dyn Error>> {
    let directory = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| "examples/line-boil-study".into());
    let packs = packs()?;
    let scenes = packs
        .iter()
        .map(authored_scene)
        .collect::<Result<Vec<_>, _>>()?;
    let expected = packs
        .iter()
        .map(expectations)
        .collect::<Result<Vec<_>, _>>()?;
    // The existing exclusive project helper supplies the pinned local Noto font and OFL text.
    rve_project::create_project(&directory, "flat-vector")?;
    for (index, ((pack, scene), oracle)) in packs.iter().zip(scenes).zip(expected).enumerate() {
        let path = directory.join(format!("{}.json", pack.id));
        let bytes = serde_json::to_vec_pretty(&scene)?;
        if index == 0 {
            // Only the placeholder just created by this process is replaced; existing destinations refuse creation above.
            rve_project::atomic_write(&path, &bytes)?;
        } else {
            rve_project::atomic_write_new(&path, &bytes)?;
        }
        rve_project::atomic_write_new(
            &directory.join(format!("{}.expectations.json", pack.id)),
            &serde_json::to_vec_pretty(&oracle)?,
        )?;
        let project = rve_project::Project::open(&path)?;
        println!(
            "{}",
            json!({"scene":project.scene_path,"schema_version":rve_scene::SCHEMA_VERSION,"frames":pack.duration_frames,
            "size":[pack.width,pack.height],"fps":pack.fps,"content_hash":project.content_hash,
            "source_rate_hz":pack.source_rate,"mask_rate_hz":pack.mask_rate})
        );
    }
    rve_project::atomic_write_new(
        &directory.join("packs.json"),
        &serde_json::to_vec_pretty(&packs)?,
    )?;
    rve_project::atomic_write_new(
        &directory.join("README.md"),
        include_bytes!("../../../examples/line-boil-study/README.md"),
    )?;
    Ok(())
}
