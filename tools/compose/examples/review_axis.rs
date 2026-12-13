// Re-evaluate an edited embedded Stage against saved eye marks, never cached camera poses.
use rve_compose::{
    scene,
    studio::{Stage, WorldMark},
};
use std::process::ExitCode;

#[derive(serde::Deserialize)]
struct Marks {
    eyes: [[f64; 3]; 2],
    #[serde(default)]
    moving_eyes: Vec<[[f64; 3]; 2]>,
}

fn main() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let deny = args.len() == 5 && args[4] == "--deny-breaks";
    if args.len() != 4 && !deny {
        return Err(
            "usage: review_axis SCENE root|composition/ID LAYER BOARD [--deny-breaks]".into(),
        );
    }
    let doc = scene::parse_scene_bytes(&std::fs::read(&args[0])?)?;
    doc.validate().map_err(|errors| format!("{errors:?}"))?;
    let (layers, frames) = if args[1] == "root" {
        (&doc.layers, doc.duration_frames)
    } else {
        let id = args[1]
            .strip_prefix("composition/")
            .ok_or("expected root or composition/ID")?;
        let owner = doc
            .compositions
            .iter()
            .find(|c| c.id == id)
            .ok_or("unknown composition")?;
        (&owner.layers, owner.duration_frames)
    };
    let layer = layers
        .iter()
        .find(|l| l.id == args[2])
        .ok_or("unknown stage layer")?;
    // The report is in viewport coordinates on the selected owner's local clock.
    if layer.timeline.is_some()
        || layer.start_frame != 0
        || layer.end_frame.unwrap_or(frames) != frames
    {
        return Err("expected an untrimmed stage with unchanged local clock".into());
    }
    let scene::Content::Scene3d { scene: stage } = &layer.content else {
        return Err("expected embedded scene3d".into());
    };
    let stage = Stage((**stage).clone());
    let marks: Marks =
        serde_json::from_reader(std::io::BufReader::new(std::fs::File::open(&args[3])?))?;
    if !marks.moving_eyes.is_empty() && marks.moving_eyes.len() as u64 != frames {
        return Err("moving eye samples must match the selected clip duration".into());
    }
    let paths: [Vec<WorldMark>; 2] = std::array::from_fn(|i| {
        if marks.moving_eyes.is_empty() {
            vec![WorldMark {
                frame: 0,
                point: marks.eyes[i],
            }]
        } else {
            marks
                .moving_eyes
                .iter()
                .enumerate()
                .map(|(frame, p)| WorldMark {
                    frame: frame as u32,
                    point: p[i],
                })
                .collect()
        }
    });
    let board = stage.moving_dialogue_board([&paths[0], &paths[1]], frames.try_into()?)?;
    serde_json::to_writer_pretty(std::io::stdout().lock(), &board)?;
    Ok(if deny && !board.axis_breaks().is_empty() {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    })
}
