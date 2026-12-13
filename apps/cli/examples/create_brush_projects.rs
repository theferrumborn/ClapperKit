//! Original nursery instruments, generated from bounded, reusable authoring data.

// Generated scenes and their receipts use the current scene schema.
use rve_scene::Scene;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, error::Error, fs, io::Read, path::PathBuf};

const FRAMES: u64 = 300;
const NATIVE: u32 = 480;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Plant {
    name: String,
    height: f64,
    bend: f64,
    reach: f64,
    width: f64,
    lean: f64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Pack {
    id: String,
    name: String,
    title: String,
    subtitle: String,
    chapters: [String; 2],
    width: u32,
    height: u32,
    seed: u64,
    reveal_windows: [[u64; 2]; 3],
    chapter_frame: u64,
    blink_frame: u64,
    plants: Vec<Plant>,
    paper: [f64; 4],
    panel: [f64; 4],
    ink: [f64; 4],
    muted: [f64; 4],
    pigments: [[f64; 4]; 3],
}

fn rect(id: &str, at: [f64; 2], size: [f64; 2], radius: f64, color: [f64; 4]) -> Value {
    json!({"id":id,"content":{"type":"rect","width":size[0],"height":size[1],"radius":radius},
        "transform":{"x":at[0],"y":at[1]},"color":color})
}

fn label(id: &str, text: &str, at: [f64; 2], size: f64, width: f64, color: [f64; 4]) -> Value {
    json!({"id":id,"content":{"type":"text","text":text,"font":"sans","size":size,"max_width":width},
        "transform":{"x":at[0],"y":at[1]},"color":color})
}

fn attach(mut layer: Value, bone: &str) -> Value {
    layer["rig_attachment"] = json!({"bone":bone,"mask_space":"owner"});
    layer
}

fn track(property: &str, keys: &[(u64, f64)]) -> Value {
    json!({"property":property,"keyframes":keys.iter().map(|(frame,value)|
        json!({"frame":frame,"value":value,"easing":{"type":"linear"}})).collect::<Vec<_>>()})
}

fn inline(points: [[f64; 2]; 7]) -> Value {
    // Two cubic segments share their middle anchor; all seven slots have stable authored IDs.
    json!({"type":"inline","path":{"commands":[{"type":"move","to":points[0]},
        {"type":"cubic","control1":points[1],"control2":points[2],"to":points[3]},
        {"type":"cubic","control1":points[4],"control2":points[5],"to":points[6]}]}})
}

fn paths(plant: &Plant) -> [[[f64; 2]; 7]; 3] {
    let (h, b, r) = (plant.height, plant.bend, plant.reach);
    [
        [
            [0., 0.],
            [-8., -h * 0.25],
            [b, -h * 0.45],
            [b, -h * 0.58],
            [b + 5., -h * 0.75],
            [b - 4., -h * 0.9],
            [b, -h],
        ],
        [
            [b, -h * 0.53],
            [-r * 0.5, -h * 0.9],
            [-r, -h * 0.85],
            [-r, -h * 0.64],
            [-r, -h * 0.45],
            [-r * 0.3, -h * 0.43],
            [b + 6., -h * 0.56],
        ],
        [
            [b - 6., -h * 0.7],
            [r * 0.35, -h * 1.02],
            [r, -h * 1.06],
            [r, -h * 0.84],
            [r, -h * 0.64],
            [r * 0.35, -h * 0.61],
            [b - 2., -h * 0.7],
        ],
    ]
}

fn brush(pack: &Pack, plant: &Plant, item: usize, stroke: usize, path: [[f64; 2]; 7]) -> Value {
    let id = format!("plant-{item}-stroke-{stroke}");
    let [begin, end] = pack.reveal_windows[stroke];
    let mut keys = vec![json!({"frame":0,"range":{"start":0,"end":0}})];
    if begin != 0 {
        keys.push(json!({"frame":begin,"range":{"start":0,"end":0}}));
    }
    keys.push(json!({"frame":end,"range":{"start":0,"end":1}}));
    let mut value = json!({"id":id,"color":pack.pigments[stroke],
        "content":{"type":"brush_stroke","stroke":{
            "source":inline(path),"reveal":{"keyframes":keys},
            "width":plant.width,"spacing":12.,
            "tip":{"aspect":1.1,"angle_deg":7.,"hardness":0.38},
            "opacity":0.48,"pigment_variation":0.22,"jitter":0.025,
            "grain":{"amount":0.48,"cell_size":2.6},
            "seed":pack.seed ^ (item as u64 * 17 + stroke as u64 + 1)}},
        "geometry":{"source_boil":{"path_id":id,
            "drawing_rate_hz":{"numerator":12,"denominator":1},"amplitude":[0.35,0.35],
            "seed":0x13b01_u64 + item as u64,"point_ids":["base","a1","a2","middle","b1","b2","tip"]}}});
    if stroke == 2 {
        let mut target = path;
        target[2][0] += 4.;
        target[3][0] += 5.;
        target[4][0] += 4.;
        value["content"]["stroke"]["morph"] = json!({"target":inline(target),"keyframes":[
            {"frame":0,"progress":0},{"frame":pack.chapter_frame,"progress":0},
            {"frame":pack.chapter_frame+36,"progress":1},{"frame":299,"progress":1}]});
    }
    attach(value, &format!("plant-{item}"))
}

fn nursery(pack: &Pack) -> Value {
    let mut layers = vec![rect("bed", [28., 392.], [424., 2.], 1., pack.muted)];
    let mut bones = Vec::new();
    let mut rest = Vec::new();
    let mut greet = Vec::new();
    let mut expressions = [Vec::new(), Vec::new()];
    for (index, plant) in pack.plants.iter().enumerate() {
        let bone = format!("plant-{index}");
        let cx = 480. * (index as f64 + 0.5) / pack.plants.len() as f64;
        bones.push(json!({"id":bone,"rest":{"x":cx,"y":338.}}));
        rest.push(json!({"bone":bone,"delta":{"rotation_degrees":0.}}));
        greet.push(json!({"bone":bone,"delta":{"rotation_degrees":plant.lean,"y":-3.}}));
        layers.push(rect(
            &format!("pot-{index}"),
            [cx - 40., 326.],
            [80., 64.],
            12.,
            pack.pigments[2],
        ));
        layers.push(rect(
            &format!("rim-{index}"),
            [cx - 46., 323.],
            [92., 11.],
            5.,
            pack.ink,
        ));
        for mark in 0..4 {
            layers.push(rect(
                &format!("tick-{index}-{mark}"),
                [cx - 25., 344. + 9. * mark as f64],
                [if mark == 0 { 14. } else { 8. }, 1.],
                0.,
                pack.paper,
            ));
        }
        for (stroke, path) in paths(plant).into_iter().enumerate() {
            layers.push(brush(pack, plant, index, stroke, path));
        }
        for side in [-1, 1] {
            let open_id = format!("eye-{index}-{side}");
            let lid_id = format!("lid-{index}-{side}");
            let eye_y = -plant.height * 0.52;
            layers.push(attach(
                json!({"id":open_id,"color":pack.ink,
                "content":{"type":"circle","radius":2.6},
                "transform":{"x":f64::from(side)*7.,"y":eye_y},
                "start_frame":pack.reveal_windows[2][1]}),
                &bone,
            ));
            let mut lid = rect(
                &lid_id,
                [f64::from(side) * 7. - 3., eye_y],
                [6., 1.5],
                0.75,
                pack.ink,
            );
            lid["start_frame"] = json!(pack.reveal_windows[2][1]);
            layers.push(attach(lid, &bone));
            expressions[0].push(json!({"layer":open_id,"delta":{"opacity":1.}}));
            expressions[0].push(json!({"layer":lid_id,"delta":{"opacity":0.}}));
            expressions[1].push(json!({"layer":open_id,"delta":{"opacity":0.}}));
            expressions[1].push(json!({"layer":lid_id,"delta":{"opacity":1.}}));
        }
        layers.push(label(
            &format!("name-{index}"),
            &plant.name,
            [cx - 64., 414.],
            12.,
            128.,
            pack.ink,
        ));
        layers.push(label(
            &format!("number-{index}"),
            &format!("0{}", index + 1),
            [cx - 12., 362.],
            12.,
            35.,
            pack.paper,
        ));
    }
    // Named pose interpolation moves the completed local brush and its eyes together.
    json!({"id":"nursery","width":NATIVE,"height":NATIVE,"duration_frames":FRAMES,
        "seed":pack.seed,"background":[0,0,0,0],"layers":layers,
        "rig":{"bones":bones,"poses":[{"id":"rest","bones":rest},{"id":"greet","bones":greet}],
            "expressions":[{"id":"awake","parts":expressions[0]},{"id":"blink","parts":expressions[1]}],
            "playback":{"poses":[{"frame":0,"value":"rest"},
                {"frame":pack.chapter_frame,"value":"rest"},{"frame":pack.chapter_frame+36,"value":"greet"},
                {"frame":290,"value":"rest"}],
                "expressions":[{"frame":0,"value":"awake","easing":{"type":"step"}},
                    {"frame":pack.blink_frame,"value":"blink","easing":{"type":"step"}},
                    {"frame":pack.blink_frame+6,"value":"awake","easing":{"type":"step"}}]}}})
}

fn authored_scene(pack: &Pack) -> Result<Scene, Box<dyn Error>> {
    let w = f64::from(pack.width);
    let h = f64::from(pack.height);
    let portrait = h > w;
    let unit = w.min(h) / if portrait { 720. } else { 1080. };
    let margin = 64. * unit;
    let (art_x, art_y, art_scale) = if portrait {
        (72. * unit, 270. * unit, 1.2 * unit)
    } else {
        (890. * unit, 110. * unit, 1.85 * unit)
    };
    let text_width = if portrait {
        w - 2. * margin
    } else {
        760. * unit
    };
    let mut layers = vec![
        rect(
            "top-rule",
            [margin, 49. * unit],
            [w - 2. * margin, 2. * unit],
            0.,
            pack.ink,
        ),
        label(
            "edition",
            "THE LITTLE NURSERY / 013",
            [margin, 68. * unit],
            17. * unit,
            text_width,
            pack.muted,
        ),
        label(
            "title",
            &pack.title,
            [margin, if portrait { 112. * unit } else { 183. * unit }],
            if portrait { 48. * unit } else { 88. * unit },
            text_width,
            pack.ink,
        ),
        label(
            "subtitle",
            &pack.subtitle,
            [margin, if portrait { 224. * unit } else { 435. * unit }],
            22. * unit,
            text_width,
            pack.muted,
        ),
        rect(
            "nursery-paper",
            [art_x, art_y],
            [480. * art_scale, 480. * art_scale],
            24. * unit,
            pack.panel,
        ),
        json!({"id":"nursery-instance","content":{"type":"composition","composition":"nursery"},
            "color":[1,1,1,1],"transform":{"x":art_x,"y":art_y,"scale_x":art_scale,"scale_y":art_scale}}),
        label(
            "footer",
            "TEN SECONDS / THREE GESTURES / ROOM TO GROW",
            [margin, h - 48. * unit],
            14. * unit,
            w - 2. * margin,
            pack.muted,
        ),
    ];
    let chapter_y = if portrait { 842. * unit } else { 740. * unit };
    for (index, caption) in pack.chapters.iter().enumerate() {
        let mut chapter = label(
            &format!("chapter-{index}"),
            caption,
            [margin, chapter_y],
            26. * unit,
            text_width,
            pack.ink,
        );
        chapter["start_frame"] = json!(if index == 0 { 0 } else { pack.chapter_frame });
        chapter["end_frame"] = json!(if index == 0 {
            pack.chapter_frame
        } else {
            FRAMES
        });
        if index == 1 {
            chapter["animations"] = json!([track(
                "opacity",
                &[(pack.chapter_frame, 0.), (pack.chapter_frame + 12, 1.)]
            )]);
        }
        layers.push(chapter);
    }
    let scene: Scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(
        &json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":pack.name,
        "width":pack.width,"height":pack.height,"fps":{"numerator":30,"denominator":1},
        "duration_frames":FRAMES,"seed":pack.seed,"background":pack.paper,
        "fonts":[{"id":"sans","family":"Noto Sans","path":"assets/fonts/NotoSans-Regular.ttf"}],
        "compositions":[nursery(pack)],"layers":layers}),
    )?)?;
    scene
        .validate()
        .map_err(|errors| format!("invalid nursery {}: {errors:?}", pack.id))?;
    Ok(scene)
}

fn expectations(pack: &Pack) -> Value {
    let frames = [0_u64, 60, 150, 299];
    let rows = frames.into_iter().map(|frame| {
        // This authored-state oracle uses finite arithmetic, independent of the scene evaluator.
        let reveal = pack.reveal_windows.map(|[a,b]| {
            if frame <= a {0.} else if frame >= b {1.} else {(frame-a) as f64/(b-a) as f64}
        });
        json!({"frame":frame,"reveal_end":reveal,"chapter":if frame<pack.chapter_frame {0} else {1},
            "source_boil_phase":frame*12/30})
    }).collect::<Vec<_>>();
    json!({"schema_version":rve_scene::SCHEMA_VERSION,"size":[pack.width,pack.height],"fps":[30,1],"frames":FRAMES,"audio":false,
        "native_art_canvas":[NATIVE,NATIVE],"plant_count":pack.plants.len(),"brush_stroke_count":pack.plants.len()*3,
        "brush_policy":{"spacing_local_units":12,"opacity_per_dab":0.48,"grain_amount":0.48,
            "grain_cell_local_units":2.6,"tip_aspect":1.1,"hardness":0.38,"jitter_width_fraction":0.025,
            "pigment_rgb_range":[0.78,1],"width_policy":"normal-axis diameter in local units"},
        "analytic_material_oracle":{"assumption":"Hypothetical unit filtered tip coverage and unit grain factor. These are scalar source-over expectations, not predictions for a sampled rendered pixel.",
            "one_dab_alpha":0.48,"two_equal_dabs_alpha":1.0-(1.0_f64-0.48).powi(2),
            "three_equal_dabs_alpha":1.0-(1.0_f64-0.48).powi(3),
            "derivation":"a_n=1-(1-0.48)^n; ordered premultiplied deposition. Grain and filtered tip coverage reduce each actual dab's alpha.",
            "paint_flags":{"ordered_linear_rgb":true,"source_over_each_dab":true,
                "static_spatial_grain":true,"cpu_prerendered_brush_texture":false,"external_nib_asset":false}},
        "source_boil":{"drawing_rate_hz":[12,1],"control_slots_per_stroke":7,"amplitude":[0.35,0.35],
            "held_integer_frame_pair":[295,296],"held_pair_phase":118,
            "held_pair_scope":"Equal full frames are expected at 295/296: full reveals, settled pose, awake expression, held chapter and identical 12Hz boil phase118.",
            "empty_identity_pair":[0,1]},
        "reveal_windows":pack.reveal_windows,"selected_frame_states":rows,
        "recommended_frames":[0,60,150,299],"shuffled_seek_order":[150,0,299,60,150,1,0,295,296,295],
        "seek_expectation":"Each repeated frame in the same backend/settings must reproduce its own bytes; this metadata contains no observed hash or measured result.",
        "reveal_endpoints":"At frame 0 each stroke has exact [0,0] and deposits no dabs; after each end frame it has exact [0,1].",
        "overlap_expectation":"Each leaf returns across its initial anchor and the stem. Width24–30 / spacing12 plus opacity0.48 intentionally accumulates alpha inside one BrushStroke; the three tinted strokes also overlap.",
        "font_sha256":"b85c38ecea8a7cfb39c24e395a4007474fa5a4fc864f6ee33309eb4948d232d5",
        "authorship":"Original nursery instruments, paths, wording, palette, poses and timing. No PDoom/p5 code, reference assets or music.",
        "evidence_scope":"Functional native-canvas corpus. Root canvas dimensions are not a full-resolution brush-style throughput benchmark. Selected states are expectations; generation, rendering, decode, metrics, full storyboard AI inspection and human review require separately recorded evidence."})
}

fn packs() -> Result<Vec<Pack>, Box<dyn Error>> {
    let bytes = if let Some(path) = std::env::args_os().nth(2) {
        let mut bytes = Vec::new();
        fs::File::open(path)?.take(65_537).read_to_end(&mut bytes)?;
        if bytes.len() > 65_536 {
            return Err("packs exceed 64 KiB".into());
        }
        bytes
    } else {
        include_bytes!("../../../examples/brush-workshop/packs.json").to_vec()
    };
    let packs: Vec<Pack> = serde_json::from_slice(&bytes)?;
    if packs.is_empty() || packs.len() > 8 {
        return Err("provide 1–8 packs".into());
    }
    let mut ids = BTreeSet::new();
    for pack in &packs {
        if pack.id.is_empty()
            || pack.id.len() > 64
            || !pack
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || !ids.insert(&pack.id)
            || !(1..=3).contains(&pack.plants.len())
            || pack.width == 0
            || pack.height == 0
            || pack.width > 1920
            || pack.height > 1920
            || !(180..=240).contains(&pack.chapter_frame)
            || !(240..=290).contains(&pack.blink_frame)
        {
            return Err("invalid finite pack bounds/ID/item count/timing".into());
        }
        let mut previous_end = 0;
        for [start, end] in pack.reveal_windows {
            if start < previous_end || start >= end || end >= pack.chapter_frame {
                return Err(
                    "three sequential reveal windows must finish before chapter two".into(),
                );
            }
            previous_end = end;
        }
        for plant in &pack.plants {
            if !(120.0..=210.0).contains(&plant.height)
                || !(24.0..=30.0).contains(&plant.width)
                || !(30.0..=56.0).contains(&plant.reach)
                || !(-20.0..=20.0).contains(&plant.bend)
                || !(-8.0..=8.0).contains(&plant.lean)
                || plant.name.is_empty()
                || plant.name.len() > 24
            {
                return Err("plant geometry/name exceeds finite nursery bounds".into());
            }
        }
    }
    if packs[0].id != "scene" {
        return Err("first pack ID must be scene".into());
    }
    Ok(packs)
}

fn main() -> Result<(), Box<dyn Error>> {
    let directory = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| "examples/brush-workshop".into());
    let packs = packs()?;
    let scenes = packs
        .iter()
        .map(authored_scene)
        .collect::<Result<Vec<_>, _>>()?;
    // Create exclusively before copying the pinned unmodified Noto Sans font and its OFL license.
    rve_project::create_project(&directory, "flat-vector")?;
    for (index, (pack, scene)) in packs.iter().zip(scenes).enumerate() {
        let path = directory.join(format!("{}.json", pack.id));
        let bytes = serde_json::to_vec_pretty(&scene)?;
        if index == 0 {
            rve_project::atomic_write(&path, &bytes)?;
        } else {
            rve_project::atomic_write_new(&path, &bytes)?;
        }
        rve_project::atomic_write_new(
            &directory.join(format!("{}.expectations.json", pack.id)),
            &serde_json::to_vec_pretty(&expectations(pack))?,
        )?;
        let project = rve_project::Project::open(&path)?;
        println!(
            "{}",
            json!({"scene":project.scene_path,"schema_version":rve_scene::SCHEMA_VERSION,"content_hash":project.content_hash,
            "size":[pack.width,pack.height],"fps":30,"frames":FRAMES,"audio":false,
            "native_art_canvas":[NATIVE,NATIVE],"plants":pack.plants.len()})
        );
    }
    rve_project::atomic_write_new(
        &directory.join("packs.json"),
        &serde_json::to_vec_pretty(&packs)?,
    )?;
    rve_project::atomic_write_new(
        &directory.join("README.md"),
        include_bytes!("../../../examples/brush-workshop/README.md"),
    )?;
    Ok(())
}
