use rve_animation::{
    Affine2, CompiledEmitter, CompiledPath, Easing, Keyframe, MotionPath, Particle,
    ParticleEmitter, ParticleLimits, PathLimits, PathSample, PathSegment, PlaybackDirection,
    Property, TimelineChain, TimelineMapping, TimelineStage, Track,
};

#[derive(Debug, PartialEq)]
struct Evaluation {
    path: PathSample,
    particles: Vec<Particle>,
}

fn evaluate(
    frame: u64,
    timeline: &TimelineChain,
    path: &CompiledPath,
    particles: &CompiledEmitter,
    progress_track: &Track,
) -> Option<Evaluation> {
    let mut mapped = timeline.map(frame, 4).unwrap()?;
    // Existing scalar keyframes can ease normalized path progress on the mapped local clock.
    mapped.progress = progress_track.evaluate(mapped.local_frame);
    Some(Evaluation {
        path: path.sample_timeline(mapped).unwrap(),
        particles: particles.particles_at(mapped.local_frame).unwrap(),
    })
}

#[test]
fn nested_timeline_drives_cached_path_keyframes_and_particles_on_shuffled_seeks() {
    let mapping = TimelineMapping {
        start_frame: u64::MAX - 100,
        delay_frames: 2,
        stagger_frames: 3,
        duration_frames: 20,
        iterations: Some(4),
        direction: PlaybackDirection::Alternate,
    };
    let mut child = mapping.clone();
    child.start_frame = 0;
    child.delay_frames = 0;
    child.stagger_frames = 0;
    child.duration_frames = 10;
    child.iterations = None;
    child.direction = PlaybackDirection::Reverse;
    let timeline = TimelineChain {
        stages: vec![
            TimelineStage {
                mapping,
                stagger_index: 2,
            },
            TimelineStage {
                mapping: child,
                stagger_index: 0,
            },
        ],
    };
    let path = MotionPath {
        segments: vec![PathSegment::CubicBezier {
            start: [0.0, 0.0],
            control1: [0.0, 10.0],
            control2: [10.0, 10.0],
            end: [10.0, 0.0],
        }],
        transform: Affine2 {
            matrix: [2.0, 0.0, 0.0, -1.0, 5.0, 3.0],
        },
    }
    .compile(&PathLimits::default())
    .unwrap();
    let particles = ParticleEmitter {
        seed: 2026,
        start_frame: 0,
        interval_frames: 3,
        burst_count: 4,
        lifetime_frames: 6,
        emissions: None,
        origin: [0.0, 0.0],
        position_spread: [1.0, 1.0],
        velocity_min: [-1.0, -2.0],
        velocity_max: [1.0, 0.0],
        acceleration: [0.0, 0.1],
    }
    .compile(&ParticleLimits::default())
    .unwrap();
    let track = Track {
        property: Property::X,
        keyframes: vec![
            Keyframe {
                frame: 0,
                value: 0.0,
                easing: Easing::CubicBezier {
                    x1: 0.42,
                    y1: 0.0,
                    x2: 0.58,
                    y2: 1.0,
                },
            },
            Keyframe {
                frame: 9,
                value: 1.0,
                easing: Easing::Linear,
            },
        ],
    };
    let onset = u64::MAX - 92;
    let expected: Vec<_> = (0..80)
        .map(|offset| evaluate(onset + offset, &timeline, &path, &particles, &track))
        .collect();
    for offset in [79, 1, 60, 0, 19, 20, 9, 10, 0, 55] {
        assert_eq!(
            evaluate(onset + offset, &timeline, &path, &particles, &track),
            expected[offset as usize]
        );
    }
    assert!(evaluate(onset - 1, &timeline, &path, &particles, &track).is_none());
    assert!(evaluate(onset + 80, &timeline, &path, &particles, &track).is_none());
    assert_eq!(expected[0].as_ref().unwrap().path.position, [25.0, 3.0]);
    // The two reversed stages at outer iteration one cancel their tangent orientation.
    assert!(!timeline.map(onset + 20, 4).unwrap().unwrap().reversed);
}

#[test]
fn configuration_schema_roundtrips_and_rejects_unknown_fields() {
    let timeline: TimelineChain = serde_json::from_str(
        r#"{"stages":[{"mapping":{
        "start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":2,
        "iterations":null,"direction":"reverse"},"stagger_index":0}]}"#,
    )
    .unwrap();
    timeline.validate(1).unwrap();
    assert_eq!(
        serde_json::from_str::<TimelineChain>(&serde_json::to_string(&timeline).unwrap()).unwrap(),
        timeline
    );
    assert!(serde_json::from_str::<TimelineChain>(r#"{"stages":[],"unknown":true}"#).is_err());
    let schema = schemars::schema_for!(TimelineChain);
    let json = serde_json::to_value(schema).unwrap();
    assert_eq!(json["additionalProperties"], false);
    let path_schema = serde_json::to_value(schemars::schema_for!(MotionPath)).unwrap();
    assert_eq!(path_schema["additionalProperties"], false);
    let particle_schema = serde_json::to_value(schemars::schema_for!(ParticleEmitter)).unwrap();
    assert_eq!(particle_schema["additionalProperties"], false);
}
