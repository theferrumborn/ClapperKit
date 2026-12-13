// Five timed drawing notes. Keep each window independently editable and animated.
use rve_compose::{Audio, cues::CueList, design::Pen, prelude::*};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .map(std::path::PathBuf::from)
        .ok_or("expected new scene path")?;
    let font = std::env::args()
        .nth(2)
        .ok_or("expected relative Noto Sans path")?;
    let root = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let gold = Color::hex("#ffd697");
    let cream = Color::hex("#fff4dc");
    let blue = Color::hex("#112233");
    let mut film = Film::new(1080, 1920, 30, 300)
        .background(blue)
        .font(Font::new("body", font, "Noto Sans"))
        .add(Layer::rect(
            "sky",
            0.,
            0.,
            1080.,
            910.,
            Color::hex("#34486b"),
        ))
        .add(Layer::circle("moon", 738., 353., 179., gold))
        .add(Layer::circle(
            "shadow",
            679.,
            319.,
            158.,
            Color::hex("#34486b"),
        ));
    // The roofline and silhouettes share a single closed contour.
    let mut city = Pen::default().start([0., 910.]);
    let mut lamps = Vec::new();
    for i in 0..10 {
        let x = i as f64 * 108.;
        let y = 540. + ((i * 79) % 137) as f64;
        city = city
            .line([x, y])
            .line([x + 28., y])
            .line([x + 28., y - 30.])
            .line([x + 77., y - 30.])
            .line([x + 77., y])
            .line([x + 108., y]);
        for j in 0..8 {
            let u = x + 21. + (j % 2) as f64 * 44.;
            let v = y + 23. + (j / 2) as f64 * 44.;
            let delay = (i * 47 + j * 37) % 235;
            lamps.push(
                Layer::rect(format!("lamp-{i}-{j}"), u, v, 19., 26., gold).animate(
                    Animation::linear("scale_y", [(delay, 0.25), (delay + 15, 1.)]),
                ),
            );
        }
    }
    film = film.add(
        city.line([1080., 910.])
            .close()
            .draw("city", blue, true, None),
    );
    for lamp in lamps {
        film = film.add(lamp);
    }
    film = film
        .add(Layer::text(
            "series",
            "GECE  /  01",
            86.,
            79.,
            36.,
            gold,
            "body",
        ))
        .add(Layer::text(
            "title",
            "Şehir uyurken",
            80.,
            131.,
            82.,
            cream,
            "body",
        ))
        .add(Layer::text(
            "topic",
            "ÇİZİM NOTLARI",
            86.,
            921.,
            30.,
            gold,
            "body",
        ));
    let mut audio = Audio::new(48000, 1);
    let mut rows = vec![];
    let mut cursor = 0;
    for (i, label) in [
        "Ufuk çizgisini kur",
        "Gökyüzüne derinlik ver",
        "Çatıları farklı yüksekliklerde çiz",
        "Pencereleri tek tek aydınlat",
        "Ay ışığını takip et",
    ]
    .into_iter()
    .enumerate()
    {
        let first = cursor;
        let words = label.split_whitespace().collect::<Vec<_>>();
        let step = 96000 / words.len() as u64;
        for (j, word) in words.iter().enumerate() {
            let t = i as u64 * 96000 + j as u64 * step;
            audio = audio.word(*word, t, t + step);
            cursor += 1;
        }
        // Each graphic uses a local clock. The title and list never move.
        let note = Layer::text(
            format!("note{i}"),
            format!("0{} / 05", i + 1),
            770.,
            916.,
            36.,
            cream,
            "body",
        )
        .animate(Animation::linear("x", [(0, 832.), (6, 770.)]));
        rows.push((first..cursor, vec![note]));
    }
    let film = film.audio(audio).spoken_list(
        root,
        CueList {
            id: "steps".into(),
            font: "body".into(),
            origin: [86., 1002.],
            width: 865.,
            row_height: 144.,
            sizes: [38., 56.],
            base: cream,
            accent: gold,
        },
        rows,
    )?;
    serde_json::to_writer(std::fs::File::create_new(path)?, &film.compile()?)?;
    Ok(())
}
