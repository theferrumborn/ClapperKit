// A held wide and two over-the-shoulder angles, with a synchronized floor plan.
use rve_compose::{
    dynamics::BodyKey,
    library::{ActingKey, LookKey, Performance},
    prelude::*,
    scene::scene3d::MeshSource3d,
    studio::{Billboard, Coverage, WorldMark},
};

fn speaker(first: bool, point: [f64; 3]) -> Result<Billboard, String> {
    let direction = if first { 1. } else { -1. };
    let hair = Color::hex(if first { "#341E34" } else { "#161830" });
    let coat = Color::hex(if first { "#FFAB38" } else { "#36D9D9" });
    let skin = Color::hex(if first { "#DA7957" } else { "#FFBC88" });
    let frames = [0, 16, 18, 20, 24, 29, 33, 39, 44, 46, 48, 54, 59, 67, 71];
    let poses = frames.map(|frame| {
        let up = first && (24..=39).contains(&frame);
        BodyKey {
            frame,
            pelvis: [230., 490.],
            wrists: [[96., 500.], if up { [395., 307.] } else { [364., 500.] }],
            ankles: [[178., 885.], [282., 885.]],
            head_degrees: 0.,
        }
    });
    let acting = frames.map(|frame| ActingKey {
        frame,
        grip: 0.35,
        blink: if (first && frame == 18) || (!first && frame == 46) {
            1.
        } else {
            0.
        },
        jaw: if (first && matches!(frame, 29 | 39)) || (!first && matches!(frame, 54 | 67)) {
            0.65
        } else {
            0.
        },
        smile: if !first && frame >= 54 { 0.9 } else { 0. },
    });
    let look = frames.map(|frame| LookKey {
        frame,
        gaze: [direction, 0.],
        brows: if first && frame >= 24 {
            [0.3, 0.7]
        } else {
            [0., 0.]
        },
    });
    let (start, end) = if first { (48, 72) } else { (24, 48) };
    let art = Performance {
        look: &look,
        hair,
        item: None,
    }
    .perform(
        Film::new(460, 960, 24, 72).background(Color::rgba(0., 0., 0., 0.)),
        800.,
        &poses,
        &acting,
        coat,
        skin,
    )?
    // Show the back of the near listener's head in the reverse angle.
    .dialogue_facing(direction, &[(start, end)])?;
    // The head sits 0.42 body heights above the pelvis. Eyes are another 0.008 up.
    Ok(Billboard {
        artwork: art,
        anchor: [230. + direction * 0.030 * 800., 490. - 800. * 0.428],
        units_per_pixel: 0.00215,
        path: vec![WorldMark { frame: 0, point }],
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = std::env::args_os()
        .nth(1)
        .ok_or("expected new scene path")?;
    let eyes = [[-1., 1.6, 0.], [1., 1.6, 0.]];
    let mut stage = Stage::studio(640, 360).object(
        "floor",
        MeshSource3d::Plane { size: [18., 18.] },
        Finish::Walnut,
        [0.; 3],
    );
    stage.0.clear_rgba = [0.065, 0.10, 0.18, 1.];
    for i in -5..=5 {
        stage = stage.object(
            format!("slat{}", i + 5),
            MeshSource3d::Box {
                size: [0.18, 4., 0.22],
            },
            Finish::Walnut,
            [i as f64 * 0.9, 2., -2.],
        );
    }
    let mut stage = stage.dialogue_cuts(
        eyes,
        false,
        &[
            (0, Coverage::Wide),
            (24, Coverage::OnFirst),
            (48, Coverage::OnSecond),
        ],
    )?;
    // The wide needs extra space beyond the eye marks for sleeves and elbows.
    for track in &mut stage.0.camera.animations.translation {
        if matches!(track.axis, rve_compose::scene::scene3d::Axis3d::Z) {
            track.keyframes[0].value *= 1.25;
        }
    }
    let board = stage.dialogue_board(eyes, 72)?;
    let mut film = stage.paper_cast(
        vec![speaker(true, eyes[0])?, speaker(false, eyes[1])?],
        None,
    )?;
    for layer in board.overlay("floorplan", [240., 12., 160., 112.])? {
        film = film.add(layer);
    }
    film.validated_scene()?;
    serde_json::to_writer(std::fs::File::create_new(out)?, &film.compile()?)?;
    serde_json::to_writer_pretty(std::io::stdout(), &board)?;
    Ok(())
}
