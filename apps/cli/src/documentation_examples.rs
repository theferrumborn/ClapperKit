//! Parse commands without executing them, and validate the scene-bearing JSON examples.
use clap::CommandFactory;
use serde_json::{Value, json};
use std::{fs, path::Path};

fn check_block(lang: &str, body: &str, root: &Path, cli: &clap::Command) -> Vec<String> {
    // Validate platform-specific examples where the command exists in the CLI.
    let mut errors = Vec::new();
    let lang = match lang {
        "sh macos linux" if cfg!(any(target_os = "macos", target_os = "linux")) => "sh",
        "sh macos linux" => return errors,
        other => other,
    };
    if matches!(lang, "sh" | "bash" | "zsh" | "shell") {
        for line in body.replace("\\\n", " ").lines() {
            let first = line.split_whitespace().next().unwrap_or("");
            if Path::new(first).file_name().and_then(|s| s.to_str()) != Some("rve") {
                continue;
            }
            // Shell quotations belong to the authoring example. No shell commands are executed.
            let Some(mut args) = shlex::split(line) else {
                errors.push(format!("unclosed quotation: {line}"));
                continue;
            };
            if let Some(i) = args
                .iter()
                .position(|s| matches!(s.as_str(), ">" | ">>" | "2>" | "|" | "&&"))
            {
                args.truncate(i);
            }
            if let Err(error) = cli.clone().try_get_matches_from(args)
                && !matches!(
                    error.kind(),
                    clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
                )
            {
                errors.push(format!("{line}\n{error}"));
            }
        }
        return errors;
    }
    if lang.split_whitespace().next() != Some("json") {
        return errors;
    }
    let mut value = match serde_json::from_str::<Value>(body) {
        Ok(v) => v,
        Err(err)
            if lang != "json"
                || body.contains("\"schema_version\"")
                || body.contains("\"format_version\"") =>
        {
            return vec![format!("invalid JSON: {err}")];
        }
        Err(_) => return errors,
    };
    if lang == "json motion-element" {
        value = json!({"format_version":1,"name":"Example","width":640,"height":360,
            "fps":{"numerator":30,"denominator":1},"background":"#101010",
            "theme":{"text":"#ffffff","muted":"#808080","accent":"#ff7733"},
            "font":{"path":"assets/fonts/NotoSans-Regular.ttf","family":"Noto Sans"},
            "scenes":[{"id":"example","duration_frames":120,"elements":[value]}]});
    }
    let result = if value.get("format_version").is_some() && value.get("scenes").is_some() {
        rve_motion::compile_cli_document(&serde_json::to_vec(&value).unwrap(), root)
            .map(|(scene, _)| scene)
    } else if value.get("schema_version").is_some() && value.get("layers").is_some() {
        Ok(value)
    } else {
        return errors;
    };
    match result.and_then(|scene| {
        rve_scene::parse_scene_bytes(&serde_json::to_vec(&scene).unwrap())
            .map_err(|e| e.to_string())?
            .validate()
            .map_err(|errors| format!("{errors:?}"))
    }) {
        Ok(()) => {}
        Err(error) => errors.push(error),
    }
    errors
}

#[test]
fn documented_examples_compile_and_commands_parse() {
    // A large clap tree needs more stack than the default test thread.
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let cli = crate::Cli::command();
            let index = fs::read_to_string(root.join("docs/INDEX.md")).unwrap();
            let mut failures = Vec::new();
            for row in index.lines() {
                let cells: Vec<_> = row.split('|').map(str::trim).collect();
                if !matches!(cells.get(2), Some(&"guide" | &"reference")) {
                    continue;
                }
                let file = cells[1].trim_matches('`');
                let doc = fs::read_to_string(root.join(file)).unwrap();
                let mut block: Option<(String, usize, String)> = None;
                for (i, line) in doc.lines().enumerate() {
                    if let Some((lang, start, body)) = &mut block {
                        if line.trim() == "```" {
                            for err in check_block(lang, body, &root, &cli) {
                                failures.push(format!("{file}:{start}: {err}"));
                            }
                            block = None;
                        } else {
                            body.push_str(line);
                            body.push('\n');
                        }
                    } else if let Some(lang) = line.trim_start().strip_prefix("```") {
                        block = Some((lang.trim().to_owned(), i + 1, String::new()));
                    }
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        })
        .unwrap()
        .join()
        .unwrap();
}
