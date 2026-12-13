//! Two conflicting letters in one silent take. An authored date is shared by
//! the letter, its archival index and its final choice. No generated images.
use rve_compose::{design::Pen, prelude::*};

const PAN: u32 = 10;
// At 30 fps leave three full seconds for the message and its archival index.
const PAGE: u32 = 116;
const EXIT: u32 = PAGE - PAN;
const HOLD: u32 = 70;
const VOTE: u32 = 90;
struct Letter {
    code: &'static str,
    day: u8,
    message: [&'static str; 3],
    action: &'static str,
    ink: &'static str,
}
impl Letter {
    fn date(&self) -> String {
        format!("{:02} EKİM 1986", self.day)
    }
    fn title(&self) -> String {
        format!("MEKTUP   /   {}", self.code)
    }
}
fn film(frames: u32) -> Film {
    Film::new(540, 960, 30, frames)
        .font(Font::new("body", "font.ttf", "Noto Sans"))
        .background(Color::hex("#11272e"))
}
fn text(id: &str, s: &str, x: f64, y: f64, size: f64, color: Color) -> Layer {
    Layer::text(id, s, x, y, size, color, "body")
}
fn letter(l: &Letter, frames: u32) -> Film {
    let ink = Color::hex(l.ink);
    let dark = Color::hex("#202d32");
    let paper = Color::hex("#f7e8c8");
    let mut f = film(frames)
        .add(text(
            "case",
            "SİRKECİ    /    KAYIP POSTA",
            48.,
            68.,
            22.,
            Color::hex("#dfbd86"),
        ))
        .add(Layer::rect(
            "back",
            52.,
            147.,
            452.,
            557.,
            Color::hex("#ae8657"),
        ))
        .add(Layer::rect("page", 38., 132., 452., 557., paper))
        .add(Layer::rect("binding", 38., 132., 8., 557., ink))
        .add(text("code", &l.title(), 76., 172., 22., ink))
        .add(text("date", &l.date(), 74., 222., 39., dark))
        .add(Layer::rect("line", 75., 306., 383., 2., ink));
    for (i, s) in l.message.iter().enumerate() {
        let y = 341. + i as f64 * 56.;
        f = f
            .add(text(&format!("line{i}"), s, 76., y, 32., dark))
            .add(Layer::rect(
                format!("rule{i}"),
                75.,
                y + 46.,
                382.,
                1.,
                Color::hex("#cfb996"),
            ));
    }
    // The stamp touches only after the moving sheet comes to rest.
    for (i, r) in [51., 47., 41., 39.].into_iter().enumerate() {
        f = f.add(
            Layer::circle(
                format!("ring{i}"),
                390.,
                605.,
                r,
                if i % 2 == 0 { ink } else { paper },
            )
            .frames(18, frames),
        );
    }
    f = f.add(text("stamp", l.code, 375., 576., 40., ink).frames(18, frames));
    for i in 0..3 {
        let y = 590. + i as f64 * 14.;
        let stroke = Pen::default()
            .start([208., y])
            .curve([252., y - 24.], [274., y + 26.], [337., y - 3.])
            .line([337., y])
            .curve([274., y + 29.], [252., y - 21.], [208., y + 3.])
            .close();
        f = f.add(
            stroke
                .draw(&format!("post{i}"), ink, true, None)
                .frames(18, frames),
        );
    }
    f.add(Layer::rounded_rect(
        "card",
        38.,
        748.,
        452.,
        78.,
        9.,
        Color::hex("#203c43"),
    ))
    .add(text(
        "index",
        &format!("{}    /    {}", l.code, l.date()),
        76.,
        762.,
        32.,
        Color::hex("#fff3cd"),
    ))
}
fn vote(letters: &[Letter; 2]) -> Film {
    let cream = Color::hex("#f7e8c8");
    let mut f = film(VOTE)
        .add(text(
            "kicker",
            "SİRKECİ    /    SON TREN",
            47.,
            80.,
            23.,
            Color::hex("#dfbd86"),
        ))
        .add(text(
            "question",
            "Hangisine inanırsın?",
            43.,
            143.,
            42.,
            cream,
        ));
    for (i, l) in letters.iter().enumerate() {
        let y = 276. + i as f64 * 218.;
        let ink = Color::hex(l.ink);
        f = f
            .add(Layer::rounded_rect(
                format!("ticket{i}"),
                39.,
                y,
                462.,
                178.,
                13.,
                cream,
            ))
            .add(Layer::circle(format!("seal{i}"), 100., y + 89., 39., ink))
            .add(text(&format!("code{i}"), l.code, 86., y + 61., 38., cream))
            .add(text(
                &format!("date{i}"),
                &l.date(),
                162.,
                y + 33.,
                29.,
                ink,
            ))
            .add(text(
                &format!("answer{i}"),
                l.action,
                162.,
                y + 84.,
                34.,
                Color::hex("#202d32"),
            ));
    }
    for i in 0..3 {
        f = f.add(
            text(
                &format!("count{i}"),
                &format!("00:0{}", 3 - i),
                210.,
                754.,
                42.,
                cream,
            )
            .frames(i * 30, (i + 1) * 30 - u32::from(i < 2)),
        );
    }
    f
}
fn closeup(l: &Letter) -> Film {
    let ink = Color::hex(l.ink);
    let cream = Color::hex("#fff0cf");
    // Cut the cancellation marks, rules and perforations out of one sheet.
    // Each subpath keeps its own geometry without another full-canvas pass.
    let mut page = Pen::default()
        .start([62., 268.])
        .line([1018., 268.])
        .line([1018., 1512.])
        .line([62., 1512.])
        .close();
    for (y, h) in [(590., 5.), (1116., 3.)] {
        page = page
            .start([135., y])
            .line([945., y])
            .line([945., y + h])
            .line([135., y + h])
            .close();
    }
    for i in 0..25 {
        let x = 103. + f64::from(i) * 36.;
        page = page
            .start([x, 308.])
            .line([x + 12., 308.])
            .line([x + 12., 320.])
            .line([x, 320.])
            .close();
    }
    for r in [129., 121., 104., 100.] {
        // Bound chord and coordinate error to 0.022 px. Store coordinates
        // on a binary grid so every quadrant shares exact endpoints.
        let grid = |v: f64| (v * 64.).round() / 64.;
        page = page.start([790. + r, 1310.]);
        for i in 1..256 {
            let (s, c) = (std::f64::consts::TAU * f64::from(i) / 256.).sin_cos();
            page = page.line([790. + grid(r * c), 1310. + grid(r * s)]);
        }
        page = page.close();
    }
    // An envelope emblem belongs to the same ink plate as the double ring.
    page = page
        .start([724., 1267.])
        .line([856., 1267.])
        .line([790., 1314.])
        .close()
        .start([724., 1279.])
        .line([790., 1326.])
        .line([856., 1279.])
        .line([856., 1353.])
        .line([724., 1353.])
        .close();
    // Reveal the archival index on arrival, outside the camera move.
    let outgoing = l.code == "A";
    let arrival = if outgoing { 0 } else { PAN + 1 };
    // Roll the cancellation outward from the seal. Stagger the four leading
    // edges without changing any point of the stationery or type.
    let cancel = |mut sheet: Pen, rolled: bool| {
        for i in 0..4 {
            let y = 1264. + f64::from(i) * 33.;
            let scale = if rolled {
                0.09 + 0.04 * f64::from(i)
            } else {
                1.
            };
            let x = |v: f64| 582. + (v - 582.) * scale;
            let wave = 86. * scale;
            sheet = sheet
                .start([x(145.), y])
                .curve([x(285.), y - wave], [x(420.), y + wave], [582., y])
                .line([582., y + 7.])
                .curve(
                    [x(420.), y + 7. + wave],
                    [x(285.), y + 7. - wave],
                    [x(145.), y + 7.],
                )
                .close();
        }
        sheet
    };
    let seal = cancel(page.clone(), true)
        .morph(
            cancel(page, false),
            "sheet",
            cream,
            &[
                (arrival, 0.),
                (arrival + 18, 0.32),
                (arrival + 71, 0.92),
                (arrival + 90, 1.),
            ],
        )
        .expect("cancellation keeps the original path topology");
    // Keep the paper and seal in motion. Type belongs to the stationary hold.
    let reading = if outgoing {
        Animation::reading_hold(0, EXIT - 6, 0, 6)
    } else {
        Animation::reading_hold(PAN + 6, PAGE - 1, 6, 0)
    }
    .expect("fixed reading window");
    let index = text(
        "index",
        &format!("{}    /    {}", l.code, l.date()),
        102.,
        1588.,
        58.,
        cream,
    )
    .animate(
        Animation::reading_hold(
            arrival + 9,
            if outgoing { EXIT - 6 } else { PAGE - 1 },
            9,
            if outgoing { 6 } else { 0 },
        )
        .expect("index follows the page"),
    )
    .animate(Animation::linear(
        "y",
        [(arrival, 1632.), (arrival + 9, 1588.)],
    ));
    Film::new(1080, 1920, 30, PAGE)
        .font(Font::new("body", "font.ttf", "Noto Sans"))
        .background(ink)
        .add(seal)
        .add(
            text(
                "case",
                "SİRKECİ    /    KAYIP POSTA",
                102.,
                134.,
                44.,
                cream,
            )
            .animate(reading.clone()),
        )
        .add(text("date", &l.date(), 132., 400., 84., ink).animate(reading.clone()))
        .add(
            text(
                "body",
                &l.message.join("\n"),
                132.,
                660.,
                72.,
                Color::hex("#182c30"),
            )
            .animate(reading),
        )
        .add(index)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1).peekable();
    let hd = args.next_if(|arg| arg == "--closeup").is_some();
    let output = args
        .next()
        .ok_or("postmarks [--closeup] NEW_SCENE [DAY_A DAY_B] beside font.ttf")?;
    let days = match (args.next(), args.next(), args.next()) {
        (None, None, None) => [17, 18],
        (Some(a), Some(b), None) => [a.parse::<u8>()?, b.parse::<u8>()?],
        _ => return Err("supply both days or neither".into()),
    };
    if days[0] == days[1] || days.iter().any(|d| !(1..=31).contains(d)) {
        return Err("expected distinct October days".into());
    }
    let doc = build(days, hd)?;
    serde_json::to_writer(std::fs::File::create_new(output)?, &doc)?;
    Ok(())
}

fn build(days: [u8; 2], hd: bool) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    // One record per piece of evidence. The actions are the viewer's choices.
    let letters = [
        Letter {
            code: "A",
            day: days[0],
            message: ["Kardeşin trende.", "Son vagona bin.", "Seni bekliyor."],
            action: "Trene bin",
            ink: "#a23424",
        },
        Letter {
            code: "B",
            day: days[1],
            message: ["Ben kardeşinim.", "O trene binme.", "Gişede bekle."],
            action: "Gişede bekle",
            ink: "#12615d",
        },
    ];
    if hd {
        let shot = Film::transition(
            closeup(&letters[0]),
            closeup(&letters[1]),
            Transition::WhipLeft,
            PAN,
        )?;
        return Ok(shot.compile_exposed(8, 1, 4)?);
    }
    // Keep both text plates spatially separate even at shutter subframes.
    // A [0,70), pan [70,80), B [80,148), separator [148,150), vote [150,240).
    let pan = Film::transition(
        letter(&letters[0], HOLD + PAN),
        letter(&letters[1], HOLD + PAN - 2),
        Transition::WhipLeft,
        PAN,
    )?;
    let separator = film(2).add(Layer::rect(
        "rule",
        46.,
        860.,
        448.,
        6.,
        Color::hex("#dfbd86"),
    ));
    let shot = Film::sequence([pan, separator, vote(&letters)])?;
    Ok(shot.compile_exposed(8, 1, 4)?)
}

#[test]
fn type_is_stationary_and_both_records_stay_paired() {
    assert!(Animation::reading_hold(8, 7, 1, 1).is_err());
    assert!(Animation::reading_hold(1, 8, 2, 1).is_err());
    assert!(Animation::reading_hold(0, u32::MAX, 0, 1).is_err());
    let pulse = Animation::reading_hold(2, 2, 2, 2).unwrap();
    assert_eq!(pulse.keyframes.len(), 3);
    let doc = build([27, 5], true).unwrap();
    let scene = rve_compose::scene::parse_scene_bytes(&serde_json::to_vec(&doc).unwrap()).unwrap();
    let mut holds = [0; 2];
    for f in 0..scene.duration_frames {
        let tree = scene.evaluate_tree(f).unwrap();
        for group in &tree.layers {
            let shot = group.child.as_ref().unwrap();
            let i = usize::from(group.layer.id == "rve_group_1");
            let mut readable = true;
            let mut count = 0;
            for item in &shot.layers {
                if let rve_compose::scene::Content::Text { text, .. } = &item.layer.content {
                    count += 1;
                    let opacity = item.layer.evaluated_transform(shot.frame).opacity;
                    if (u64::from(EXIT)..u64::from(PAGE)).contains(&f) {
                        assert_eq!(opacity, 0., "moving type at {f}");
                    }
                    if matches!(item.layer.id.as_str(), "date" | "index") {
                        assert!(text.ends_with(["27 EKİM 1986", "05 EKİM 1986"][i]));
                    }
                    readable &= opacity == 1.;
                }
            }
            assert_eq!(count, 4);
            holds[i] += usize::from(readable);
        }
    }
    assert!(holds.iter().all(|&n| n >= 90));
}

#[test]
fn dates_follow_the_letter_through_the_cut() {
    // Reversed chronology catches accidental sorting or a hardcoded index.
    let doc = build([27, 5], false).unwrap();
    assert_eq!(doc["duration_frames"], 240);
    let mut dates = Vec::new();
    for composition in doc["compositions"].as_array().unwrap() {
        for layer in composition["layers"].as_array().unwrap() {
            if matches!(
                layer["id"].as_str(),
                Some("date" | "index" | "date0" | "date1")
            ) {
                dates.push(layer["content"]["text"].as_str().unwrap());
            }
        }
    }
    assert_eq!(
        dates,
        [
            "27 EKİM 1986",
            "A    /    27 EKİM 1986",
            "05 EKİM 1986",
            "B    /    05 EKİM 1986",
            "27 EKİM 1986",
            "05 EKİM 1986"
        ]
    );
}
