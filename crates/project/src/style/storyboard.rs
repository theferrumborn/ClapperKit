//! Independently authored storyboard shots compile into ordinary faded groups.
use super::RecipeDefinition;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryboardShot {
    pub role: String,
    pub asset: String,
    pub caption_slot: String,
    pub matte_token: String,
    pub start_event: String,
    pub enter_end_event: String,
    pub exit_start_event: String,
    pub end_event: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryboardLayout {
    pub version: u32,
    /// Image x/y/width/height as fractions of the corresponding canvas axes.
    pub image: [f64; 4],
    /// Caption x/y/max-width as fractions of the corresponding canvas axes.
    pub caption: [f64; 3],
    pub font_size: f64,
    pub shots: Vec<StoryboardShot>,
}

pub fn prepare_storyboard(layout: &StoryboardLayout) -> Result<RecipeDefinition, String> {
    let valid_name = |s: &str| {
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    let l = layout;
    if l.version != 1
        || !(1..=16).contains(&l.shots.len())
        || !l
            .image
            .iter()
            .chain(l.caption.iter())
            .chain([&l.font_size])
            .all(|n| n.is_finite() && (0.0..=1.0).contains(n))
        || l.image[2] == 0.0
        || l.image[3] == 0.0
        || l.caption[2] == 0.0
        || l.font_size == 0.0
        || l.image[0] + l.image[2] > 1.0
        || l.image[1] + l.image[3] > 1.0
        || l.caption[0] + l.caption[2] > 1.0
        || l.caption[1] >= 1.0
    {
        return Err(
            "storyboard requires 1..16 shots and bounded normalized image/caption geometry".into(),
        );
    }
    let mut roles = BTreeSet::new();
    let mut nodes = Vec::with_capacity(l.shots.len());
    for s in &l.shots {
        let names = [
            &s.role,
            &s.asset,
            &s.caption_slot,
            &s.matte_token,
            &s.start_event,
            &s.enter_end_event,
            &s.exit_start_event,
            &s.end_event,
        ];
        let events = [
            &s.start_event,
            &s.enter_end_event,
            &s.exit_start_event,
            &s.end_event,
        ];
        if !names.into_iter().all(|name| valid_name(name))
            || !roles.insert(&s.role)
            || events.iter().collect::<BTreeSet<_>>().len() != 4
        {
            return Err("storyboard needs bounded identifiers, unique roles and four distinct events per shot".into());
        }
        // Group opacity fades the matte, image and caption together. Overlapping shots
        // use ordinary source-over in authored order, rather than a special dissolve.
        let opacity: Vec<_> = events.iter().zip([0.0, 1.0, 1.0, 0.0]).map(|(event, value)|
            json!({"at":{"type":"event","name":event},"value":{"type":"literal","value":value},"easing":{"type":"linear"}})).collect();
        nodes.push(json!({"type":"group","role":s.role,
            "window":{"start":{"type":"event","name":s.start_event},"end":{"type":"event","name":s.end_event}},
            "animations":[{"property":"opacity","keyframes":opacity}],"nodes":[
                {"type":"layer","layer":{"role":"matte","content":{"type":"rect",
                    "width":{"type":"canvas","axis":"width","fraction":1},
                    "height":{"type":"canvas","axis":"height","fraction":1},"radius":{"type":"literal","value":0}},
                    "color":{"type":"token","name":s.matte_token},"animations":[]}},
                {"type":"layer","layer":{"role":"image","content":{"type":"image","asset":s.asset,
                    "width":{"type":"canvas","axis":"width","fraction":l.image[2]},
                    "height":{"type":"canvas","axis":"height","fraction":l.image[3]}},
                    "color":{"type":"token","name":"image"},"transform":{
                        "x":{"type":"canvas","axis":"width","fraction":l.image[0]},
                        "y":{"type":"canvas","axis":"height","fraction":l.image[1]}},"animations":[]}},
                {"type":"layer","layer":{"role":"caption","content":{"type":"text","text":{"type":"slot","name":s.caption_slot},
                    "font":"sans","size":{"type":"canvas","axis":"width","fraction":l.font_size},
                    "max_width":{"type":"canvas","axis":"width","fraction":l.caption[2]}},
                    "color":{"type":"token","name":"ink"},"transform":{
                        "x":{"type":"canvas","axis":"width","fraction":l.caption[0]},
                        "y":{"type":"canvas","axis":"height","fraction":l.caption[1]}},"animations":[]}}
            ]}));
    }
    let mut result: RecipeDefinition = serde_json::from_value(json!({"authoring_version":1,"id":"storyboard-shots","revision":1,
        "name":"Storyboard Shots","description":"Bounded independently timed image, matte and caption shots with linear fades.",
        "parameters":{},"required_capabilities":["images","shapes","text","nested_composition","color_tokens","content_substitution","transform_tracks"],
        "background":{"type":"token","name":"background"},"nodes":nodes})).map_err(|e| e.to_string())?;
    // Generated fractions must satisfy the existing compiler's exact readback guard.
    for _ in 0..8 {
        let bytes = serde_json::to_vec(&result).map_err(|e| e.to_string())?;
        let restored = super::parse_definition(&bytes).map_err(|e| e.to_string())?;
        if restored == result {
            return Ok(result);
        }
        result = restored;
    }
    Err("storyboard geometry did not stabilize in canonical JSON".into())
}
