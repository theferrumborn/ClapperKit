//! Static, non-executing parser for an intentionally limited GSAP subset.
//!
//! Accepted statements are `const|let|var NAME = gsap.timeline({paused:true});`
//! (optionally with `defaults:{duration:NUMBER,ease:'...'}`), literal
//! `NAME.to|from|fromTo|set(TARGET, {...}, POSITION)` and `NAME.addLabel` calls,
//! `window.__timelines = window.__timelines || {};`, and exactly one
//! `window.__timelines['COMPOSITION'] = NAME;` (or `.COMPOSITION`). Calls may be
//! chained on the constructor or on the timeline variable. TARGET is `'#id'`,
//! a `'#a, #b'` list, one `'.class'` selector or an array of `'#id'` strings.
//! Tween options are `duration`, `ease`, `immediateRender:false`, `stagger`
//! (seconds or `{each, from:'start'|'end'}`), `repeat` and `yoyo`; omitted
//! duration and ease use GSAP's documented defaults (0.5s, `power1.out`).
//! Unknown syntax and properties are rejected. ASCII source may use bounded
//! JavaScript string escapes and quoted property keys.
//! Parsing does not establish GSAP equivalence: callers must separately handle
//! immediate rendering, overlapping tweens, clocks and exact frame boundaries.
//! Positions are seconds, `+=N`/`-=N` (timeline end), `<`/`>` with an optional
//! signed offset (start/end of the preceding tween) or declared labels.

use std::collections::BTreeMap;

const MAX_SCRIPT_BYTES: usize = 128 * 1024;
const MAX_TOKENS: usize = 16_384;
const MAX_TWEENS: usize = 1024;
const MAX_ATOM_BYTES: usize = 256;
const MAX_TARGETS: usize = 256;
/// Upper bound for unrolled `repeat` cycles per tween.
pub const MAX_REPEAT: u32 = 64;

#[derive(Debug, Clone, PartialEq)]
pub struct GsapTimeline {
    pub composition_id: String,
    pub tweens: Vec<GsapTween>,
    /// Labels retain declaration order relative to tween insertion.
    pub labels: Vec<GsapLabel>,
    pub groups: Vec<GsapGroup>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GsapGroup {
    pub first: usize,
    pub end: usize,
    pub scope: usize,
    pub parent_scope: usize,
    pub position_seconds: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GsapLabel {
    pub name: String,
    pub position_seconds: Option<String>,
    pub before_tween: usize,
    pub scope: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GsapMethod {
    To,
    From,
    FromTo,
    Set,
}

/// Element IDs without `#`; only array literals carry their own target order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GsapTargets {
    /// One `#id` or an array of them, in authored order.
    Ids(Vec<String>),
    /// A `'#a, #b'` selector list, which GSAP resolves in document order.
    DocumentOrderIds(Vec<String>),
    /// One `.class` selector, resolved in document order.
    Class(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GsapStagger {
    pub each_seconds: String,
    /// `from:'end'` delays the last target least.
    pub from_end: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GsapTween {
    pub method: GsapMethod,
    pub targets: GsapTargets,
    /// Values of `from` and `fromTo`; empty for `to` and `set`.
    pub from: BTreeMap<String, String>,
    /// Values of `to`, `fromTo` and `set`; empty for `from`.
    pub to: BTreeMap<String, String>,
    /// "0" only for `set`.
    pub duration_seconds: String,
    /// Nonnegative delay on the containing timeline's clock.
    pub delay_seconds: String,
    /// Nonnegative hold between repeated iterations.
    pub repeat_delay_seconds: String,
    pub position_seconds: Option<String>,
    pub ease: GsapEase,
    /// True when the tween's initial values are not rendered eagerly.
    pub deferred_start: bool,
    pub stagger: Option<GsapStagger>,
    pub repeat: u32,
    pub yoyo: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GsapCurve {
    Linear,
    Power1,
    Power2,
    Power3,
    Power4,
    Sine,
    Circ,
    Expo,
    Steps(u32),
    Back(f64),
    Elastic,
    Bounce,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GsapMode {
    In,
    Out,
    InOut,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GsapEase {
    pub curve: GsapCurve,
    pub mode: GsapMode,
}

impl GsapEase {
    /// GSAP's documented default ease.
    pub const DEFAULT: Self = Self {
        curve: GsapCurve::Power1,
        mode: GsapMode::Out,
    };

    fn parse(value: &str) -> Option<Self> {
        let (name, args) = match value.split_once('(') {
            Some((name, rest)) => (name, Some(rest.strip_suffix(')')?)),
            None => (value, None),
        };
        let (family, mode) = match name.split_once('.') {
            Some((family, "in")) => (family, GsapMode::In),
            Some((family, "out")) => (family, GsapMode::Out),
            Some((family, "inOut")) => (family, GsapMode::InOut),
            Some(_) => return None,
            None => (name, GsapMode::Out),
        };
        let curve = match family {
            "none" | "linear" if family == name => GsapCurve::Linear,
            "power0" => GsapCurve::Linear,
            "power1" | "quad" => GsapCurve::Power1,
            "power2" | "cubic" => GsapCurve::Power2,
            "power3" | "quart" => GsapCurve::Power3,
            "power4" | "quint" | "strong" => GsapCurve::Power4,
            "sine" => GsapCurve::Sine,
            "circ" => GsapCurve::Circ,
            "expo" => GsapCurve::Expo,
            "steps" if family == name => {
                let raw = args?;
                if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                let count = raw
                    .parse::<u32>()
                    .ok()
                    .filter(|count| (1..=4096).contains(count))?;
                GsapCurve::Steps(count)
            }
            "back" => GsapCurve::Back(match args {
                None => 1.70158,
                Some(raw) if valid_unsigned_decimal(raw) => {
                    raw.parse().ok().filter(|value: &f64| value.is_finite())?
                }
                Some(_) => return None,
            }),
            "elastic"
                if args.is_none_or(|raw| {
                    mode != GsapMode::InOut
                        && matches!(raw.replace(' ', "").as_str(), "1,0.3" | "1,.3")
                }) =>
            {
                GsapCurve::Elastic
            }
            "bounce" => GsapCurve::Bounce,
            _ => return None,
        };
        if args.is_some()
            && !matches!(
                curve,
                GsapCurve::Back(_) | GsapCurve::Elastic | GsapCurve::Steps(_)
            )
        {
            return None;
        }
        Some(Self { curve, mode })
    }

    /// GSAP's eased ratio at linear progress `p`, following its in/out/inOut construction.
    pub fn ratio(self, p: f64) -> f64 {
        if p.is_nan() || p <= 0.0 {
            return 0.0;
        }
        if p >= 1.0 {
            return 1.0;
        }
        // The native curves are GSAP's own out forms; avoid a needless double reflection.
        match (self.curve, self.mode) {
            (GsapCurve::Elastic, GsapMode::Out) => return rve_scene::Easing::Elastic.evaluate(p),
            // The in-out curve uses a different oscillation period from the in and out forms.
            (GsapCurve::Elastic, GsapMode::InOut) => {
                let phase = (20.0 * p - 11.125) * (2.0 * std::f64::consts::PI / 4.5);
                return if p < 0.5 {
                    -0.5 * 2.0_f64.powf(20.0 * p - 10.0) * phase.sin()
                } else {
                    0.5 * 2.0_f64.powf(-20.0 * p + 10.0) * phase.sin() + 1.0
                };
            }
            // GSAP steps quantizes against count + 1, including a plateau at one.
            (GsapCurve::Steps(count), _) => {
                return ((p * f64::from(count + 1)).floor() / f64::from(count)).min(1.0);
            }
            (GsapCurve::Bounce, GsapMode::Out) => return rve_scene::Easing::Bounce.evaluate(p),
            _ => {}
        }
        let ease_in = |p: f64| match self.curve {
            GsapCurve::Linear => p,
            GsapCurve::Power1 => p * p,
            GsapCurve::Power2 => p * p * p,
            GsapCurve::Power3 => p.powi(4),
            GsapCurve::Power4 => p.powi(5),
            GsapCurve::Sine => 1.0 - (p * std::f64::consts::FRAC_PI_2).cos(),
            GsapCurve::Circ => 1.0 - (1.0 - p * p).sqrt(),
            // This expression reproduces the registered GSAP 3.15 expo curve's sampled values.
            GsapCurve::Expo => p * 2.0_f64.powf(10.0 * (p - 1.0)) + p.powi(6) * (1.0 - p),
            GsapCurve::Steps(_) => unreachable!("step easing returns before mode interpolation"),
            GsapCurve::Back(overshoot) => p * p * ((overshoot + 1.0) * p - overshoot),
            GsapCurve::Elastic => 1.0 - rve_scene::Easing::Elastic.evaluate(1.0 - p),
            GsapCurve::Bounce => 1.0 - rve_scene::Easing::Bounce.evaluate(1.0 - p),
        };
        match self.mode {
            GsapMode::In => ease_in(p),
            GsapMode::Out => 1.0 - ease_in(1.0 - p),
            GsapMode::InOut if p < 0.5 => ease_in(p * 2.0) / 2.0,
            GsapMode::InOut => 1.0 - ease_in((1.0 - p) * 2.0) / 2.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Ident(String),
    Number(String),
    String(String),
    Punct(char),
    Or,
}

/// Parse a complete script, refusing unknown statements rather than skipping them.
pub fn parse(input: &str) -> Result<GsapTimeline, String> {
    let tokens = lex(input)?;
    let mut parser = Parser {
        tokens,
        cursor: 0,
        default_duration: None,
        default_ease: None,
        constants: BTreeMap::new(),
        children: BTreeMap::new(),
        groups: Vec::new(),
        scope: 0,
        next_scope: 1,
        declarations: std::collections::BTreeSet::new(),
    };
    let mut initialized = false;
    if parser.peek() == Some(&Token::Ident("window".to_owned()))
        && parser.tokens.get(parser.cursor + 3) == Some(&Token::Punct('='))
    {
        // OpenDesign scaffolds commonly initialize the registry before declaring the timeline.
        parser.ident("window")?;
        parser.punct('.')?;
        parser.ident("__timelines")?;
        parser.punct('=')?;
        parser.ident("window")?;
        parser.punct('.')?;
        parser.ident("__timelines")?;
        parser.expect(Token::Or)?;
        parser.punct('{')?;
        parser.punct('}')?;
        parser.punct(';')?;
        initialized = true;
    }
    if parser.peek() == Some(&Token::Ident("window".to_owned())) {
        // Direct registry assignment can carry chained literal tweens without executing JavaScript.
        parser.ident("window")?;
        parser.punct('.')?;
        parser.ident("__timelines")?;
        let composition_id = parser.registry_key()?;
        parser.punct('=')?;
        parser.timeline_constructor(true)?;
        let mut tweens = Vec::new();
        let mut labels = Vec::new();
        parser.tween_chain(&mut tweens, &mut labels, false)?;
        parser.punct(';')?;
        if parser.peek().is_some() {
            return Err("unsupported statement after direct timeline assignment".into());
        }
        return Ok(GsapTimeline {
            composition_id,
            tweens,
            labels,
            groups: parser.groups,
        });
    }
    // Literal constants may appear before the root timeline declaration.
    while parser.peek() == Some(&Token::Ident("const".to_owned()))
        && matches!(parser.tokens.get(parser.cursor + 3), Some(Token::Number(_)))
    {
        parser.ident("const")?;
        let constant = parser.take_ident()?;
        if !valid_label(&constant) || matches!(constant.as_str(), "window" | "gsap") {
            return Err("invalid GSAP numeric constant name".into());
        }
        parser.punct('=')?;
        let value = parser.nonnegative_seconds("constant")?;
        parser.punct(';')?;
        if !parser.declarations.insert(constant.clone()) {
            return Err("duplicate GSAP numeric constant".into());
        }
        parser.constants.insert(constant, value);
    }
    match parser.take() {
        Some(Token::Ident(keyword)) if matches!(keyword.as_str(), "const" | "let" | "var") => {}
        _ => return Err("expected const, let or var timeline declaration".into()),
    }
    let name = parser.take_ident()?;
    if parser.constants.contains_key(&name) {
        return Err("GSAP timeline variable duplicates a numeric constant".into());
    }
    parser.declarations.insert(name.clone());
    // These names either are JavaScript keywords or shadow globals used by this grammar.
    if matches!(
        name.as_str(),
        "gsap"
            | "window"
            | "await"
            | "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "enum"
            | "export"
            | "extends"
            | "false"
            | "finally"
            | "for"
            | "function"
            | "if"
            | "import"
            | "in"
            | "instanceof"
            | "let"
            | "new"
            | "null"
            | "return"
            | "super"
            | "switch"
            | "this"
            | "throw"
            | "true"
            | "try"
            | "typeof"
            | "var"
            | "void"
            | "while"
            | "with"
            | "yield"
            | "implements"
            | "interface"
            | "package"
            | "private"
            | "protected"
            | "public"
            | "static"
    ) {
        return Err("invalid or reserved GSAP timeline variable".into());
    }
    parser.punct('=')?;
    parser.timeline_constructor(true)?;
    let mut tweens = Vec::new();
    let mut labels = Vec::new();
    // The constructor and each fromTo call return the same timeline in this subset.
    parser.tween_chain(&mut tweens, &mut labels, false)?;
    parser.punct(';')?;
    let mut composition_id = None;
    while parser.peek().is_some() {
        if parser.peek() == Some(&Token::Ident("const".to_owned())) {
            parser.ident("const")?;
            let constant = parser.take_ident()?;
            if !valid_label(&constant)
                || matches!(constant.as_str(), "window" | "gsap")
                || parser.declarations.len() >= MAX_TWEENS
                || !parser.declarations.insert(constant.clone())
            {
                return Err("invalid or duplicate GSAP declaration".into());
            }
            parser.punct('=')?;
            if parser.peek() == Some(&Token::Ident("gsap".to_owned())) {
                let previous_duration = parser.default_duration.take();
                let previous_ease = parser.default_ease.take();
                let previous_scope = parser.scope;
                let scope = parser.next_scope;
                parser.next_scope = parser
                    .next_scope
                    .checked_add(1)
                    .ok_or("GSAP scope overflow")?;
                parser.scope = scope;
                let previous_groups = std::mem::take(&mut parser.groups);
                parser.timeline_constructor(false)?;
                let mut children = Vec::new();
                let mut child_labels = Vec::new();
                parser.tween_chain(&mut children, &mut child_labels, false)?;
                parser.punct(';')?;
                let child = ChildTimeline {
                    tweens: children,
                    labels: child_labels,
                    groups: std::mem::take(&mut parser.groups),
                    scope,
                    default_duration: parser.default_duration.take(),
                    default_ease: parser.default_ease.take(),
                };
                parser.children.insert(constant, child);
                parser.groups = previous_groups;
                parser.scope = previous_scope;
                parser.default_duration = previous_duration;
                parser.default_ease = previous_ease;
            } else {
                let value = parser.nonnegative_seconds("constant")?;
                parser.punct(';')?;
                parser.constants.insert(constant, value);
            }
        } else if parser.peek() == Some(&Token::Ident(name.clone())) {
            parser.ident(&name)?;
            parser.tween_chain(&mut tweens, &mut labels, true)?;
            parser.punct(';')?;
        } else if let Some(Token::Ident(child_name)) = parser.peek().cloned()
            && parser.children.contains_key(&child_name)
        {
            parser.ident(&child_name)?;
            let mut child = parser
                .children
                .remove(&child_name)
                .ok_or("missing GSAP child")?;
            let previous_duration =
                std::mem::replace(&mut parser.default_duration, child.default_duration.take());
            let previous_ease =
                std::mem::replace(&mut parser.default_ease, child.default_ease.take());
            let previous_scope = std::mem::replace(&mut parser.scope, child.scope);
            let previous_groups =
                std::mem::replace(&mut parser.groups, std::mem::take(&mut child.groups));
            parser.tween_chain(&mut child.tweens, &mut child.labels, true)?;
            parser.punct(';')?;
            child.groups = std::mem::replace(&mut parser.groups, previous_groups);
            child.default_duration = parser.default_duration.take();
            child.default_ease = parser.default_ease.take();
            parser.scope = previous_scope;
            parser.children.insert(child_name, child);
            parser.default_duration = previous_duration;
            parser.default_ease = previous_ease;
        } else {
            parser.ident("window")?;
            parser.punct('.')?;
            parser.ident("__timelines")?;
            if parser.peek() == Some(&Token::Punct('=')) {
                if initialized || composition_id.is_some() {
                    return Err("timeline registry initialization must appear at most once before registration".into());
                }
                parser.punct('=')?;
                parser.ident("window")?;
                parser.punct('.')?;
                parser.ident("__timelines")?;
                parser.expect(Token::Or)?;
                parser.punct('{')?;
                parser.punct('}')?;
                parser.punct(';')?;
                initialized = true;
            } else {
                if composition_id.is_some() {
                    return Err("multiple timeline registrations are unsupported".into());
                }
                let id = parser.registry_key()?;
                parser.punct('=')?;
                parser.ident(&name)?;
                parser.punct(';')?;
                composition_id = Some(id);
            }
        }
    }
    // An unattached live child runs independently in GSAP, so importing only its parent would lose motion.
    if !parser.children.is_empty() {
        return Err("GSAP child timelines must be attached exactly once".into());
    }
    Ok(GsapTimeline {
        composition_id: composition_id.ok_or("missing timeline registration")?,
        tweens,
        labels,
        groups: parser.groups,
    })
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ATOM_BYTES
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn valid_selector_id(id: &str) -> bool {
    // HTML IDs may start with digits, but an unescaped CSS selector cannot.
    if !valid_id(id) {
        return false;
    }
    let bytes = id.as_bytes();
    bytes[0].is_ascii_alphabetic()
        || bytes[0] == b'_'
        || (bytes[0] == b'-'
            && bytes
                .get(1)
                .is_some_and(|b| b.is_ascii_alphabetic() || matches!(*b, b'_' | b'-')))
}

struct Parser {
    tokens: Vec<Token>,
    cursor: usize,
    default_duration: Option<String>,
    default_ease: Option<GsapEase>,
    constants: BTreeMap<String, String>,
    children: BTreeMap<String, ChildTimeline>,
    groups: Vec<GsapGroup>,
    scope: usize,
    next_scope: usize,
    declarations: std::collections::BTreeSet<String>,
}

struct ChildTimeline {
    tweens: Vec<GsapTween>,
    labels: Vec<GsapLabel>,
    groups: Vec<GsapGroup>,
    scope: usize,
    default_duration: Option<String>,
    default_ease: Option<GsapEase>,
}

#[derive(Default)]
struct Vars {
    properties: BTreeMap<String, String>,
    duration: Option<String>,
    delay: Option<String>,
    repeat_delay: Option<String>,
    ease: Option<GsapEase>,
    deferred: bool,
    stagger: Option<GsapStagger>,
    repeat: Option<u32>,
    yoyo: Option<bool>,
}

impl Parser {
    /// `gsap.timeline({paused:true[, defaults:{duration, ease}]})`.
    fn timeline_constructor(&mut self, require_paused: bool) -> Result<(), String> {
        self.ident("gsap")?;
        self.punct('.')?;
        self.ident("timeline")?;
        self.punct('(')?;
        if !require_paused && self.peek() == Some(&Token::Punct(')')) {
            return self.punct(')');
        }
        self.punct('{')?;
        let mut paused = None;
        while self.peek() != Some(&Token::Punct('}')) {
            match self.property_name()?.as_str() {
                "paused" if paused.is_none() => {
                    self.punct(':')?;
                    paused = Some(self.boolean()?);
                }
                "defaults" if self.default_duration.is_none() && self.default_ease.is_none() => {
                    self.punct(':')?;
                    let vars = self.object(true)?;
                    if !vars.properties.is_empty()
                        || vars.deferred
                        || vars.stagger.is_some()
                        || vars.repeat.is_some()
                        || vars.delay.is_some()
                        || vars.repeat_delay.is_some()
                        || vars.yoyo.is_some()
                    {
                        return Err("GSAP timeline defaults support only duration and ease".into());
                    }
                    self.default_duration = vars.duration;
                    self.default_ease = vars.ease;
                }
                other => {
                    return Err(format!(
                        "unsupported or duplicate GSAP timeline option {other}"
                    ));
                }
            }
            if self.peek() == Some(&Token::Punct(',')) {
                self.punct(',')?;
            } else if self.peek() != Some(&Token::Punct('}')) {
                return Err("expected comma in GSAP object".into());
            }
        }
        if require_paused && paused != Some(true) {
            return Err("GSAP timeline must be created with paused:true".into());
        }
        if !require_paused && paused == Some(true) {
            return Err("paused GSAP child timelines are unsupported".into());
        }
        self.punct('}')?;
        self.punct(')')
    }
    /// The composition key after `window.__timelines`: `['id']` or `.id`.
    fn registry_key(&mut self) -> Result<String, String> {
        let id = if self.peek() == Some(&Token::Punct('.')) {
            self.punct('.')?;
            self.take_ident()?
        } else {
            self.punct('[')?;
            let id = self.take_string()?;
            self.punct(']')?;
            id
        };
        if !valid_id(&id) {
            return Err("invalid composition ID".into());
        }
        Ok(id)
    }
    fn targets(&mut self) -> Result<GsapTargets, String> {
        const UNSUPPORTED: &str =
            "GSAP target must be '#id', a '#a, #b' list, one '.class' or an array of '#id' strings";
        let id = |selector: &str| {
            selector
                .trim()
                .strip_prefix('#')
                .filter(|id| valid_selector_id(id))
                .map(str::to_owned)
                .ok_or(UNSUPPORTED)
        };
        let unique = |ids: &[String]| {
            ids.iter()
                .enumerate()
                .all(|(index, id)| !ids[..index].contains(id))
        };
        if self.peek() == Some(&Token::Punct('[')) {
            self.punct('[')?;
            let mut ids = Vec::new();
            while self.peek() != Some(&Token::Punct(']')) {
                if ids.len() >= MAX_TARGETS {
                    return Err("GSAP target limit exceeded".into());
                }
                ids.push(id(&self.take_string()?)?);
                if self.peek() == Some(&Token::Punct(',')) {
                    self.punct(',')?;
                } else if self.peek() != Some(&Token::Punct(']')) {
                    return Err("expected comma in GSAP target array".into());
                }
            }
            self.punct(']')?;
            if ids.is_empty() || !unique(&ids) {
                return Err("GSAP target array must name distinct elements".into());
            }
            return Ok(GsapTargets::Ids(ids));
        }
        let selector = self.take_string()?;
        if let Some(class) = selector.trim().strip_prefix('.') {
            if !valid_selector_id(class) {
                return Err(UNSUPPORTED.into());
            }
            return Ok(GsapTargets::Class(class.to_owned()));
        }
        let ids = selector.split(',').map(id).collect::<Result<Vec<_>, _>>()?;
        if ids.len() > MAX_TARGETS || !unique(&ids) {
            return Err("GSAP selector list must name a bounded set of distinct elements".into());
        }
        Ok(if ids.len() == 1 {
            GsapTargets::Ids(ids)
        } else {
            GsapTargets::DocumentOrderIds(ids)
        })
    }
    fn tween_chain(
        &mut self,
        tweens: &mut Vec<GsapTween>,
        labels: &mut Vec<GsapLabel>,
        required: bool,
    ) -> Result<(), String> {
        if required && self.peek() != Some(&Token::Punct('.')) {
            return Err("timeline statement requires a tween or label call".into());
        }
        while self.peek() == Some(&Token::Punct('.')) {
            if tweens.len() >= MAX_TWEENS {
                return Err("GSAP tween limit exceeded".into());
            }
            self.punct('.')?;
            let method = self.take_ident()?;
            if method == "add" {
                self.punct('(')?;
                let child_name = self.take_ident()?;
                let position_seconds = self.position()?;
                self.punct(')')?;
                let child = self
                    .children
                    .remove(&child_name)
                    .ok_or("GSAP add requires a previously declared unused child timeline")?;
                if child.tweens.is_empty() {
                    return Err("GSAP child timeline must contain tweens".into());
                }
                let first = tweens.len();
                if first + child.tweens.len() > MAX_TWEENS
                    || labels.len() + child.labels.len() > MAX_TWEENS
                {
                    return Err("GSAP tween limit exceeded".into());
                }
                tweens.extend(child.tweens);
                labels.extend(child.labels.into_iter().map(|mut label| {
                    label.before_tween += first;
                    label
                }));
                self.groups.push(GsapGroup {
                    first,
                    end: tweens.len(),
                    scope: child.scope,
                    parent_scope: self.scope,
                    position_seconds,
                });
                self.groups
                    .extend(child.groups.into_iter().map(|mut group| {
                        group.first += first;
                        group.end += first;
                        group
                    }));
                continue;
            }
            if method == "addLabel" {
                if labels.len() >= MAX_TWEENS {
                    return Err("GSAP label limit exceeded".into());
                }
                self.punct('(')?;
                let name = self.take_string()?;
                if !valid_label(&name) {
                    return Err("unsupported GSAP label name".into());
                }
                if labels
                    .iter()
                    .any(|label| label.name == name && label.scope == self.scope)
                {
                    return Err("duplicate GSAP label".into());
                }
                let position_seconds = self.position()?;
                self.punct(')')?;
                labels.push(GsapLabel {
                    name,
                    position_seconds,
                    before_tween: tweens.len(),
                    scope: self.scope,
                });
                continue;
            }
            let method = match method.as_str() {
                "to" => GsapMethod::To,
                "from" => GsapMethod::From,
                "fromTo" => GsapMethod::FromTo,
                "set" => GsapMethod::Set,
                other => {
                    return Err(format!(
                        "unsupported GSAP timeline method {other}; only to, from, fromTo, set and addLabel are supported"
                    ));
                }
            };
            self.punct('(')?;
            let targets = self.targets()?;
            self.punct(',')?;
            let from = if method == GsapMethod::FromTo {
                let vars = self.object(false)?;
                self.punct(',')?;
                vars.properties
            } else {
                BTreeMap::new()
            };
            // `set` is a zero-duration assignment: tween options have no exact meaning there.
            let vars = self.object(method != GsapMethod::Set)?;
            if vars.properties.is_empty()
                || (method == GsapMethod::FromTo
                    && (from.is_empty() || from.keys().ne(vars.properties.keys())))
            {
                return Err("GSAP from/to property sets must match and be nonempty".into());
            }
            let duration_seconds = if method == GsapMethod::Set {
                "0".to_owned()
            } else {
                let duration = vars
                    .duration
                    .or_else(|| self.default_duration.clone())
                    .unwrap_or_else(|| "0.5".to_owned());
                if duration
                    .parse::<f64>()
                    .map_err(|_| "invalid GSAP duration")?
                    <= 0.0
                {
                    return Err("GSAP duration must be positive".into());
                }
                duration
            };
            let ease = vars.ease.or(self.default_ease).unwrap_or(GsapEase::DEFAULT);
            let position_seconds = self.position()?;
            self.punct(')')?;
            // GSAP `to` is deferred by default; `from`/`fromTo` need explicit immediateRender:false.
            let deferred_start = method == GsapMethod::To || vars.deferred;
            let (from, to) = if method == GsapMethod::From {
                (vars.properties, BTreeMap::new())
            } else {
                (from, vars.properties)
            };
            tweens.push(GsapTween {
                method,
                targets,
                from,
                to,
                duration_seconds,
                delay_seconds: vars.delay.unwrap_or_else(|| "0".to_owned()),
                repeat_delay_seconds: vars.repeat_delay.unwrap_or_else(|| "0".to_owned()),
                position_seconds,
                ease,
                deferred_start,
                stagger: vars.stagger,
                repeat: vars.repeat.unwrap_or(0),
                yoyo: vars.yoyo.unwrap_or(false),
            });
        }
        Ok(())
    }
    fn position(&mut self) -> Result<Option<String>, String> {
        if self.peek() != Some(&Token::Punct(',')) {
            return Ok(None);
        }
        self.punct(',')?;
        let value = match self.take() {
            Some(Token::Number(number)) => {
                if number.parse::<f64>().map_err(|_| "invalid GSAP position")? < 0.0 {
                    return Err("GSAP position must be nonnegative".into());
                }
                number
            }
            Some(Token::String(value)) if valid_position_string(&value) => value,
            Some(Token::Ident(name)) => {
                let base = self
                    .constants
                    .get(&name)
                    .cloned()
                    .ok_or("unknown GSAP numeric constant")?;
                if self.peek() == Some(&Token::Punct('+')) {
                    self.punct('+')?;
                    let addition = self.nonnegative_seconds("constant position offset")?;
                    format!("@sum:{base}:{addition}")
                } else {
                    base
                }
            }
            _ => return Err("unsupported GSAP position".into()),
        };
        Ok(Some(value))
    }
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.cursor)
    }
    fn take(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.cursor).cloned();
        if token.is_some() {
            self.cursor += 1;
        }
        token
    }
    fn expect(&mut self, expected: Token) -> Result<(), String> {
        if self.take() != Some(expected.clone()) {
            return Err(format!(
                "unsupported GSAP syntax at token {}: expected {expected:?}",
                self.cursor
            ));
        }
        Ok(())
    }
    fn ident(&mut self, value: &str) -> Result<(), String> {
        self.expect(Token::Ident(value.to_owned()))
    }
    fn punct(&mut self, value: char) -> Result<(), String> {
        self.expect(Token::Punct(value))
    }
    fn take_ident(&mut self) -> Result<String, String> {
        match self.take() {
            Some(Token::Ident(value)) => Ok(value),
            _ => Err("expected identifier".into()),
        }
    }
    fn take_string(&mut self) -> Result<String, String> {
        match self.take() {
            Some(Token::String(value)) => Ok(value),
            _ => Err("expected literal string".into()),
        }
    }
    fn property_name(&mut self) -> Result<String, String> {
        match self.take() {
            Some(Token::Ident(value) | Token::String(value)) => Ok(value),
            _ => Err("expected a literal property name".into()),
        }
    }
    fn take_number(&mut self) -> Result<String, String> {
        match self.take() {
            Some(Token::Number(value)) => Ok(value),
            _ => Err("expected finite numeric literal".into()),
        }
    }
    fn boolean(&mut self) -> Result<bool, String> {
        match self.take_ident()?.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err("expected true or false".into()),
        }
    }
    fn nonnegative_seconds(&mut self, what: &str) -> Result<String, String> {
        let value = self.take_number()?;
        if value.starts_with('-') {
            return Err(format!("negative GSAP {what} is unsupported"));
        }
        Ok(value)
    }
    fn stagger(&mut self) -> Result<GsapStagger, String> {
        if self.peek() != Some(&Token::Punct('{')) {
            return Ok(GsapStagger {
                each_seconds: self.nonnegative_seconds("stagger")?,
                from_end: false,
            });
        }
        self.punct('{')?;
        let (mut each, mut from) = (None, None);
        while self.peek() != Some(&Token::Punct('}')) {
            let key = self.property_name()?;
            self.punct(':')?;
            match key.as_str() {
                "each" if each.is_none() => each = Some(self.nonnegative_seconds("stagger")?),
                "from" if from.is_none() => {
                    from = Some(match self.take_string()?.as_str() {
                        "start" => false,
                        "end" => true,
                        other => {
                            return Err(format!(
                                "unsupported GSAP stagger from {other}; only start and end are supported"
                            ));
                        }
                    })
                }
                other => {
                    return Err(format!(
                        "unsupported or duplicate GSAP stagger option {other}"
                    ));
                }
            }
            if self.peek() == Some(&Token::Punct(',')) {
                self.punct(',')?;
            } else if self.peek() != Some(&Token::Punct('}')) {
                return Err("expected comma in GSAP object".into());
            }
        }
        self.punct('}')?;
        Ok(GsapStagger {
            each_seconds: each.ok_or("GSAP stagger object requires each")?,
            from_end: from.unwrap_or(false),
        })
    }
    fn object(&mut self, target: bool) -> Result<Vars, String> {
        let mut vars = Vars::default();
        self.punct('{')?;
        while self.peek() != Some(&Token::Punct('}')) {
            let key = self.property_name()?;
            self.punct(':')?;
            match key.as_str() {
                "duration" if target => {
                    if vars.duration.is_some() {
                        return Err("duplicate duration".into());
                    }
                    vars.duration = Some(self.take_number()?);
                }
                "delay" if target => {
                    if vars.delay.is_some() {
                        return Err("duplicate GSAP delay".into());
                    }
                    vars.delay = Some(self.nonnegative_seconds("delay")?);
                }
                "repeatDelay" if target => {
                    if vars.repeat_delay.is_some() {
                        return Err("duplicate GSAP repeatDelay".into());
                    }
                    vars.repeat_delay = Some(self.nonnegative_seconds("repeatDelay")?);
                }
                "ease" if target => {
                    if vars.ease.is_some() {
                        return Err("duplicate GSAP ease".into());
                    }
                    let name = self.take_string()?;
                    vars.ease = Some(
                        GsapEase::parse(&name)
                            .ok_or_else(|| format!("unsupported GSAP ease {name}"))?,
                    );
                }
                "immediateRender" if target => {
                    if vars.deferred {
                        return Err("duplicate immediateRender".into());
                    }
                    self.ident("false")?;
                    vars.deferred = true;
                }
                "stagger" if target => {
                    if vars.stagger.is_some() {
                        return Err("duplicate GSAP stagger".into());
                    }
                    vars.stagger = Some(self.stagger()?);
                }
                "repeat" if target => {
                    if vars.repeat.is_some() {
                        return Err("duplicate GSAP repeat".into());
                    }
                    let raw = self.take_number()?;
                    // Infinite (-1) and fractional repeats have no bounded keyframe form.
                    vars.repeat = Some(
                        raw.parse::<u32>()
                            .ok()
                            .filter(|count| *count <= MAX_REPEAT)
                            .ok_or_else(|| {
                                format!("GSAP repeat must be an integer from 0 to {MAX_REPEAT}")
                            })?,
                    );
                }
                "yoyo" if target => {
                    if vars.yoyo.is_some() {
                        return Err("duplicate GSAP yoyo".into());
                    }
                    vars.yoyo = Some(self.boolean()?);
                }
                "x" | "y" | "opacity" | "autoAlpha" | "scaleX" | "scaleY" | "rotation" => {
                    let value = self.take_number()?;
                    // autoAlpha adds only a visibility toggle at zero, which paints like opacity 0.
                    let key = if key == "autoAlpha" {
                        "opacity".to_owned()
                    } else {
                        key
                    };
                    if vars.properties.insert(key, value).is_some() {
                        return Err("duplicate GSAP property".into());
                    }
                }
                _ => return Err(format!("unsupported GSAP property {key}")),
            }
            if self.peek() == Some(&Token::Punct(',')) {
                self.punct(',')?;
            } else if self.peek() != Some(&Token::Punct('}')) {
                return Err("expected comma in GSAP object".into());
            }
        }
        self.punct('}')?;
        Ok(vars)
    }
}

fn valid_position_string(value: &str) -> bool {
    if let Some(rest) = value.strip_prefix(['<', '>']) {
        // GSAP accepts "<", "<0.5", "<+0.5", "<+=0.5" and the "-" forms; percentages are not supported.
        let offset = rest
            .strip_prefix("+=")
            .or_else(|| rest.strip_prefix("-="))
            .or_else(|| rest.strip_prefix('+'))
            .or_else(|| rest.strip_prefix('-'))
            .unwrap_or(rest);
        return rest.is_empty() || valid_unsigned_decimal(offset);
    }
    let offset_at = value.find("+=").or_else(|| value.find("-="));
    let (name, offset) = offset_at.map_or((value, None), |index| {
        (&value[..index], Some(&value[index + 2..]))
    });
    let valid_name = name.is_empty() || valid_label(name);
    valid_name
        && match offset {
            Some(value) => valid_unsigned_decimal(value),
            None => !name.is_empty(),
        }
}

fn valid_label(name: &str) -> bool {
    valid_id(name) && (name.as_bytes()[0].is_ascii_alphabetic() || name.as_bytes()[0] == b'_')
}

fn valid_unsigned_decimal(value: &str) -> bool {
    if value.is_empty() || value.len() > 64 || !value.is_ascii() {
        return false;
    }
    let mut parts = value.split(['e', 'E']);
    let mantissa = parts.next().unwrap_or("");
    let mut digits = 0usize;
    let mut dot = false;
    for byte in mantissa.bytes() {
        match byte {
            b'0'..=b'9' => digits += 1,
            b'.' if !dot => dot = true,
            _ => return false,
        }
    }
    if digits == 0 {
        return false;
    }
    if let Some(exponent) = parts.next() {
        let unsigned = exponent
            .strip_prefix('+')
            .or_else(|| exponent.strip_prefix('-'))
            .unwrap_or(exponent);
        if unsigned.is_empty() || !unsigned.bytes().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
    }
    parts.next().is_none()
}

fn hex_escape(bytes: &[u8], at: &mut usize, digits: usize) -> Result<u32, String> {
    let end = at.checked_add(digits).ok_or("invalid GSAP string escape")?;
    let part = bytes.get(*at..end).ok_or("truncated GSAP string escape")?;
    let mut value = 0u32;
    for byte in part {
        let digit = (*byte as char)
            .to_digit(16)
            .ok_or("invalid GSAP string escape")?;
        value = value * 16 + digit;
    }
    *at = end;
    Ok(value)
}

fn unicode_escape(bytes: &[u8], at: &mut usize) -> Result<char, String> {
    let code = if bytes.get(*at) == Some(&b'{') {
        *at += 1;
        let start = *at;
        while bytes.get(*at).is_some_and(u8::is_ascii_hexdigit) {
            *at += 1;
        }
        let digits = *at - start;
        if digits == 0 || digits > 6 || bytes.get(*at) != Some(&b'}') {
            return Err("invalid GSAP Unicode escape".into());
        }
        let mut pos = start;
        let code = hex_escape(bytes, &mut pos, digits)?;
        *at += 1;
        code
    } else {
        let first = hex_escape(bytes, at, 4)?;
        if (0xd800..=0xdbff).contains(&first) {
            // JS strings use UTF-16; combine a paired surrogate before forming UTF-8.
            if !bytes
                .get(*at..)
                .is_some_and(|tail| tail.starts_with(b"\\u"))
            {
                return Err("unpaired GSAP Unicode surrogate".into());
            }
            *at += 2;
            let second = hex_escape(bytes, at, 4)?;
            if !(0xdc00..=0xdfff).contains(&second) {
                return Err("unpaired GSAP Unicode surrogate".into());
            }
            0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00)
        } else {
            first
        }
    };
    char::from_u32(code).ok_or_else(|| "invalid GSAP Unicode scalar value".into())
}

fn string_literal(bytes: &[u8], at: &mut usize) -> Result<String, String> {
    let quote = bytes[*at];
    *at += 1;
    let start = *at;
    let mut result = String::new();
    while let Some(&byte) = bytes.get(*at) {
        if *at - start > MAX_ATOM_BYTES {
            return Err("oversized GSAP string".into());
        }
        *at += 1;
        if byte == quote {
            return Ok(result);
        }
        let character = match byte {
            b'\n' | b'\r' => return Err("multiline GSAP strings are unsupported".into()),
            b'\\' => {
                let escape = *bytes.get(*at).ok_or("unterminated GSAP string escape")?;
                *at += 1;
                match escape {
                    b'\'' | b'"' | b'\\' | b'/' => escape as char,
                    b'b' => '\u{8}',
                    b'f' => '\u{c}',
                    b'n' => '\n',
                    b'r' => '\r',
                    b't' => '\t',
                    b'v' => '\u{b}',
                    b'0' if !bytes.get(*at).is_some_and(u8::is_ascii_digit) => '\0',
                    b'x' => char::from_u32(hex_escape(bytes, at, 2)?)
                        .ok_or("invalid GSAP hex escape")?,
                    b'u' => unicode_escape(bytes, at)?,
                    // Octal, line continuations and identity escapes remain explicitly unsupported.
                    _ => return Err("unsupported GSAP string escape".into()),
                }
            }
            _ => byte as char,
        };
        result.push(character);
        if result.len() > MAX_ATOM_BYTES {
            return Err("oversized decoded GSAP string".into());
        }
    }
    Err("unterminated GSAP string".into())
}

fn lex(input: &str) -> Result<Vec<Token>, String> {
    if input.len() > MAX_SCRIPT_BYTES || !input.is_ascii() {
        return Err("GSAP script exceeds bounds or is non-ASCII".into());
    }
    let bytes = input.as_bytes();
    let mut at = 0;
    let mut tokens = Vec::new();
    while at < bytes.len() {
        if bytes[at].is_ascii_whitespace() {
            at += 1;
            continue;
        }
        if bytes[at..].starts_with(b"//") {
            at += 2;
            while at < bytes.len() && bytes[at] != b'\n' && bytes[at] != b'\r' {
                at += 1;
            }
            continue;
        }
        if bytes[at..].starts_with(b"/*") {
            at += 2;
            while at + 1 < bytes.len() && &bytes[at..at + 2] != b"*/" {
                at += 1;
            }
            if at + 1 >= bytes.len() {
                return Err("unterminated comment".into());
            }
            at += 2;
            continue;
        }
        let token = if matches!(bytes[at], b'\'' | b'"') {
            Token::String(string_literal(bytes, &mut at)?)
        } else if bytes[at].is_ascii_alphabetic() || matches!(bytes[at], b'_' | b'$') {
            let start = at;
            at += 1;
            while at < bytes.len()
                && (bytes[at].is_ascii_alphanumeric() || matches!(bytes[at], b'_' | b'$'))
            {
                at += 1;
            }
            if at - start > MAX_ATOM_BYTES {
                return Err("oversized identifier".into());
            }
            Token::Ident(input[start..at].to_owned())
        } else if bytes[at].is_ascii_digit()
            || bytes[at] == b'-'
            || (bytes[at] == b'.' && at + 1 < bytes.len() && bytes[at + 1].is_ascii_digit())
        {
            let start = at;
            if bytes[at] == b'-' {
                at += 1;
            }
            while at < bytes.len() && bytes[at].is_ascii_digit() {
                at += 1;
            }
            if at < bytes.len() && bytes[at] == b'.' {
                at += 1;
                while at < bytes.len() && bytes[at].is_ascii_digit() {
                    at += 1;
                }
            }
            if at < bytes.len() && matches!(bytes[at], b'e' | b'E') {
                at += 1;
                if at < bytes.len() && matches!(bytes[at], b'+' | b'-') {
                    at += 1;
                }
                while at < bytes.len() && bytes[at].is_ascii_digit() {
                    at += 1;
                }
            }
            let value = &input[start..at];
            let unsigned = value.strip_prefix('-').unwrap_or(value);
            // Legacy leading-zero integer literals can have different JS meanings across modes.
            if unsigned.as_bytes().first() == Some(&b'0')
                && unsigned.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
            {
                return Err("leading-zero numeric literals are unsupported".into());
            }
            if value.len() > MAX_ATOM_BYTES || !value.parse::<f64>().is_ok_and(f64::is_finite) {
                return Err("invalid or nonfinite number".into());
            }
            Token::Number(value.to_owned())
        } else if bytes[at..].starts_with(b"||") {
            at += 2;
            Token::Or
        } else if b".,:;=(){}[]+".contains(&bytes[at]) {
            let value = bytes[at] as char;
            at += 1;
            Token::Punct(value)
        } else {
            return Err(format!("unsupported GSAP token at byte {at}"));
        };
        if tokens.len() == MAX_TOKENS {
            return Err("GSAP token limit exceeded".into());
        }
        tokens.push(token);
    }
    Ok(tokens)
}
