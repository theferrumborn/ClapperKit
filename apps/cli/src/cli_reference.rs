//! The one-page command reference, shipped in the binary so it cannot drift from the docs.

pub const REFERENCE: &str = include_str!("../../../docs/CLI_REFERENCE.md");

/// The whole reference, or the `## ` section whose heading contains `topic` (case-insensitive).
pub fn reference(topic: Option<&str>) -> Result<String, String> {
    let Some(topic) = topic
        .map(str::to_lowercase)
        .filter(|topic| !topic.is_empty())
    else {
        return Ok(REFERENCE.to_owned());
    };
    let mut headings = Vec::new();
    let mut section = String::new();
    let mut matched = false;
    for line in REFERENCE.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            if matched {
                break;
            }
            headings.push(heading);
            matched = heading.to_lowercase().contains(&topic);
        }
        if matched {
            section.push_str(line);
            section.push('\n');
        }
    }
    if section.is_empty() {
        Err(format!(
            "no command section matches `{topic}`; sections: {}",
            headings.join(", ")
        ))
    } else {
        Ok(section)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn missing(command: &clap::Command, prefix: &str, out: &mut Vec<String>) {
        for sub in command
            .get_subcommands()
            .filter(|sub| sub.get_name() != "help")
        {
            let path = format!("{prefix} {}", sub.get_name());
            if !REFERENCE.contains(&format!("`{path}`")) {
                out.push(path.clone());
            }
            missing(sub, &path, out);
        }
    }

    // Walk clap's actual command tree so added subcommands and arguments cannot
    // bypass the documentation check.
    fn undocumented_help(command: &clap::Command, prefix: &str, out: &mut Vec<String>) {
        for arg in command.get_arguments() {
            if arg
                .get_help()
                .is_none_or(|help| help.to_string().trim().is_empty())
            {
                out.push(format!("{prefix}: argument {}", arg.get_id()));
            }
        }
        for sub in command
            .get_subcommands()
            .filter(|sub| sub.get_name() != "help")
        {
            let path = format!("{prefix} {}", sub.get_name());
            match sub.get_about() {
                None => out.push(format!("{path}: missing command description")),
                Some(about) if about.to_string().trim().is_empty() => {
                    out.push(format!("{path}: missing command description"));
                }
                Some(about) if !sub.has_subcommands() => {
                    let description = about.to_string();
                    match description.split_once("Effect:") {
                        None => out.push(format!("{path}: missing Effect: declaration")),
                        Some((summary, _)) if summary.trim().is_empty() => {
                            out.push(format!("{path}: missing command description"));
                        }
                        Some((_, effect))
                            if !["new", "replac", "reports only"]
                                .iter()
                                .any(|phrase| effect.contains(phrase)) =>
                        {
                            out.push(format!("{path}: Effect: does not describe file behavior"));
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            undocumented_help(sub, &path, out);
        }
    }

    #[test]
    fn help_guard_detects_missing_arguments_and_file_effects() {
        // A newly added command must provide both a useful description and a file effect.
        let command = clap::Command::new("fixture").subcommand(
            clap::Command::new("export")
                .about("Export a scene")
                .arg(clap::Arg::new("output")),
        );
        let mut errors = Vec::new();
        undocumented_help(&command, "fixture", &mut errors);
        assert!(errors.iter().any(|error| error.contains("argument output")));
        assert!(errors.iter().any(|error| error.contains("missing Effect:")));

        // Merely saying that a command writes does not distinguish replacement.
        let vague = clap::Command::new("fixture").subcommand(
            clap::Command::new("export")
                .about("Export a scene. Effect: writes files.")
                .arg(clap::Arg::new("output").help("Output path.")),
        );
        errors.clear();
        undocumented_help(&vague, "fixture", &mut errors);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("does not describe file behavior"))
        );

        let complete = clap::Command::new("fixture").subcommand(
            clap::Command::new("export")
                .about("Export a scene. Effect: writes a new output.")
                .arg(clap::Arg::new("output").help("New output path.")),
        );
        errors.clear();
        undocumented_help(&complete, "fixture", &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn commands_and_arguments_have_help_and_effects() {
        let missing = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(|| {
                let mut missing = Vec::new();
                undocumented_help(
                    &<crate::Cli as clap::CommandFactory>::command(),
                    "rve",
                    &mut missing,
                );
                missing
            })
            .unwrap()
            .join()
            .unwrap();
        assert!(missing.is_empty(), "missing help:\n{}", missing.join("\n"));
    }

    fn collect_commands(
        command: &clap::Command,
        prefix: &str,
        out: &mut std::collections::BTreeSet<String>,
    ) {
        for sub in command
            .get_subcommands()
            .filter(|sub| sub.get_name() != "help")
        {
            let path = format!("{prefix} {}", sub.get_name());
            out.insert(path.clone());
            collect_commands(sub, &path, out);
        }
    }

    #[test]
    fn command_reference_matches_clap_tree_including_feature_gates() {
        // The table has one exact command per row. Parse only that column,
        // leaving examples and explanatory prose out of the command catalogue.
        let documented_rows: Vec<String> = REFERENCE
            .lines()
            .filter_map(|line| line.strip_prefix("| `rve "))
            .filter_map(|rest| {
                rest.split_once("` |")
                    .map(|(path, _)| format!("rve {path}"))
            })
            .filter(|path| {
                (path != "rve measure-clip" || cfg!(feature = "clip-decode"))
                    && (path != "rve project restore-declared"
                        || cfg!(any(target_os = "macos", target_os = "linux")))
            })
            .collect();
        let documented: std::collections::BTreeSet<_> = documented_rows.iter().cloned().collect();
        assert_eq!(
            documented.len(),
            documented_rows.len(),
            "duplicate command rows in CLI reference"
        );
        let actual = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(|| {
                let mut paths = std::collections::BTreeSet::new();
                collect_commands(
                    &<crate::Cli as clap::CommandFactory>::command(),
                    "rve",
                    &mut paths,
                );
                paths
            })
            .unwrap()
            .join()
            .unwrap();
        let missing: Vec<_> = actual.difference(&documented).collect();
        let stale: Vec<_> = documented.difference(&actual).collect();
        assert!(
            missing.is_empty() && stale.is_empty(),
            "CLI reference mismatch; missing: {missing:?}; stale: {stale:?}"
        );
    }

    #[test]
    fn reference_names_every_command_and_serves_sections() {
        // Building the clap tree for this many subcommands overflows the default
        // 2 MiB test-thread stack in debug builds.
        let out = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(|| {
                let mut out = Vec::new();
                missing(
                    &<crate::Cli as clap::CommandFactory>::command(),
                    "rve",
                    &mut out,
                );
                out
            })
            .unwrap()
            .join()
            .unwrap();
        assert!(
            out.is_empty(),
            "docs/CLI_REFERENCE.md does not mention: {}",
            out.join(", ")
        );
        assert_eq!(reference(None).unwrap(), REFERENCE);
        assert!(reference(Some("RENDER")).unwrap().starts_with("## Render"));
        assert!(
            reference(Some("no-such-topic"))
                .unwrap_err()
                .contains("Quick path")
        );
    }
}

#[cfg(test)]
mod output_tests {
    use crate::{Command, CommandOutput, MotionCommand, run};

    #[test]
    fn references_return_plain_text_to_the_caller() {
        // Both documentation routes preserve their Markdown bytes without exiting this process.
        let cases = [
            (
                Command::Commands {
                    topic: Some("render".into()),
                },
                super::reference(Some("render")).unwrap(),
            ),
            (
                Command::Motion {
                    command: MotionCommand::Reference {
                        topic: Some("layout".into()),
                    },
                },
                rve_motion::reference(Some("layout")).unwrap(),
            ),
        ];
        for (command, expected) in cases {
            let CommandOutput::Markdown(text) = run(command).unwrap() else {
                panic!("expected Markdown")
            };
            assert_eq!(text, expected);
        }
        assert!(
            run(Command::Commands {
                topic: Some("does-not-exist".into())
            })
            .is_err()
        );
    }
}
