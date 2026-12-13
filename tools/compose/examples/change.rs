//! A collector recognizes the token. One release clock drives both cuts and every tap.
use rve_compose::{
    Audio, AudioTrack,
    design::Pen,
    dynamics::{BodyKey, BounceTrack},
    library::{ActingKey, LookKey, Performance},
    prelude::*,
};
use std::path::PathBuf;
const DROP: u32 = 18;
const INSET: u32 = 25;
const REACTION: u32 = 60;
const INK: &str = "#1c1c32";
const SKIN: &str = "#eb9869";
fn room(n: u32) -> Film {
    let mut f = Film::new(540, 960, 30, n).background(Color::hex("#21374a"));
    for (x, y, r) in [
        (73., 84., 58.),
        (462., 70., 51.),
        (384., 96., 17.),
        (162., 49., 18.),
    ] {
        f = f.add(Layer::circle(
            format!("lamp{}", x as u32),
            x,
            y,
            r,
            Color::rgba(1., 0.67, 0.31, 0.14),
        ));
    }
    f
}
fn token(mut f: Film, motion: &BounceTrack) -> Film {
    // Offset the insignia and rim together without baking a sprite.
    let disc = |id: &str, dx: f64, dy: f64, r, tint: &str| {
        let mut y = motion.vertical.clone();
        for k in &mut y.keyframes {
            k.value += dy;
        }
        Layer::circle(id, 270. + dx, 282. + dy, r, Color::hex(tint))
            .animate(y)
            .depth(0.)
    };
    let mut layers = vec![];
    for (id, r, c) in [
        ("rim", 54., "#934522"),
        ("gold", 51., "#ffeab0"),
        ("groove", 46., "#a85b26"),
        ("field", 43., "#f9ad39"),
    ] {
        layers.push(disc(id, 0., 0., r, c));
    }
    for i in 0..16 {
        let (s, c) = (std::f64::consts::TAU * f64::from(i) / 16.).sin_cos();
        layers.push(disc(&format!("dot{i}"), 36. * c, 36. * s, 2.2, "#aa5a25"));
    }
    layers.push(disc("moon", 0., 0., 27., "#fff0af"));
    layers.push(disc("shade", 10., -5., 21., "#f9ad39"));
    layers.push(disc("star", 13., -6., 6., "#9b4725"));
    for layer in layers {
        f = f.add(layer);
    }
    f
}
fn payment(track: &BounceTrack, cut: u32) -> Film {
    let mut f = room(cut);
    for (i, y, h, c) in [
        (0, 690., 270., "#944733"),
        (1, 690., 8., "#ffd691"),
        (2, 708., 16., "#5a2a2c"),
        (3, 760., 200., "#402237"),
        (4, 778., 3., "#bc7444"),
    ] {
        f = f.add(Layer::rect(format!("desk{i}"), 0., y, 540., h, Color::hex(c)).depth(0.));
    }
    // Pinch the upper rim. The two tips separate before the hand leaves.
    let hand = |layer: Layer, dx: f64| {
        layer
            .depth(0.)
            .animate(Animation::linear(
                "x",
                [(0, 0.), (DROP, 0.), (DROP + 4, dx)],
            ))
            .animate(Animation::linear(
                "y",
                [
                    (0, -38.),
                    (12, 0.),
                    (DROP, 0.),
                    (DROP + 5, -52.),
                    (DROP + 13, -390.),
                ],
            ))
    };
    let fingers = Pen::default()
        .start([26., -60.])
        .line([265., -60.])
        .line([354., 124.])
        .curve([385., 184.], [354., 256.], [326., 264.])
        .curve([298., 270.], [295., 245.], [307., 218.])
        .line([304., 171.])
        .line([256., 144.])
        .line([278., 201.])
        .curve([288., 234.], [248., 248.], [231., 220.])
        .line([206., 186.])
        .curve([200., 207.], [176., 207.], [160., 190.])
        .line([85., 96.])
        .close();
    f = f.add(hand(
        fingers.draw("fingers", Color::hex("#c36b52"), true, None),
        22.,
    ));
    f = token(f, track);
    let thumb = Pen::default()
        .start([23., -45.])
        .line([254., -45.])
        .line([309., 85.])
        .curve([326., 131.], [231., 154.], [234., 194.])
        .line([254., 245.])
        .curve([274., 287.], [235., 310.], [210., 277.])
        .line([153., 195.])
        .curve([131., 154.], [94., 143.], [65., 83.])
        .close();
    let nail = Pen::default()
        .start([207., 252.])
        .curve([209., 242.], [223., 233.], [236., 235.])
        .line([247., 258.])
        .curve([251., 275.], [231., 284.], [222., 273.])
        .close();
    f = f
        .add(hand(
            thumb.draw("thumb", Color::hex(SKIN), true, None),
            -26.,
        ))
        .add(hand(
            nail.draw("nail", Color::hex("#ffd1a0"), true, None),
            -26.,
        ));
    // Match cut on the falling token, with the counter visible in both views.
    f.camera(
        rve_compose::Camera::new(540., 960.)
            .animate(Animation::linear(
                "zoom",
                [(0, 1.), (INSET - 1, 1.), (INSET, 1.65)],
            ))
            .animate(Animation::linear(
                "y",
                [(0, 480.), (INSET - 1, 480.), (INSET, 567.)],
            )),
    )
}
fn face() -> Result<Film, String> {
    let keys = [0, 3, 5, 7, 10, 16, 23, 29, 38, 50, 59];
    let body = keys.map(|frame| BodyKey {
        frame,
        pelvis: [270., if frame < 7 { 1430. } else { 1400. }],
        wrists: [[-210., 1430.], [750., 1430.]],
        ankles: [[90., 2390.], [450., 2390.]],
        head_degrees: if frame <= 5 {
            7.
        } else if frame < 23 {
            -5.
        } else {
            -2.
        },
    });
    let acts = keys.map(|frame| ActingKey {
        frame,
        grip: 0.2,
        blink: if frame == 5 { 1. } else { 0. },
        jaw: match frame {
            10 | 23 | 38 => 0.6,
            16 | 29 => 0.2,
            _ => 0.,
        },
        smile: if frame >= 38 { 0.52 } else { 0. },
    });
    let looks = keys.map(|frame| LookKey {
        frame,
        // Let the eyes find the other actor before the blink and head turn.
        gaze: if frame == 0 {
            [-0.4, 1.]
        } else {
            [-0.92, -0.2]
        },
        brows: if frame < 5 {
            [-1., -1.]
        } else if frame < 29 {
            [1., 0.68]
        } else {
            [0.65, 0.1]
        },
    });
    Performance {
        hair: Color::hex(INK),
        look: &looks,
        item: None,
    }
    .portrait(
        room(REACTION),
        2410.,
        &body,
        &acts,
        Color::hex("#17716d"),
        Color::hex(SKIN),
    )
}
fn edit(track: &BounceTrack, samples: u32) -> Result<Film, String> {
    let cut = track.contacts.last().ok_or("missing contact")?.0 + 2;
    let mut film = Film::sequence([payment(track, cut), face()?])?
        .font(Font::new("body", "font.ttf", "Noto Sans"))
        .audio(Audio::new(48000, 1).asset("change", "coin.wav"));
    for (i, &(at, gain)) in track.contacts.iter().enumerate() {
        // The final sound is deliberately allowed to ring across the reaction cut.
        film = film.cue(
            at,
            at + 1,
            vec![],
            vec![AudioTrack {
                id: format!("tap{i}"),
                asset: "change".into(),
                start_frame: 0,
                end_frame: samples.div_ceil(1600),
                source_start_sample: 0,
                source_end_sample: samples.into(),
                gain: 0.8 * gain,
                fade_in_samples: 0,
                fade_out_samples: 0,
                channel_map: vec![vec![1.]],
                looped: false,
            }],
        )?;
    }
    film.cue(
        cut + 9,
        cut + 56,
        vec![
            Layer::rounded_rect("subtitle-band", 60., 732., 420., 85., 22., Color::hex(INK)),
            Layer::text(
                "subtitle",
                "Bu babamın parası.",
                94.,
                751.,
                36.,
                Color::hex("#fff1ce"),
                "body",
            )
            .max_width(374.),
        ],
        vec![],
    )
}
fn falling_token() -> Result<BounceTrack, String> {
    let mut track = BounceTrack::falling(DROP, 30, 282., 636., 0.4, 2)?;
    // Until release the coin and the hand descend together.
    track.vertical.keyframes[0].value -= 38.;
    track
        .vertical
        .keyframes
        .insert(1, Keyframe::linear(12, 282.));
    Ok(track)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("change NEW_SCENE beside coin.wav and font.ttf")?,
    );
    let wav = hound::WavReader::open(output.with_file_name("coin.wav"))?;
    if wav.spec().channels != 1 || wav.spec().sample_rate != 48000 || wav.duration() == 0 {
        return Err("expected 48 kHz mono coin.wav".into());
    }
    let track = falling_token()?;
    let film = edit(&track, wav.duration())?;
    film.validated_scene()?;
    serde_json::to_writer(std::fs::File::create_new(output)?, &film.compile()?)?;
    Ok(())
}

#[test]
fn eyes_lead_the_turn_and_brows_clear_the_sclera() -> Result<(), String> {
    let scene = face()?.validated_scene()?;
    let mut first_gaze = None;
    let mut first_turn = None;
    let mut initial = None;
    for frame in 0..scene.duration_frames {
        let tree = scene.evaluate_tree(frame).unwrap();
        let part = |id: &str| tree.layers.iter().find(|v| v.layer.id == id).unwrap();
        assert!(
            !tree
                .layers
                .iter()
                .any(|v| v.layer.id.ends_with("-arm") || v.layer.id.ends_with("-hand"))
        );
        let angle = part("face").rig.unwrap().source.matrix.b;
        let gaze = part("eye-0").layer.evaluated_transform(frame).x;
        let (x, b) = *initial.get_or_insert((gaze, angle));
        if (x - gaze).abs() > 1e-6 {
            first_gaze.get_or_insert(frame);
        }
        if (b - angle).abs() > 1e-6 {
            first_turn.get_or_insert(frame);
        }
        // Compare in common head space before the shared rotation and translation.
        for i in 0..2 {
            let brow = part(&format!("brow-{i}")).layer;
            let eye = part(&format!("sclera-{i}")).layer;
            let rve_compose::scene::Content::Rect { height, .. } = brow.content else {
                panic!()
            };
            let rve_compose::scene::Content::Circle { radius } = eye.content else {
                panic!()
            };
            let white = eye.evaluated_transform(frame);
            assert!(brow.evaluated_transform(frame).y + height < white.y - radius * white.scale_y);
        }
    }
    assert_eq!((first_gaze, first_turn), (Some(1), Some(6)));
    Ok(())
}

#[test]
fn grip_contact_and_face_clearance() -> Result<(), String> {
    let motion = falling_token()?;
    let scene = edit(&motion, 16320)?.validated_scene()?;
    let cut = motion.contacts.last().unwrap().0 + 2;
    let mut hits = vec![];
    let mut resting = false;
    let mut captions = 0;
    for f in 0..scene.duration_frames {
        let tree = scene.evaluate_tree(f).unwrap();
        let shot = tree
            .layers
            .iter()
            .find_map(|item| item.child.as_deref())
            .unwrap();
        let part = |id: &str| shot.layers.iter().find(|item| item.layer.id == id).unwrap();
        if f < u64::from(cut) {
            let rim = part("rim").layer.evaluated_transform(f);
            if f <= u64::from(DROP) {
                let hand = part("thumb").layer.evaluated_transform(f);
                assert!((rim.y - hand.y - 282.).abs() < 1e-6);
            }
            // Count only the transition into contact, never the held rest.
            let contact = (rim.y + 54. - 690.).abs() < 1e-6;
            if contact && !resting {
                hits.push(f);
            }
            resting = contact;
            assert!(rim.y + 54. <= 690.);
            assert_eq!(
                part("rim").projection.unwrap().scale,
                if f < u64::from(INSET) { 1. } else { 1.65 }
            );
        } else if tree.layers.iter().any(|l| l.layer.id == "subtitle") {
            let m = part("face").rig.unwrap().source.matrix;
            let chin = m.y + 2410. * 0.085 * m.b.hypot(m.d);
            assert!(chin + 48. < 732., "face at {f}");
            captions += 1;
        }
    }
    assert_eq!(captions, 47);
    let tracks = &scene.audio.as_ref().unwrap().tracks;
    assert_eq!(
        hits,
        tracks.iter().map(|t| t.start_frame).collect::<Vec<_>>()
    );
    assert!(tracks.last().unwrap().end_frame > u64::from(cut));
    Ok(())
}
