use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

// The test operates on the checkout, including untracked Markdown files.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn markdown_files(dir: &Path, root: &Path, files: &mut BTreeSet<String>) {
    for entry in fs::read_dir(dir).expect("read document directory") {
        let entry = entry.expect("read document entry");
        let path = entry.path();
        if entry.file_type().expect("document type").is_dir() {
            markdown_files(&path, root, files);
        } else if path.extension().is_some_and(|extension| extension == "md") {
            files.insert(
                path.strip_prefix(root)
                    .expect("relative document")
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
    }
}

fn documents(root: &Path) -> BTreeMap<String, String> {
    let index = fs::read_to_string(root.join("docs/INDEX.md")).expect("read docs/INDEX.md");
    let mut result = BTreeMap::new();
    for line in index.lines().filter(|line| line.starts_with("| `")) {
        let columns: Vec<_> = line.split('|').map(str::trim).collect();
        assert!(columns.len() == 6, "invalid index row: {line}");
        let path = columns[1].trim_matches('`');
        let kind = columns[2];
        assert!(
            matches!(
                kind,
                "reference" | "guide" | "plan" | "ledger" | "history" | "decision"
            ),
            "invalid kind for {path}: {kind}"
        );
        assert!(
            !columns[3].is_empty() && !columns[4].is_empty(),
            "missing owner or purpose for {path}"
        );
        assert!(
            result.insert(path.to_owned(), kind.to_owned()).is_none(),
            "duplicate index entry: {path}"
        );
    }
    result
}

#[test]
fn index_covers_all_documents() {
    let root = root();
    let mut actual = BTreeSet::new();
    markdown_files(&root.join("docs"), &root, &mut actual);
    markdown_files(&root.join("skills"), &root, &mut actual);
    let indexed: BTreeSet<_> = documents(&root).into_keys().collect();
    let missing: Vec<_> = actual.difference(&indexed).collect();
    let stale: Vec<_> = indexed.difference(&actual).collect();
    assert!(
        missing.is_empty() && stale.is_empty(),
        "unindexed: {missing:#?}\nmissing files: {stale:#?}"
    );
}

// Match a date without adding a regex dependency to the production workspace.
fn iso_date(line: &str) -> bool {
    line.as_bytes().windows(10).any(|part| {
        part[0..4].iter().all(u8::is_ascii_digit)
            && part[4] == b'-'
            && part[5..7].iter().all(u8::is_ascii_digit)
            && part[7] == b'-'
            && part[8..10].iter().all(u8::is_ascii_digit)
    })
}

#[test]
fn references_and_guides_have_no_session_status() {
    let root = root();
    let forbidden = [
        "compiler-checked",
        "not built or tested",
        "this session",
        "not yet run",
        "remains unverified",
        "now supports",
        "now accepts",
        "newly",
        "has not been executed",
        "> unresolved:",
    ];
    let mut violations = Vec::new();
    for (path, kind) in documents(&root) {
        if kind != "reference" && kind != "guide" {
            continue;
        }
        let content = fs::read_to_string(root.join(&path)).expect("read indexed document");
        for (number, line) in content.lines().enumerate() {
            let lower = line.to_lowercase();
            if iso_date(line) {
                violations.push(format!("{path}:{}: ISO date", number + 1));
            }
            for phrase in forbidden {
                if lower.contains(phrase) {
                    violations.push(format!("{path}:{}: {phrase}", number + 1));
                }
            }
        }
    }
    assert!(
        violations.is_empty(),
        "{} status violations:\n{}",
        violations.len(),
        violations.join("\n")
    );
}

fn percent_decode(text: &str) -> Result<String, String> {
    let mut bytes = Vec::new();
    let mut iter = text.bytes();
    while let Some(byte) = iter.next() {
        if byte == b'%' {
            let pair = [
                iter.next().ok_or("short escape")?,
                iter.next().ok_or("short escape")?,
            ];
            let pair = std::str::from_utf8(&pair).map_err(|_| "invalid escape")?;
            bytes.push(u8::from_str_radix(pair, 16).map_err(|_| "invalid escape")?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).map_err(|_| "non-UTF8 target".into())
}

// GitHub headings retain letters, numbers, hyphens and underscores.
fn slug(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                Some(c)
            } else if c.is_whitespace() {
                Some('-')
            } else {
                None
            }
        })
        .collect()
}

fn heading_ids(content: &str) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    let mut counts = BTreeMap::<String, usize>::new();
    let mut fenced = false;
    for line in content.lines() {
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        if let Some((marker, heading)) = line.trim_start().split_once(' ')
            && !marker.is_empty()
            && marker.len() <= 6
            && marker.bytes().all(|b| b == b'#')
        {
            let base = slug(heading.trim_end_matches('#').trim_end());
            let count = counts.entry(base.clone()).or_default();
            let id = if *count == 0 {
                base
            } else {
                format!("{base}-{count}")
            };
            *count += 1;
            ids.insert(id);
        }
        if let Some((_, suffix)) = line.split_once("id=\"")
            && let Some((id, _)) = suffix.split_once('"')
        {
            ids.insert(id.to_owned());
        }
    }
    ids
}

fn inline_targets(line: &str) -> Vec<&str> {
    let mut targets = Vec::new();
    let mut rest = line;
    let mut in_code = false;
    while let Some((before, suffix)) = rest.split_once("](") {
        // Markdown code spans are examples, not navigable destinations.
        if before.bytes().filter(|byte| *byte == b'`').count() % 2 == 1 {
            in_code = !in_code;
        }
        if in_code {
            rest = suffix;
            continue;
        }
        let mut depth = 0usize;
        let mut end = None;
        let mut escaped = false;
        for (offset, character) in suffix.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if character == '\\' {
                escaped = true;
                continue;
            }
            match character {
                '(' => depth += 1,
                ')' if depth == 0 => {
                    end = Some(offset);
                    break;
                }
                ')' => depth -= 1,
                _ => {}
            }
        }
        let Some(end) = end else { break };
        let value = suffix[..end].trim();
        let value = if let Some(angle) = value.strip_prefix('<') {
            angle.split_once('>').map_or(angle, |(value, _)| value)
        } else {
            value.split_whitespace().next().unwrap_or("")
        };
        targets.push(value);
        rest = &suffix[end + 1..];
    }
    targets
}

#[test]
fn local_markdown_links_and_anchors_resolve() {
    let root = root();
    let mut files = BTreeSet::new();
    markdown_files(&root.join("docs"), &root, &mut files);
    markdown_files(&root.join("skills"), &root, &mut files);
    files.insert("README.md".into());
    files.insert("AGENTS.md".into());
    let mut violations = Vec::new();
    for name in files {
        let source = root.join(&name);
        let Ok(content) = fs::read_to_string(&source) else {
            continue;
        };
        let mut fenced = false;
        for (number, line) in content.lines().enumerate() {
            if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
                fenced = !fenced;
                continue;
            }
            if fenced {
                continue;
            }
            // Reference definitions are destinations even when reused many times.
            let mut targets = inline_targets(line);
            if let Some((label, destination)) = line.trim_start().split_once("]:")
                && label.starts_with('[')
                && !label.contains(']')
                && let Some(target) = destination.split_whitespace().next()
            {
                targets.push(target.trim_matches(['<', '>']));
            }
            for target in targets {
                if target.contains("://")
                    || target.starts_with("mailto:")
                    || target.starts_with("data:")
                {
                    continue;
                }
                let (path, anchor) = target.split_once('#').unwrap_or((target, ""));
                let path = path.split('?').next().unwrap_or("");
                let Ok(path) = percent_decode(path) else {
                    violations.push(format!("{name}:{}: invalid target {target}", number + 1));
                    continue;
                };
                let destination = if path.is_empty() {
                    source.clone()
                } else {
                    source.parent().unwrap().join(&path)
                };
                // Historical evidence records may cite gitignored `.tmp/` or `artifacts/` outputs
                // that are absent from clean checkouts; every tracked file and anchor remains strict.
                if path.starts_with(".tmp/")
                    || path.starts_with("artifacts/")
                    || path.starts_with("../.tmp/")
                    || path.starts_with("../artifacts/")
                    || path.starts_with("../../.tmp/")
                    || path.starts_with("../../artifacts/")
                {
                    continue;
                }
                if !destination.exists() {
                    violations.push(format!("{name}:{}: missing {target}", number + 1));
                } else if !anchor.is_empty() && destination.is_file() {
                    let Ok(anchor) = percent_decode(anchor) else {
                        violations.push(format!("{name}:{}: invalid anchor {target}", number + 1));
                        continue;
                    };
                    if let Ok(destination_text) = fs::read_to_string(&destination)
                        && !heading_ids(&destination_text).contains(&anchor)
                    {
                        violations.push(format!("{name}:{}: missing anchor {target}", number + 1));
                    }
                }
            }
        }
    }
    assert!(
        violations.is_empty(),
        "{} invalid links:\n{}",
        violations.len(),
        violations.join("\n")
    );
}
