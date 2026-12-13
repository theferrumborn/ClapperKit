//! Three deterministic, editable SVG parallax studies.
#[path = "shared/noise.rs"]
mod noise;
use serde_json::{Value, json};
use std::{env, fmt::Write, fs, path::Path};
type Palette = [&'static str; 11];
const STYLES: [(&str, Palette); 3] = [
    (
        "illustrated",
        [
            "#9fcbd0", "#718d91", "#dedbc2", "#7c9862", "#c3a664", "#f3d891", "#965b40", "#4e3734",
            "#d09164", "#42666b", "#e5b390",
        ],
    ),
    (
        "pixel",
        [
            "#77b5c5", "#69898b", "#d5dec4", "#76944d", "#b69a50", "#f1d078", "#653d32", "#412d2d",
            "#bd7a4b", "#536f77", "#e7ae7a",
        ],
    ),
    (
        "lowpoly",
        [
            "#86bdc3", "#638591", "#d5dac5", "#78945a", "#b89a55", "#efd07c", "#8e5840", "#4c3837",
            "#c68b61", "#3e6770", "#e3b28e",
        ],
    ),
];
fn foreground(style: &str, palette: Palette) -> String {
    // Seed once per variant so the same stalks cross the camera in each style.
    let mut rng = noise::Noise::new(88);
    // Rejection sampling preserves the spacing of the original seeded field.
    let mut next = |span: u32| loop {
        let candidate = rng.word() >> span.leading_zeros();
        if candidate < span {
            break candidate as i32;
        }
    };
    let color = palette[5];
    let mut body = String::new();
    for _ in 0..230 {
        let x = next(3100);
        let y = 835 + next(305);
        let h = 45 + next(80);
        let w = 3 + next(4);
        if style == "pixel" {
            write!(body,r#"<path d="M{x} {y}v-{h}h{}v{h}z M{} {}h28v14h-28z M{} {}h20v18h-20z" fill="{color}" opacity=".82"/>"#,w*2,x-14,y-h+25,x-8,y-h+2).unwrap();
        } else {
            let tip = x + 6;
            write!(body,r#"<path d="M{x} {y}q-4 -{} 6 -{h} M{tip} {}l-16 -13 M{tip} {}l17 -16 M{tip} {}l-16 -14" fill="none" stroke="{color}" stroke-width="{w}" stroke-linecap="round" opacity=".85"/>"#,h/2,y-h,y-h+20,y-h+36).unwrap();
        }
    }
    body
}

fn track(property: &str, points: impl IntoIterator<Item = (usize, i32)>) -> Value {
    let easing = if property == "opacity" {
        "step"
    } else {
        "linear"
    };
    let keys: Vec<_> = points
        .into_iter()
        .map(|(frame, value)| json!({"frame":frame,"value":value,"easing":{"type":easing}}))
        .collect();
    json!({"property":property,"keyframes":keys})
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output = env::args()
        .nth(1)
        .ok_or("usage: highland <new-directory>")?;
    fs::create_dir(&output)?;
    for (style, palette) in STYLES {
        let dir = Path::new(&output).join(style);
        fs::create_dir_all(dir.join("assets"))?;
        let mut assets = Vec::new();
        let mut layers = Vec::new();
        let mut add = |id: &str,
                       [width, height]: [u32; 2],
                       [x, y]: [i32; 2],
                       body: String,
                       tracks: Vec<Value>|
         -> std::io::Result<()> {
            let path = format!("assets/{id}.svg");
            fs::write(
                dir.join(&path),
                format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">{body}</svg>"#
                ),
            )?;
            assets.push(json!({"id":id,"kind":"svg","path":path}));
            layers.push(json!({"id":id,"content":{"type":"svg","asset":id,"width":width,"height":height},"color":[1,1,1,1],"transform":{"x":x,"y":y},"animations":tracks,"start_frame":0}));
            Ok(())
        };
        add(
            "landscape",
            [3000, 1080],
            [-250, 0],
            background(style, palette),
            vec![track("x", [(0, -250), (299, -650)])],
        )?;
        for pose in 0..4 {
            let frames = (0..300).step_by(5).chain([299]);
            let visibility = frames
                .clone()
                .map(|frame| (frame, i32::from(frame / 5 % 4 == pose)));
            let bob = frames.map(|frame| (frame, [320, 313, 307, 315][frame / 5 % 4]));
            add(
                &format!("horse-{pose}"),
                [800, 600],
                [560, 320],
                rider(style, pose, palette),
                vec![
                    track("opacity", visibility),
                    track("x", [(0, 560), (299, 760)]),
                    track("y", bob),
                ],
            )?;
        }
        add(
            "barley",
            [3100, 1150],
            [-100, 0],
            foreground(style, palette),
            vec![track("x", [(0, -100), (299, -900)])],
        )?;
        let bytes = serde_json::to_vec_pretty(
            &json!({"schema_version":35,"name":format!("Highland ride - {style}"),"width":1920,"height":1080,"fps":{"numerator":30,"denominator":1},"duration_frames":300,"seed":88,"background":[0.02,0.04,0.05,1],"fonts":[],"assets":assets,"layers":layers}),
        )?;
        rve_scene::parse_scene_bytes(&bytes)?
            .validate()
            .map_err(|errors| format!("{errors:?}"))?;
        fs::write(dir.join("scene.json"), bytes)?;
    }
    Ok(())
}
fn background(style: &str, palette: Palette) -> String {
    let [sky, far, peak, hill, ground, ..] = palette;
    let mut b = String::new();
    if style == "pixel" {
        write!(b,r##"<rect width="3000" height="1080" fill="{sky}"/><rect x="2250" y="100" width="130" height="130" fill="#ffe6ac"/>"##).unwrap();
        for x in [200, 900, 1600, 2300] {
            write!(
                b,
                r##"<path d="M{x} 265h90v-30h150v30h90v36h-330z" fill="#e5e6cc" opacity=".65"/>"##
            )
            .unwrap();
        }
        write!(b,r##"<path d="M0 610V510h160v-60h120v-80h100v-60h100v60h120v80h100v70h100v-100h120v-80h100v-80h110v80h100v70h130v110h120v-60h130v-90h100v-70h120v70h100v90h100v60h150v-90h130v-80h120v80h120v90h140v100z" fill="{far}"/>"##).unwrap();
        write!(b,r##"<path d="M0 680v-100h180v-50h230v60h250v-70h250v65h230v-80h220v80h260v-65h230v70h240v-80h230v70h240v-50h340v150z" fill="{hill}"/><rect x="0" y="680" width="3000" height="400" fill="{ground}"/>"##).unwrap();
    } else {
        write!(b,r##"<defs><linearGradient id="sky" x2="0" y2="1"><stop stop-color="{sky}"/><stop offset="1" stop-color="#f5dfb4"/></linearGradient></defs><rect width="3000" height="1080" fill="url(#sky)"/><circle cx="2360" cy="160" r="75" fill="#ffebbc" opacity=".8"/>"##).unwrap();
        write!(b,r##"<path d="M0 620L220 390 350 490 520 270 745 540 930 320 1080 500 1270 240 1490 530 1700 330 1880 530 2080 270 2290 515 2450 330 2680 550 2850 390 3000 550V760H0z" fill="{far}"/>"##).unwrap();
        write!(b,r##"<path d="M440 370L520 270 620 392 535 357 500 380z M1180 360L1270 240 1370 380 1280 340 1240 370z M1995 380L2080 270 2180 390 2084 350 2050 375z" fill="{peak}" opacity=".85"/>"##).unwrap();
        write!(b,r##"<path d="M0 660Q330 510 650 650 Q970 510 1250 650 Q1560 490 1860 640 Q2170 520 2470 650 Q2750 520 3000 630V850H0z" fill="{hill}"/><path d="M0 720Q700 610 1350 735T2600 710T3000 720V1080H0z" fill="{ground}"/>"##).unwrap();
        if style == "lowpoly" {
            for x in (0..3000).step_by(300) {
                write!(b,r##"<path d="M{x} 690l150 -95 150 95 -120 -30z" fill="#d8c083" opacity=".22"/>"##).unwrap();
            }
        }
    }
    b
}
fn rider(style: &str, pose: usize, palette: Palette) -> String {
    let [.., horse, shade, light, coat, skin] = palette;
    let mut b = String::new();
    if style == "pixel" {
        let mut rect = |x: i32, y: i32, w: i32, h: i32, color: &str| {
            write!(
                b,
                r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{color}"/>"#
            )
            .unwrap()
        };
        let legs = [
            [
                (180, 400, 40, 100),
                (200, 480, 90, 30),
                (260, 400, 40, 80),
                (290, 460, 90, 30),
                (470, 400, 40, 80),
                (500, 460, 90, 30),
                (530, 380, 40, 80),
                (560, 440, 90, 30),
            ],
            [
                (160, 400, 40, 80),
                (100, 460, 80, 30),
                (240, 400, 40, 100),
                (200, 480, 60, 30),
                (460, 400, 40, 100),
                (420, 480, 60, 30),
                (540, 400, 40, 100),
                (570, 480, 60, 30),
            ],
            [
                (180, 400, 40, 80),
                (210, 460, 90, 30),
                (260, 400, 40, 100),
                (300, 480, 60, 30),
                (470, 400, 40, 100),
                (500, 480, 60, 30),
                (530, 400, 40, 80),
                (470, 460, 80, 30),
            ],
            [
                (160, 400, 40, 100),
                (110, 480, 70, 30),
                (250, 400, 40, 80),
                (200, 460, 80, 30),
                (470, 400, 40, 80),
                (510, 460, 90, 30),
                (540, 400, 40, 100),
                (580, 480, 60, 30),
            ],
        ];
        for (x, y, w, h) in legs[pose] {
            rect(x, y, w, h, shade);
        }
        for (x, y, w, h) in [
            (140, 280, 380, 120),
            (180, 250, 280, 180),
            (480, 240, 80, 140),
            (520, 200, 60, 140),
            (560, 160, 60, 140),
            (600, 160, 60, 100),
            (640, 180, 60, 80),
            (680, 210, 40, 50),
        ] {
            rect(x, y, w, h, horse);
        }
        for (x, y, w, h) in [
            (100, 260, 60, 40),
            (80, 280, 40, 40),
            (100, 320, 60, 40),
            (140, 300, 40, 80),
            (570, 140, 50, 30),
            (590, 120, 30, 30),
            (620, 140, 30, 40),
            (640, 200, 20, 20),
        ] {
            rect(x, y, w, h, shade);
        }
        for (x, y, w, h) in [
            (180, 270, 220, 20),
            (160, 290, 300, 20),
            (200, 310, 260, 20),
        ] {
            rect(x, y, w, h, light);
        }
        rect(280, 240, 140, 40, shade);
        rect(300, 220, 80, 30, "#caa066");
        for (x, y, w, h, col) in [
            (300, 150, 80, 80, coat),
            (320, 120, 60, 40, skin),
            (320, 100, 60, 20, shade),
            (300, 120, 100, 10, shade),
            (360, 170, 40, 30, coat),
            (400, 190, 60, 20, coat),
            (450, 200, 20, 20, skin),
            (300, 230, 30, 70, shade),
            (320, 280, 30, 40, shade),
        ] {
            rect(x, y, w, h, col);
        }
        rect(470, 210, 160, 5, shade);
        rect(660, 225, 10, 10, "#1d1918");
        return b;
    }
    let legs = [
        [
            [(165, 430), (215, 518), (270, 525)],
            [(260, 425), (330, 485), (390, 465)],
            [(480, 425), (540, 510), (600, 520)],
            [(525, 425), (600, 470), (655, 450)],
        ],
        [
            [(165, 430), (110, 490), (65, 505)],
            [(260, 425), (225, 505), (185, 550)],
            [(480, 425), (435, 505), (385, 545)],
            [(525, 425), (565, 515), (610, 550)],
        ],
        [
            [(165, 430), (230, 475), (290, 460)],
            [(260, 425), (300, 505), (345, 540)],
            [(480, 425), (515, 500), (545, 540)],
            [(525, 425), (460, 490), (400, 490)],
        ],
        [
            [(165, 430), (120, 510), (75, 535)],
            [(260, 425), (205, 480), (150, 470)],
            [(480, 425), (545, 480), (610, 455)],
            [(525, 425), (590, 510), (640, 535)],
        ],
    ];
    for (i, leg) in legs[pose].iter().enumerate() {
        for (points, width, color) in [
            (&leg[..], 29, if i % 2 == 0 { shade } else { horse }),
            (&leg[1..], 15, shade),
        ] {
            let pts = points
                .iter()
                .map(|(x, y)| format!("{x},{y}"))
                .collect::<Vec<_>>()
                .join(" ");
            write!(b,r##"<polyline points="{pts}" fill="none" stroke="{color}" stroke-width="{width}" stroke-linecap="round" stroke-linejoin="round"/>"##).unwrap();
        }
    }
    write!(b,r##"<path d="M154 282 Q105 246 75 258 Q54 274 85 311 L139 333 Q95 337 70 322 Q86 360 145 354 Q165 405 235 423 L425 430 Q497 430 535 385 L568 320 L620 300 Q648 292 651 274 L689 265 Q713 260 707 235 L685 222 L663 176 L642 148 L632 105 L610 139 L589 153 Q563 181 550 210 L511 247 Q457 258 400 247 L244 240 Q185 243 154 282z" fill="{horse}"/>"##).unwrap();
    write!(b,r##"<path d="M157 283Q100 252 72 258 Q100 278 122 308L91 296 75 320Q108 347 150 340z M585 155Q610 115 632 113L622 155 660 202 627 191 604 174z" fill="{shade}"/>"##).unwrap();
    write!(b,r##"<path d="M172 297Q220 260 300 265L415 269Q457 274 473 297Q430 294 405 319L230 325Q190 324 172 297z" fill="{light}" opacity=".5"/><circle cx="662" cy="222" r="5" fill="#201b1a"/><path d="M639 243Q667 256 698 248" fill="none" stroke="{shade}" stroke-width="4"/>"##).unwrap();
    write!(b,r##"<path d="M280 252Q350 220 410 251L405 282 280 280z" fill="{shade}"/><path d="M315 230Q355 212 388 232L379 255 317 253z" fill="#caa066"/>"##).unwrap();
    write!(b,r##"<path d="M320 231L300 264 329 318 350 313 346 276 376 252z" fill="{shade}"/><path d="M321 224Q315 189 324 158L350 142 381 157 395 198 377 230z" fill="{coat}"/><path d="M351 145Q333 132 341 109Q346 91 364 96Q384 101 379 121Q374 139 365 145z" fill="{skin}"/><path d="M332 105L344 83 370 83 385 102 395 108 330 110z" fill="{shade}"/>"##).unwrap();
    write!(b,r##"<path d="M378 163Q390 192 422 206L459 225" fill="none" stroke="{coat}" stroke-width="20" stroke-linecap="round"/><circle cx="458" cy="225" r="8" fill="{skin}"/><path d="M459 225Q510 220 570 223L660 244" fill="none" stroke="{shade}" stroke-width="4"/>"##).unwrap();
    if style == "lowpoly" {
        write!(b,r##"<path d="M156 296L248 244 320 315 240 410 160 360z M388 255L510 250 467 367 410 420 300 350z" fill="{light}" opacity=".22"/><path d="M510 250L620 157 650 236 570 305 535 385z" fill="{shade}" opacity=".18"/>"##).unwrap();
    }
    b
}
