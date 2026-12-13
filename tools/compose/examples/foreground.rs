//! Timing fixture: a marshal signals, a traveller ducks, and two windows pass.
use rve_compose::{
    design::Pen,
    dynamics::BodyKey,
    library::{ActingKey, LookKey, Performance},
    prelude::*,
};

const SIGNAL: u32 = 6;
const DUCK: u32 = 16;
const PASS: u32 = 30;
const FRAMES: u32 = 64;
fn actor_stage() -> Result<Film, String> {
    let dark = Color::hex("#20253e");
    let amber = Color::hex("#ffbd49");
    let skin = Color::hex("#ffc693");
    let mut stage = Film::new(180, 320, 30, FRAMES).background(Color::hex("#506183"));
    // Keep the platform and the warning signal in the base camera.
    for (id, x, y, w, h, tint) in [
        ("rail", 0., 202., 180., 9., "#233049"),
        ("platform", 0., 233., 180., 87., "#192535"),
        ("edge", 0., 233., 180., 6., "#fcbc48"),
        ("pole", 153., 0., 8., 233., "#354367"),
    ] {
        stage = stage.add(Layer::rect(id, x, y, w, h, Color::hex(tint)));
    }
    stage = stage
        .add(Layer::rounded_rect(
            "uniform", 4., 131., 37., 99., 13., dark,
        ))
        .add(Layer::circle("marshal", 25., 114., 15., skin))
        .add(Layer::circle("eye", 33., 111., 2., dark))
        .add(Layer::rounded_rect("cap", 8., 94., 34., 14., 5., dark))
        .add(Layer::rect("visor", 9., 105., 40., 4., amber));
    let sleeve = Pen::default()
        .start([0., -7.])
        .line([42., -4.])
        .line([42., 4.])
        .line([0., 7.])
        .close();
    // Both the hand and sleeve pivot at the shoulder.
    for (name, p, c) in [
        ("signal", sleeve, amber),
        (
            "hand",
            Pen::default()
                .start([42., -4.])
                .line([60., -4.])
                .line([60., -1.])
                .line([52., 0.])
                .line([50., 5.])
                .line([42., 4.])
                .close(),
            skin,
        ),
    ] {
        stage = stage.add(
            p.draw(name, c, true, None)
                .animate(Animation::linear("x", [(0, 24.)]))
                .animate(Animation::linear("y", [(0, 141.)]))
                .animate(Animation::linear(
                    "rotation_degrees",
                    [(0, 88.), (SIGNAL, 88.), (12, 29.), (22, 34.), (29, 88.)],
                )),
        );
    }
    let times = [0, 10, DUCK, 25, 54, 63];
    let poses = times.map(|frame| {
        let down = (25..=54).contains(&frame);
        let y = if down { 197. } else { 142. };
        BodyKey {
            frame,
            pelvis: [99., y],
            wrists: [[71., y - 4.], [129., y - 6.]],
            ankles: [[77., 226.], [122., 226.]],
            head_degrees: if down { -12. } else { 0. },
        }
    });
    let keys = times.map(|frame| ActingKey {
        frame,
        blink: 0.,
        grip: 0.3,
        jaw: if frame == DUCK { 0.6 } else { 0. },
        smile: 0.,
    });
    let look = times.map(|frame| LookKey {
        frame,
        gaze: [-0.95, if frame >= 25 { -0.8 } else { 0.4 }],
        brows: [0.55, 0.8],
    });
    Performance {
        look: &look,
        hair: dark,
        item: None,
    }
    .perform(stage, 170., &poses, &keys, Color::hex("#d54930"), skin)
}
fn carriage() -> Film {
    // One even-odd plate: the windows are actual holes, not painted glass.
    let mut p = Pen::default();
    for (l, t, r, b) in [
        (0., 0., 300., 225.),
        (44., 23., 120., 119.),
        (180., 23., 256., 119.),
    ] {
        p = p
            .start([l, t])
            .line([r, t])
            .line([r, b])
            .line([l, b])
            .close();
    }
    let mut car = Film::new(300, 225, 30, 24)
        .background(Color::rgba(0., 0., 0., 0.))
        .add(p.draw("carriage", Color::hex("#106263"), true, None));
    for (id, y, h, col) in [
        ("roof", 0., 9., "#193c4a"),
        ("trim", 127., 5., "#ffdf86"),
        ("panel", 137., 43., "#eee5cb"),
        ("skirt", 200., 25., "#173343"),
    ] {
        car = car.add(Layer::rect(id, 0., y, 300., h, Color::hex(col)));
    }
    car
}
fn build() -> Result<Film, String> {
    Ok(actor_stage()?
        .foreground(carriage(), PASS, [180., 72.], [-300., 72.])?
        .font(Font::new("body", "NotoSans-Regular.ttf", "Noto Sans"))
        .add(Layer::rounded_rect(
            "plate",
            22.,
            246.,
            136.,
            40.,
            9.,
            Color::hex("#101526"),
        ))
        .add(Layer::text(
            "caption",
            "Hemen eğil!",
            38.,
            254.,
            18.,
            Color::hex("#fff3ce"),
            "body",
        )))
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = std::env::args_os()
        .nth(1)
        .ok_or("foreground NEW_SCENE beside NotoSans-Regular.ttf")?;
    let doc = build()?.compile_exposed(8, 1, 2)?;
    serde_json::to_writer(std::fs::File::create_new(out)?, &doc)?;
    Ok(())
}

#[cfg(all(test, feature = "text-fit"))]
mod tests {
    use super::*;
    #[test]
    fn windows_occlude_then_reveal_without_smearing_the_caption() -> Result<(), String> {
        let film = build()?;
        let doc = film.compile_exposed(8, 1, 2)?;
        let scene = rve_compose::scene::parse_scene_bytes(&serde_json::to_vec(&doc).unwrap())
            .map_err(|e| e.to_string())?;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        let mut renderer = rve_render::Renderer::new(&scene, &root).map_err(|e| e.to_string())?;
        let mut capture = |frame| {
            renderer
                .render(&scene, frame)
                .map(|r| r.rgba)
                .map_err(|e| e.to_string())
        };
        let base = capture(28)?;
        let face = |b: &[u8]| {
            let i = (136 * 180 + 99) * 4;
            [b[i], b[i + 1], b[i + 2]]
        };
        assert!(face(&base)[0] > 200);
        // At 49 the shutter straddles the carriage's trailing edge.
        let half = capture(49)?;
        assert!(face(&half)[0] > 50 && face(&half)[0] < face(&base)[0]);
        for (f, visible) in [
            (35, false),
            (39, true),
            (42, false),
            (45, true),
            (48, false),
            (39, true),
        ] {
            let image = capture(f)?;
            if visible {
                assert_eq!(face(&image), face(&base), "window {f}");
            } else {
                assert!(face(&image)[0] < 50 && face(&image)[1] > 75, "post {f}");
            }
            for y in 248..284 {
                let range = (180 * y + 27) * 4..(180 * y + 153) * 4;
                assert!(
                    base[range.clone()] == image[range],
                    "caption row {y} frame {f}"
                );
            }
        }
        // The car has left. The traveller is returning to the original mark.
        let restored = capture(63)?;
        let start = capture(0)?;
        assert_eq!(face(&restored), face(&start));
        Ok(())
    }
}

#[test]
fn placement_rejects_invalid_windows() {
    let base = Film::new(180, 320, 30, 64);
    for (fps, start, duration, x) in [
        (24, 0, 1, 0.),
        (30, 0, 0, 0.),
        (30, 63, 2, 0.),
        (30, u32::MAX, 1, 0.),
        (30, 0, 1, f64::NAN),
    ] {
        let art = Film::new(64, 128, fps, duration);
        assert!(
            base.clone()
                .foreground(art, start, [0.; 2], [x, 0.])
                .is_err()
        );
    }
}

#[test]
fn shutter_choices_replay_from_the_same_mark() -> Result<(), String> {
    // Both decisions begin with the same half-open shutter over the face.
    let actor = Film::new(540, 960, 30, 30).add(Layer::circle(
        "visitor",
        270.,
        410.,
        55.,
        Color::rgb(1., 0.6, 0.3),
    ));
    let shutter = Film::new(180, 300, 30, 30).background(Color::rgb(0.1, 0.2, 0.3));
    let open = actor
        .clone()
        .foreground(shutter.clone(), 0, [270., 260.], [400., 260.])?;
    let close = actor
        .clone()
        .foreground(shutter, 0, [270., 260.], [180., 260.])?;
    let scene = actor
        .choice_reel(
            [open, close],
            ["Aç", "Kapat"],
            "Ne yapalım?",
            Font::new("body", "NotoSans-Regular.ttf", "Noto Sans"),
            1,
        )?
        .validated_scene()?;
    // Seek backwards from the vote. Check both replay slots against their takes.
    for offset in [29, 0, 15] {
        let frame = scene.evaluate_tree(90 + offset).unwrap();
        let vote = frame.layers[0].child.as_ref().unwrap();
        let views: Vec<_> = vote
            .layers
            .iter()
            .filter_map(|l| l.child.as_ref())
            .collect();
        assert_eq!(views.len(), 2);
        for (i, view) in views.iter().enumerate() {
            let take = scene.evaluate_tree(30 + 30 * i as u64 + offset).unwrap();
            let shot = take.layers[0].child.as_ref().unwrap().layers[0]
                .child
                .as_ref()
                .unwrap();
            for sample in [shot, *view] {
                assert_eq!(sample.frame, offset);
                let x = sample.layers[1].layer.evaluated_transform(sample.frame).x;
                let delta = [130., -90.][i];
                assert!((x - (270. + delta * offset as f64 / 30.)).abs() < 1e-6);
            }
        }
    }
    Ok(())
}

#[test]
fn signal_before_duck_before_pass() -> Result<(), String> {
    let scene = build()?.validated_scene()?;
    let mut events = [None; 3];
    for frame in 0..scene.duration_frames {
        let tree = scene.evaluate_tree(frame).unwrap();
        let base = tree.layers[0].child.as_ref().unwrap();
        let part = |id: &str| base.layers.iter().find(|l| l.layer.id == id).unwrap();
        let angle = part("signal")
            .layer
            .evaluated_transform(frame)
            .rotation_degrees;
        let head = part("face").rig.unwrap().source.matrix;
        if angle < 40. {
            events[0].get_or_insert(frame);
        }
        // Record the first frame past the midpoint of the 55 px crouch.
        if head.y > 142. - 0.42 * 170. + 27.5 {
            events[1].get_or_insert(frame);
        }
        let foreground = tree.layers.get(1).filter(|l| l.child.is_some());
        if let Some(layer) = foreground {
            events[2].get_or_insert(frame);
            assert_eq!(layer.child.as_ref().unwrap().frame, frame - u64::from(PASS));
            let expected = 180. - 20. * (frame - u64::from(PASS)) as f64;
            assert!((layer.layer.evaluated_transform(frame).x - expected).abs() < 1e-10);
            assert!(head.y > 120.);
        }
        assert_eq!(foreground.is_some(), (30..54).contains(&frame));
        assert_eq!(tree.layers.last().unwrap().layer.id, "caption");
    }
    assert_eq!(events, [Some(11), Some(21), Some(30)]);
    Ok(())
}
