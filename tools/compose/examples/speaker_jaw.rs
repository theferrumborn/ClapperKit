//! Inspect one speaker's full-film jaw keys before attaching them to a performer.
use rve_compose::{
    library::{ActingKey, speaker_dialogue},
    scene::parse_scene_bytes,
};
use std::{env, fs};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let usage = "speaker_jaw SCENE SPEAKER.wav TRACK [TRACK ...]";
    let scene = parse_scene_bytes(&fs::read(args.next().ok_or(usage)?)?)?;
    let path = args.next().ok_or(usage)?;
    let tracks = args.collect::<Vec<_>>();
    let ids = tracks.iter().map(String::as_str).collect::<Vec<_>>();
    // Substitute the performer's authored blink, smile and grip keys here.
    let acting = [ActingKey {
        frame: 0,
        blink: 0.,
        smile: 0.,
        grip: 0.,
        jaw: 0.,
    }];
    let keys = speaker_dialogue(&scene, path, &ids, &acting, 0.01, 0.24)?;
    let jaw = keys.iter().map(|key| key.jaw).collect::<Vec<_>>();
    println!(
        "{}",
        serde_json::json!({"track_ids":tracks,"fps":scene.fps,
        "active_frames":jaw.iter().filter(|v|**v>0.).count(),"jaw":jaw})
    );
    Ok(())
}
