//! A coin and the three impact sounds share one editable motion track.
//! Run rve sfx-synth --preset coin --output DIR/coin.wav first.
use rve_compose::{Audio, AudioTrack, dynamics::BounceTrack, prelude::*};
use std::{io::Write, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output = PathBuf::from(std::env::args_os().nth(1).ok_or("coin_contact NEW_SCENE")?);
    let wav = hound::WavReader::open(output.with_file_name("coin.wav"))?;
    if wav.spec().channels != 1 || wav.spec().sample_rate != 48000 || wav.duration() == 0 {
        return Err("expected nonempty mono coin.wav at 48000 Hz".into());
    }
    let samples = wav.duration();
    let frames = samples.div_ceil(1600);
    let motion = BounceTrack::falling(4, 16, 88., 262., 0.4, 2)?;
    let mut film = Film::new(360, 360, 30, 56)
        .background(Color::hex("#172733"))
        .audio(Audio::new(48000, 1).asset("change", "coin.wav"))
        .add(Layer::rect(
            "counter",
            0.,
            302.,
            360.,
            58.,
            Color::hex("#9c5342"),
        ))
        .add(Layer::rect(
            "brass",
            0.,
            302.,
            360.,
            3.,
            Color::hex("#ffd794"),
        ));
    // All rings use the same local centre, including the bottom of the rim.
    for (id, r, tint) in [
        ("rim", 40., "#c47721"),
        ("edge", 37., "#ffe399"),
        ("stamp", 32., "#e49c2e"),
        ("face", 29., "#ffc940"),
    ] {
        film = film.add(
            Layer::circle(id, 180., 88., r, Color::hex(tint)).animate(motion.vertical.clone()),
        );
    }
    for j in 0..8 {
        let angle = f64::from(j) * std::f64::consts::FRAC_PI_4;
        let mut track = motion.vertical.clone();
        for key in &mut track.keyframes {
            key.value += angle.sin() * 21.;
        }
        film = film.add(
            Layer::circle(
                format!("stamp{j}"),
                180. + angle.cos() * 21.,
                0.,
                2.4,
                Color::hex("#ba6e12"),
            )
            .animate(track),
        );
    }
    film = film
        .add(Layer::circle("seal", 180., 0., 12., Color::hex("#ffd974")).animate(motion.vertical));
    for (i, (frame, speed)) in motion.contacts.iter().copied().enumerate() {
        let sound = AudioTrack {
            id: format!("tap{i}"),
            asset: "change".into(),
            start_frame: 0,
            end_frame: frames,
            source_start_sample: 0,
            source_end_sample: samples.into(),
            gain: 0.8 * speed,
            fade_in_samples: 0,
            fade_out_samples: 0,
            channel_map: vec![vec![1.]],
            looped: false,
        };
        let flashes = [-1., 1.]
            .into_iter()
            .enumerate()
            .map(|(side, s)| {
                Layer::circle(
                    format!("flash{i}_{side}"),
                    180. + s * 22.,
                    298.,
                    3.,
                    Color::hex("#ffe6ad"),
                )
                .animate(Animation::linear(
                    "x",
                    [(0, 180. + s * 22.), (4, 180. + s * 55.)],
                ))
                .animate(Animation::linear("y", [(0, 298.), (4, 275.)]))
                .animate(Animation::linear("opacity", [(0, 1.), (4, 0.)]))
            })
            .collect();
        film = film.cue(frame, frame + 4, flashes, vec![sound])?;
    }
    let scene = film.validated_scene()?;
    for (frame, _) in motion.contacts {
        let tree = scene.evaluate_tree(frame.into()).unwrap();
        let rim = tree.layers.iter().find(|l| l.layer.id == "rim").unwrap();
        assert_eq!(rim.layer.evaluated_transform(frame.into()).y + 40., 302.);
        println!("frame {frame} sample {}", frame * 1600);
    }
    std::fs::File::create_new(output)?.write_all(&serde_json::to_vec_pretty(&film.compile()?)?)?;
    Ok(())
}
