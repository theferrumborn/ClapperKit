use naga::back::{hlsl, msl, spv};

#[path = "../src/scene3d/cinema/kernel.rs"]
mod kernel;

#[test]
fn cinema_translates_all_stages_for_native_drivers() {
    for hardware in [true, false] {
        // Ensure all-elided and full transport variants preserve binding contracts.
        for enabled in [true, false] {
            let src = kernel::specialized(
                kernel::variant(false, hardware, false, false, true),
                [16, 4],
                3,
                true,
                enabled,
                enabled,
                enabled,
            );
            assert!(src.contains("j<3u"));
            assert!(src.contains("@workgroup_size(16,4)"));
            assert!(!src.contains("if shadow && (flags&2u)"));
            if hardware {
                let instanced = kernel::instanced(src.clone());
                assert_eq!(
                    instanced.matches("candidate.instance_custom_data").count(),
                    2
                );
                translate(&instanced, true, false);
            }
            translate(&src, hardware, false);
        }
    }
    for hardware in [false, true] {
        for flags in [16, 32, 64, 112, 86] {
            let source = kernel::sampling(kernel::source(false, hardware, false, false), flags);
            translate(&source, hardware, false);
        }
    }
    for hardware in [false, true] {
        translate(
            &kernel::native_product(kernel::source(false, hardware, false, false)),
            hardware,
            false,
        );
    }
    // Translation checks are independent of runtime hardware qualification.
    for (wide, hardware) in [(false, false), (true, false), (false, true), (true, true)] {
        for stratified in [false, true] {
            for counters in [false, true] {
                translate(
                    &kernel::source(wide, hardware, stratified, counters),
                    hardware,
                    counters,
                );
            }
        }
    }
}
fn translate(source: &str, hardware: bool, counters: bool) {
    let module = naga::front::wgsl::parse_str(source)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
    // Verify host allocation arithmetic against the shader's actual storage layout.
    let tris = module
        .global_variables
        .iter()
        .find(|(_, v)| v.name.as_deref() == Some("tris"))
        .unwrap()
        .1;
    assert!(matches!(
        module.types[tris.ty].inner,
        naga::TypeInner::Array { stride: 48, .. }
    ));
    let work = module
        .types
        .iter()
        .find(|(_, t)| t.name.as_deref() == Some("Work"))
        .unwrap()
        .1;
    let naga::TypeInner::Struct { members, .. } = &work.inner else {
        panic!("expected Work struct")
    };
    assert_eq!(
        members.iter().map(|m| m.offset).collect::<Vec<_>>(),
        [0, 16]
    );
    assert!(matches!(
        module.types[members[1].ty].inner,
        naga::TypeInner::Array { stride: 16, .. }
    ));
    let frontier = module
        .types
        .iter()
        .find(|(_, t)| t.name.as_deref() == Some("Frontier"))
        .unwrap()
        .1;
    let naga::TypeInner::Struct { members, .. } = &frontier.inner else {
        panic!("expected Frontier struct")
    };
    let jobs = members.last().unwrap();
    assert_eq!(jobs.offset, 32);
    assert!(matches!(
        module.types[jobs.ty].inner,
        naga::TypeInner::Array { stride: 160, .. }
    ));
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        (if hardware {
            naga::valid::Capabilities::RAY_QUERY
        } else {
            naga::valid::Capabilities::empty()
        }) | if source.contains("u64(") {
            naga::valid::Capabilities::SHADER_INT64
        } else {
            naga::valid::Capabilities::empty()
        },
    )
    .validate(&module)
    .unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
    let binary = spv::write_vec(&module, &info, &Default::default(), None).unwrap();
    assert_eq!(binary[0], 0x07230203);
    let metal = {
        msl::write_string(
            &module,
            &info,
            &msl::Options {
                lang_version: if hardware { (3, 2) } else { (2, 4) },
                ..Default::default()
            },
            &Default::default(),
        )
        .unwrap()
        .1
    };
    let mut text = String::new();
    let dx = hlsl::Writer::new(
        &mut text,
        &hlsl::Options {
            shader_model: hlsl::ShaderModel::V6_5,
            ..Default::default()
        },
        &Default::default(),
    )
    .write(&module, &info, None)
    .unwrap();
    for (i, entry) in module.entry_points.iter().enumerate() {
        // Ensure the driver receives the intended traversal binding in every
        // ray-producing pass. Translation alone cannot catch dead query code.
        let uses = |binding| {
            module.global_variables.iter().any(|(handle, var)| {
                var.binding
                    .as_ref()
                    .is_some_and(|b| b.group == 0 && b.binding == binding)
                    && !info.get_entry_point(i)[handle].is_empty()
            })
        };
        let traces = matches!(
            entry.name.as_str(),
            "main" | "refine" | "waveStep" | "temporal" | "photons"
        );
        assert_eq!(uses(18), counters && traces, "counters {}", entry.name);
        assert_eq!(uses(17), hardware && traces, "query binding {}", entry.name);
        assert_eq!(uses(1), !hardware && traces, "tree binding {}", entry.name);
        assert_eq!(entry.stage, naga::ShaderStage::Compute);
        assert!(metal.entry_point_names[i].is_ok(), "MSL {}", entry.name);
        assert!(dx.entry_point_names[i].is_ok(), "HLSL {}", entry.name);
    }
}

// A translated query can still lose every shadow on a native driver.
// Check the same CLI on the same opaque caustics fixture, including
// cold history, adapter selection, cache separation and repeatability.
#[test]
#[ignore = "requires RVE_CLI and RVE_RT_SCENE absolute paths"]
fn native_query_shadow_regression() {
    use std::{env, fs, process::Command};
    let root = env::temp_dir().join(format!(
        "rve-ray-check-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let render = |hardware: bool, frame: &str, label: &str| {
        let output = root.join(format!("{label}-{frame}.png"));
        let mut host = Command::new(env::var("RVE_CLI").unwrap());
        host.env_remove("RVE_CINEMA_INSTANCES")
            .env_remove("RVE_CINEMA_GPU")
            .env_remove("RVE_CINEMA_RT");
        let instanced = label.starts_with("instance");
        if instanced {
            host.env("RVE_CINEMA_INSTANCES", "1");
        }
        if !hardware {
            host.env("RVE_CINEMA_RT", "0");
        }
        let result = host
            .args([
                "preview",
                &env::var("RVE_RT_SCENE").unwrap(),
                "--backend",
                "cinema",
                "--frame",
                frame,
                "--no-cache",
                "--output",
            ])
            .arg(&output)
            .env_remove("RVE_CINEMA_TUNE")
            .env_remove("RVE_CINEMA_INT64")
            .env_remove("RVE_CINEMA_RAY_STATS")
            .env_remove("RVE_CINEMA_HISTORY")
            .env_remove("RVE_CINEMA_RESTIR")
            .env_remove("RVE_CINEMA_GUIDING")
            .env_remove("RVE_CINEMA_BVH")
            .env_remove("RVE_CINEMA_STRATIFIED")
            .env_remove("RVE_CINEMA_SVGF")
            .env_remove("RVE_CINEMA_WAVEFRONT")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let report = String::from_utf8(result.stdout).unwrap();
        assert_eq!(report.contains("-rt3"), hardware, "{report}");
        assert!(report.contains("cinema-auto-"), "{report}");
        assert_eq!(report.contains("-rt3i"), instanced);
        let mut reader =
            png::Decoder::new(std::io::BufReader::new(fs::File::open(output).unwrap()))
                .read_info()
                .unwrap();
        let mut data = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut data).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert_eq!(info.bit_depth, png::BitDepth::Eight);
        data
    };
    // Cold builds can fail intermittently. Report the first bad pixel rather
    // than printing two complete frames when an acceleration build races.
    let compare = |frame: &str, label: &str, data: &[u8]| {
        let again = render(true, frame, label);
        assert_eq!(data.len(), again.len());
        if let Some(i) = data.iter().zip(&again).position(|(a, b)| a != b) {
            panic!(
                "{label} frame {frame} pixel {} channel {} changed {} -> {}",
                i / 4,
                i % 4,
                data[i],
                again[i]
            );
        }
    };
    for frame in ["0", "11", "23"] {
        let reference = render(false, frame, "reference");
        let actual = render(true, frame, "query");
        let instances = render(true, frame, "instance");
        for pass in 1..=4 {
            compare(frame, &format!("repeat-{pass}"), &actual);
            compare(frame, &format!("instance-repeat-{pass}"), &instances);
        }
        for actual in [actual, instances] {
            assert_eq!(reference.len(), actual.len());
            assert!(reference.chunks_exact(4).any(|p| p != &reference[..4]));
            let mut squared = 0u64;
            for (i, (&a, &b)) in actual.iter().zip(&reference).enumerate() {
                if i % 4 == 3 {
                    assert_eq!(a, b);
                } else {
                    squared += u64::from(a.abs_diff(b)).pow(2);
                }
            }
            let mse = squared as f64 / (actual.len() / 4 * 3) as f64;
            let psnr = 10. * (65025. / mse).log10();
            eprintln!("frame {frame} PSNR {psnr:.3} dB");
            assert!(psnr >= 65., "frame {frame} query diverged from compute");
        }
    }
}
