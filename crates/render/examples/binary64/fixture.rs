#[path = "scene.rs"]
mod scene;
pub fn prepare(
    label: &str,
) -> Result<rve_render::scene3d::prepare::PreparedScene3d, Box<dyn std::error::Error>> {
    scene::prepare(
        std::env::args_os().nth(1).ok_or("expected scene path")?,
        label,
    )
}
// Compose the same arithmetic kernels as the isolated operation probes.
pub fn shader(body: &str, divide: bool) -> String {
    let callable = |source: &str, name: &str| {
        let (prefix, body) = source.split_once("@compute @workgroup_size(64)").unwrap();
        let prefix = prefix
            .lines()
            .filter(|line| !line.starts_with("@group"))
            .collect::<Vec<_>>()
            .join("\n");
        let body = body.split_once("    let bits = input[i];").unwrap().1;
        let body = body
            .replace("output[i] = ", "return ")
            .replace("; return;", ";")
            .replace(";\n        return;", ";");
        format!("{prefix}\nfn {name}(bits:vec4<u32>)->vec2<u32> {{ {body}\n")
    };
    let mut parts = vec![
        callable(include_str!("../binary64_add_probe.wgsl"), "fadd"),
        callable(include_str!("../binary64_multiply_probe.wgsl"), "fmul"),
    ];
    if divide {
        parts.push(callable(
            include_str!("../binary64_divide_probe.wgsl"),
            "fdiv",
        ));
    }
    parts.push(body.to_owned());
    parts.join("\n")
}
