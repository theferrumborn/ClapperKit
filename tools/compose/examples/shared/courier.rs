// A sealed envelope rises into view. The eyes move before the wrist.
use rve_compose::{
    design::Pen,
    dynamics::BodyKey,
    library::{ActingKey, HeldItem, LookKey, Performance},
    prelude::*,
};
pub fn courier() -> Result<Film, String> {
    let paper = Color::rgb(0.98, 0.88, 0.66);
    let ink = Color::rgb(0.036, 0.019, 0.028);
    let start = BodyKey {
        frame: 0,
        pelvis: [212., 525.],
        wrists: [[45., 502.], [365., 520.]],
        ankles: [[164., 864.], [251., 864.]],
        head_degrees: -6.,
    };
    let end = BodyKey {
        frame: 45,
        wrists: [[45., 502.], [360., 247.]],
        head_degrees: 8.,
        ..start
    };
    let poses = [
        start,
        BodyKey { frame: 14, ..start },
        BodyKey {
            frame: 32,
            wrists: [[45., 502.], [381., 345.]],
            head_degrees: 3.,
            ..start
        },
        end,
    ];
    let look = [
        LookKey {
            frame: 0,
            gaze: [-1., 0.],
            brows: [0., 0.],
        },
        LookKey {
            frame: 8,
            gaze: [-1., 0.],
            brows: [0., 0.],
        },
        LookKey {
            frame: 12,
            gaze: [1., 1.],
            brows: [0.2, 0.5],
        },
        LookKey {
            frame: 48,
            gaze: [1., 0.5],
            brows: [0.4, 1.],
        },
    ];
    let acting = [
        (0, 0., 0., 0.),
        (6, 0., 0., 0.),
        (8, 1., 0., 0.),
        (11, 0., 0., 0.),
        (42, 0., 0., 0.),
        (49, 0., 0.55, 0.),
        (59, 0., 0., 0.9),
    ]
    .map(|(frame, blink, jaw, smile)| ActingKey {
        frame,
        blink,
        jaw,
        smile,
        grip: 0.86,
    });
    let layers = vec![
        Layer::rounded_rect("envelope", 0., 0., 100., 82., 4., paper),
        Pen::default()
            .start([0., 0.])
            .line([50., 51.])
            .line([100., 0.])
            .close()
            .draw("flap", Color::rgb(0.86, 0.65, 0.39), true, None),
        Layer::circle("wax", 50., 46., 11., Color::rgb(0.55, 0.025, 0.02)),
        Layer::circle("seal", 50., 46., 7., Color::rgb(0.32, 0.014, 0.015)),
    ];
    let actor = Performance {
        look: &look,
        hair: ink,
        item: Some(HeldItem {
            arm: Arm::Right,
            handle: [10., 63.],
            degrees: &[8., 8., -16., -5.],
            layers,
        }),
    };
    let film = actor.perform(
        Film::new(540, 960, 30, 60).background(Color::rgb(0.85, 0.78, 0.63)),
        720.,
        &poses,
        &acting,
        Color::rgb(0.025, 0.15, 0.18),
        Color::rgb(0.85, 0.44, 0.26),
    )?;
    Ok(film)
}
