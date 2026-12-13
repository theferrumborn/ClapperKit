//! Expand a bounded code panel into independently editable motion text elements.
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

use super::notation_nodes::{LineMetrics, NodeBody};

const MAX_BYTES: usize = 16_384;
const MAX_LINES: usize = 128;
const MAX_COLUMNS: usize = 512;
const MAX_GLYPHS: usize = 2048;
const MAX_DISTINCT_GLYPHS: usize = 512;
const MAX_SIDE: f64 = 16_384.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Text,
    Keyword,
    String,
    Comment,
    Number,
}

fn number(
    map: &Map<String, Value>,
    key: &str,
    default: f64,
    range: std::ops::RangeInclusive<f64>,
) -> Result<f64, String> {
    let value = match map.get(key) {
        None => default,
        Some(value) => value
            .as_f64()
            .ok_or_else(|| format!("code {key} must be a number"))?,
    };
    if !value.is_finite() || !range.contains(&value) {
        return Err(format!("code {key} is outside its supported range"));
    }
    Ok(value)
}

fn whole(
    map: &Map<String, Value>,
    key: &str,
    default: usize,
    range: std::ops::RangeInclusive<usize>,
) -> Result<usize, String> {
    let value = match map.get(key) {
        None => default,
        Some(value) => usize::try_from(
            value
                .as_u64()
                .ok_or_else(|| format!("code {key} must be an integer"))?,
        )
        .map_err(|_| format!("code {key} is too large"))?,
    };
    if !range.contains(&value) {
        return Err(format!("code {key} is outside its supported range"));
    }
    Ok(value)
}

// Independent codepoint cells cannot preserve bidi, combining or contextual glyph shaping.
fn supported_glyph(ch: char) -> bool {
    let n = ch as u32;
    !ch.is_control()
        && matches!(n,
            0x0020..=0x007e | 0x00a0..=0x02ff | 0x0370..=0x052f
            | 0x1e00..=0x1fff | 0x2000..=0x206f | 0x2070..=0x218f
            | 0x2c60..=0x2c7f | 0xa720..=0xa7ff | 0xab30..=0xab6f)
        && !matches!(n, 0x00ad | 0x0483..=0x0489 | 0x061c | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f)
}

fn keyword(word: &str, language: &str) -> bool {
    match language {
        "json" => matches!(word, "true" | "false" | "null"),
        "rust" => matches!(
            word,
            "as" | "async"
                | "await"
                | "break"
                | "const"
                | "continue"
                | "crate"
                | "dyn"
                | "else"
                | "enum"
                | "extern"
                | "false"
                | "fn"
                | "for"
                | "if"
                | "impl"
                | "in"
                | "let"
                | "loop"
                | "match"
                | "mod"
                | "move"
                | "mut"
                | "pub"
                | "ref"
                | "return"
                | "self"
                | "Self"
                | "static"
                | "struct"
                | "super"
                | "trait"
                | "true"
                | "type"
                | "unsafe"
                | "use"
                | "where"
                | "while"
                | "abstract"
                | "become"
                | "box"
                | "do"
                | "final"
                | "macro"
                | "override"
                | "priv"
                | "typeof"
                | "unsized"
                | "virtual"
                | "yield"
                | "try"
        ),
        _ => false,
    }
}

// Return the quote and hash count only when the prefix actually starts a raw string.
fn raw_string_prefix(chars: &[char], start: usize) -> Option<(usize, usize)> {
    let prefix = if chars[start] == 'r' {
        1
    } else if chars[start] == 'b' && chars.get(start + 1) == Some(&'r') {
        2
    } else {
        return None;
    };
    let mut quote = start + prefix;
    while chars.get(quote) == Some(&'#') {
        quote += 1;
    }
    (chars.get(quote) == Some(&'"')).then_some((quote, quote - start - prefix))
}

// Tokenization tracks strings, raw strings and nested Rust comments without evaluating input.
fn highlight(chars: &[char], language: &str) -> Result<Vec<Token>, String> {
    let mut tokens = vec![Token::Text; chars.len()];
    if language == "plain" {
        return Ok(tokens);
    }
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        let current = chars[i];
        if language == "rust" && current == '/' && chars.get(i + 1) == Some(&'/') {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            tokens[start..i].fill(Token::Comment);
        } else if language == "rust" && current == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            let mut depth = 1_usize;
            while i < chars.len() && depth != 0 {
                match (chars[i], chars.get(i + 1)) {
                    ('/', Some('*')) => {
                        depth += 1;
                        i += 2;
                    }
                    ('*', Some('/')) => {
                        depth -= 1;
                        i += 2;
                    }
                    _ => i += 1,
                }
            }
            if depth != 0 {
                return Err("code has an unterminated block comment".into());
            }
            tokens[start..i].fill(Token::Comment);
        } else if language == "rust"
            && let Some((cursor, hashes)) = raw_string_prefix(chars, i)
        {
            if hashes > 255 {
                return Err("Rust raw string delimiter exceeds 255 hashes".into());
            }
            i = cursor + 1;
            let mut closed = false;
            while i < chars.len() {
                if chars[i] == '"'
                    && (0..hashes).all(|offset| chars.get(i + 1 + offset) == Some(&'#'))
                {
                    i += hashes + 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err("code has an unterminated raw string".into());
            }
            tokens[start..i].fill(Token::String);
        } else if language == "rust"
            && current == 'r'
            && chars.get(i + 1) == Some(&'#')
            && chars
                .get(i + 2)
                .is_some_and(|ch| ch.is_ascii_alphabetic() || *ch == '_')
        {
            // Raw identifiers such as r#type are names rather than keywords.
            i += 3;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
        } else if language == "rust"
            && current == 'b'
            && matches!(chars.get(i + 1), Some('\'' | '"'))
        {
            tokens[i] = Token::String;
            i += 1;
        } else if current == '"' {
            i += 1;
            let mut closed = false;
            while i < chars.len() {
                match chars[i] {
                    '\\' => {
                        i += 1;
                        if i >= chars.len() {
                            break;
                        }
                        if language == "json" {
                            if chars[i] == 'u' {
                                if !(1..=4).all(|offset| {
                                    chars.get(i + offset).is_some_and(char::is_ascii_hexdigit)
                                }) {
                                    return Err(
                                        "JSON code string has an invalid Unicode escape".into()
                                    );
                                }
                                i += 4;
                            } else if !matches!(
                                chars[i],
                                '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't'
                            ) {
                                return Err("JSON code string has an invalid escape".into());
                            }
                        }
                        i += 1;
                    }
                    '"' => {
                        i += 1;
                        closed = true;
                        break;
                    }
                    '\n' if language == "json" => {
                        return Err("JSON code string cannot span lines".into());
                    }
                    _ => i += 1,
                }
            }
            if !closed {
                return Err("code has an unterminated string".into());
            }
            tokens[start..i].fill(Token::String);
        } else if language == "rust" && current == '\'' {
            // A closing quote after one scalar or escaped sequence distinguishes chars from lifetimes.
            let mut end = i + 1;
            if chars.get(end) == Some(&'\\') {
                end += 1;
                while end < chars.len() && !matches!(chars[end], '\'' | '\n') {
                    end += 1;
                }
            } else if end < chars.len() && chars[end] != '\n' {
                end += 1;
            }
            if chars.get(end) == Some(&'\'') {
                i = end + 1;
                tokens[start..i].fill(Token::String);
            } else {
                i += 1;
            }
        } else if current.is_ascii_alphabetic() || current == '_' {
            i += 1;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            if keyword(&word, language) {
                tokens[start..i].fill(Token::Keyword);
            }
        } else if current.is_ascii_digit() {
            i += 1;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '.')
            {
                i += 1;
            }
            tokens[start..i].fill(Token::Number);
        } else {
            i += 1;
        }
    }
    Ok(tokens)
}

#[allow(clippy::too_many_arguments)]
fn emit(
    elements: &mut Vec<Value>,
    id: String,
    ch: char,
    x: f64,
    y: f64,
    size: f64,
    wrap_width: f64,
    color: &Value,
) -> Result<(), String> {
    if elements.len() >= MAX_GLYPHS {
        return Err("code node exceeds 2048 visible glyphs".into());
    }
    // The measured advance plus a small allowance avoids wrapping the individual glyph.
    elements.push(
        json!({"id":id,"kind":"text","text":ch.to_string(),"x":x,"y":y,
        "size":size,"max_width":wrap_width,"color":color}),
    );
    Ok(())
}

/// Construct a code panel in local coordinates; the caller applies the component transform.
pub(crate) fn build<F>(
    element: &Map<String, Value>,
    text_color: &Value,
    measure: &mut F,
) -> Result<NodeBody, String>
where
    F: FnMut(&str, f64) -> Result<LineMetrics, String>,
{
    let text = element
        .get("text")
        .and_then(Value::as_str)
        .ok_or("code node needs text")?;
    if text.len() > MAX_BYTES {
        return Err("code text exceeds 16384 bytes".into());
    }
    let language = match element.get("language") {
        None => "plain",
        Some(value) => value.as_str().ok_or("code language must be a string")?,
    };
    if !matches!(language, "plain" | "rust" | "json") {
        return Err("code language must be plain, rust or json".into());
    }
    let size = number(element, "size", 24.0, 1.0..=256.0)?;
    let padding = number(element, "padding", size * 0.5, 0.0..=1024.0)?;
    let tab_width = whole(element, "tab_width", 4, 1..=16)?;
    let line_numbers = match element.get("line_numbers") {
        None => false,
        Some(value) => value.as_bool().ok_or("code line_numbers must be boolean")?,
    };
    let palette = match element.get("syntax_palette") {
        None => None,
        Some(value) => Some(
            value
                .as_object()
                .ok_or("code syntax_palette must be an object")?,
        ),
    };
    if palette.is_some_and(|map| {
        map.keys().any(|key| {
            !matches!(
                key.as_str(),
                "text" | "keyword" | "string" | "comment" | "number" | "line_number"
            )
        })
    }) {
        return Err("code syntax_palette contains an unknown color".into());
    }
    let keyword_color = json!("#c792ea");
    let string_color = json!("#a5d39c");
    let comment_color = json!("#8b98aa");
    let number_color = json!("#ffcb8b");
    let line_color = json!("#778394");
    let color = |key| {
        palette.and_then(|map| map.get(key)).unwrap_or(match key {
            "keyword" => &keyword_color,
            "string" => &string_color,
            "comment" => &comment_color,
            "number" => &number_color,
            "line_number" => &line_color,
            _ => text_color,
        })
    };
    // CRLF is one line break; isolated CR and unsupported glyph controls fail closed.
    let mut chars = Vec::with_capacity(text.len());
    let mut iter = text.chars().peekable();
    while let Some(ch) = iter.next() {
        if ch == '\r' && iter.peek() == Some(&'\n') {
            iter.next();
            chars.push('\n');
        } else if ch == '\n' || ch == '\t' || supported_glyph(ch) {
            chars.push(ch);
        } else {
            return Err(format!(
                "code contains unsupported character U+{:04X}",
                ch as u32
            ));
        }
    }
    let types = highlight(&chars, language)?;
    let line_count = chars.iter().filter(|&&ch| ch == '\n').count() + 1;
    if line_count > MAX_LINES {
        return Err("code node exceeds 128 lines".into());
    }
    let digits = line_count.to_string().len();
    let gutter = if line_numbers { digits + 2 } else { 0 };
    let mut distinct = BTreeSet::new();
    let mut visible = 0usize;
    let mut column = 0usize;
    let mut max_columns = 0usize;
    for &ch in &chars {
        match ch {
            '\n' => {
                max_columns = max_columns.max(column);
                column = 0;
            }
            '\t' => column += tab_width - (column % tab_width),
            _ => {
                if ch != ' ' {
                    visible += 1;
                    distinct.insert(ch);
                }
                column += 1;
            }
        }
        if column > MAX_COLUMNS {
            return Err("code node exceeds 512 columns after tab expansion".into());
        }
    }
    max_columns = max_columns.max(column);
    if line_numbers {
        for line in 1..=line_count {
            let number = line.to_string();
            visible += number.len();
            distinct.extend(number.chars());
        }
    }
    if visible > MAX_GLYPHS || distinct.len() > MAX_DISTINCT_GLYPHS {
        return Err("code node exceeds the visible or distinct glyph budget".into());
    }
    // A whitespace-only listing still needs a font-derived cell and line height.
    if distinct.is_empty() {
        distinct.insert('M');
    }
    let mut metrics = BTreeMap::new();
    let (mut left, mut right, mut top, mut bottom) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for ch in distinct {
        let bounds = measure(&ch.to_string(), size)?;
        if [
            bounds.left,
            bounds.right,
            bounds.top,
            bounds.bottom,
            bounds.baseline,
        ]
        .iter()
        .any(|value| !value.is_finite())
            || bounds.right <= bounds.left
            || bounds.bottom <= bounds.top
        {
            return Err(format!("code glyph {ch:?} returned invalid layout bounds"));
        }
        left = left.min(bounds.left);
        right = right.max(bounds.right);
        top = top.min(bounds.top - bounds.baseline);
        bottom = bottom.max(bounds.bottom - bounds.baseline);
        metrics.insert(ch, bounds);
    }
    // Ceil both extents so f32 coordinates do not shrink the safety margin.
    let min_cell = (right - left).ceil().max(1.0);
    let min_line_height = (bottom - top).ceil().max(1.0);
    let cell = number(element, "cell_width", min_cell, 0.0..=MAX_SIDE)?;
    let line_height = number(
        element,
        "line_height",
        (size * 1.4).ceil().max(min_line_height),
        0.0..=MAX_SIDE,
    )?;
    if cell < min_cell {
        return Err(format!(
            "code cell_width must be at least {min_cell} for the selected font and glyphs"
        ));
    }
    if line_height < min_line_height {
        return Err(format!(
            "code line_height must be at least {min_line_height} for the selected font and glyphs"
        ));
    }
    let width = (padding * 2.0 + (gutter + max_columns).max(1) as f64 * cell).ceil();
    let height = (padding * 2.0 + (line_count - 1) as f64 * line_height + min_line_height).ceil();
    if width > MAX_SIDE
        || height > MAX_SIDE
        || width * height > rve_scene::ResourceLimits::default().max_pixels as f64
    {
        return Err("code node dimensions exceed the canvas budget".into());
    }
    let wrap_width = (right - left + 2.0).ceil();
    let glyph_position = |ch: char, column: usize, line: usize| -> Result<(f64, f64), String> {
        let glyph = metrics.get(&ch).ok_or("code glyph was not measured")?;
        Ok((
            padding + column as f64 * cell - left,
            padding + line as f64 * line_height - top - glyph.baseline,
        ))
    };
    let mut highlight_lines = BTreeSet::new();
    if let Some(raw_lines) = element.get("highlight_lines") {
        let arr = raw_lines
            .as_array()
            .ok_or("code highlight_lines must be an array of 1-based line numbers")?;
        for item in arr {
            let line_num = item
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| *n >= 1 && *n <= line_count)
                .ok_or(
                    "code highlight_lines entries must be 1-based line numbers inside the snippet",
                )?;
            highlight_lines.insert(line_num - 1);
        }
    }
    let highlight_color = element
        .get("highlight_color")
        .cloned()
        .unwrap_or_else(|| json!("accent"));
    let mut elements = Vec::new();
    elements
        .try_reserve_exact(visible + highlight_lines.len() * 2)
        .map_err(|_| "code glyph allocation failed")?;
    for &hl in &highlight_lines {
        let bar_y = (padding + hl as f64 * line_height - 2.0).max(0.0);
        elements.push(json!({
            "id": format!("highlight-bg-{hl}"),
            "kind": "rect",
            "x": 0.0,
            "y": bar_y,
            "width": width,
            "height": line_height,
            "radius": 4.0,
            "color": highlight_color,
            "opacity": 0.18
        }));
        elements.push(json!({
            "id": format!("highlight-bar-{hl}"),
            "kind": "rect",
            "x": 0.0,
            "y": bar_y,
            "width": 4.0,
            "height": line_height,
            "radius": 2.0,
            "color": highlight_color,
            "opacity": 0.95
        }));
    }
    let mut line = 0_usize;
    let mut column = 0_usize;
    if line_numbers {
        for (idx, ch) in format!("{:>digits$}", 1).chars().enumerate() {
            if ch != ' ' {
                let (x, y) = glyph_position(ch, idx, 0)?;
                emit(
                    &mut elements,
                    format!("line-0-{idx}"),
                    ch,
                    x,
                    y,
                    size,
                    wrap_width,
                    color("line_number"),
                )?;
            }
        }
    }
    for (ch, token) in chars.iter().copied().zip(types) {
        if ch == '\n' {
            line += 1;
            column = 0;
            if line_numbers {
                for (idx, ch) in format!("{:>digits$}", line + 1).chars().enumerate() {
                    if ch != ' ' {
                        let (x, y) = glyph_position(ch, idx, line)?;
                        emit(
                            &mut elements,
                            format!("line-{line}-{idx}"),
                            ch,
                            x,
                            y,
                            size,
                            wrap_width,
                            color("line_number"),
                        )?;
                    }
                }
            }
            continue;
        }
        if ch == '\t' {
            column += tab_width - (column % tab_width);
        } else {
            if ch != ' ' {
                let key = match token {
                    Token::Text => "text",
                    Token::Keyword => "keyword",
                    Token::String => "string",
                    Token::Comment => "comment",
                    Token::Number => "number",
                };
                let (x, y) = glyph_position(ch, gutter + column, line)?;
                emit(
                    &mut elements,
                    format!("glyph-{line}-{column}"),
                    ch,
                    x,
                    y,
                    size,
                    wrap_width,
                    color(key),
                )?;
            }
            column += 1;
        }
        if column > MAX_COLUMNS {
            return Err("code node exceeds 512 columns after tab expansion".into());
        }
    }
    Ok(NodeBody {
        width: width as u32,
        height: height as u32,
        elements,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn measure(_: &str, size: f64) -> Result<LineMetrics, String> {
        Ok(LineMetrics {
            left: 0.0,
            top: 0.0,
            right: size,
            bottom: size * 1.25,
            baseline: size * 0.8,
        })
    }
    fn panel(v: Value) -> NodeBody {
        build(v.as_object().unwrap(), &json!("#ffffff"), &mut measure).unwrap()
    }
    #[test]
    fn whitespace_tabs_line_numbers_and_glyph_ids_are_stable() {
        let b = panel(
            json!({"text":" x\tA\n\n\tB","size":10,"cell_width":10,"line_height":15,"padding":5,"tab_width":4,"line_numbers":true}),
        );
        assert_eq!((b.width, b.height), (90, 53));
        let a = b.elements.iter().find(|e| e["text"] == "A").unwrap();
        assert_eq!(
            (a["x"].as_f64().unwrap(), a["y"].as_f64().unwrap()),
            (75.0, 5.0)
        );
        let b2 = b.elements.iter().find(|e| e["text"] == "B").unwrap();
        assert_eq!(
            (b2["x"].as_f64().unwrap(), b2["y"].as_f64().unwrap()),
            (75.0, 35.0)
        );
        assert_eq!(a["id"], "glyph-0-4");
        assert_eq!(b2["id"], "glyph-2-4");
    }

    #[test]
    fn measured_extents_prevent_overhang_and_align_glyph_baselines() {
        let mut metrics = |text: &str, _size: f64| {
            Ok(if text == "W" {
                LineMetrics {
                    left: -2.0,
                    right: 14.0,
                    top: -3.0,
                    bottom: 14.0,
                    baseline: 9.0,
                }
            } else {
                LineMetrics {
                    left: 0.0,
                    right: 4.0,
                    top: 2.0,
                    bottom: 11.0,
                    baseline: 7.0,
                }
            })
        };
        let value = json!({"text":"Wi","size":10,"padding":0});
        let result = build(value.as_object().unwrap(), &json!("text"), &mut metrics).unwrap();
        assert_eq!((result.width, result.height), (32, 17));
        let wide = &result.elements[0];
        let narrow = &result.elements[1];
        assert_eq!(
            (wide["x"].as_f64().unwrap(), wide["y"].as_f64().unwrap()),
            (2.0, 3.0)
        );
        assert_eq!(
            (narrow["x"].as_f64().unwrap(), narrow["y"].as_f64().unwrap()),
            (18.0, 5.0)
        );
        assert_eq!(
            wide["y"].as_f64().unwrap() + 9.0,
            narrow["y"].as_f64().unwrap() + 7.0
        );

        let width = json!({"text":"Wi","size":10,"cell_width":15});
        let error = build(width.as_object().unwrap(), &json!("text"), &mut metrics)
            .err()
            .unwrap();
        assert!(error.contains("cell_width must be at least 16"), "{error}");
        let height = json!({"text":"Wi","size":10,"line_height":16});
        let error = build(height.as_object().unwrap(), &json!("text"), &mut metrics)
            .err()
            .unwrap();
        assert!(error.contains("line_height must be at least 17"), "{error}");
    }
    #[test]
    fn rust_comments_and_raw_strings_do_not_mix_token_colors() {
        let v = json!({"text":"let s = r#\"// hi\"#; /* a /* b */ c */\n42", "language":"rust",
            "syntax_palette":{"keyword":"#111111","string":"#222222","comment":"#333333","number":"#444444"}});
        let b = panel(v);
        let at = |id: &str| b.elements.iter().find(|e| e["id"] == id).unwrap()["color"].clone();
        assert_eq!(at("glyph-0-0"), "#111111");
        assert_eq!(at("glyph-0-11"), "#222222");
        assert_eq!(at("glyph-0-21"), "#333333");
        assert_eq!(at("glyph-1-0"), "#444444");
    }
    #[test]
    fn rust_keywords_are_not_confused_with_raw_prefixes_or_lifetimes() {
        let chars: Vec<_> = "return r#type; let a: &'a str = \"ok\";".chars().collect();
        let colors = highlight(&chars, "rust").unwrap();
        assert!(colors[..6].iter().all(|v| *v == Token::Keyword));
        assert!(colors[7..13].iter().all(|v| *v == Token::Text));
        assert_eq!(colors[15], Token::Keyword);
        assert_eq!(colors[24], Token::Text);
    }
    #[test]
    fn malformed_options_and_unshapable_controls_are_rejected() {
        for v in [
            json!({"text":"x","language":"typescript"}),
            json!({"text":"x","tab_width":0}),
            json!({"text":"x","syntax_palette":{"unexpected":"text"}}),
            json!({"text":"\"broken","language":"json"}),
            json!({"text":"\"\\z\"","language":"json"}),
            json!({"text":"/* broken","language":"rust"}),
            json!({"text":"a\u{301}"}),
            json!({"text":"a\r"}),
        ] {
            assert!(
                build(v.as_object().unwrap(), &json!("text"), &mut measure).is_err(),
                "{v}"
            );
        }
    }

    #[test]
    fn code_cells_reject_joining_scripts_and_keep_precomposed_ltr_identifiers() {
        for text in ["// سلام", "// שלום", "a\u{301}", "क्", "👩‍💻"] {
            let value = json!({"text":text,"language":"rust"});
            let error = build(value.as_object().unwrap(), &json!("text"), &mut measure)
                .err()
                .expect("unshapable code text must be rejected");
            assert!(error.contains("unsupported character"), "{error}");
        }
        let value = json!({"text":"let değişken_ışık = 5; // Türkçe", "language":"rust"});
        let result = build(value.as_object().unwrap(), &json!("text"), &mut measure).unwrap();
        let rendered: String = result
            .elements
            .iter()
            .filter_map(|element| element["text"].as_str())
            .collect();
        assert_eq!(rendered, "letdeğişken_ışık=5;//Türkçe");
    }
}
