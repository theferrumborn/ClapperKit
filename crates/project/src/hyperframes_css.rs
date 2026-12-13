//! Bounded static CSS cascade for the native HyperFrames import subset.
//!
//! This is not a general CSS parser. Unsupported syntax and declarations fail
//! explicitly so they cannot silently change the imported composition.

use std::collections::{BTreeMap, BTreeSet};

const MAX_RULES: usize = 4096;
const MAX_DECLARATIONS: usize = 64;
const MAX_BYTES: usize = 128 * 1024;
const MAX_MATCH_WORK: usize = 1_000_000;

/// One unambiguous regular project-local face; broader CSS font matching is not inferred.
#[derive(Clone)]
pub(crate) struct FontFace {
    pub family: String,
    pub path: String,
}

#[derive(Clone)]
struct Rule {
    selectors: Vec<Selector>,
    declarations: BTreeMap<String, String>,
}

#[derive(Clone)]
struct Selector {
    ids: Vec<String>,
    classes: Vec<String>,
}

#[derive(Clone, Default)]
pub(crate) struct Stylesheets {
    rules: Vec<Rule>,
    selector_count: usize,
    classes: BTreeSet<String>,
    bytes: usize,
    match_work: usize,
    font_face: Option<FontFace>,
}

pub(crate) fn family_name(value: &str) -> Result<&str, String> {
    let value = value.trim();
    let value = if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        &value[1..value.len() - 1]
    } else {
        value
    };
    if value.is_empty()
        || value.len() > 256
        || value.trim() != value
        || value
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\\' | '\'' | '"' | ',' | ';'))
    {
        return Err("font-family must be one plain family name".into());
    }
    Ok(value)
}

fn font_face(input: &str) -> Result<FontFace, String> {
    let mut declarations = BTreeMap::new();
    for item in input
        .split(';')
        .map(str::trim)
        .filter(|item| !item.is_empty())
    {
        let (name, value) = item
            .split_once(':')
            .ok_or("malformed @font-face declaration")?;
        let (name, value) = (name.trim(), value.trim());
        if !matches!(
            name,
            "font-family" | "src" | "font-style" | "font-weight" | "font-stretch" | "font-display"
        ) || value.is_empty()
            || declarations.insert(name, value).is_some()
        {
            return Err(format!(
                "unsupported or duplicate @font-face property {name}"
            ));
        }
    }
    let family = family_name(
        declarations
            .get("font-family")
            .copied()
            .ok_or("@font-face requires font-family")?,
    )?
    .to_owned();
    if declarations
        .get("font-style")
        .is_some_and(|value| *value != "normal")
        || declarations
            .get("font-weight")
            .is_some_and(|value| !matches!(*value, "normal" | "400"))
        || declarations
            .get("font-stretch")
            .is_some_and(|value| *value != "normal")
        || declarations
            .get("font-display")
            .is_some_and(|value| !matches!(*value, "auto" | "block" | "swap"))
    {
        return Err("@font-face supports only a regular, non-variable face".into());
    }
    let source = declarations
        .get("src")
        .copied()
        .ok_or("@font-face requires src")?
        .trim();
    let body = source
        .strip_prefix("url(")
        .ok_or("@font-face src requires one local url()")?;
    let end = body.find(')').ok_or("unterminated @font-face url")?;
    let raw_path = body[..end].trim();
    let path = if raw_path.len() >= 2
        && ((raw_path.starts_with('"') && raw_path.ends_with('"'))
            || (raw_path.starts_with('\'') && raw_path.ends_with('\'')))
    {
        &raw_path[1..raw_path.len() - 1]
    } else {
        raw_path
    };
    let path = path.strip_prefix("./").unwrap_or(path);
    // Keep URL decoding, remote fetches, fragments and CSS escapes outside the project-local file boundary.
    if !rve_scene::safe_relative_path(path)
        || path.trim() != path
        || path
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '?' | '#' | '%' | '\'' | '"' | ';'))
    {
        return Err("@font-face source must be a plain project-relative file".into());
    }
    let suffix = body[end + 1..].trim();
    if !suffix.is_empty()
        && !matches!(
            suffix,
            "format('truetype')"
                | "format(\"truetype\")"
                | "format('opentype')"
                | "format(\"opentype\")"
                | "format('woff')"
                | "format(\"woff\")"
                | "format('woff2')"
                | "format(\"woff2\")"
        )
    {
        return Err(
            "@font-face supports one local source with an optional known format hint".into(),
        );
    }
    Ok(FontFace {
        family,
        path: path.to_owned(),
    })
}

fn identifier(value: &str) -> bool {
    let mut chars = value.bytes();
    matches!(chars.next(), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_'))
        && value.len() <= 128
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'_' | b'-'))
}

// CSS removes comments between tokens; replacing them with whitespace would
// turn `.a/**/.b` into a descendant selector. Refuse joins that could fuse
// tokens instead of silently interpreting them as a different declaration.
fn without_comments(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut output = String::with_capacity(input.len());
    let mut at = 0;
    let mut segment = 0;
    let mut quote = None;
    while at < bytes.len() {
        if let Some(delimiter) = quote {
            if bytes[at] == b'\\' && at + 1 < bytes.len() {
                at += 2;
                continue;
            }
            if bytes[at] == delimiter {
                quote = None;
            }
            at += 1;
            continue;
        }
        if matches!(bytes[at], b'\'' | b'"') {
            quote = Some(bytes[at]);
            at += 1;
            continue;
        }
        if bytes[at..].starts_with(b"*/") {
            return Err("stray CSS comment terminator".into());
        }
        if !bytes[at..].starts_with(b"/*") {
            at += 1;
            continue;
        }
        output.push_str(&input[segment..at]);
        loop {
            at += 2;
            while at + 1 < bytes.len() && &bytes[at..at + 2] != b"*/" {
                at += 1;
            }
            if at + 1 >= bytes.len() {
                return Err("unterminated CSS comment".into());
            }
            at += 2;
            if !bytes[at..].starts_with(b"/*") {
                break;
            }
        }
        if let (Some(&before), Some(&after)) = (output.as_bytes().last(), bytes.get(at)) {
            // A comment ends an identifier token: `url/**/(` is not the CSS function `url(`.
            if (before.is_ascii_alphanumeric() || matches!(before, b'_' | b'-') || before >= 0x80)
                && after == b'('
            {
                return Err("CSS comment separates an identifier from a function delimiter".into());
            }
            let boundary = |ch: u8| ch.is_ascii_whitespace() || b"{},:;()".contains(&ch);
            let compound_boundary = (before.is_ascii_alphanumeric()
                || matches!(before, b'_' | b'-'))
                && (after == b'#'
                    || (after == b'.'
                        && bytes
                            .get(at + 1)
                            .is_some_and(|ch| ch.is_ascii_alphabetic() || *ch == b'_')));
            if !boundary(before) && !boundary(after) && !compound_boundary {
                return Err("CSS comment separates tokens that cannot be safely joined".into());
            }
        }
        segment = at;
    }
    output.push_str(&input[segment..]);
    Ok(output)
}

fn selector(input: &str) -> Result<Selector, String> {
    let mut result = Selector {
        ids: Vec::new(),
        classes: Vec::new(),
    };
    let mut at = 0;
    while at < input.len() {
        let prefix = input.as_bytes()[at];
        if !matches!(prefix, b'#' | b'.') {
            return Err("only compound ID and class CSS selectors are supported".into());
        }
        at += 1;
        let start = at;
        while at < input.len() && !matches!(input.as_bytes()[at], b'#' | b'.') {
            at += 1;
        }
        let name = &input[start..at];
        if !identifier(name) || result.ids.len() + result.classes.len() >= MAX_DECLARATIONS {
            return Err("unsupported CSS selector or selector component limit exceeded".into());
        }
        if prefix == b'#' {
            result.ids.push(name.to_owned());
        } else {
            result.classes.push(name.to_owned());
        }
    }
    if result.ids.is_empty() && result.classes.is_empty() {
        return Err("empty CSS selector".into());
    }
    Ok(result)
}

fn declarations(input: &str) -> Result<BTreeMap<String, String>, String> {
    let mut result = BTreeMap::new();
    for declaration in input
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let (property, value) = declaration
            .split_once(':')
            .ok_or("malformed CSS declaration")?;
        let (property, value) = (property.trim(), value.trim());
        if !matches!(
            property,
            "position"
                | "width"
                | "height"
                | "min-width"
                | "min-height"
                | "background-color"
                | "overflow"
                | "left"
                | "top"
                | "border-radius"
                | "opacity"
                | "font-family"
                | "font-size"
                | "font-weight"
                | "font-style"
                | "color"
                | "white-space"
                | "object-fit"
                | "display"
                | "box-sizing"
                | "padding"
                | "padding-top"
                | "padding-right"
                | "padding-bottom"
                | "padding-left"
                | "margin"
                | "margin-top"
                | "margin-right"
                | "margin-bottom"
                | "margin-left"
                | "gap"
                | "row-gap"
                | "column-gap"
                | "flex-direction"
                | "flex-wrap"
                | "grid-template-columns"
                | "grid-template-rows"
                | "grid-column"
                | "grid-row"
                | "grid-auto-rows"
                | "grid-auto-columns"
                | "grid-auto-flow"
                | "grid-column-start"
                | "grid-column-end"
                | "grid-row-start"
                | "grid-row-end"
                | "justify-items"
                | "justify-self"
                | "justify-content"
                | "align-items"
                | "align-content"
                | "align-self"
                | "flex-grow"
                | "flex-shrink"
        ) || value.is_empty()
            || value.len() > 256
            || value
                .chars()
                .any(|ch| ch.is_control() || matches!(ch, '{' | '}' | '!' | '@' | '\\'))
        {
            return Err(format!("unsupported CSS declaration {property}"));
        }
        if result.len() >= MAX_DECLARATIONS && !result.contains_key(property) {
            return Err("CSS declaration limit exceeded".into());
        }
        // Repeated declarations of the same specificity follow CSS source order.
        result.insert(property.to_owned(), value.to_owned());
    }
    Ok(result)
}

impl Stylesheets {
    pub(crate) fn append(&mut self, input: &str) -> Result<(), String> {
        self.bytes = self
            .bytes
            .checked_add(input.len())
            .ok_or("CSS size overflow")?;
        if self.bytes > MAX_BYTES {
            return Err("CSS size limit exceeded".into());
        }
        let input = without_comments(input)?;
        let mut rest = input.trim();
        while !rest.is_empty() {
            let open = rest.find('{').ok_or("CSS rule requires '{'")?;
            let selector = rest[..open].trim();
            let body = &rest[open + 1..];
            let close = body.find('}').ok_or("CSS rule requires '}'")?;
            if selector == "@font-face" {
                if self.font_face.is_some() {
                    return Err("multiple @font-face declarations are not supported".into());
                }
                self.font_face = Some(font_face(&body[..close])?);
                rest = body[close + 1..].trim();
                continue;
            }
            let selectors: Vec<_> = selector
                .split(',')
                .map(|part| self::selector(part.trim()))
                .collect::<Result<_, _>>()?;
            let count = self
                .selector_count
                .checked_add(selectors.len())
                .ok_or("CSS selector count overflow")?;
            if count > MAX_RULES {
                return Err("CSS selector limit exceeded".into());
            }
            let declarations = declarations(&body[..close])?;
            if declarations.is_empty() {
                return Err("empty CSS rules are unsupported".into());
            }
            for selector in &selectors {
                self.classes.extend(selector.classes.iter().cloned());
            }
            self.selector_count = count;
            self.rules.push(Rule {
                selectors,
                declarations,
            });
            rest = body[close + 1..].trim();
        }
        Ok(())
    }

    pub(crate) fn font_face(&self) -> Option<&FontFace> {
        self.font_face.as_ref()
    }

    pub(crate) fn computed(
        &mut self,
        id: Option<&str>,
        class: Option<&str>,
        inline: Option<&str>,
    ) -> Result<String, String> {
        // Count every component so long compound selectors cannot evade the existing work budget.
        let work = self
            .rules
            .iter()
            .flat_map(|rule| &rule.selectors)
            .map(|selector| selector.ids.len() + selector.classes.len())
            .sum::<usize>();
        self.match_work = self
            .match_work
            .checked_add(work)
            .ok_or("CSS matching work overflow")?;
        if self.match_work > MAX_MATCH_WORK {
            return Err("CSS matching work limit exceeded".into());
        }
        let classes: BTreeSet<&str> = class.unwrap_or("").split_ascii_whitespace().collect();
        for class in &classes {
            // `clip` is a known HyperFrames marker; other classes must have an admitted rule.
            if !identifier(class) || (*class != "clip" && !self.classes.contains(*class)) {
                return Err(format!("unsupported CSS class {class}"));
            }
        }
        let mut result = BTreeMap::<String, ((usize, usize), String)>::new();
        for rule in &self.rules {
            // A selector list contributes its most specific matching member, not its first member.
            let specificity = rule
                .selectors
                .iter()
                .filter(|selector| {
                    selector.ids.iter().all(|name| id == Some(name.as_str()))
                        && selector
                            .classes
                            .iter()
                            .all(|name| classes.contains(name.as_str()))
                })
                .map(|selector| (selector.ids.len(), selector.classes.len()))
                .max();
            if let Some(specificity) = specificity {
                for (name, value) in &rule.declarations {
                    if result
                        .get(name)
                        .is_none_or(|(previous, _)| specificity >= *previous)
                    {
                        result.insert(name.clone(), (specificity, value.clone()));
                    }
                }
            }
        }
        let mut result: BTreeMap<String, String> = result
            .into_iter()
            .map(|(name, (_, value))| (name, value))
            .collect();
        if let Some(inline) = inline {
            result.extend(declarations(&without_comments(inline)?)?);
        }
        // Existing importer checks each resulting property's support for its element.
        Ok(result
            .into_iter()
            .map(|(name, value)| format!("{name}:{value};"))
            .collect())
    }
}
