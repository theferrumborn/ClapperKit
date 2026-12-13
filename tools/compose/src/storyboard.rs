//! Deterministic storyboard IR: a small content-graph/meta-layer in the spirit
//! of OpenDesign html-video. It plans titled shots first, then compiles them to
//! a code-first `Film`; no HTML or browser is involved.

use crate::{Actor, Animation, Arm, Color, Film, Font, Layer, Leg};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActorCue {
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub armed: bool,
    pub actions: Vec<ActorCueAction>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ActorCueAction {
    WalkTo {
        to_x: f64,
        start: u32,
        duration: u32,
    },
    Punch {
        right: bool,
        start: u32,
        duration: u32,
    },
    Kick {
        right: bool,
        start: u32,
        duration: u32,
    },
    Shoot {
        start: u32,
        duration: u32,
    },
    Fall {
        start: u32,
        duration: u32,
    },
    Crouch {
        start: u32,
        duration: u32,
    },
    Jump {
        start: u32,
        duration: u32,
    },
    Hit {
        start: u32,
        duration: u32,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StoryboardShot {
    Title {
        title: String,
        subtitle: String,
        duration_frames: u32,
    },
    Statement {
        text: String,
        caption: String,
        duration_frames: u32,
    },
    End {
        title: String,
        subtitle: String,
        duration_frames: u32,
    },
    Duel {
        title: String,
        caption: String,
        duration_frames: u32,
        hero: ActorCue,
        enemy: ActorCue,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Storyboard {
    pub title: String,
    pub shots: Vec<StoryboardShot>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: String,
    pub code: String,
    pub shot: Option<usize>,
    pub message: String,
}

impl Diagnostic {
    fn warning(code: &str, shot: Option<usize>, message: impl Into<String>) -> Self {
        Self {
            severity: "warning".into(),
            code: code.into(),
            shot,
            message: message.into(),
        }
    }
    fn error(code: &str, shot: Option<usize>, message: impl Into<String>) -> Self {
        Self {
            severity: "error".into(),
            code: code.into(),
            shot,
            message: message.into(),
        }
    }
    pub fn is_error(&self) -> bool {
        self.severity == "error"
    }
}

fn shot_duration(shot: &StoryboardShot) -> u32 {
    match shot {
        StoryboardShot::Title {
            duration_frames, ..
        }
        | StoryboardShot::Statement {
            duration_frames, ..
        }
        | StoryboardShot::End {
            duration_frames, ..
        }
        | StoryboardShot::Duel {
            duration_frames, ..
        } => *duration_frames,
    }
}

fn cue_action_timing(action: &ActorCueAction) -> (u32, u32) {
    match action {
        ActorCueAction::WalkTo {
            start, duration, ..
        }
        | ActorCueAction::Punch {
            start, duration, ..
        }
        | ActorCueAction::Kick {
            start, duration, ..
        }
        | ActorCueAction::Shoot { start, duration }
        | ActorCueAction::Fall { start, duration }
        | ActorCueAction::Crouch { start, duration }
        | ActorCueAction::Jump { start, duration }
        | ActorCueAction::Hit { start, duration } => (*start, *duration),
    }
}

impl Storyboard {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            shots: Vec::new(),
        }
    }

    pub fn title_card(
        mut self,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        duration_frames: u32,
    ) -> Self {
        self.shots.push(StoryboardShot::Title {
            title: title.into(),
            subtitle: subtitle.into(),
            duration_frames,
        });
        self
    }

    pub fn statement(
        mut self,
        text: impl Into<String>,
        caption: impl Into<String>,
        duration_frames: u32,
    ) -> Self {
        self.shots.push(StoryboardShot::Statement {
            text: text.into(),
            caption: caption.into(),
            duration_frames,
        });
        self
    }

    pub fn end_card(
        mut self,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        duration_frames: u32,
    ) -> Self {
        self.shots.push(StoryboardShot::End {
            title: title.into(),
            subtitle: subtitle.into(),
            duration_frames,
        });
        self
    }

    /// Beat template: hook title, one statement per `(text, caption)` point, then a close card.
    pub fn explainer<T: Into<String>, C: Into<String>>(
        title: impl Into<String>,
        hook: impl Into<String>,
        points: impl IntoIterator<Item = (T, C)>,
        close: impl Into<String>,
        beat_frames: u32,
    ) -> Self {
        let title = title.into();
        let mut board = Self::new(title.clone()).title_card(title.clone(), hook, beat_frames);
        for (text, caption) in points {
            board = board.statement(text, caption, beat_frames);
        }
        board.end_card(close, title, beat_frames)
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        let storyboard: Self = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        storyboard.validate()?;
        Ok(storyboard)
    }

    pub fn to_json(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        serde_json::to_vec_pretty(self).map_err(|error| error.to_string())
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.title.trim().is_empty() {
            return Err("storyboard title must not be empty".into());
        }
        if self.shots.is_empty() {
            return Err("storyboard needs at least one shot".into());
        }
        for (index, shot) in self.shots.iter().enumerate() {
            if shot_duration(shot) == 0 {
                return Err(format!("storyboard shot {index} has zero duration"));
            }
            if let StoryboardShot::Duel {
                duration_frames,
                hero,
                enemy,
                ..
            } = shot
            {
                for cue in [hero, enemy] {
                    for action in &cue.actions {
                        let (start, duration) = cue_action_timing(action);
                        if start
                            .checked_add(duration)
                            .is_none_or(|end| end > *duration_frames)
                        {
                            return Err(format!(
                                "storyboard shot {index} has an actor action outside its duration"
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Non-fatal production diagnostics plus any action-bound errors. `validate`
    /// still rejects the errors; `inspect` can show warnings before compiling.
    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        if self.shots.len() > 32 {
            diagnostics.push(Diagnostic::warning(
                "many-shots",
                None,
                "more than 32 shots; the contact sheet samples down to 16 frames",
            ));
        }
        if !self
            .shots
            .iter()
            .any(|shot| matches!(shot, StoryboardShot::Title { .. }))
        {
            diagnostics.push(Diagnostic::warning(
                "no-title",
                None,
                "storyboard has no title shot",
            ));
        }
        if !self
            .shots
            .iter()
            .any(|shot| matches!(shot, StoryboardShot::End { .. }))
        {
            diagnostics.push(Diagnostic::warning(
                "no-end",
                None,
                "storyboard has no end shot",
            ));
        }
        for (index, shot) in self.shots.iter().enumerate() {
            let duration = shot_duration(shot);
            if duration < 12 {
                diagnostics.push(Diagnostic::warning(
                    "short-shot",
                    Some(index),
                    format!("shot {index} is only {duration} frames"),
                ));
            }
            match shot {
                StoryboardShot::Title {
                    title, subtitle, ..
                } => {
                    if title.trim().is_empty() {
                        diagnostics.push(Diagnostic::warning(
                            "empty-title",
                            Some(index),
                            "title is empty",
                        ));
                    }
                    if subtitle.trim().is_empty() {
                        diagnostics.push(Diagnostic::warning(
                            "empty-subtitle",
                            Some(index),
                            "subtitle is empty",
                        ));
                    }
                    if title.chars().count() > 60 {
                        diagnostics.push(Diagnostic::warning(
                            "long-title",
                            Some(index),
                            "title may overflow the frame",
                        ));
                    }
                }
                StoryboardShot::Statement { text, caption, .. } => {
                    if text.trim().is_empty() {
                        diagnostics.push(Diagnostic::warning(
                            "empty-statement",
                            Some(index),
                            "statement text is empty",
                        ));
                    }
                    if caption.chars().count() > 100 {
                        diagnostics.push(Diagnostic::warning(
                            "long-caption",
                            Some(index),
                            "caption may overflow the frame",
                        ));
                    }
                }
                StoryboardShot::End { title, .. } => {
                    if title.trim().is_empty() {
                        diagnostics.push(Diagnostic::warning(
                            "empty-end-title",
                            Some(index),
                            "end title is empty",
                        ));
                    }
                }
                StoryboardShot::Duel {
                    title,
                    caption,
                    duration_frames,
                    hero,
                    enemy,
                } => {
                    if title.trim().is_empty() {
                        diagnostics.push(Diagnostic::warning(
                            "empty-duel-title",
                            Some(index),
                            "duel title is empty",
                        ));
                    }
                    if caption.trim().is_empty() {
                        diagnostics.push(Diagnostic::warning(
                            "empty-duel-caption",
                            Some(index),
                            "duel caption is empty",
                        ));
                    }
                    for cue in [hero, enemy] {
                        for action in &cue.actions {
                            let (start, span) = cue_action_timing(action);
                            if start
                                .checked_add(span)
                                .is_none_or(|end| end > *duration_frames)
                            {
                                diagnostics.push(Diagnostic::error(
                                    "action-outside-shot",
                                    Some(index),
                                    "actor action ends after the shot duration",
                                ));
                            }
                        }
                    }
                }
            }
        }
        diagnostics
    }

    /// Compile every shot as its own film and concatenate with the code-first
    /// sequence primitive. Fonts are resolved relative to the project root.
    pub fn compile(&self, width: u32, height: u32, fps: u32, font: Font) -> Result<Film, String> {
        self.validate()?;
        let mut films = Vec::with_capacity(self.shots.len());
        for (index, shot) in self.shots.iter().enumerate() {
            let duration = match shot {
                StoryboardShot::Title {
                    duration_frames, ..
                }
                | StoryboardShot::Statement {
                    duration_frames, ..
                }
                | StoryboardShot::End {
                    duration_frames, ..
                }
                | StoryboardShot::Duel {
                    duration_frames, ..
                } => *duration_frames,
            };
            let mut film = Film::new(width, height, fps, duration)
                .name(format!("{} / shot {index}", self.title))
                .background(Color::hex("#0b0b0f"))
                .font(font.clone())
                .add(
                    Layer::rect(
                        format!("shot-{index}-bg"),
                        0.0,
                        0.0,
                        f64::from(width),
                        f64::from(height),
                        Color::hex("#10131b"),
                    )
                    .animate(Animation::linear("opacity", [(0, 1.0), (duration, 1.0)])),
                )
                .add(
                    Layer::rect(
                        format!("shot-{index}-accent"),
                        f64::from(width) * 0.08,
                        f64::from(height) * 0.72,
                        f64::from(width) * 0.12,
                        6.0,
                        Color::hex("#ffb76b"),
                    )
                    .animate(Animation::linear(
                        "x",
                        [
                            (0, f64::from(width) * 0.08),
                            (duration, f64::from(width) * 0.32),
                        ],
                    )),
                );
            match shot {
                StoryboardShot::Title {
                    title, subtitle, ..
                } => {
                    film = film.title(
                        format!("shot-{index}-title"),
                        title,
                        f64::from(width) * 0.32,
                        f64::from(height) * 0.36,
                        f64::from(height) * 0.10,
                        Color::hex("#f4f1e8"),
                        "sans",
                        0,
                        duration,
                    );
                    film = film.title(
                        format!("shot-{index}-sub"),
                        subtitle,
                        f64::from(width) * 0.32,
                        f64::from(height) * 0.49,
                        f64::from(height) * 0.032,
                        Color::hex("#8fdce8"),
                        "sans",
                        0,
                        duration,
                    );
                }
                StoryboardShot::Statement { text, caption, .. } => {
                    film = film.title(
                        format!("shot-{index}-text"),
                        text,
                        f64::from(width) * 0.16,
                        f64::from(height) * 0.34,
                        f64::from(height) * 0.075,
                        Color::hex("#f4f1e8"),
                        "sans",
                        0,
                        duration,
                    );
                    film = film.title(
                        format!("shot-{index}-caption"),
                        caption,
                        f64::from(width) * 0.16,
                        f64::from(height) * 0.58,
                        f64::from(height) * 0.026,
                        Color::hex("#8f98a6"),
                        "sans",
                        0,
                        duration,
                    );
                }
                StoryboardShot::End {
                    title, subtitle, ..
                } => {
                    film = film.title(
                        format!("shot-{index}-title"),
                        title,
                        f64::from(width) * 0.30,
                        f64::from(height) * 0.40,
                        f64::from(height) * 0.085,
                        Color::hex("#f4f1e8"),
                        "sans",
                        0,
                        duration,
                    );
                    film = film.title(
                        format!("shot-{index}-sub"),
                        subtitle,
                        f64::from(width) * 0.30,
                        f64::from(height) * 0.52,
                        f64::from(height) * 0.025,
                        Color::hex("#ffb76b"),
                        "sans",
                        0,
                        duration,
                    );
                }
                StoryboardShot::Duel {
                    title,
                    caption,
                    duration_frames,
                    hero,
                    enemy,
                } => {
                    film = film
                        .add(Layer::rect(
                            format!("shot-{index}-floor"),
                            0.0,
                            f64::from(height) * 0.73,
                            f64::from(width),
                            f64::from(height) * 0.27,
                            Color::hex("#202530"),
                        ))
                        .add(Layer::rect(
                            format!("shot-{index}-pillar-l"),
                            f64::from(width) * 0.06,
                            f64::from(height) * 0.06,
                            f64::from(width) * 0.03,
                            f64::from(height) * 0.70,
                            Color::hex("#171c26"),
                        ))
                        .add(Layer::rect(
                            format!("shot-{index}-pillar-r"),
                            f64::from(width) * 0.91,
                            f64::from(height) * 0.06,
                            f64::from(width) * 0.03,
                            f64::from(height) * 0.70,
                            Color::hex("#171c26"),
                        ))
                        .add(Layer::text(
                            format!("shot-{index}-neon"),
                            title,
                            f64::from(width) * 0.68,
                            f64::from(height) * 0.06,
                            f64::from(height) * 0.040,
                            Color::hex("#6de8ff"),
                            "sans",
                        ))
                        .add(Layer::text(
                            format!("shot-{index}-caption"),
                            caption,
                            f64::from(width) * 0.06,
                            f64::from(height) * 0.90,
                            f64::from(height) * 0.026,
                            Color::hex("#9fb2bd"),
                            "sans",
                        ));
                    let mut hero_actor = Actor::new(format!("shot-{index}-hero"), hero.x, hero.y);
                    if hero.armed {
                        hero_actor = hero_actor.armed();
                    }
                    for action in &hero.actions {
                        hero_actor = match action {
                            ActorCueAction::WalkTo {
                                to_x,
                                start,
                                duration,
                            } => hero_actor.walk_to(*to_x, *start, *duration),
                            ActorCueAction::Punch {
                                right,
                                start,
                                duration,
                            } => hero_actor.punch(
                                if *right { Arm::Right } else { Arm::Left },
                                *start,
                                *duration,
                            ),
                            ActorCueAction::Kick {
                                right,
                                start,
                                duration,
                            } => hero_actor.kick(
                                if *right { Leg::Right } else { Leg::Left },
                                *start,
                                *duration,
                            ),
                            ActorCueAction::Shoot { start, duration } => {
                                hero_actor.shoot(*start, *duration)
                            }
                            ActorCueAction::Fall { start, duration } => {
                                hero_actor.fall(*start, *duration)
                            }
                            ActorCueAction::Crouch { start, duration } => {
                                hero_actor.crouch(*start, *duration)
                            }
                            ActorCueAction::Jump { start, duration } => {
                                hero_actor.jump(*start, *duration)
                            }
                            ActorCueAction::Hit { start, duration } => {
                                hero_actor.hit(*start, *duration)
                            }
                        };
                    }
                    let mut enemy_actor =
                        Actor::new(format!("shot-{index}-enemy"), enemy.x, enemy.y).style(
                            crate::ActorStyle {
                                body: Color::hex("#c94b4b"),
                                trim: Color::hex("#6d2028"),
                                visor: Color::hex("#ffd37e"),
                                scale: 1.0,
                            },
                        );
                    if enemy.armed {
                        enemy_actor = enemy_actor.armed();
                    }
                    for action in &enemy.actions {
                        enemy_actor = match action {
                            ActorCueAction::WalkTo {
                                to_x,
                                start,
                                duration,
                            } => enemy_actor.walk_to(*to_x, *start, *duration),
                            ActorCueAction::Punch {
                                right,
                                start,
                                duration,
                            } => enemy_actor.punch(
                                if *right { Arm::Right } else { Arm::Left },
                                *start,
                                *duration,
                            ),
                            ActorCueAction::Kick {
                                right,
                                start,
                                duration,
                            } => enemy_actor.kick(
                                if *right { Leg::Right } else { Leg::Left },
                                *start,
                                *duration,
                            ),
                            ActorCueAction::Shoot { start, duration } => {
                                enemy_actor.shoot(*start, *duration)
                            }
                            ActorCueAction::Fall { start, duration } => {
                                enemy_actor.fall(*start, *duration)
                            }
                            ActorCueAction::Crouch { start, duration } => {
                                enemy_actor.crouch(*start, *duration)
                            }
                            ActorCueAction::Jump { start, duration } => {
                                enemy_actor.jump(*start, *duration)
                            }
                            ActorCueAction::Hit { start, duration } => {
                                enemy_actor.hit(*start, *duration)
                            }
                        };
                    }
                    film = film.actor(hero_actor).actor(enemy_actor);
                    let _ = duration_frames;
                }
            }
            films.push(film);
        }
        Film::sequence(films)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Storyboard {
        Storyboard::new("Floor 13")
            .title_card("FLOOR 13", "CONTAINMENT BREACH", 120)
            .statement("NO BROWSER. NO NODE.", "PURE RUST.", 150)
            .end_card("NO EXIT.", "FLOOR 13", 90)
    }

    #[test]
    fn storyboard_round_trips_json() {
        let bytes = board().to_json().unwrap();
        let decoded = Storyboard::from_json(&bytes).unwrap();
        assert_eq!(decoded.shots.len(), 3);
        assert_eq!(decoded.title, "Floor 13");
    }

    #[test]
    fn storyboard_compiles_to_current_scene() {
        let film = board()
            .compile(
                1920,
                1080,
                60,
                Font::new("sans", "assets/NotoSans-Regular.ttf", "Noto Sans"),
            )
            .unwrap();
        let json = film.compile().unwrap();
        // The CLI storyboard shares the current film compiler.
        assert_eq!(json["schema_version"], rve_scene::SCHEMA_VERSION);
        assert_eq!(json["duration_frames"], 360);
        let bytes = serde_json::to_vec(&json).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();
    }

    #[test]
    fn diagnostics_warn_about_missing_end_and_short_shots() {
        let board = Storyboard::new("warnings").title_card("A", "", 4);
        let diagnostics = board.diagnostics();
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "no-end")
        );
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "short-shot")
        );
        assert!(!diagnostics.iter().any(Diagnostic::is_error));
    }

    #[test]
    fn explainer_template_expands_to_hook_points_and_close() {
        let board = Storyboard::explainer(
            "RVE",
            "WHY",
            [("FAST", "rust"), ("SMALL", "one binary")],
            "TRY IT",
            60,
        );
        assert_eq!(board.shots.len(), 4);
        assert!(matches!(board.shots[0], StoryboardShot::Title { .. }));
        assert!(matches!(board.shots[3], StoryboardShot::End { .. }));
        let film = board
            .compile(640, 360, 30, Font::new("sans", "font.ttf", "Noto Sans"))
            .unwrap();
        assert_eq!(film.compile().unwrap()["duration_frames"], 240);
        // Zero-length beats stay a validation error, not a panic.
        assert!(
            Storyboard::explainer("x", "y", [("a", "b")], "z", 0)
                .validate()
                .is_err()
        );
    }

    #[test]
    fn rejects_empty_storyboard() {
        assert!(Storyboard::new("empty").validate().is_err());
    }

    #[test]
    fn duel_shot_compiles_with_procedural_actors() {
        let board = Storyboard {
            title: "duel".into(),
            shots: vec![StoryboardShot::Duel {
                title: "FLOOR 13".into(),
                caption: "NO EXIT.".into(),
                duration_frames: 300,
                hero: ActorCue {
                    x: 430.0,
                    y: 885.0,
                    armed: true,
                    actions: vec![
                        ActorCueAction::WalkTo {
                            to_x: 720.0,
                            start: 0,
                            duration: 60,
                        },
                        ActorCueAction::Punch {
                            right: true,
                            start: 120,
                            duration: 30,
                        },
                        ActorCueAction::Shoot {
                            start: 200,
                            duration: 20,
                        },
                    ],
                },
                enemy: ActorCue {
                    x: 1500.0,
                    y: 885.0,
                    armed: false,
                    actions: vec![
                        ActorCueAction::WalkTo {
                            to_x: 1210.0,
                            start: 20,
                            duration: 60,
                        },
                        ActorCueAction::Fall {
                            start: 240,
                            duration: 40,
                        },
                    ],
                },
            }],
        };
        let film = board
            .compile(1920, 1080, 60, Font::new("sans", "font.ttf", "Noto Sans"))
            .unwrap();
        let json = film.compile().unwrap();
        assert_eq!(json["duration_frames"], 300);
        // `Film::sequence` isolates each shot in its own composition, so the root
        // holds one placement and the shot's actor layers live in the definition.
        let root = json["layers"].as_array().unwrap();
        assert_eq!(root.len(), 1);
        assert_eq!(root[0]["content"]["type"], "composition");
        let shot = &json["compositions"][0];
        assert_eq!(root[0]["content"]["composition"], shot["id"]);
        assert!(shot["layers"].as_array().unwrap().len() > 16);
        let bytes = serde_json::to_vec(&json).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();
    }
}
