//! A bounded math-expression subset lowered to native motion text and rectangles.
use serde_json::{Map, Value, json};

use super::notation_nodes::{LineMetrics, NodeBody};

const MAX_INPUT_BYTES: usize = 4096;
const MAX_DEPTH: usize = 16;
const MAX_NODES: usize = 512;
const MAX_SIDE: f64 = 16_384.0;
const MAX_SURFACE_PIXELS: f64 = 16_777_216.0;

enum Expression {
    Sequence(Vec<Expression>),
    Text(String),
    Space,
    Fraction(Box<Expression>, Box<Expression>),
    Root(Box<Expression>),
    Scripts {
        base: Box<Expression>,
        upper: Option<Box<Expression>>,
        lower: Option<Box<Expression>>,
    },
}

// Mathematical atoms are independently placed, so accept scripts that do not need contextual shaping.
fn supported_atom(character: char) -> bool {
    let code = character as u32;
    matches!(code,
        0x0021..=0x007e | 0x00a0..=0x02ff | 0x0370..=0x052f
        | 0x1e00..=0x1fff | 0x2000..=0x206f | 0x2070..=0x22ff
        | 0x27c0..=0x27ef | 0x2980..=0x2aff | 0x2c60..=0x2c7f
        | 0xa720..=0xa7ff | 0xab30..=0xab6f | 0x1d400..=0x1d7ff)
        && !matches!(code, 0x00ad | 0x0483..=0x0489 | 0x200b..=0x200f
            | 0x202a..=0x202e | 0x2060..=0x206f)
}

struct Parser<'a> {
    input: std::iter::Peekable<std::str::Chars<'a>>,
    nodes: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input: input.chars().peekable(),
            nodes: 0,
        }
    }

    fn count(&mut self) -> Result<(), String> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err("latex expression exceeds the node budget".into());
        }
        Ok(())
    }

    fn skip_space(&mut self) {
        while self.input.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            self.input.next();
        }
    }

    fn sequence(&mut self, depth: usize, grouped: bool) -> Result<Expression, String> {
        if depth > MAX_DEPTH {
            return Err("latex expression exceeds the nesting budget".into());
        }
        let mut result = Vec::new();
        loop {
            self.skip_space();
            match self.input.peek().copied() {
                None if grouped => return Err("latex group is missing a closing brace".into()),
                None => break,
                Some('}') if grouped => {
                    self.input.next();
                    break;
                }
                Some('}') => return Err("latex has an unexpected closing brace".into()),
                Some('^' | '_') => return Err("latex script needs a preceding expression".into()),
                _ => {}
            }
            let base = self.atom(depth)?;
            let mut upper = None;
            let mut lower = None;
            loop {
                self.skip_space();
                let target = match self.input.peek().copied() {
                    Some('^') => &mut upper,
                    Some('_') => &mut lower,
                    _ => break,
                };
                self.input.next();
                if target.is_some() {
                    return Err("latex expression has a duplicate script".into());
                }
                self.skip_space();
                *target = Some(Box::new(self.atom(depth + 1)?));
            }
            if upper.is_some() || lower.is_some() {
                self.count()?;
                result.push(Expression::Scripts {
                    base: Box::new(base),
                    upper,
                    lower,
                });
            } else {
                result.push(base);
            }
        }
        if result.is_empty() {
            return Err("latex expression or group is empty".into());
        }
        self.count()?;
        Ok(Expression::Sequence(result))
    }

    fn required_group(&mut self, depth: usize, context: &str) -> Result<Expression, String> {
        self.skip_space();
        if self.input.next() != Some('{') {
            return Err(format!("latex {context} needs a braced group"));
        }
        self.sequence(depth + 1, true)
    }

    fn atom(&mut self, depth: usize) -> Result<Expression, String> {
        if depth > MAX_DEPTH {
            return Err("latex expression exceeds the nesting budget".into());
        }
        let character = self
            .input
            .next()
            .ok_or("latex expression ends unexpectedly")?;
        self.count()?;
        match character {
            '{' => self.sequence(depth + 1, true),
            '\\' => self.command(depth),
            '}' | '^' | '_' | '$' | '&' | '%' | '#' | '~' => {
                Err(format!("unsupported latex character {character:?}"))
            }
            c if !supported_atom(c) => Err(format!(
                "latex character U+{:04X} requires unsupported shaping",
                c as u32
            )),
            c => Ok(Expression::Text(c.to_string())),
        }
    }

    fn command(&mut self, depth: usize) -> Result<Expression, String> {
        let mut command = String::new();
        while self.input.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            if let Some(c) = self.input.next() {
                command.push(c);
            }
        }
        if command.is_empty() {
            return match self.input.next() {
                Some(',' | ' ') => Ok(Expression::Space),
                Some(c @ ('{' | '}' | '_' | '%' | '#' | '&')) => {
                    Ok(Expression::Text(c.to_string()))
                }
                _ => Err("unsupported or incomplete latex command".into()),
            };
        }
        match command.as_str() {
            "frac" => {
                let numerator = self.required_group(depth, "fraction numerator")?;
                let denominator = self.required_group(depth, "fraction denominator")?;
                Ok(Expression::Fraction(
                    Box::new(numerator),
                    Box::new(denominator),
                ))
            }
            "sqrt" => Ok(Expression::Root(Box::new(
                self.required_group(depth, "square root")?,
            ))),
            _ => {
                let text = match command.as_str() {
                    "alpha" => "α",
                    "beta" => "β",
                    "gamma" => "γ",
                    "delta" => "δ",
                    "epsilon" => "ε",
                    "theta" => "θ",
                    "lambda" => "λ",
                    "mu" => "μ",
                    "pi" => "π",
                    "rho" => "ρ",
                    "sigma" => "σ",
                    "tau" => "τ",
                    "phi" => "φ",
                    "omega" => "ω",
                    "Gamma" => "Γ",
                    "Delta" => "Δ",
                    "Theta" => "Θ",
                    "Lambda" => "Λ",
                    "Pi" => "Π",
                    "Sigma" => "Σ",
                    "Phi" => "Φ",
                    "Omega" => "Ω",
                    "times" => "×",
                    "cdot" => "·",
                    "div" => "÷",
                    "pm" => "±",
                    "mp" => "∓",
                    "le" | "leq" => "≤",
                    "ge" | "geq" => "≥",
                    "ne" | "neq" => "≠",
                    "approx" => "≈",
                    "infty" => "∞",
                    "sum" => "∑",
                    "prod" => "∏",
                    "int" => "∫",
                    "partial" => "∂",
                    "nabla" => "∇",
                    "rightarrow" | "to" => "→",
                    "leftarrow" => "←",
                    "sin" => "sin",
                    "cos" => "cos",
                    "tan" => "tan",
                    "log" => "log",
                    "ln" => "ln",
                    _ => return Err(format!("unsupported latex command \\{command}")),
                };
                Ok(Expression::Text(text.to_owned()))
            }
        }
    }
}

enum Draw {
    Text {
        x: f64,
        y: f64,
        size: f64,
        width: f64,
        value: String,
    },
    Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
}

struct Layout {
    width: f64,
    top: f64,
    bottom: f64,
    draws: Vec<Draw>,
}

impl Layout {
    fn shift(&mut self, x: f64, y: f64) {
        self.top += y;
        self.bottom += y;
        for draw in &mut self.draws {
            match draw {
                Draw::Text { x: dx, y: dy, .. } | Draw::Rect { x: dx, y: dy, .. } => {
                    *dx += x;
                    *dy += y;
                }
            }
        }
    }
}

fn text_layout<F>(text: &str, size: f64, measure: &mut F) -> Result<Layout, String>
where
    F: FnMut(&str, f64) -> Result<LineMetrics, String>,
{
    let LineMetrics {
        left,
        top,
        right,
        bottom,
        baseline,
    } = measure(text, size)?;
    if [left, top, right, bottom, baseline]
        .iter()
        .any(|value| !value.is_finite())
        || right <= left
        || bottom <= top
    {
        return Err("latex text measurement returned invalid bounds".into());
    }
    Ok(Layout {
        width: right - left,
        top: top - baseline,
        bottom: bottom - baseline,
        draws: vec![Draw::Text {
            x: -left,
            y: -baseline,
            size,
            width: right - left,
            value: text.to_owned(),
        }],
    })
}

fn layout<F>(expression: &Expression, size: f64, measure: &mut F) -> Result<Layout, String>
where
    F: FnMut(&str, f64) -> Result<LineMetrics, String>,
{
    match expression {
        Expression::Text(text) => text_layout(text, size, measure),
        Expression::Space => Ok(Layout {
            width: size * 0.2,
            top: 0.0,
            bottom: 0.0,
            draws: Vec::new(),
        }),
        Expression::Sequence(items) => {
            let mut result = Layout {
                width: 0.0,
                top: 0.0,
                bottom: 0.0,
                draws: Vec::new(),
            };
            for item in items {
                let mut child = layout(item, size, measure)?;
                child.shift(result.width, 0.0);
                result.width += child.width;
                result.top = result.top.min(child.top);
                result.bottom = result.bottom.max(child.bottom);
                result.draws.extend(child.draws);
            }
            Ok(result)
        }
        Expression::Scripts { base, upper, lower } => {
            let mut result = layout(base, size, measure)?;
            let base_top = result.top;
            let base_bottom = result.bottom;
            let x = result.width + size * 0.04;
            let mut script_width = 0.0_f64;
            if let Some(expr) = upper {
                let mut script = layout(expr, size * 0.65, measure)?;
                script_width = script_width.max(script.width);
                let dy = base_top + size * 0.30 - script.bottom;
                script.shift(x, dy);
                result.top = result.top.min(script.top);
                result.bottom = result.bottom.max(script.bottom);
                result.draws.extend(script.draws);
            }
            if let Some(expr) = lower {
                let mut script = layout(expr, size * 0.65, measure)?;
                script_width = script_width.max(script.width);
                let dy = base_bottom - size * 0.18 - script.top;
                script.shift(x, dy);
                result.top = result.top.min(script.top);
                result.bottom = result.bottom.max(script.bottom);
                result.draws.extend(script.draws);
            }
            result.width = x + script_width;
            Ok(result)
        }
        Expression::Fraction(numerator, denominator) => {
            let mut top = layout(numerator, size * 0.8, measure)?;
            let mut bottom = layout(denominator, size * 0.8, measure)?;
            let padding = size * 0.14;
            let gap = size * 0.12;
            let rule = (size * 0.045).max(1.0);
            let width = top.width.max(bottom.width) + padding * 2.0;
            let rule_y = -size * 0.2;
            let top_shift = rule_y - gap - top.bottom;
            let bottom_shift = rule_y + rule + gap - bottom.top;
            top.shift((width - top.width) / 2.0, top_shift);
            bottom.shift((width - bottom.width) / 2.0, bottom_shift);
            let mut draws = top.draws;
            draws.push(Draw::Rect {
                x: 0.0,
                y: rule_y,
                width,
                height: rule,
            });
            draws.extend(bottom.draws);
            Ok(Layout {
                width,
                top: top.top.min(rule_y),
                bottom: bottom.bottom.max(rule_y + rule),
                draws,
            })
        }
        Expression::Root(child) => {
            let mut content = layout(child, size, measure)?;
            let gap = size * 0.10;
            let rule = (size * 0.045).max(1.0);
            let root_size = (content.bottom - content.top + gap).max(size).min(512.0);
            let mut sign = text_layout("√", root_size, measure)?;
            let sign_shift = content.bottom - sign.bottom;
            sign.shift(0.0, sign_shift);
            let start = sign.width;
            let rule_y = content.top - gap - rule;
            content.shift(start, 0.0);
            let width = start + content.width + size * 0.05;
            let mut draws = sign.draws;
            draws.push(Draw::Rect {
                x: start,
                y: rule_y,
                width: width - start,
                height: rule,
            });
            draws.extend(content.draws);
            Ok(Layout {
                width,
                top: sign.top.min(rule_y),
                bottom: sign.bottom.max(content.bottom),
                draws,
            })
        }
    }
}

/// The caller measures each text run using its captured motion font and native renderer.
pub(crate) fn build<F>(
    element: &Map<String, Value>,
    text_color: &Value,
    measure: &mut F,
) -> Result<NodeBody, String>
where
    F: FnMut(&str, f64) -> Result<LineMetrics, String>,
{
    let input = element
        .get("text")
        .and_then(Value::as_str)
        .ok_or("latex needs text")?;
    if input.is_empty() || input.len() > MAX_INPUT_BYTES {
        return Err("latex input must contain 1..=4096 bytes".into());
    }
    let size = match element.get("size") {
        Some(value) => value.as_f64().ok_or("latex size must be a number")?,
        None => 32.0,
    };
    if !size.is_finite() || !(1.0..=512.0).contains(&size) {
        return Err("latex size must be finite and between 1 and 512".into());
    }
    let mut parser = Parser::new(input);
    let expression = parser.sequence(0, false)?;
    let mut result = layout(&expression, size, measure)?;
    if result.draws.len() > MAX_NODES {
        return Err("latex output exceeds the element budget".into());
    }
    let padding = 2.0;
    let width = (result.width + padding * 2.0).ceil();
    let height = (result.bottom - result.top + padding * 2.0).ceil();
    if !width.is_finite()
        || !height.is_finite()
        || width <= 0.0
        || height <= 0.0
        || width > MAX_SIDE
        || height > MAX_SIDE
        || width * height > MAX_SURFACE_PIXELS
    {
        return Err("latex layout exceeds the canvas budget".into());
    }
    result.shift(padding, padding - result.top);
    let mut elements = Vec::with_capacity(result.draws.len());
    for (index, draw) in result.draws.into_iter().enumerate() {
        let id = format!("latex-{index}");
        let node = match draw {
            Draw::Text {
                x,
                y,
                size,
                width,
                value,
            } => json!({
                "id":id, "kind":"text", "text":value, "x":x, "y":y,
                "size":size, "max_width":(width + size + 2.0).ceil(), "color":text_color
            }),
            Draw::Rect {
                x,
                y,
                width,
                height,
            } => json!({
                "id":id, "kind":"rect", "x":x, "y":y,
                "width":width, "height":height, "color":text_color
            }),
        };
        elements.push(node);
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

    fn measure(text: &str, size: f64) -> Result<LineMetrics, String> {
        // Analytic metrics make placement assertions independent of font installation.
        Ok(LineMetrics {
            left: 0.0,
            top: 0.0,
            right: text.chars().count() as f64 * size * 0.6,
            bottom: size * 1.25,
            baseline: size * 0.8,
        })
    }

    fn example(text: &str) -> Result<NodeBody, String> {
        let element = json!({"kind":"latex","text":text,"size":40});
        build(element.as_object().unwrap(), &json!("#fff"), &mut measure)
    }

    #[test]
    fn fraction_has_centered_numerator_rule_and_denominator() {
        let body = example(r"\frac{a}{bc}").unwrap();
        assert_eq!(body.elements.len(), 4);
        let num = &body.elements[0];
        let rule = &body.elements[1];
        let den1 = &body.elements[2];
        assert_eq!(rule["kind"], "rect");
        assert!(num["y"].as_f64().unwrap() < rule["y"].as_f64().unwrap());
        assert!(den1["y"].as_f64().unwrap() > rule["y"].as_f64().unwrap());
        assert!(num["x"].as_f64().unwrap() > den1["x"].as_f64().unwrap());
    }

    #[test]
    fn scripts_and_root_use_distinct_positions_and_real_measurements() {
        let body = example(r"x_2^3+\sqrt{\alpha}").unwrap();
        let texts: Vec<_> = body
            .elements
            .iter()
            .filter(|x| x["kind"] == "text")
            .collect();
        assert_eq!(
            texts
                .iter()
                .map(|x| x["text"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["x", "3", "2", "+", "√", "α"]
        );
        assert!(texts[1]["y"].as_f64().unwrap() < texts[0]["y"].as_f64().unwrap());
        assert!(texts[2]["y"].as_f64().unwrap() > texts[0]["y"].as_f64().unwrap());
        assert_eq!(
            body.elements.iter().filter(|x| x["kind"] == "rect").count(),
            1
        );
        assert!(body.width > 0 && body.height > 0);
    }

    #[test]
    fn contextual_scripts_and_combining_marks_fail_closed() {
        for input in ["سلام", "שלום", "a\u{301}", "क्", "👩‍💻"] {
            let error = example(input)
                .err()
                .expect("unshapable expression must fail");
            assert!(error.contains("unsupported shaping"), "{input}: {error}");
        }
        assert!(example(r"değişken+λ+\frac{α}{β}").is_ok());
    }

    #[test]
    fn measured_baselines_and_negative_bearings_are_preserved() {
        let element = json!({"kind":"latex","text":"ab","size":40});
        let mut metrics = |text: &str, _size: f64| {
            Ok(if text == "a" {
                LineMetrics {
                    left: -3.0,
                    top: -2.0,
                    right: 12.0,
                    bottom: 25.0,
                    baseline: 18.0,
                }
            } else {
                LineMetrics {
                    left: 1.0,
                    top: 4.0,
                    right: 20.0,
                    bottom: 30.0,
                    baseline: 22.0,
                }
            })
        };
        let body = build(
            element.as_object().unwrap(),
            &json!("#ffffff"),
            &mut metrics,
        )
        .unwrap();
        let first = &body.elements[0];
        let second = &body.elements[1];
        let first_baseline = first["y"].as_f64().unwrap() + 18.0;
        let second_baseline = second["y"].as_f64().unwrap() + 22.0;
        assert!((first_baseline - second_baseline).abs() < 1e-12);
        assert!(first["x"].as_f64().unwrap() - 3.0 >= 0.0);
        assert!(second["x"].as_f64().unwrap() + 20.0 <= f64::from(body.width));
        assert!(first["y"].as_f64().unwrap() - 2.0 >= 0.0);
        assert!(second["y"].as_f64().unwrap() + 30.0 <= f64::from(body.height));
    }

    #[test]
    fn malformed_and_unsupported_expressions_fail_closed() {
        for input in [
            "",
            "{}",
            "^2",
            "x^^2",
            "x_1_2",
            r"\frac{a}",
            r"\sqrt[]",
            r"\begin{x}",
            "a}",
            "$x$",
        ] {
            assert!(example(input).is_err(), "{input:?}");
        }
        assert!(
            example(&format!(
                "{}a{}",
                "{".repeat(MAX_DEPTH + 2),
                "}".repeat(MAX_DEPTH + 2)
            ))
            .is_err()
        );
        assert!(example(&"x".repeat(MAX_NODES + 1)).is_err());
    }
}
