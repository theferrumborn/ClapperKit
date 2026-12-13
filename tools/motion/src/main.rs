use std::env;
mod registry_batch;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rve_motion::{
    TEMPLATES, compile_file_with_variables, init_template, inspect_file_with_variables_and_output,
};

fn read_registry(path: &str) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(1_048_577)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 1_048_576 {
        return Err("registry exceeds limit".into());
    }
    Ok(bytes)
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("rve-motion: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let (command, rest) = args.split_first().ok_or(
        "usage: rve-motion <compile|inspect|init|templates|catalog|plan|registry-compile> ...",
    )?;
    match command.as_str() {
        "registry-batch" => registry_batch::run(rest),
        "registry-compile" => compile_registry(rest),
        "catalog" | "plan" => {
            if rest.len() != if command == "catalog" { 1 } else { 2 } {
                return Err("invalid argument count".into());
            }
            let path = rest.first().ok_or("registry path required")?;
            let bytes = read_registry(path)?;
            let registry = rve_motion::registry::Registry::parse(&bytes)?;
            let root = Path::new(path).parent();
            let root = root
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let value = if command == "catalog" {
                registry.list()
            } else {
                let request = read_registry(rest.get(1).ok_or("request required")?)?;
                let request = serde_json::from_slice(&request).map_err(|e| e.to_string())?;
                serde_json::to_value(registry.plan(root, &bytes, &request)?)
                    .map_err(|e| e.to_string())?
            };
            println!("{value}");
            Ok(())
        }
        "compile" => {
            let (input, output, variables) = parse_input(rest, true)?;
            let output = output.unwrap_or_else(|| {
                let mut name = input.clone();
                name.set_extension("scene.json");
                name
            });
            let report = compile_file_with_variables(&input, &output, variables.as_deref())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
            );
            Ok(())
        }
        "inspect" => {
            let (input, output, variables) = parse_input(rest, true)?;
            // The prospective output controls asset resolution but is never written.
            let report = inspect_file_with_variables_and_output(
                &input,
                variables.as_deref(),
                output.as_deref(),
            )?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
            );
            Ok(())
        }
        "init" => {
            let (directory, template) = parse_init(rest)?;
            let composition = init_template(&directory, &template)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "composition": composition,
                    "template": template,
                    "templates": TEMPLATES
                }))
                .map_err(|error| error.to_string())?
            );
            Ok(())
        }
        "templates" => {
            println!("{}", serde_json::to_string_pretty(&TEMPLATES).unwrap());
            Ok(())
        }
        "-h" | "--help" | "help" => {
            println!(
                "rve-motion — compile compact agent-authored motion graphics to Scene18\n\
                 \n\
                 usage:\n\
                   rve-motion compile INPUT [--output FILE] [--variables FILE]\n\
                   rve-motion inspect INPUT [--variables FILE] [--output FILE]\n\
                   rve-motion init DIR [--template title|statement|product]\n\
                   rve-motion templates\n\
                   rve-motion catalog REGISTRY\n\
                   rve-motion plan REGISTRY REQUEST\n\
                   rve-motion registry-compile REGISTRY ID OUTPUT [--props FILE] [--expected-source HASH] [--expected-expanded HASH]\n\
                 \n\
                 The compiled scene's font path is resolved relative to OUTPUT,\n\
                 matching the engine's project-relative asset rules. Audio-reactive\n\
                 WAV paths are resolved relative to the composition file. Inspect\n\
                 --output chooses the prospective scene path without writing it."
            );
            Ok(())
        }
        other => Err(format!("unknown command `{other}`")),
    }
}

fn compile_registry(args: &[String]) -> Result<(), String> {
    if args.len() < 3 || args[..3].iter().any(|arg| arg.starts_with("--")) {
        return Err("registry-compile needs REGISTRY ID OUTPUT".into());
    }
    let mut props_path: Option<&str> = None;
    let mut expected_source: Option<&str> = None;
    let mut expected_expanded: Option<&str> = None;
    let mut index = 3;
    while index < args.len() {
        let flag = args[index].as_str();
        let value = args
            .get(index + 1)
            .filter(|value| !value.starts_with("--"))
            .ok_or_else(|| format!("{flag} needs a value"))?;
        let slot = match flag {
            "--props" => &mut props_path,
            "--expected-source" => &mut expected_source,
            "--expected-expanded" => &mut expected_expanded,
            _ => return Err(format!("unknown argument `{flag}`")),
        };
        if slot.replace(value.as_str()).is_some() {
            return Err(format!("{flag} can only be provided once"));
        }
        index += 2;
    }
    let bytes = read_registry(&args[0])?;
    let registry = rve_motion::registry::Registry::parse(&bytes)?;
    let props = match props_path {
        Some(path) => serde_json::from_slice(&read_registry(path)?)
            .map_err(|error| format!("props JSON must be an object: {error}"))?,
        None => serde_json::Map::new(),
    };
    let root = Path::new(&args[0])
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let compiled = registry.compile(root, &args[1], &props, expected_source, expected_expanded)?;
    let output = Path::new(&args[2]);
    let name = output
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| name.to_ascii_lowercase().ends_with(".json"))
        .ok_or("OUTPUT must be a UTF-8 .json filename")?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = parent
        .canonicalize()
        .map_err(|error| format!("output directory: {error}"))?;
    // Compiled asset paths are relative to the composition source directory.
    if parent != compiled.source_root {
        return Err(format!(
            "output directory must be the composition source directory: {}",
            compiled.source_root.display()
        ));
    }
    let output = parent.join(name);
    let scene = serde_json::to_vec_pretty(&compiled.scene).map_err(|error| error.to_string())?;
    if rve_project::import_source::hash_bytes(&scene) != compiled.scene_blake3 {
        return Err("serialized scene hash does not match compilation".into());
    }
    #[derive(serde::Serialize)]
    struct Receipt<'a> {
        scene_file: &'a Path,
        source_root: &'a str,
        source_blake3: &'a str,
        expanded_source_blake3: &'a str,
        scene_blake3: &'a str,
        metadata: &'a rve_motion::registry::Metadata,
        summary: &'a rve_motion::Summary,
        props: &'a serde_json::Map<String, serde_json::Value>,
        analysis_inputs: &'a [rve_motion::registry::AnalysisInput],
    }
    let receipt = serde_json::to_string_pretty(&Receipt {
        scene_file: &output,
        source_root: &compiled.relative_source_root,
        source_blake3: &compiled.source_blake3,
        expanded_source_blake3: &compiled.expanded_source_blake3,
        scene_blake3: &compiled.scene_blake3,
        metadata: &compiled.metadata,
        summary: &compiled.summary,
        props: &compiled.props,
        analysis_inputs: &compiled.analysis_inputs,
    })
    .map_err(|error| format!("receipt serialization: {error}"))?;
    // Publish the complete snapshot atomically and never replace an existing file.
    rve_project::atomic_write_new(&output, &scene)
        .map_err(|error| format!("scene publication: {error}"))?;
    println!("{receipt}");
    Ok(())
}

fn parse_input(
    rest: &[String],
    allow_output: bool,
) -> Result<(PathBuf, Option<PathBuf>, Option<PathBuf>), String> {
    let input = rest
        .first()
        .filter(|argument| !argument.starts_with("--"))
        .ok_or("missing INPUT composition")?;
    let mut output = None;
    let mut variables = None;
    let mut index = 1;
    while index < rest.len() {
        match rest[index].as_str() {
            "--output" if allow_output => {
                index += 1;
                let value = rest.get(index).ok_or("--output needs a file path")?.clone();
                if output.replace(PathBuf::from(value)).is_some() {
                    return Err("--output can only be provided once".into());
                }
            }
            "--variables" => {
                index += 1;
                let value = rest.get(index).ok_or("--variables needs a file path")?;
                if variables.replace(PathBuf::from(value)).is_some() {
                    return Err("--variables can only be provided once".into());
                }
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
        index += 1;
    }
    Ok((PathBuf::from(input), output, variables))
}

fn parse_init(rest: &[String]) -> Result<(PathBuf, String), String> {
    let directory = rest
        .first()
        .filter(|argument| !argument.starts_with("--"))
        .ok_or("init needs DIR")?;
    let mut template = "title".to_owned();
    let mut index = 1;
    while index < rest.len() {
        match rest[index].as_str() {
            "--template" => {
                index += 1;
                template = rest.get(index).ok_or("--template needs a name")?.clone();
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
        index += 1;
    }
    Ok((Path::new(directory).to_path_buf(), template))
}
