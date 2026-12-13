// Each probe supplies its own input distribution and reference arithmetic.
#[path = "readback.rs"]
mod readback;
pub fn verify(
    op: &str,
    cases: &[(f64, f64)],
    words: &[[u32; 4]],
    expected: &[u64],
    shader: String,
) -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(cases.len(), words.len());
    assert_eq!(cases.len(), expected.len());
    let (adapter, run) = readback::setup::<u64>(op, words)?;
    let actual = run(shader.clone())?;
    let (name, guard) = match op {
        "divide" => ("division", "round_up"),
        "multiply" => ("multiplication", "guard"),
        "add" => ("addition", "guard"),
        _ => unreachable!(),
    };
    let mismatches = readback::mismatches(&actual, expected, 8, |i, actual, expected| {
        eprintln!("{i}: {:?}: {actual:016x} != {expected:016x}", cases[i]);
    });
    println!(
        "adapter={:?} cases={} mismatches={mismatches}",
        adapter.get_info(),
        cases.len()
    );
    if mismatches != 0 {
        return Err(format!("binary64 {name} mismatch").into());
    }
    // A disabled rounding branch is a negative control for the test distribution.
    let negative = run(shader.replace(
        &format!("if {guard} && (lower"),
        &format!("if false && {guard} && (lower"),
    ))?;
    let rejected = negative
        .iter()
        .zip(expected)
        .filter(|(a, b)| a != b)
        .count();
    println!("truncation_negative_mismatches={rejected}");
    if rejected == 0 {
        return Err("negative control unexpectedly passed".into());
    }
    Ok(())
}

// Only the standalone add and divide probes accept bounded local WGSL input.
pub fn production_shader(function: &str) -> Result<String, Box<dyn std::error::Error>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    let prefix = if function == "fmul" {
        include_str!("../../src/scene3d/gpu_binary64.wgsl")
    } else {
        let path = std::env::args_os().nth(1).ok_or("expected WGSL path")?;
        std::fs::File::open(path)?
            .take(1_000_001)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 1_000_000 {
            return Err("shader input too large".into());
        }
        std::str::from_utf8(&bytes)?
    };
    Ok(format!(
        r#"{prefix}
@group(0) @binding(0) var<storage, read> input: array<vec4<u32>>;
@group(0) @binding(1) var<storage, read_write> output: array<vec2<u32>>;
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id:vec3<u32>) {{
    if id.x < arrayLength(&input) {{ output[id.x] = {function}(input[id.x]); }}
}}"#
    ))
}
