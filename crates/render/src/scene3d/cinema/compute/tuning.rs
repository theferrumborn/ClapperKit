// The engine owns one adapter. Keep at most two scene classes per adapter and
// compile only transport stages, never a second post-processing chain.
use super::*;
use std::sync::Mutex;
use std::time::Duration;

// Vendor IDs only expand the search. Never assume a faster kernel from a name.
pub(super) fn groups(vendor: u32, limits: &wgpu::Limits) -> Vec<[u32; 2]> {
    let mut sizes = vec![[8, 8], [8, 4], [16, 4]];
    match vendor {
        0x10de => sizes.extend([[32, 1], [32, 2]]),
        0x1002 | 0x1022 => sizes.extend([[16, 8], [32, 2]]),
        0x8086 => sizes.extend([[16, 2], [16, 8]]),
        _ => {}
    }
    sizes.retain(|&[x, y]| {
        x <= limits.max_compute_workgroup_size_x
            && y <= limits.max_compute_workgroup_size_y
            && x * y <= limits.max_compute_invocations_per_workgroup
    });
    sizes
}

#[test]
fn candidates_respect_device_limits_and_keep_a_generic_route() {
    let mut limits = wgpu::Limits::default();
    assert!(groups(0x10de, &limits).contains(&[32, 1]));
    assert!(groups(0x1002, &limits).contains(&[16, 8]));
    assert!(groups(0x8086, &limits).contains(&[16, 2]));
    assert_eq!(groups(0, &limits).len(), 3);
    limits.max_compute_invocations_per_workgroup = 32;
    limits.max_compute_workgroup_size_x = 16;
    for vendor in [0x10de, 0x1002, 0x8086, 0] {
        let sizes = groups(vendor, &limits);
        assert!(sizes.contains(&[8, 4]));
        assert!(sizes.iter().all(|&[x, y]| x <= 16 && x * y <= 32));
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Class {
    size: [u32; 2],
    lights: usize,
    every_caster: bool,
    glass: bool,
    bump: bool,
    coat: bool,
    adaptive: bool,
}
impl Class {
    fn of(w: &World<'_>, adaptive: bool) -> Self {
        let mut key = Self {
            size: w.scene.size(),
            lights: w.lights.len(),
            every_caster: true,
            glass: false,
            bump: false,
            coat: false,
            adaptive,
        };
        for obj in w.scene.objects() {
            key.every_caster &= obj.casts_shadow;
            let p = w.scene.source().materials[obj.material_index]
                .pbr
                .unwrap_or_default();
            key.glass |= p.transmission > 0.;
            key.bump |= p.bump_strength > 0.;
            key.coat |= p.clearcoat > 0.;
        }
        key
    }
}
pub(super) struct Variant {
    pub pipelines: Vec<wgpu::ComputePipeline>,
    pub group: [u32; 2],
}
type Entry = (Class, Option<Arc<Variant>>);
// A verified frame belongs only to the current invocation. Cache pipelines,
// never the image or its history, across requests of the same scene class.
pub(super) enum Selection {
    Cached(Arc<Variant>),
    Ready(Box<(Vec<[f32; 4]>, Resident)>),
}

pub(super) fn pixel_hash(pixels: &[[f32; 4]]) -> blake3::Hash {
    blake3::hash(bytemuck::cast_slice(pixels))
}

// A probe always runs without history. A matching pixel count alone is
// insufficient because the camera projection uses both viewport dimensions.
fn reusable_probe(size: [u32; 2], target: [u32; 2], has_history: bool) -> bool {
    size == target && !has_history
}

#[test]
fn calibration_requires_exact_viewport_and_empty_history() {
    for w in [1, 63, 64, 65, 256, 1920] {
        for h in [1, 63, 65, 256, 1080] {
            for previous in [false, true] {
                for size in [[w, h], [h, w], [w / 2, h], [w, h / 2], [w + 1, h + 1]] {
                    assert_eq!(
                        reusable_probe(size, [w, h], previous),
                        !previous && size[0] == w && size[1] == h
                    );
                }
            }
        }
    }
}
#[derive(Default)]
pub(super) struct Tuner(Mutex<Vec<Entry>>);

// Keep the most recently used decision first, including decisions to use
// the general kernel. Neither a guide nor a rendered frame enters this list.
fn promote(entries: &mut [Entry], key: Class) -> Option<&Entry> {
    let index = entries.iter().position(|(prior, _)| *prior == key)?;
    entries.swap(0, index);
    entries.first()
}

fn remember(entries: &mut Vec<Entry>, entry: Entry) {
    entries.truncate(1);
    entries.insert(0, entry);
}

#[test]
fn alternating_general_decisions_evict_only_the_cold_class() {
    let key = |width| Class {
        size: [width, 64],
        lights: 0,
        every_caster: true,
        glass: false,
        bump: false,
        coat: false,
        adaptive: false,
    };
    let mut entries = Vec::new();
    remember(&mut entries, (key(96), None));
    remember(&mut entries, (key(97), None));
    assert!(matches!(promote(&mut entries, key(96)), Some((_, None))));
    remember(&mut entries, (key(98), None));
    assert!(promote(&mut entries, key(97)).is_none());
    assert!(promote(&mut entries, key(96)).is_some());
    assert!(promote(&mut entries, key(98)).is_some());
    assert_eq!(entries.len(), 2);
}

fn compile(e: &Engine, key: Class, group: [u32; 2], shadow: bool) -> Option<Variant> {
    let src = kernel::specialized(
        kernel::variant(e.wide, e.hardware, kernel_flags() & 8 != 0, false, shadow),
        group,
        key.lights,
        key.every_caster,
        key.glass,
        key.bump,
        key.coat,
    );
    let src = kernel::sampling(src, kernel_flags());
    let src = if e.instances {
        kernel::instanced(src)
    } else {
        src
    };
    let src = if e.device.features().contains(wgpu::Features::SHADER_INT64) {
        kernel::native_product(src)
    } else {
        src
    };
    let scope = e.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let module = e.device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Cinema scene specialization"),
        source: wgpu::ShaderSource::Wgsl(src.into()),
    });
    let mut pipelines = e.pipelines.clone();
    // Fixed sampling never dispatches the adaptive refinement stage.
    for i in std::iter::once(0).chain(key.adaptive.then_some(7)) {
        pipelines[i] = e
            .device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(STAGES[i]),
                layout: None,
                module: &module,
                entry_point: Some(STAGES[i]),
                compilation_options: Default::default(),
                cache: None,
            });
    }
    if let Some(err) = pollster::block_on(scope.pop()) {
        eprintln!("cinema rejected variant {err}");
        return None;
    }
    Some(Variant { pipelines, group })
}

fn improves(time: Duration, best: Duration, baseline: Duration) -> bool {
    time < best && time.as_secs_f64() < baseline.as_secs_f64() * 0.97
}

enum Measurement {
    Median(Duration),
    Eliminated,
}

// Two misses force the three-run median to miss the same strict threshold,
// even with a zero-duration third run. Never promote a two-run winner.
fn measure(
    mut run: impl FnMut() -> Option<Duration>,
    limit: Option<(Duration, Duration)>,
) -> Option<Measurement> {
    let mut times = [run()?, run()?, Duration::ZERO];
    if let Some((best, baseline)) = limit
        && !improves(times[0].min(times[1]), best, baseline)
    {
        return Some(Measurement::Eliminated);
    }
    times[2] = run()?;
    times.sort_unstable();
    Some(Measurement::Median(times[1]))
}

#[test]
fn calibration_pruning_preserves_three_run_winners() {
    // Include ties at both cutoffs, a faster third run and interrupted probes.
    let ticks = [0, 1, 49, 50, 51, 96, 97, 98, 100, 110].map(Duration::from_nanos);
    let base = Duration::from_nanos(100);
    for best in ticks {
        for a in ticks {
            for b in ticks {
                for c in ticks {
                    let mut sorted = [a, b, c];
                    sorted.sort_unstable();
                    let mut values = [a, b, c].into_iter();
                    let result = measure(|| values.next(), Some((best, base))).unwrap();
                    let expected = sorted[1] < best && sorted[1].as_nanos() < 97;
                    match result {
                        Measurement::Median(t) => {
                            assert_eq!(t, sorted[1]);
                            assert_eq!(improves(t, best, base), expected);
                            assert_eq!(values.len(), 0);
                        }
                        Measurement::Eliminated => {
                            assert!(!expected);
                            assert_eq!(values.len(), 1);
                        }
                    }
                }
            }
        }
    }
    let mut partial = [Duration::ZERO, Duration::ZERO].into_iter();
    assert!(measure(|| partial.next(), Some((base, base))).is_none());
    let mut baseline = [base, base, Duration::ZERO].into_iter();
    assert!(matches!(measure(||baseline.next(),None),Some(Measurement::Median(t)) if t==base));
    assert_eq!(baseline.len(), 0);
}

impl Tuner {
    #[cfg(test)]
    pub(super) fn has_decision(&self, w: &World<'_>, adaptive: bool) -> bool {
        // Observing a decision must not change eviction order.
        let key = Class::of(w, adaptive);
        self.0
            .lock()
            .unwrap()
            .iter()
            .any(|(prior, _)| *prior == key)
    }

    pub(super) fn pick(
        &self,
        e: &Engine,
        w: &World<'_>,
        adaptive: bool,
        history: Option<&Resident>,
        overlap: bool,
    ) -> Option<Selection> {
        let key = Class::of(w, adaptive);
        let mut cached = self.0.lock().ok()?;
        if let Some((_, v)) = promote(&mut cached, key) {
            return v.clone().map(Selection::Cached);
        }
        // Measure a bounded, aspect-preserving probe without history. Verify
        // the winner separately at production resolution with real history.
        let mut size = key.size;
        while u64::from(size[0]) * u64::from(size[1]) > 65536 {
            size = size.map(|x| x.div_ceil(2));
        }
        // Preload the same immutable geometry for the general pipeline and
        // every candidate. Only the first probe pays for BLAS/TLAS creation.
        let (original, resident) =
            run_pass_reusing(w, 16, adaptive, None, overlap, false, None, size, history).ok()?;
        let reference = pixel_hash(&original);
        let deliverable = reusable_probe(size, key.size, history.is_some());
        let original = deliverable.then_some(original);
        let probe = |variant: Option<&Variant>| {
            let start = std::time::Instant::now();
            let frame = run_pass_reusing(
                w,
                16,
                adaptive,
                None,
                overlap,
                false,
                variant,
                size,
                Some(&resident),
            )
            .ok()?;
            Some((start.elapsed(), frame))
        };
        let median = |candidate: Option<&Variant>, limit| {
            measure(
                || {
                    let (elapsed, frame) = probe(candidate)?;
                    (pixel_hash(&frame.0) == reference).then_some(elapsed)
                },
                limit,
            )
        };
        let Measurement::Median(baseline) = median(None, None)? else {
            return None;
        };
        let mut best = baseline;
        eprintln!("cinema tune reference={best:?} class={key:?}");
        let mut winner = None;
        for (group, shadow) in e
            .tuning_groups
            .iter()
            .map(|&size| (size, false))
            .chain(e.hardware.then_some(([8, 8], true)))
        {
            let Some(v) = compile(e, key, group, shadow) else {
                continue;
            };
            let Some(measured) = median(Some(&v), Some((best, baseline))) else {
                eprintln!("cinema tune group={group:?} shadow={shadow} rejected");
                continue;
            };
            let Measurement::Median(t) = measured else {
                eprintln!(
                    "cinema tune group={group:?} shadow={shadow} eliminated after two probes"
                );
                continue;
            };
            eprintln!("cinema tune group={group:?} shadow={shadow} median={t:?}");
            if improves(t, best, baseline) {
                winner = Some(Arc::new(v));
                best = t;
            }
        }
        // Full passes use the caller's history, even when the geometry was
        // prepared at a reduced resolution. Never cache the probe as history.
        let full = |variant: Option<&Variant>| {
            run_pass_reusing(
                w,
                16,
                adaptive,
                history,
                overlap,
                false,
                variant,
                key.size,
                Some(&resident),
            )
            .ok()
        };
        let mut ready = None;
        if let Some(v) = winner.as_deref() {
            let expected = if deliverable {
                reference
            } else {
                pixel_hash(&full(None)?.0)
            };
            let candidate = full(Some(v))?;
            if expected == pixel_hash(&candidate.0) {
                ready = Some(candidate);
            } else {
                eprintln!("cinema tune full resolution mismatch");
                winner = None;
                best = baseline;
            }
        }
        if ready.is_none() {
            ready = match original {
                Some(pixels) => Some((pixels, resident)),
                None => full(None),
            };
        }
        eprintln!("cinema tune specialized={} best={best:?}", winner.is_some());
        remember(&mut cached, (key, winner));
        ready.map(|frame| Selection::Ready(Box::new(frame)))
    }
}

#[test]
#[ignore = "requires an explicit native GPU backend"]
fn native_portable_groups_share_geometry_without_sharing_history() {
    let engine = checked_native_engine();
    let limits = engine.device.limits();
    // Exercise all legal search shapes on this adapter. This checks shader
    // layout and odd edges, not the performance of other vendors' hardware.
    let mut shapes = std::collections::BTreeSet::new();
    for vendor in [0, 0x10de, 0x1002, 0x1022, 0x8086] {
        shapes.extend(groups(vendor, &limits));
    }
    assert!(!shapes.is_empty());
    let mut scene = super::super::tests::fixture();
    scene.width = 99;
    scene.height = 73;
    scene.objects[0].casts_shadow = true;
    scene.objects[0].receives_shadow = true;
    let state = super::super::tests::sample(&scene);
    let settings = Settings::default();
    let mut world = World::with_history(&state, &settings, None, true).unwrap();
    world.lights.push(([0.6, 0., 0.8], [1.; 3]));
    let key = Class::of(&world, true);
    let size = world.scene.size();
    let (_, probe) = run_pass(&world, 16, true, None, false, false, None, [50, 37]).unwrap();
    let (expected, full) = run_pass(&world, 16, true, None, false, false, None, size).unwrap();
    let (next, _) = run_pass(&world, 16, true, Some(&full), false, false, None, size).unwrap();
    for group in shapes {
        let pipeline = compile(engine, key, group, false).expect("legal group must compile");
        for (history, reference) in [(None, &expected), (Some(&full), &next)] {
            let (actual, resident) = run_pass_reusing(
                &world,
                16,
                true,
                history,
                false,
                false,
                Some(&pipeline),
                size,
                Some(&probe),
            )
            .unwrap();
            assert_eq!(
                pixel_hash(&actual),
                pixel_hash(reference),
                "group {group:?}"
            );
            assert!(Arc::ptr_eq(
                probe.surfaces.as_ref().unwrap(),
                resident.surfaces.as_ref().unwrap()
            ));
            if engine.hardware {
                assert!(Arc::ptr_eq(
                    probe.acceleration.as_ref().unwrap(),
                    resident.acceleration.as_ref().unwrap()
                ));
            }
            assert_eq!(resident.pixels.size(), full.pixels.size());
            assert_ne!(resident.pixels.size(), probe.pixels.size());
        }
        eprintln!("verified group {group:?}");
    }
    // A fresh tree with the same dimensions and a changed transform cannot
    // inherit a previous calibration's buffers.
    let mut moved = scene.clone();
    moved.objects[0].transform.translation = [0.5, 0., 0.];
    let moved_state = super::super::tests::sample(&moved);
    let moved_world = World::with_history(&moved_state, &settings, None, true).unwrap();
    let (cold, _) = run_pass(&moved_world, 16, true, None, false, false, None, size).unwrap();
    let (actual, resident) = run_pass_reusing(
        &moved_world,
        16,
        true,
        None,
        false,
        false,
        None,
        size,
        Some(&probe),
    )
    .unwrap();
    assert_eq!(pixel_hash(&actual), pixel_hash(&cold));
    assert!(!Arc::ptr_eq(
        probe.surfaces.as_ref().unwrap(),
        resident.surfaces.as_ref().unwrap()
    ));
}
