//! Author an original reusable signal robot, acting palettes and independent FK landmarks.
// Generated scenes and their receipts use the current scene schema.
use rve_scene::Scene;
use serde_json::{Value, json};
use std::{error::Error, fs, io::Write, path::PathBuf};

const FRAMES: u64 = 240;
const INK: [f64; 4] = [0.035, 0.055, 0.07, 1.0];
const PANEL: [f64; 4] = [0.055, 0.09, 0.115, 1.0];
const TEAL: [f64; 4] = [0.30, 0.83, 0.74, 1.0];
const TEAL_DARK: [f64; 4] = [0.13, 0.43, 0.43, 1.0];
const CORAL: [f64; 4] = [0.96, 0.43, 0.34, 1.0];
const CREAM: [f64; 4] = [0.88, 0.93, 0.90, 1.0];
const MUTED: [f64; 4] = [0.39, 0.52, 0.57, 1.0];
const GOLD: [f64; 4] = [1.0, 0.75, 0.32, 1.0];

fn rect(id: &str, x: f64, y: f64, w: f64, h: f64, r: f64, color: [f64; 4]) -> Value {
    json!({"id":id,"content":{"type":"rect","width":w,"height":h,"radius":r},
        "transform":{"x":x,"y":y},"color":color})
}
fn circle(id: &str, x: f64, y: f64, radius: f64, color: [f64; 4]) -> Value {
    json!({"id":id,"content":{"type":"circle","radius":radius},
        "transform":{"x":x,"y":y},"color":color})
}
fn label(id: &str, value: &str, x: f64, y: f64, size: f64, width: f64, color: [f64; 4]) -> Value {
    json!({"id":id,"content":{"type":"text","text":value,"font":"sans","size":size,"max_width":width},
        "transform":{"x":x,"y":y},"color":color})
}
fn attach(mut layer: Value, bone: &str) -> Value {
    layer["rig_attachment"] = json!({"bone":bone,"mask_space":"owner"});
    layer
}
fn bone(id: &str, parent: Option<&str>, x: f64, y: f64) -> Value {
    json!({"id":id,"parent":parent,"rest":{"x":x,"y":y}})
}
fn key(frame: u64, value: &str) -> Value {
    json!({"frame":frame,"value":value,"easing":{"type":"cubic_bezier","x1":0.4,"y1":0,"x2":0.2,"y2":1}})
}
fn step(frame: u64, value: &str) -> Value {
    json!({"frame":frame,"value":value,"easing":{"type":"step"}})
}
fn pose(id: &str, channels: &[(&str, f64)]) -> Value {
    json!({"id":id,"bones":channels.iter().map(|(bone,angle)|
        json!({"bone":bone,"delta":{"rotation_degrees":angle}})).collect::<Vec<_>>()})
}
fn expression(id: &str, face: &str, holding: bool) -> Value {
    let blink = face == "blink";
    let surprised = face == "surprised";
    let smile = face == "happy" || blink;
    let mut parts = Vec::new();
    // Alternative art starts at alpha one; named states select its visibility without hidden defaults.
    for (layer, visible) in [
        ("eye-left", !blink),
        ("eye-right", !blink),
        ("lid-left", blink),
        ("lid-right", blink),
        ("mouth-neutral", !smile && !surprised),
        ("mouth-smile", smile),
        ("mouth-surprise", surprised),
        ("token-standing", !holding),
        ("token-standing-core", !holding),
        ("token-held", holding),
        ("token-held-core", holding),
    ] {
        parts.push(json!({"layer":layer,"delta":{"opacity":if visible {1} else {0}}}));
    }
    let brow = if surprised {
        -7.0
    } else if smile {
        -2.0
    } else {
        0.0
    };
    parts.push(json!({"layer":"brow-left","delta":{"y":brow,"rotation_degrees":if smile {-9.0} else {0.0}}}));
    parts.push(json!({"layer":"brow-right","delta":{"y":brow,"rotation_degrees":if smile {9.0} else {0.0}}}));
    json!({"id":id,"parts":parts})
}
fn playback(alternate: bool) -> Value {
    if alternate {
        json!({"poses":[key(0,"idle"),key(38,"lift"),key(70,"wave-a"),key(105,"wave-b"),
            key(142,"wave-a"),key(180,"settle"),key(239,"idle")],
            "expressions":[step(0,"happy"),step(90,"blink"),step(96,"happy"),step(180,"grip"),step(210,"happy")]})
    } else {
        json!({"poses":[key(0,"idle"),key(24,"anticipate"),key(60,"reach"),key(64,"reach"),
            key(96,"lift"),key(120,"wave-a"),key(148,"wave-b"),key(176,"wave-a"),
            key(208,"settle"),key(239,"idle")],
            "expressions":[step(0,"neutral"),step(32,"curious"),step(60,"grip"),step(84,"happy"),
            step(184,"blink"),step(190,"happy")]})
    }
}

fn robot() -> Value {
    let sqrt3 = 3_f64.sqrt();
    let token = [230.0 + 36.0 * sqrt3, 201.0];
    let mut layers = vec![
        rect(
            "floor-shadow",
            108.,
            292.,
            164.,
            10.,
            5.,
            [0.025, 0.045, 0.06, 1.],
        ),
        rect("token-pedestal", token[0] - 4., 220., 8., 16., 3., MUTED),
        rect("token-plinth", token[0] - 29., 234., 58., 6., 3., TEAL_DARK),
        circle("token-standing", token[0], token[1], 12., GOLD),
        circle("token-standing-core", token[0], token[1], 4., INK),
        attach(
            rect("arm-left", -10., 0., 20., 45., 10., TEAL_DARK),
            "upper-left",
        ),
        attach(
            rect("forearm-left", -9., 0., 18., 45., 9., TEAL),
            "lower-left",
        ),
        attach(circle("elbow-left", 0., 0., 11., CORAL), "lower-left"),
        attach(circle("hand-left", 0., 0., 14., CREAM), "hand-left"),
        attach(
            rect("thigh-left", -12., 0., 24., 30., 10., TEAL_DARK),
            "thigh-left",
        ),
        attach(rect("shin-left", -10., 0., 20., 31., 9., TEAL), "shin-left"),
        attach(
            rect("boot-left", -20., -8., 45., 20., 9., CREAM),
            "foot-left",
        ),
        attach(
            rect("thigh-right", -12., 0., 24., 30., 10., TEAL_DARK),
            "thigh-right",
        ),
        attach(
            rect("shin-right", -10., 0., 20., 31., 9., TEAL),
            "shin-right",
        ),
        attach(
            rect("boot-right", -20., -8., 45., 20., 9., CREAM),
            "foot-right",
        ),
        attach(rect("body", -41., -35., 82., 87., 21., CREAM), "root"),
        attach(
            rect("chest-panel", -29., -18., 58., 43., 12., TEAL_DARK),
            "root",
        ),
        attach(rect("chest-line-a", -17., -6., 25., 4., 2., TEAL), "root"),
        attach(rect("chest-line-b", -17., 3., 34., 4., 2., TEAL), "root"),
        attach(circle("chest-led", 17., -4., 4., GOLD), "root"),
        attach(rect("neck", -13., -4., 26., 22., 6., CORAL), "head"),
        attach(
            rect("arm-right", -10., 0., 20., 45., 10., TEAL_DARK),
            "upper-right",
        ),
        attach(
            rect("forearm-right", -9., 0., 18., 45., 9., TEAL),
            "lower-right",
        ),
        attach(circle("elbow-right", 0., 0., 11., CORAL), "lower-right"),
        attach(circle("hand-right", 0., 0., 14., CREAM), "hand-right"),
        attach(circle("token-held", 0., -18., 12., GOLD), "hand-right"),
        attach(circle("token-held-core", 0., -18., 4., INK), "hand-right"),
        attach(
            rect("antenna-stem", -3., -23., 6., 25., 3., CREAM),
            "antenna",
        ),
        attach(circle("antenna-tip", 0., -23., 7., CORAL), "antenna"),
        attach(circle("ear-left", -57., 0., 9., CORAL), "head"),
        attach(circle("ear-right", 57., 0., 9., CORAL), "head"),
        attach(rect("head-shell", -57., -39., 114., 78., 26., TEAL), "head"),
        attach(rect("face-panel", -43., -21., 86., 42., 16., INK), "head"),
        attach(circle("eye-left", -19., -3., 6., CREAM), "head"),
        attach(circle("eye-right", 19., -3., 6., CREAM), "head"),
        attach(rect("lid-left", -26., -3., 14., 4., 2., CREAM), "head"),
        attach(rect("lid-right", 12., -3., 14., 4., 2., CREAM), "head"),
        attach(rect("brow-left", -28., -17., 18., 3., 1.5, CREAM), "head"),
        attach(rect("brow-right", 10., -17., 18., 3., 1.5, CREAM), "head"),
        attach(rect("mouth-neutral", -9., 13., 18., 3., 1.5, CORAL), "head"),
        attach(circle("mouth-surprise", 0., 13., 6., CORAL), "head"),
    ];
    layers.push(attach(json!({"id":"mouth-smile","color":CORAL,
        "content":{"type":"vector","shape":{"source":{"type":"inline","path":{"commands":[
            {"type":"move","to":[-13,9]}, {"type":"cubic","control1":[-7,20],"control2":[7,20],"to":[13,9]}]}},
            "fill":false,"stroke":{"width":3,"line_cap":"round","line_join":"round"}}}}),"head"));
    layers.push(attach(
        circle("hand-joint-marker", 0., 0., 2.5, INK),
        "hand-right",
    ));
    let mut anticipate = pose(
        "anticipate",
        &[
            ("head", -8.),
            ("upper-right", 15.),
            ("lower-right", 15.),
            ("upper-left", 10.),
        ],
    );
    anticipate["bones"]
        .as_array_mut()
        .unwrap()
        .push(json!({"bone":"root","delta":{"y":6,"rotation_degrees":-3}}));
    // Parent IDs, not declaration order, define this forest; the hand deliberately precedes its ancestors.
    let bones = vec![
        bone("root", None, 190., 170.),
        bone("head", Some("root"), 0., -70.),
        bone("antenna", Some("head"), 0., -39.),
        bone("hand-right", Some("lower-right"), 0., 45.),
        bone("lower-right", Some("upper-right"), 0., 45.),
        bone("upper-right", Some("root"), 40., -5.),
        bone("upper-left", Some("root"), -40., -5.),
        bone("lower-left", Some("upper-left"), 0., 45.),
        bone("hand-left", Some("lower-left"), 0., 45.),
        bone("thigh-left", Some("root"), -22., 48.),
        bone("shin-left", Some("thigh-left"), 0., 30.),
        bone("foot-left", Some("shin-left"), 0., 31.),
        bone("thigh-right", Some("root"), 22., 48.),
        bone("shin-right", Some("thigh-right"), 0., 30.),
        bone("foot-right", Some("shin-right"), 0., 31.),
    ];
    json!({"id":"signal-robot","width":400,"height":320,"duration_frames":FRAMES,"background":[0,0,0,0],
        "layers":layers,"rig":{"bones":bones,
            "poses":[pose("idle",&[]),anticipate,pose("reach",&[("upper-right",-60.),("head",5.)]),
                pose("lift",&[("upper-right",-130.),("lower-right",15.),("hand-right",-15.),("head",7.)]),
                pose("wave-a",&[("upper-right",-150.),("lower-right",-8.),("hand-right",-5.),("head",-5.)]),
                pose("wave-b",&[("upper-right",-115.),("lower-right",35.),("hand-right",10.),("head",6.)]),
                pose("settle",&[("upper-right",-45.),("lower-right",25.)])],
            "expressions":[expression("neutral","neutral",false),expression("curious","surprised",false),
                expression("grip","surprised",true),expression("happy","happy",true),expression("blink","blink",true)],
            "playback":playback(false)}})
}

fn shear_control() -> Value {
    let mut shape = attach(
        rect("sheared-block", -14., -8., 28., 16., 3., CORAL),
        "turn",
    );
    shape["gradient"] = json!({"type":"linear","start":[-14,0],"end":[14,0],
        "stops":[{"offset":0,"color":CORAL},{"offset":1,"color":GOLD}]});
    json!({"id":"shear-control","width":132,"height":90,"duration_frames":FRAMES,
        "background":[0,0,0,0],"rig":{"bones":[
            {"id":"stretch","rest":{"x":58,"y":42,"scale_x":2,"scale_y":1}},
            {"id":"turn","parent":"stretch","rest":{"rotation_degrees":45}}]},
        "layers":[shape,circle("origin",58.,42.,2.5,CREAM),attach(circle("tip",10.,0.,2.5,INK),"turn")]})
}

fn authored_scene() -> Result<Scene, Box<dyn Error>> {
    let mut main = json!({"id":"main-actor","content":{"type":"composition","composition":"signal-robot"},
        "color":[1,1,1,1],"transform":{"x":104,"y":147}});
    // A small parent scale affects the completed character, not individual bone opacities.
    main["animations"] = json!([{"property":"scale_x","keyframes":[{"frame":0,"value":1},{"frame":239,"value":1.015}]},
        {"property":"scale_y","keyframes":[{"frame":0,"value":1},{"frame":239,"value":1.015}]}]);
    let second = json!({"id":"answering-actor","content":{"type":"composition","composition":"signal-robot"},
        "color":[1,1,1,1],"transform":{"x":652,"y":137,"scale_x":0.55,"scale_y":0.55,"opacity":0.5},
        "rig_playback":playback(true)});
    let mut layers = vec![
        rect("rule", 40., 20., 880., 1., 0., TEAL_DARK),
        label(
            "eyebrow",
            "RVE  /  CHARACTER LAB 08",
            40.,
            30.,
            11.,
            800.,
            TEAL,
        ),
        label(
            "headline",
            "Small joints. Clear intent.",
            38.,
            49.,
            35.,
            870.,
            CREAM,
        ),
        label(
            "deck",
            "One reusable rig. Two performances.",
            40.,
            99.,
            14.,
            800.,
            MUTED,
        ),
        rect("main-card", 40., 134., 560., 348., 18., PANEL),
        rect("answer-card", 620., 134., 300., 188., 18., PANEL),
        rect("shear-card", 620., 338., 300., 144., 18., PANEL),
        label(
            "main-kicker",
            "01 / PICK UP A SIGNAL",
            58.,
            150.,
            11.,
            450.,
            TEAL,
        ),
        label("answer-kicker", "02 / ANSWER", 638., 150., 11., 250., TEAL),
        main,
        second,
        label(
            "answer-note",
            "ALT PLAYBACK / GROUP ALPHA 0.5",
            638.,
            299.,
            10.,
            266.,
            MUTED,
        ),
        label(
            "shear-kicker",
            "03 / SHEAR SURVIVES",
            638.,
            353.,
            11.,
            266.,
            TEAL,
        ),
        json!({"id":"shear-instance","content":{"type":"composition","composition":"shear-control"},
            "color":[1,1,1,1],"transform":{"x":634,"y":377}}),
        label(
            "matrix-note",
            "S(2,1) then R(45)",
            766.,
            393.,
            11.,
            144.,
            CREAM,
        ),
        label(
            "matrix-dot",
            "column dot = -1.5",
            766.,
            414.,
            11.,
            144.,
            MUTED,
        ),
        label(
            "footer",
            "4 SECONDS  /  15 BONES  /  NAMED POSES + EXPRESSIONS  /  ORIGINAL STUDY",
            40.,
            506.,
            10.,
            880.,
            MUTED,
        ),
    ];
    for (index, (start, end, caption)) in [
        (0, 24, "REST"),
        (24, 60, "ANTICIPATE"),
        (60, 84, "REACH + GRIP"),
        (84, 112, "LIFT"),
        (112, 184, "WAVE"),
        (184, 208, "BLINK"),
        (208, 240, "HOLD + SETTLE"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut phase = label(
            &format!("phase-{index}"),
            caption,
            58.,
            456.,
            12.,
            480.,
            CREAM,
        );
        phase["start_frame"] = json!(start);
        phase["end_frame"] = json!(end);
        layers.push(phase);
    }
    // Frame60 is an authored pickup landmark: these crosshair arms are independent of FK evaluation.
    let scale60 = 1.0 + 0.015 * 60.0 / 239.0;
    let hand = [
        104.0 + scale60 * (230.0 + 45.0 * 3_f64.sqrt()),
        147.0 + scale60 * 210.0,
    ];
    for (id, x, y, w, h) in [
        ("oracle-left", hand[0] - 9., hand[1] - 0.5, 5., 1.),
        ("oracle-right", hand[0] + 4., hand[1] - 0.5, 5., 1.),
        ("oracle-top", hand[0] - 0.5, hand[1] - 9., 1., 5.),
        ("oracle-bottom", hand[0] - 0.5, hand[1] + 4., 1., 5.),
    ] {
        let mut marker = rect(id, x, y, w, h, 0., CORAL);
        marker["start_frame"] = json!(60);
        marker["end_frame"] = json!(61);
        layers.push(marker);
    }
    let scene: Scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(
        &json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"Signal / original rig acting study",
        "width":960,"height":540,"fps":{"numerator":60,"denominator":1},"duration_frames":FRAMES,
        "seed":81,"background":INK,"fonts":[{"id":"sans","path":"assets/fonts/NotoSans-Regular.ttf","family":"Noto Sans"}],
        "layers":layers,"compositions":[robot(),shear_control()]}),
    )?)?;
    scene
        .validate()
        .map_err(|errors| format!("invalid authored rig study: {errors:?}"))?;
    Ok(scene)
}

fn expectations() -> Value {
    let s = 1.0 + 0.015 * 60.0 / 239.0;
    let h = [230.0 + 45.0 * 3_f64.sqrt(), 210.0];
    let t = [230.0 + 36.0 * 3_f64.sqrt(), 201.0];
    json!({"authorship":"original geometric robot, acting, layout and token; no reference assets or character source copied",
        "schema_version":rve_scene::SCHEMA_VERSION,"size":[960,540],"fps":[60,1],"frames":FRAMES,"audio":false,
        "bones_in_robot":15,"main_instance":{"origin":[104,147],"scale_at_frame60":s},
        "pickup_frame":60,"pickup_hand_local":h,"pickup_token_local":t,
        "pickup_hand_root":[104.0+s*h[0],147.0+s*h[1]],
        "pickup_token_root":[104.0+s*t[0],147.0+s*t[1]],
        "pickup_derivation":"shoulder=(230,165), two45px segments at -60deg: hand=(230+45sqrt3,210); token=(0,-18) in that hand frame gives (230+36sqrt3,201)",
        "shear":{"native_origin":[58,42],"columns":[[2_f64.sqrt(),1.0/2_f64.sqrt()],[-2_f64.sqrt(),1.0/2_f64.sqrt()]],
            "column_dot":-1.5,"tip_local":[10,0],"tip_native":[58.0+10.0*2_f64.sqrt(),42.0+10.0/2_f64.sqrt()],
            "tip_root":[634.0+58.0+10.0*2_f64.sqrt(),377.0+42.0+10.0/2_f64.sqrt()]},
        "second_instance":{"origin":[652,137],"scale":0.55,"group_opacity":0.5,"playback_override":true},
        "main_pose_frames":[0,24,60,64,96,120,148,176,208,239],
        "main_expression_frames":[0,32,60,84,184,190],"blink_half_open_frames":[184,190],
        "recommended_frames":[0,24,59,60,64,96,120,148,176,184,190,208,239],
        "font_sha256":"b85c38ecea8a7cfb39c24e395a4007474fa5a4fc864f6ee33309eb4948d232d5",
        "limits":"Manual analytic landmarks and authored state keys only; no IK, skinning, full3D, lip sync, copied mascot, human review or real-time claim. Silent sample; root-cue integration has separate engine tests."})
}

const README: &str = r#"# Signal / original rig acting study

An independently drawn geometric signal robot demonstrates scene-v8 forward kinematics, named local poses and facial expression palettes. The 960×540,60FPS,240-frame silent scene is four seconds. Its15-bone forest uses stable parent IDs, including a deliberately non-topological declaration order. The character anticipates, reaches for an amber signal token, lifts it, waves, blinks and settles. Named expressions select separate mouth/eyelid artwork and move brows; this is authored acting, not mesh deformation or automatic lip sync.

The character is one reusable400×320 composition. A smaller second instance replaces the complete playback with a different performance and applies0.5 group opacity to the completed float character. Bones have no alpha. A parent scale1→1.015 gently changes the main completed character, preserving native viewport bounds. The right-hand dot and a one-frame root crosshair at frame60 expose an independently calculated pickup landmark. A separate S(2,1)→R(45°) rig produces genuine shear; its columns have dot product−1.5 and cannot be reproduced by discarding shear into a single TRS.

`expectations.json` derives hand/token coordinates and the shear tip using ordinary trigonometry, not the engine evaluator. At frame60 the shoulder is(230,165), its two45px segments point at−60°, giving hand(230+45√3,210). The token center is(0,−18) in the hand frame, hence(230+36√3,201). Standing and held token variants switch with an explicit step key at that pickup pose. Camera/FK/root-audio-clock interactions have separate permanent engine fixtures; this visual-only example introduces no audio or inferred cues.

```sh
cargo run --locked -p rve-cli --example create_rig_project -- artifacts/rig-study-new
cargo build --release --locked -p rve-cli --features gpu
.target/release/rve preview examples/rig-study/scene.json --frame 120 --backend cpu --output artifacts/rig-cpu-120.png
.target/release/rve preview examples/rig-study/scene.json --frame 120 --backend gpu --output artifacts/rig-metal-120.png
.target/release/rve render examples/rig-study/scene.json --backend gpu --output artifacts/rig-study.mp4 --speed 10 --quantizer 120 --threads 2
artifacts/v3-release-bin/rve-verify-media artifacts/rig-study.mp4 --expected-frames 240 --width 960 --height 540 --fps-num 60 --fps-den 1
```

Generation refuses an existing destination. These commands are reproduction instructions, not final export/decode/performance evidence. The engine's normal shapes/vectors, rig palette data and composition controls perform all animation; no renderer branch recognizes this sample. All geometry, robot design, wording and acting were authored independently. No reference mascot, music, art or code was copied. Noto Sans is the unmodified pinned local font with its SIL OFL1.1 text in `assets/fonts/`; the hash is recorded in expectations. All generated files stay on KIOXIA.

CPU/Metal frame comparisons, full independent movie decode, benchmark conditions and external human review remain separate acceptance evidence. AI technical image inspection is not human review. This scene does not claim IK, skinning, constraints, arbitrary3D, automatic lip sync or real-time rendering.
"#;

fn write_new(path: &std::path::Path, bytes: &[u8]) -> Result<(), Box<dyn Error>> {
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
fn main() -> Result<(), Box<dyn Error>> {
    let directory = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("examples/rig-study"));
    let scene = authored_scene()?;
    fs::create_dir(&directory)?;
    fs::create_dir(directory.join("assets"))?;
    fs::create_dir(directory.join("assets/fonts"))?;
    write_new(
        &directory.join("assets/fonts/NotoSans-Regular.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )?;
    write_new(
        &directory.join("assets/fonts/OFL.txt"),
        include_bytes!("../../../assets/fonts/OFL.txt"),
    )?;
    write_new(
        &directory.join("scene.json"),
        &serde_json::to_vec_pretty(&scene)?,
    )?;
    write_new(
        &directory.join("expectations.json"),
        &serde_json::to_vec_pretty(&expectations())?,
    )?;
    write_new(&directory.join("README.md"), README.as_bytes())?;
    // Real admission uses the immutable asset/font snapshot shared by ordinary project clients.
    let project = rve_project::Project::open(&directory.join("scene.json"))?;
    println!(
        "{}",
        json!({"scene":project.scene_path,"schema_version":rve_scene::SCHEMA_VERSION,"frames":FRAMES,
        "size":[960,540],"fps":60,"audio":false,"content_hash":project.content_hash,
        "authorship":"original robot, geometry, acting and analytic landmarks; no external art"})
    );
    Ok(())
}
