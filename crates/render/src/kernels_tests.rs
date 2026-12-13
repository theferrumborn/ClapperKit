//! Registration contracts and host extensions are tested through actual render paths.
use super::*;
use crate::{Backend, Renderer, RendererInputs};
use serde_json::json;

const INVERT_WGSL: &str = r#"
// This original test extension is installed by trusted Rust, never by scene JSON.
fn kernel_pixel(index:u32, pixel:vec4<f32>)->vec4<f32> {
    return vec4<f32>(vec3<f32>(pixel.a) - pixel.rgb, pixel.a);
}
"#;
fn invert(
    _: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    _: &[f32],
) -> Result<(), RenderError> {
    for (input, output) in input.iter().zip(output) {
        *output = [
            input[3] - input[0],
            input[3] - input[1],
            input[3] - input[2],
            input[3],
        ];
    }
    Ok(())
}
fn custom_spec(id: &str) -> KernelSpec {
    KernelSpec {
        id: id.into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![],
        work_per_pixel: 1,
        time_dependent: false,
    }
}
fn context() -> KernelContext {
    KernelContext {
        width: 2,
        height: 1,
        seed: (1 << 40) | 3,
        tick: (1 << 51) | 7,
    }
}
fn custom_registry() -> Arc<TrustedKernelRegistry> {
    let mut builder = TrustedKernelRegistry::builder();
    builder
        .register(custom_spec("invert-linear-v1"), INVERT_WGSL.into(), invert)
        .unwrap();
    builder.build()
}
fn scene(id: &str, parameters: &[f32]) -> Scene {
    serde_json::from_value(json!({
        "schema_version":9,"name":"trusted host kernel oracle","width":16,"height":16,
        "duration_frames":4,"fps":{"numerator":30,"denominator":1},"background":[0,0,0,0],"fonts":[],
        "layers":[{"id":"patch","color":[1,0,0,0.5],"content":{"type":"rect","width":16,"height":16},
            "effects":[{"type":"kernel","kernel":id,"parameters":parameters}]}]
    })).unwrap()
}
fn render(scene: &Scene, registry: Arc<TrustedKernelRegistry>, backend: Backend) -> crate::Frame {
    let inputs = RendererInputs {
        kernels: registry,
        ..RendererInputs::default()
    };
    let mut renderer = Renderer::new_with_inputs(scene, inputs, backend).unwrap();
    if backend == Backend::Gpu {
        assert!(renderer.gpu_adapter_info().unwrap().contains("Metal"));
    }
    renderer.render(scene, 0).unwrap()
}

#[test]
fn posterize_has_an_independent_linear_staircase_and_preserves_alpha() {
    let registry = TrustedKernelRegistry::builtin();
    let source = [[0.1, 0.3, 0.49, 0.5], [0.49, 0.74, 0.99, 1.0]];
    let mut actual = [[0.0; 4]; 2];
    registry
        .apply(
            "posterize-linear-v1",
            &context(),
            &source,
            &mut actual,
            &[3.0],
        )
        .unwrap();
    assert_eq!(actual, [[0.0, 0.25, 0.5, 0.5], [0.5, 0.5, 1.0, 1.0]]);
    assert!(
        registry
            .apply(
                "posterize-linear-v1",
                &context(),
                &source,
                &mut actual,
                &[2.5]
            )
            .is_err()
    );
    assert!(
        registry
            .apply(
                "posterize-linear-v1",
                &context(),
                &source,
                &mut actual,
                &[257.0]
            )
            .is_err()
    );
    assert!(
        registry
            .apply("posterize-linear-v1", &context(), &source, &mut actual, &[])
            .is_err()
    );
}

#[test]
fn rgb_split_clamps_rows_and_preserves_premultiplication() {
    let registry = TrustedKernelRegistry::builtin();
    let source = [
        [0.2, 0.1, 0.0, 0.25],
        [0.1, 0.2, 0.3, 0.5],
        [0.8, 0.6, 0.4, 1.0],
        [0.0; 4],
        [0.0; 4],
        [0.0; 4],
    ];
    let context = KernelContext {
        width: 3,
        height: 2,
        seed: 0,
        tick: 0,
    };
    let mut result = [[0.0; 4]; 6];
    registry
        .apply(
            "rgb-split-linear-v1",
            &context,
            &source,
            &mut result,
            &[1.0],
        )
        .unwrap();
    assert_eq!(
        &result[..3],
        &[
            [0.2, 0.1, 0.3, 0.5],
            [0.2, 0.2, 0.4, 1.0],
            [0.1, 0.6, 0.4, 1.0]
        ]
    );
    // The second row stays transparent; the first row never samples the next row.
    assert_eq!(&result[3..], &[[0.0; 4]; 3]);
    registry
        .apply(
            "rgb-split-linear-v1",
            &context,
            &source,
            &mut result,
            &[0.0],
        )
        .unwrap();
    assert_eq!(result, source);
    registry
        .apply(
            "rgb-split-linear-v1",
            &context,
            &source,
            &mut result,
            &[32.0],
        )
        .unwrap();
    assert_eq!(
        &result[..3],
        &[
            [0.2, 0.1, 0.4, 1.0],
            [0.2, 0.2, 0.4, 1.0],
            [0.2, 0.6, 0.4, 1.0]
        ]
    );
    assert_eq!(&result[3..], &[[0.0; 4]; 3]);
    for bad in [-1.0, 0.5, 33.0] {
        assert!(
            registry
                .apply(
                    "rgb-split-linear-v1",
                    &context,
                    &source,
                    &mut result,
                    &[bad]
                )
                .is_err()
        );
    }
}

#[test]
fn rgb_split_gradient_changes_pixels_and_matches_actual_metal() {
    let mut value = serde_json::to_value(scene("rgb-split-linear-v1", &[2.0])).unwrap();
    value["layers"][0]["content"]["width"] = 8.into();
    value["layers"][0]["content"]["height"] = 12.into();
    value["layers"][0]["transform"] = json!({"x":3,"y":2});
    value["layers"][0]["color"] = json!([1, 1, 1, 1]);
    value["layers"][0]["gradient"] = json!({"type":"linear","start":[0,0],"end":[8,0],
        "stops":[{"offset":0,"color":[1,0,0,1]},{"offset":1,"color":[0,0,1,1]}]});
    let shifted: Scene = serde_json::from_value(value).unwrap();
    let mut unshifted = shifted.clone();
    unshifted.layers[0].effects.clear();
    let cpu = render(&shifted, TrustedKernelRegistry::builtin(), Backend::Cpu);
    let plain = render(&unshifted, TrustedKernelRegistry::builtin(), Backend::Cpu);
    assert_ne!(cpu.rgba, plain.rgba);
    #[cfg(feature = "gpu")]
    {
        let gpu = render(&shifted, TrustedKernelRegistry::builtin(), Backend::Gpu);
        let worst = cpu
            .rgba
            .iter()
            .zip(&gpu.rgba)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 3, "maximum stored channel error {worst}");
    }
}

#[test]
fn tape_identity_blackout_and_high_clock_bits_are_bounded() {
    let registry = TrustedKernelRegistry::builtin();
    let input: Vec<_> = (0..128)
        .map(|i| [i as f32 / 256.0, 0.25, 0.125, 0.5])
        .collect();
    let context = KernelContext {
        width: 16,
        height: 8,
        seed: 7,
        tick: 9,
    };
    let mut identity = vec![[0.0; 4]; input.len()];
    registry
        .apply(
            "tape-tracking-v1",
            &context,
            &input,
            &mut identity,
            &[0.0, 2.0, 0.0, 4.0],
        )
        .unwrap();
    assert_eq!(identity, input);
    let mut black = identity.clone();
    registry
        .apply(
            "tape-tracking-v1",
            &context,
            &input,
            &mut black,
            &[0.0, 2.0, 256.0, 4.0],
        )
        .unwrap();
    assert!(black.iter().all(|pixel| *pixel == [0.0, 0.0, 0.0, 0.5]));
    let params = [4.0, 2.0, 80.0, 4.0];
    let mut base = identity.clone();
    registry
        .apply("tape-tracking-v1", &context, &input, &mut base, &params)
        .unwrap();
    for changed in [
        KernelContext {
            seed: context.seed | (1 << 40),
            ..context
        },
        KernelContext {
            tick: context.tick | (1 << 51),
            ..context
        },
    ] {
        let mut result = identity.clone();
        registry
            .apply("tape-tracking-v1", &changed, &input, &mut result, &params)
            .unwrap();
        assert_ne!(base, result);
    }
    for bad in [
        [33.0, 2.0, 0.0, 4.0],
        [0.0, 0.0, 0.0, 4.0],
        [0.0, 2.0, 257.0, 4.0],
        [0.0, 2.0, 0.0, 0.5],
    ] {
        assert!(
            registry
                .apply("tape-tracking-v1", &context, &input, &mut identity, &bad)
                .is_err()
        );
    }
}

#[test]
fn tape_held_frames_and_actual_metal_agree() {
    let mut value =
        serde_json::to_value(scene("tape-tracking-v1", &[3.0, 2.0, 100.0, 4.0])).unwrap();
    value["layers"][0]["color"] = json!([1, 1, 1, 1]);
    value["layers"][0]["gradient"] = json!({"type":"linear","start":[0,0],"end":[16,0],
        "stops":[{"offset":0,"color":[1,0,0,1]},{"offset":1,"color":[0,0,1,1]}]});
    value["layers"][0]["effects"][0]["hold_frames"] = 2.into();
    value["layers"][0]["effects"][0]["seed"] = ((1u64 << 40) | 7).into();
    let scene: Scene = serde_json::from_value(value).unwrap();
    let mut cpu =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
    let first = cpu.render(&scene, 0).unwrap();
    let held = cpu.render(&scene, 1).unwrap();
    let next = cpu.render(&scene, 2).unwrap();
    assert_eq!(first.rgba, held.rgba);
    assert_ne!(first.rgba, next.rgba);
    #[cfg(feature = "gpu")]
    {
        let mut gpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        assert!(gpu.gpu_adapter_info().unwrap().contains("Metal"));
        for (frame, reference) in [(0, first), (1, held), (2, next)] {
            let output = gpu.render(&scene, frame).unwrap();
            let worst = reference
                .rgba
                .iter()
                .zip(&output.rgba)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(
                worst <= 3,
                "frame {frame}: maximum stored channel error {worst}"
            );
        }
    }
}

#[test]
fn descriptors_reject_ambiguous_or_unbounded_contracts() {
    let mut invalid = custom_spec("bad/ID");
    let mut builder = TrustedKernelRegistry::builder();
    assert!(
        builder
            .register(invalid.clone(), INVERT_WGSL.into(), invert)
            .is_err()
    );
    invalid.id = "okay-v1".into();
    invalid.work_per_pixel = 65;
    assert!(
        builder
            .register(invalid.clone(), INVERT_WGSL.into(), invert)
            .is_err()
    );
    invalid.work_per_pixel = 0;
    assert!(
        builder
            .register(invalid.clone(), INVERT_WGSL.into(), invert)
            .is_err()
    );
    invalid.work_per_pixel = 1;
    invalid.parameters = vec![KernelParamSpec {
        name: "p".into(),
        min: f32::NAN,
        max: 1.0,
        integer: false,
    }];
    assert!(
        builder
            .register(invalid.clone(), INVERT_WGSL.into(), invert)
            .is_err()
    );
    invalid.parameters[0].min = 0.1;
    invalid.parameters[0].max = 0.9;
    invalid.parameters[0].integer = true;
    assert!(
        builder
            .register(invalid.clone(), INVERT_WGSL.into(), invert)
            .is_err()
    );
    invalid.parameters[0].min = -1.0;
    invalid.parameters[0].max = 1.0;
    invalid.parameters.push(invalid.parameters[0].clone());
    assert!(
        builder
            .register(invalid, INVERT_WGSL.into(), invert)
            .is_err()
    );
    assert!(builder.build().is_empty());
}

#[test]
fn registration_limits_are_checked_before_freezing_and_duplicates_fail() {
    let mut builder = TrustedKernelRegistry::builder();
    assert!(
        builder
            .register(
                custom_spec("large"),
                "x".repeat(MAX_KERNEL_WGSL_BYTES + 1),
                invert
            )
            .is_err()
    );
    assert!(
        builder
            .register(custom_spec("empty"), String::new(), invert)
            .is_err()
    );
    builder
        .register(custom_spec("k0"), INVERT_WGSL.into(), invert)
        .unwrap();
    assert!(
        builder
            .register(custom_spec("k0"), INVERT_WGSL.into(), invert)
            .is_err()
    );
    for index in 1..MAX_TRUSTED_KERNELS {
        builder
            .register(
                custom_spec(&format!("k{index}")),
                INVERT_WGSL.into(),
                invert,
            )
            .unwrap();
    }
    assert!(
        builder
            .register(custom_spec("overflow"), INVERT_WGSL.into(), invert)
            .is_err()
    );
    let registry = builder.build();
    assert_eq!(registry.len(), MAX_TRUSTED_KERNELS);
    assert!(!registry.is_empty());
    assert!(registry.retained_bytes() > INVERT_WGSL.len() as u64 * MAX_TRUSTED_KERNELS as u64);
}

#[test]
fn fingerprint_covers_installed_code_descriptor_cpu_version_and_not_registration_order() {
    let make = |reverse: bool, body: &str, version: &str, max: f32| {
        let mut a = custom_spec("a");
        a.cpu_version = version.into();
        a.parameters.push(KernelParamSpec {
            name: "n".into(),
            min: 0.0,
            max,
            integer: false,
        });
        let b = custom_spec("b");
        let mut builder = TrustedKernelRegistry::builder();
        if reverse {
            builder
                .register(b.clone(), INVERT_WGSL.into(), invert)
                .unwrap();
        }
        builder.register(a, body.into(), invert).unwrap();
        if !reverse {
            builder.register(b, INVERT_WGSL.into(), invert).unwrap();
        }
        builder.build()
    };
    let a = make(false, INVERT_WGSL, "1", 1.0);
    assert_eq!(
        a.fingerprint(),
        make(true, INVERT_WGSL, "1", 1.0).fingerprint()
    );
    assert_ne!(
        a.fingerprint(),
        make(
            false,
            &format!("{INVERT_WGSL}\n// shader version marker"),
            "1",
            1.0
        )
        .fingerprint()
    );
    assert_ne!(
        a.fingerprint(),
        make(false, INVERT_WGSL, "2", 1.0).fingerprint()
    );
    assert_ne!(
        a.fingerprint(),
        make(false, INVERT_WGSL, "1", 2.0).fingerprint()
    );
    let debug = format!("{a:?}");
    assert!(debug.contains("fingerprint"));
    assert!(!debug.contains("kernel_pixel"));
    assert!(!debug.contains("This original test extension"));
}

fn clock_callback(
    context: &KernelContext,
    _: &[[f32; 4]],
    output: &mut [[f32; 4]],
    _: &[f32],
) -> Result<(), RenderError> {
    let pixel = [
        f32::from((context.seed >> 40) as u8),
        f32::from((context.tick >> 51) as u8),
        f32::from((context.tick & 7) as u8) / 7.0,
        1.0,
    ];
    output.fill(pixel);
    Ok(())
}
#[test]
fn static_kernels_receive_zero_tick_but_keep_seed_and_dynamic_kernels_keep_high_clock_bits() {
    for dynamic in [false, true] {
        let mut spec = custom_spec("clock-v1");
        spec.time_dependent = dynamic;
        let mut builder = TrustedKernelRegistry::builder();
        builder
            .register(spec, INVERT_WGSL.into(), clock_callback)
            .unwrap();
        let mut actual = [[0.0; 4]; 2];
        builder
            .build()
            .apply("clock-v1", &context(), &[[0.0; 4]; 2], &mut actual, &[])
            .unwrap();
        assert_eq!(
            actual,
            [[
                1.0,
                if dynamic { 1.0 } else { 0.0 },
                if dynamic { 1.0 } else { 0.0 },
                1.0
            ]; 2]
        );
    }
}

fn bad_output(
    _: &KernelContext,
    _: &[[f32; 4]],
    output: &mut [[f32; 4]],
    _: &[f32],
) -> Result<(), RenderError> {
    output[0] = [f32::INFINITY, f32::NAN, -1.0, 0.5];
    output[1] = [2.0, -f32::INFINITY, 0.4, f32::NAN];
    Ok(())
}
#[test]
fn callback_outputs_are_canonical_premultiplied_and_dimensions_are_checked() {
    let mut builder = TrustedKernelRegistry::builder();
    builder
        .register(custom_spec("bad-output"), INVERT_WGSL.into(), bad_output)
        .unwrap();
    let registry = builder.build();
    let mut output = [[1.0; 4]; 2];
    registry
        .apply("bad-output", &context(), &[[0.0; 4]; 2], &mut output, &[])
        .unwrap();
    assert_eq!(output, [[0.0, 0.0, 0.0, 0.5], [0.0; 4]]);
    assert!(
        registry
            .apply("bad-output", &context(), &[], &mut output, &[])
            .is_err()
    );
    assert!(
        registry
            .apply(
                "bad-output",
                &KernelContext {
                    width: 0,
                    ..context()
                },
                &[[0.0; 4]; 2],
                &mut output,
                &[]
            )
            .is_err()
    );
}

#[test]
fn host_registered_kernel_renders_and_default_inputs_reject_it() {
    let scene = scene("invert-linear-v1", &[]);
    // Unknown code is rejected before a GPU device or render queue is constructed.
    assert!(matches!(
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu),
        Err(RenderError::Kernel(_))
    ));
    let actual = render(&scene, custom_registry(), Backend::Cpu);
    assert_eq!(&actual.rgba[(8 * 16 + 8) * 4..][..4], &[0, 255, 255, 128]);
    #[cfg(feature = "gpu")]
    {
        let gpu = render(&scene, custom_registry(), Backend::Gpu);
        assert_eq!(actual.rgba, gpu.rgba);
    }
}

#[test]
fn builtin_posterize_runs_the_same_quantization_in_actual_cpu_and_gpu_renderers() {
    let mut scene = scene("posterize-linear-v1", &[4.0]);
    scene.layers[0].color = [0.4, 0.7, 0.9, 0.5];
    let cpu = render(&scene, TrustedKernelRegistry::builtin(), Backend::Cpu);
    #[cfg(feature = "gpu")]
    {
        let gpu = render(&scene, TrustedKernelRegistry::builtin(), Backend::Gpu);
        assert_eq!(cpu.rgba, gpu.rgba);
    }
    assert_eq!(cpu.rgba[3], 128);
}

#[cfg(feature = "gpu")]
fn nonfinite_bits(
    context: &KernelContext,
    _: &[[f32; 4]],
    output: &mut [[f32; 4]],
    _: &[f32],
) -> Result<(), RenderError> {
    let positive = context.seed as u32;
    let negative = (context.seed >> 32) as u32;
    output.fill([
        f32::from_bits(positive),
        f32::from_bits(negative),
        f32::from_bits(positive | 1),
        0.5,
    ]);
    Ok(())
}
#[cfg(feature = "gpu")]
#[test]
fn metal_runtime_nonfinite_bitpatterns_obey_the_cpu_sanitization_contract() {
    let mut builder = TrustedKernelRegistry::builder();
    builder
        .register(
            custom_spec("nonfinite-bits-v1"),
            r#"
fn kernel_pixel(index:u32,pixel:vec4<f32>)->vec4<f32> {
    let positive = kernel_context.seed_low;
    let negative = kernel_context.seed_high;
    return vec4<f32>(bitcast<f32>(positive),bitcast<f32>(negative),bitcast<f32>(positive | 1u),0.5);
}
"#
            .into(),
            nonfinite_bits,
        )
        .unwrap();
    let registry = builder.build();
    let mut scene = scene("nonfinite-bits-v1", &[]);
    // Bit patterns originate in runtime integer uniforms, not an undefined division.
    scene.seed = 0xff80_0000_7f80_0000;
    let cpu = render(&scene, Arc::clone(&registry), Backend::Cpu);
    let gpu = render(&scene, registry, Backend::Gpu);
    assert_eq!(cpu.rgba, gpu.rgba);
    assert_eq!(&gpu.rgba[(8 * 16 + 8) * 4..][..4], &[0, 0, 0, 128]);
}

#[cfg(feature = "gpu")]
#[test]
fn invalid_trusted_wgsl_is_a_reported_error_without_cpu_fallback() {
    let mut builder = TrustedKernelRegistry::builder();
    builder
        .register(custom_spec("invalid-v1"), "not valid WGSL".into(), invert)
        .unwrap();
    let scene = scene("invalid-v1", &[]);
    let mut renderer = Renderer::new_with_inputs(
        &scene,
        RendererInputs {
            kernels: builder.build(),
            ..RendererInputs::default()
        },
        Backend::Gpu,
    )
    .unwrap();
    assert!(matches!(
        renderer.render(&scene, 0),
        Err(RenderError::Kernel(_))
    ));
}

#[test]
fn small_host_values_with_huge_spare_capacity_are_compacted_before_retention() {
    let mut body = String::with_capacity(1024 * 1024);
    body.push_str(INVERT_WGSL);
    let mut spec = custom_spec("compact-v1");
    let mut id = String::with_capacity(1024 * 1024);
    id.push_str(&spec.id);
    spec.id = id;
    spec.parameters = Vec::with_capacity(65_536);
    let mut builder = TrustedKernelRegistry::builder_with_builtins();
    builder.register(spec, body, invert).unwrap();
    let registry = builder.build();
    assert_eq!(registry.len(), TrustedKernelRegistry::builtin().len() + 1);
    assert!(registry.get("posterize-linear-v1").is_some());
    assert!(
        registry.retained_bytes() < TrustedKernelRegistry::builtin().retained_bytes() + 4_096,
        "retained bytes {} grew unexpectedly beyond builtin {}",
        registry.retained_bytes(),
        TrustedKernelRegistry::builtin().retained_bytes()
    );
}

#[cfg(feature = "gpu")]
#[test]
fn actual_metal_context_preserves_u64_seed_and_clock_words_without_f64_rounding() {
    let source = r#"
fn kernel_pixel(index:u32,pixel:vec4<f32>)->vec4<f32> {
    return vec4<f32>(f32((kernel_context.seed_high >> 8u) & 1u),
        f32((kernel_context.tick_high >> 19u) & 1u),
        f32(kernel_context.tick_low & 7u) / 7.0, 1.0);
}
"#;
    let frame = (1_u64 << 51) | 7;
    for dynamic in [false, true] {
        let mut spec = custom_spec("context-v1");
        spec.time_dependent = dynamic;
        let mut builder = TrustedKernelRegistry::builder();
        builder
            .register(spec, source.into(), clock_callback)
            .unwrap();
        let registry = builder.build();
        let mut scene = scene("context-v1", &[]);
        scene.seed = (1_u64 << 40) | 3;
        scene.duration_frames = frame + 1;
        let mut cpu = Renderer::new_with_inputs(
            &scene,
            RendererInputs {
                kernels: Arc::clone(&registry),
                ..RendererInputs::default()
            },
            Backend::Cpu,
        )
        .unwrap();
        let mut gpu = Renderer::new_with_inputs(
            &scene,
            RendererInputs {
                kernels: registry,
                ..RendererInputs::default()
            },
            Backend::Gpu,
        )
        .unwrap();
        let actual = gpu.render(&scene, frame).unwrap();
        assert_eq!(actual.rgba, cpu.render(&scene, frame).unwrap().rgba);
        let expected = if dynamic {
            [255, 255, 255, 255]
        } else {
            [255, 0, 0, 255]
        };
        assert_eq!(&actual.rgba[(8 * 16 + 8) * 4..][..4], &expected);
    }
}

#[test]
fn halftone_vignette_and_crt_kernels_validate_preserve_identities_and_match_gpu() {
    let registry = TrustedKernelRegistry::builtin();
    let context = KernelContext {
        width: 16,
        height: 16,
        seed: 42,
        tick: 3,
    };
    let input: Vec<[f32; 4]> = (0..256)
        .map(|i| {
            let v = (i % 16) as f32 / 15.0;
            [v * 0.8, v * 0.5, v * 0.25, 0.8]
        })
        .collect();

    // Vignette strength=0 is exact identity; positive strength darkens corners more than center.
    let mut vig_id = vec![[0.0; 4]; 256];
    registry
        .apply(
            "vignette-linear-v1",
            &context,
            &input,
            &mut vig_id,
            &[0.0, 40.0, 120.0],
        )
        .unwrap();
    assert_eq!(vig_id, input);
    let mut vig = vec![[0.0; 4]; 256];
    registry
        .apply(
            "vignette-linear-v1",
            &context,
            &input,
            &mut vig,
            &[80.0, 30.0, 110.0],
        )
        .unwrap();
    assert!(vig[0][0] <= input[0][0]);
    assert!(vig[8 * 16 + 8][0] >= vig[15 * 16 + 15][0]);
    assert!((vig[0][3] - input[0][3]).abs() < 1e-6);

    // CRT scanlines darkness=0, flicker=0 is exact identity; positive values darken off-rows.
    let mut crt_id = vec![[0.0; 4]; 256];
    registry
        .apply(
            "crt-scanlines-v1",
            &context,
            &input,
            &mut crt_id,
            &[4.0, 0.0, 0.0],
        )
        .unwrap();
    assert_eq!(crt_id, input);
    let mut crt = vec![[0.0; 4]; 256];
    registry
        .apply(
            "crt-scanlines-v1",
            &context,
            &input,
            &mut crt,
            &[4.0, 60.0, 10.0],
        )
        .unwrap();
    assert!(crt[2 * 16 + 10][0] < crt[10][0]);

    // Halftone produces monochrome premultiplied ink preserving alpha, and invert flips values.
    let mut ht = vec![[0.0; 4]; 256];
    let mut ht_inv = vec![[0.0; 4]; 256];
    registry
        .apply(
            "halftone-dots-v1",
            &context,
            &input,
            &mut ht,
            &[6.0, 45.0, 115.0, 0.0],
        )
        .unwrap();
    registry
        .apply(
            "halftone-dots-v1",
            &context,
            &input,
            &mut ht_inv,
            &[6.0, 45.0, 115.0, 1.0],
        )
        .unwrap();
    for (p, inv) in ht.iter().zip(&ht_inv) {
        assert!((p[0] - p[1]).abs() < 1e-5 && (p[1] - p[2]).abs() < 1e-5);
        assert!((p[3] - 0.8).abs() < 1e-5);
        assert!((p[0] + inv[0] - 0.8).abs() < 1e-4);
    }

    // Parameter bounds reject out-of-range values.
    assert!(
        registry
            .apply(
                "halftone-dots-v1",
                &context,
                &input,
                &mut ht,
                &[1.0, 0.0, 100.0, 0.0]
            )
            .is_err()
    );
    assert!(
        registry
            .apply(
                "vignette-linear-v1",
                &context,
                &input,
                &mut vig,
                &[101.0, 30.0, 100.0]
            )
            .is_err()
    );
    assert!(
        registry
            .apply(
                "crt-scanlines-v1",
                &context,
                &input,
                &mut crt,
                &[1.0, 50.0, 0.0]
            )
            .is_err()
    );

    // Render full scene through CPU (and real Metal GPU when enabled).
    for (id, params) in [
        ("halftone-dots-v1", vec![6.0, 30.0, 120.0, 0.0]),
        ("vignette-linear-v1", vec![70.0, 35.0, 115.0]),
        ("crt-scanlines-v1", vec![4.0, 50.0, 15.0]),
    ] {
        let mut value = serde_json::to_value(scene(id, &params)).unwrap();
        value["layers"][0]["color"] = json!([1, 1, 1, 1]);
        value["layers"][0]["gradient"] = json!({"type":"linear","start":[0,0],"end":[16,16],
            "stops":[{"offset":0,"color":[0.95,0.85,0.6,1]},{"offset":1,"color":[0.15,0.2,0.35,1]}]});
        let test_scene: Scene = serde_json::from_value(value).unwrap();
        let mut cpu =
            Renderer::new_with_inputs(&test_scene, RendererInputs::default(), Backend::Cpu)
                .unwrap();
        let cpu_frame = cpu.render(&test_scene, 0).unwrap();
        #[cfg(feature = "gpu")]
        {
            let mut gpu =
                Renderer::new_with_inputs(&test_scene, RendererInputs::default(), Backend::Gpu)
                    .unwrap();
            let gpu_frame = gpu.render(&test_scene, 0).unwrap();
            let worst = cpu_frame
                .rgba
                .iter()
                .zip(&gpu_frame.rgba)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(worst <= 3, "{id}: max CPU/GPU channel delta {worst}");
        }
        #[cfg(not(feature = "gpu"))]
        let _ = cpu_frame;
    }
}

#[test]
fn film_grain_chromatic_aberration_and_duotone_kernels_validate_and_match_gpu() {
    let registry = TrustedKernelRegistry::builtin();
    let context = KernelContext {
        width: 16,
        height: 16,
        seed: 99,
        tick: 5,
    };
    let input: Vec<[f32; 4]> = (0..256)
        .map(|i| {
            let x = (i % 16) as f32 / 15.0;
            let y = (i / 16) as f32 / 15.0;
            [x * 0.9, y * 0.7, (1.0 - x) * 0.8, 0.9]
        })
        .collect();

    // Film grain strength=0 is identity; positive strength modulates midtones.
    let mut fg_id = vec![[0.0; 4]; 256];
    registry
        .apply(
            "film-grain-v1",
            &context,
            &input,
            &mut fg_id,
            &[0.0, 2.0, 70.0],
        )
        .unwrap();
    assert_eq!(fg_id, input);
    let mut fg = vec![[0.0; 4]; 256];
    registry
        .apply(
            "film-grain-v1",
            &context,
            &input,
            &mut fg,
            &[55.0, 2.0, 80.0],
        )
        .unwrap();
    assert_ne!(fg, input);

    // Chromatic aberration strength=0 is identity; positive strength shifts corner R/B.
    let mut ca_id = vec![[0.0; 4]; 256];
    registry
        .apply(
            "chromatic-aberration-v1",
            &context,
            &input,
            &mut ca_id,
            &[0.0, 100.0],
        )
        .unwrap();
    assert_eq!(ca_id, input);
    let mut ca = vec![[0.0; 4]; 256];
    registry
        .apply(
            "chromatic-aberration-v1",
            &context,
            &input,
            &mut ca,
            &[4.0, 100.0],
        )
        .unwrap();
    assert_ne!(ca[0], input[0]);

    // Duotone mix=0 is identity; mix=100 maps luma into shadow..highlight range.
    let mut dt_id = vec![[0.0; 4]; 256];
    registry
        .apply(
            "duotone-v1",
            &context,
            &input,
            &mut dt_id,
            &[15.0, 25.0, 60.0, 240.0, 190.0, 80.0, 110.0, 0.0],
        )
        .unwrap();
    assert_eq!(dt_id, input);
    let mut dt = vec![[0.0; 4]; 256];
    registry
        .apply(
            "duotone-v1",
            &context,
            &input,
            &mut dt,
            &[15.0, 25.0, 60.0, 240.0, 190.0, 80.0, 110.0, 100.0],
        )
        .unwrap();
    assert_ne!(dt, input);

    // Full CPU + Metal GPU render parity check.
    for (id, params) in [
        ("film-grain-v1", vec![45.0, 2.0, 75.0]),
        ("chromatic-aberration-v1", vec![4.0, 120.0]),
        (
            "duotone-v1",
            vec![20.0, 30.0, 75.0, 245.0, 200.0, 95.0, 115.0, 85.0],
        ),
    ] {
        let mut value = serde_json::to_value(scene(id, &params)).unwrap();
        value["layers"][0]["color"] = json!([1, 1, 1, 1]);
        value["layers"][0]["gradient"] = json!({"type":"linear","start":[0,0],"end":[16,16],
            "stops":[{"offset":0,"color":[0.9,0.75,0.5,1]},{"offset":1,"color":[0.15,0.2,0.4,1]}]});
        let test_scene: Scene = serde_json::from_value(value).unwrap();
        let mut cpu =
            Renderer::new_with_inputs(&test_scene, RendererInputs::default(), Backend::Cpu)
                .unwrap();
        let cpu_frame = cpu.render(&test_scene, 0).unwrap();
        #[cfg(feature = "gpu")]
        {
            let mut gpu =
                Renderer::new_with_inputs(&test_scene, RendererInputs::default(), Backend::Gpu)
                    .unwrap();
            let gpu_frame = gpu.render(&test_scene, 0).unwrap();
            let worst = cpu_frame
                .rgba
                .iter()
                .zip(&gpu_frame.rgba)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(worst <= 3, "{id}: max CPU/GPU channel delta {worst}");
        }
        #[cfg(not(feature = "gpu"))]
        let _ = cpu_frame;
    }
}

#[test]
fn deformation_25d_kernels_and_custom_wgsl_validator_behave_deterministically() {
    let registry = TrustedKernelRegistry::builtin();
    let context = KernelContext {
        width: 16,
        height: 16,
        seed: 11,
        tick: 12,
    };
    let input: Vec<[f32; 4]> = (0..256)
        .map(|i| {
            let x = (i % 16) as f32 / 15.0;
            let y = (i / 16) as f32 / 15.0;
            [x * 0.85, y * 0.75, (1.0 - y) * 0.65, 1.0]
        })
        .collect();

    // page-curl-v1: progress=0 is exact identity; progress=45 curls and shades pixels.
    let mut pc_id = vec![[0.0; 4]; 256];
    registry
        .apply(
            "page-curl-v1",
            &context,
            &input,
            &mut pc_id,
            &[0.0, 0.0, 40.0, 60.0],
        )
        .unwrap();
    assert_eq!(pc_id, input);
    let mut pc = vec![[0.0; 4]; 256];
    registry
        .apply(
            "page-curl-v1",
            &context,
            &input,
            &mut pc,
            &[45.0, 20.0, 40.0, 60.0],
        )
        .unwrap();
    assert_ne!(pc, input);

    // wave-warp-v1: amplitude=0 is exact identity; positive amplitude warps smoothly.
    let mut ww_id = vec![[0.0; 4]; 256];
    registry
        .apply(
            "wave-warp-v1",
            &context,
            &input,
            &mut ww_id,
            &[0.0, 32.0, 10.0, 0.0],
        )
        .unwrap();
    assert_eq!(ww_id, input);
    let mut ww = vec![[0.0; 4]; 256];
    registry
        .apply(
            "wave-warp-v1",
            &context,
            &input,
            &mut ww,
            &[4.0, 16.0, 15.0, 1.0],
        )
        .unwrap();
    assert_ne!(ww, input);

    // perspective-tilt-v1: (0, 0, fov, 100) is exact identity; tilted plane transforms frame.
    let mut pt_id = vec![[0.0; 4]; 256];
    registry
        .apply(
            "perspective-tilt-v1",
            &context,
            &input,
            &mut pt_id,
            &[0.0, 0.0, 60.0, 100.0],
        )
        .unwrap();
    assert_eq!(pt_id, input);
    let mut pt = vec![[0.0; 4]; 256];
    registry
        .apply(
            "perspective-tilt-v1",
            &context,
            &input,
            &mut pt,
            &[15.0, -25.0, 60.0, 100.0],
        )
        .unwrap();
    assert_ne!(pt, input);

    // agx-tonemap-v1: mix=0 is exact identity; full mix applies filmic highlight roll-off
    // while keeping pure black at zero and preserving alpha.
    let mut agx_id = vec![[0.0; 4]; 256];
    registry
        .apply(
            "agx-tonemap-v1",
            &context,
            &input,
            &mut agx_id,
            &[0.5, 1.15, 1.2, 0.0],
        )
        .unwrap();
    assert_eq!(agx_id, input);
    let mut agx = vec![[0.0; 4]; 256];
    registry
        .apply(
            "agx-tonemap-v1",
            &context,
            &input,
            &mut agx,
            &[0.4, 1.15, 1.2, 1.0],
        )
        .unwrap();
    assert_ne!(agx, input);
    assert_eq!(agx[0][3], input[0][3]);
    let black_src = [[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 0.0]];
    let mut black_out = [[1.0; 4]; 2];
    registry
        .apply(
            "agx-tonemap-v1",
            &KernelContext {
                width: 2,
                height: 1,
                seed: 0,
                tick: 0,
            },
            &black_src,
            &mut black_out,
            &[1.0, 1.2, 1.2, 1.0],
        )
        .unwrap();
    assert_eq!(black_out[0], [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(black_out[1], [0.0, 0.0, 0.0, 0.0]);

    // Custom WGSL validation & host registration.
    assert!(validate_custom_wgsl("fn helper() -> f32 { return 1.0; }").is_err());
    assert!(
        validate_custom_wgsl(
            "fn kernel_pixel(i: u32, p: vec4<f32>) -> vec4<f32> { loop { break; } return p; }"
        )
        .is_err()
    );
    assert!(validate_custom_wgsl("@group(0) @binding(3) var<uniform> x: u32; fn kernel_pixel(i: u32, p: vec4<f32>) -> vec4<f32> { return p; }").is_err());
    let mut builder = TrustedKernelRegistry::builder_with_builtins();
    builder
        .register_wgsl_shader(
            custom_spec("custom-tint-v1"),
            "fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> { return pixel; }".into(),
            None,
        )
        .unwrap();
    let custom_reg = builder.build();
    assert!(custom_reg.get("custom-tint-v1").is_some());
    assert!(
        custom_reg
            .list_specs()
            .iter()
            .any(|s| s.id == "page-curl-v1")
    );

    // Full CPU + Metal GPU render parity for the 2.5D and AgX filmic kernels.
    for (id, params) in [
        ("page-curl-v1", vec![45.0, 20.0, 40.0, 60.0]),
        ("wave-warp-v1", vec![3.0, 16.0, 10.0, 0.0]),
        ("perspective-tilt-v1", vec![12.0, -18.0, 60.0, 100.0]),
        ("agx-tonemap-v1", vec![0.4, 1.15, 1.2, 1.0]),
    ] {
        let mut value = serde_json::to_value(scene(id, &params)).unwrap();
        value["layers"][0]["color"] = json!([1, 1, 1, 1]);
        value["layers"][0]["gradient"] = json!({"type":"linear","start":[0,0],"end":[16,16],
            "stops":[{"offset":0,"color":[0.95,0.85,0.65,1]},{"offset":1,"color":[0.2,0.3,0.55,1]}]});
        let test_scene: Scene = serde_json::from_value(value).unwrap();
        let mut cpu =
            Renderer::new_with_inputs(&test_scene, RendererInputs::default(), Backend::Cpu)
                .unwrap();
        let cpu_frame = cpu.render(&test_scene, 0).unwrap();
        #[cfg(feature = "gpu")]
        {
            let mut gpu =
                Renderer::new_with_inputs(&test_scene, RendererInputs::default(), Backend::Gpu)
                    .unwrap();
            let gpu_frame = gpu.render(&test_scene, 0).unwrap();
            let worst = cpu_frame
                .rgba
                .iter()
                .zip(&gpu_frame.rgba)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(worst <= 4, "{id}: max CPU/GPU channel delta {worst}");
        }
        #[cfg(not(feature = "gpu"))]
        let _ = cpu_frame;
    }
}

#[test]
fn hdr_3d_layer_preserves_overbright_highlights_into_agx_on_cpu_and_gpu() {
    let make_scene = |light_intensity: f64| -> Scene {
        let val = json!({
            "schema_version": 35,
            "name": "hdr-3d-agx",
            "width": 32,
            "height": 32,
            "duration_frames": 1,
            "fps": {"numerator": 30, "denominator": 1},
            "background": [0.0, 0.0, 0.0, 1.0],
            "fonts": [],
            "layers": [{
                "id": "cube",
                "color": [1.0, 1.0, 1.0, 1.0],
                "content": {
                    "type": "scene3d",
                    "scene": {
                        "width": 32,
                        "height": 32,
                        "clear_rgba": [0.0, 0.0, 0.0, 0.0],
                        "samples": "center",
                        "meshes": [{"id": "b", "source": {"type": "box", "size": [1.6, 1.6, 1.6]}}],
                        "materials": [{
                            "id": "m",
                            "base_rgba": [0.85, 0.45, 0.25, 1.0],
                            "alpha": {"type": "opaque"},
                            "diffuse": 1.0,
                            "specular_rgb": [0.0, 0.0, 0.0],
                            "shininess": 1.0,
                            "cull": "back",
                            "pbr": {
                                "metallic": 0.2,
                                "roughness": 0.35
                            }
                        }],
                        "objects": [{
                            "id": "o",
                            "mesh": "b",
                            "material": "m",
                            "transform": {"translation": [0.0, 0.0, 0.0], "rotation_xyzw": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]},
                            "animations": {"translation": [], "scale": [], "rotation": []},
                            "casts_shadow": false,
                            "receives_shadow": false
                        }],
                        "camera": {
                            "pose": {"translation": [0.0, 0.0, 3.2], "rotation_xyzw": [0.0, 0.0, 0.0, 1.0]},
                            "animations": {"translation": [], "rotation": []},
                            "projection": {"type": "perspective", "vertical_fov_degrees": 40.0},
                            "near": 0.1,
                            "far": 20.0
                        },
                        "ambient_rgb": [0.0, 0.0, 0.0],
                        "lights": [{
                            "id": "key",
                            "rotation_xyzw": [0.0, 0.0, 0.0, 1.0],
                            "rotation_keys": [],
                            "linear_rgb": [1.0, 1.0, 1.0],
                            "intensity": light_intensity,
                            "intensity_keys": [],
                            "shadow": {"type": "none"}
                        }]
                    }
                },
                "effects": [{
                    "type": "kernel",
                    "kernel": "agx-tonemap-v1",
                    "parameters": [0.0, 1.0, 1.0, 1.0]
                }]
            }]
        });
        rve_scene::parse_scene_bytes(&serde_json::to_vec(&val).unwrap()).unwrap()
    };

    let moderate = make_scene(3.5);
    let overbright = make_scene(18.0);
    let cpu_mod = render(&moderate, TrustedKernelRegistry::builtin(), Backend::Cpu);
    let cpu_hdr = render(&overbright, TrustedKernelRegistry::builtin(), Backend::Cpu);
    let center = (16 * 32 + 16) * 4;
    // If the 3D pass had prematurely clamped at 1.0, both intensities would saturate identically.
    assert!(
        cpu_hdr.rgba[center] > cpu_mod.rgba[center] + 10,
        "expected unclamped HDR 3D radiance to roll higher through AgX: hdr={} mod={}",
        cpu_hdr.rgba[center],
        cpu_mod.rgba[center]
    );
    #[cfg(feature = "gpu")]
    {
        let gpu_hdr = render(&overbright, TrustedKernelRegistry::builtin(), Backend::Gpu);
        let worst = cpu_hdr
            .rgba
            .iter()
            .zip(&gpu_hdr.rgba)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 3, "HDR 3D -> AgX CPU/GPU max delta {worst}");
    }
}

#[test]
fn film_grain_shadow_rolloff_suppresses_dark_noise_cpu_and_metal() {
    let registry = TrustedKernelRegistry::builtin();
    let context = KernelContext {
        width: 32,
        height: 32,
        seed: 42,
        tick: 7,
    };
    let dark_in = vec![[0.005, 0.005, 0.005, 1.0]; 32 * 32];
    let mid_in = vec![[0.35, 0.35, 0.35, 1.0]; 32 * 32];
    let mut dark_out = vec![[0.0; 4]; 32 * 32];
    let mut mid_out = vec![[0.0; 4]; 32 * 32];
    registry
        .apply(
            "film-grain-v1",
            &context,
            &dark_in,
            &mut dark_out,
            &[60.0, 1.0, 0.0],
        )
        .unwrap();
    registry
        .apply(
            "film-grain-v1",
            &context,
            &mid_in,
            &mut mid_out,
            &[60.0, 1.0, 0.0],
        )
        .unwrap();
    let avg_dev = |a: &[[f32; 4]], b: &[[f32; 4]]| -> f32 {
        a.iter()
            .zip(b)
            .map(|(x, y)| (x[0] - y[0]).abs())
            .sum::<f32>()
            / a.len() as f32
    };
    let dark_dev = avg_dev(&dark_in, &dark_out);
    let mid_dev = avg_dev(&mid_in, &mid_out);
    assert!(
        dark_dev < mid_dev * 0.35,
        "expected shadow rolloff to suppress near-black grain: dark_dev={dark_dev} mid_dev={mid_dev}"
    );
    #[cfg(feature = "gpu")]
    {
        let dark_scene = scene("film-grain-v1", &[60.0, 1.0, 0.0]);
        let cpu_frame = render(&dark_scene, TrustedKernelRegistry::builtin(), Backend::Cpu);
        let gpu_frame = render(&dark_scene, TrustedKernelRegistry::builtin(), Backend::Gpu);
        let worst = cpu_frame
            .rgba
            .iter()
            .zip(&gpu_frame.rgba)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(
            worst <= 2,
            "film-grain-v1 shadow rolloff CPU/GPU max delta {worst}"
        );
    }
}

#[test]
fn god_rays_and_anamorphic_flare_identity_and_cpu_gpu_parity() {
    let registry = TrustedKernelRegistry::builtin();
    let context = KernelContext {
        width: 32,
        height: 32,
        seed: 9,
        tick: 0,
    };
    let mut input = vec![[0.05, 0.06, 0.08, 1.0]; 32 * 32];
    for y in 6..12 {
        for x in 13..19 {
            input[y * 32 + x] = [0.98, 0.95, 0.90, 1.0];
        }
    }

    // god-rays-v1: exposure == 0 is exact identity; positive exposure casts radial light below source.
    let mut gr_id = vec![[0.0; 4]; 32 * 32];
    registry
        .apply(
            "god-rays-v1",
            &context,
            &input,
            &mut gr_id,
            &[50.0, 25.0, 60.0, 0.0, 93.0, 90.0],
        )
        .unwrap();
    assert_eq!(gr_id, input);
    let mut gr_out = vec![[0.0; 4]; 32 * 32];
    registry
        .apply(
            "god-rays-v1",
            &context,
            &input,
            &mut gr_out,
            &[50.0, 25.0, 50.0, 90.0, 94.0, 100.0],
        )
        .unwrap();
    assert!(
        gr_out[20 * 32 + 16][0] > input[20 * 32 + 16][0] + 0.02,
        "god-rays-v1 should brighten pixels along ray from light source"
    );

    // anamorphic-flare-v1: intensity == 0 is exact identity; positive intensity casts horizontal streak.
    let mut af_id = vec![[0.0; 4]; 32 * 32];
    registry
        .apply(
            "anamorphic-flare-v1",
            &context,
            &input,
            &mut af_id,
            &[65.0, 24.0, 0.0, 120.0, 190.0, 255.0],
        )
        .unwrap();
    assert_eq!(af_id, input);
    let mut af_out = vec![[0.0; 4]; 32 * 32];
    registry
        .apply(
            "anamorphic-flare-v1",
            &context,
            &input,
            &mut af_out,
            &[65.0, 16.0, 120.0, 120.0, 190.0, 255.0],
        )
        .unwrap();
    assert!(
        af_out[9 * 32 + 5][2] > input[9 * 32 + 5][2] + 0.02,
        "anamorphic-flare-v1 should cast horizontal blue-tinted streak"
    );

    #[cfg(feature = "gpu")]
    {
        for (id, params) in [
            ("god-rays-v1", vec![50.0, 25.0, 50.0, 90.0, 94.0, 100.0]),
            (
                "anamorphic-flare-v1",
                vec![65.0, 20.0, 110.0, 120.0, 190.0, 255.0],
            ),
        ] {
            let s = scene(id, &params);
            let cpu_frame = render(&s, TrustedKernelRegistry::builtin(), Backend::Cpu);
            let gpu_frame = render(&s, TrustedKernelRegistry::builtin(), Backend::Gpu);
            let worst = cpu_frame
                .rgba
                .iter()
                .zip(&gpu_frame.rgba)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(worst <= 3, "{id} CPU/GPU max delta {worst}");
        }
    }
}

#[test]
fn color_grade_v1_identity_warm_grade_and_cpu_gpu_parity() {
    let registry = TrustedKernelRegistry::builtin();
    let context = KernelContext {
        width: 16,
        height: 16,
        seed: 1,
        tick: 0,
    };
    let input = vec![[0.25, 0.25, 0.25, 1.0]; 256];
    let mut id_out = vec![[0.0; 4]; 256];
    registry
        .apply(
            "color-grade-v1",
            &context,
            &input,
            &mut id_out,
            &[0.5, 1.2, 1.3, 0.4, -0.1, 0.2, -0.1, 0.0],
        )
        .unwrap();
    assert_eq!(id_out, input);

    let params = [0.3, 1.15, 1.25, 0.5, 0.0, 0.1, -0.05, 1.0];
    let mut graded = vec![[0.0; 4]; 256];
    registry
        .apply("color-grade-v1", &context, &input, &mut graded, &params)
        .unwrap();
    assert!(
        graded[0][0] > graded[0][2] + 0.05,
        "positive temperature should warm red over blue"
    );

    #[cfg(feature = "gpu")]
    {
        let s = scene("color-grade-v1", &params);
        let cpu_frame = render(&s, TrustedKernelRegistry::builtin(), Backend::Cpu);
        let gpu_frame = render(&s, TrustedKernelRegistry::builtin(), Backend::Gpu);
        let worst = cpu_frame
            .rgba
            .iter()
            .zip(&gpu_frame.rgba)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 2, "color-grade-v1 CPU/GPU max delta {worst}");
    }
}

#[test]
fn lut_3d_v1_presets_and_cpu_gpu_parity() {
    let registry = TrustedKernelRegistry::builtin();
    let context = KernelContext {
        width: 16,
        height: 16,
        seed: 1,
        tick: 0,
    };
    let input = vec![[0.62, 0.45, 0.34, 1.0]; 256];
    let mut id_out = vec![[0.0; 4]; 256];
    registry
        .apply("lut-3d-v1", &context, &input, &mut id_out, &[0.0, 1.0])
        .unwrap();
    assert_eq!(id_out, input);

    for preset in [1.0_f32, 2.0, 3.0, 4.0] {
        let params = [preset, 0.9];
        let mut graded = vec![[0.0; 4]; 256];
        registry
            .apply("lut-3d-v1", &context, &input, &mut graded, &params)
            .unwrap();
        assert_ne!(graded, input, "preset {preset} should grade pixels");

        #[cfg(feature = "gpu")]
        {
            let s = scene("lut-3d-v1", &params);
            let cpu_frame = render(&s, TrustedKernelRegistry::builtin(), Backend::Cpu);
            let gpu_frame = render(&s, TrustedKernelRegistry::builtin(), Backend::Gpu);
            let worst = cpu_frame
                .rgba
                .iter()
                .zip(&gpu_frame.rgba)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(
                worst <= 2,
                "lut-3d-v1 preset {preset} CPU/GPU max delta {worst}"
            );
        }
    }
}
