//! The HUD helper derives display text and geometry from the same bounded input.

use rve_project::style::{self, OrbitalReadingError, RecipeDefinition, RecipeRequest};

const DEF: &str = include_str!("../../../presets/recipes/hud-orbital-v1.json");
const INPUT: &str = include_str!("../../../examples/hud-recipes/orbital-a.request.json");

fn request() -> RecipeRequest {
    style::parse_request(INPUT.as_bytes()).unwrap()
}

#[test]
fn clamped_values_and_labels_are_derived_without_mutating_source() {
    let mut input = request();
    let channels = input.content.items.get_mut("channels").unwrap();
    for (channel, value) in channels.iter_mut().zip([-0.0, 0.005, 1.9]) {
        channel.numbers.insert("value".into(), value);
        channel.text.insert("reading".into(), "stale".into());
    }
    let before = input.clone();
    let output = style::prepare_orbital_readings(&input).unwrap();
    assert_eq!(input, before);
    let channels = &output.content.items["channels"];
    assert_eq!(channels[0].numbers["value"].to_bits(), 0.0_f64.to_bits());
    assert_eq!(channels[0].text["reading"], "0%");
    assert_eq!(channels[1].numbers["value"], 0.005);
    assert_eq!(channels[1].text["reading"], "1%");
    assert_eq!(channels[2].numbers["value"], 1.0);
    assert_eq!(channels[2].text["reading"], "100%");
    assert_eq!(channels[1].text["label"], "POWER");
}

#[test]
fn prepared_request_compiles_with_matching_labels_and_bar_scales() {
    let mut input = request();
    for (channel, value) in input
        .content
        .items
        .get_mut("channels")
        .unwrap()
        .iter_mut()
        .zip([-1.0, 0.5, 2.0])
    {
        channel.numbers.insert("value".into(), value);
    }
    let prepared = style::prepare_orbital_readings(&input).unwrap();
    let definition: RecipeDefinition = style::parse_definition(DEF.as_bytes()).unwrap();
    let scene = style::compile(&definition, &prepared).unwrap().scene;
    let channels = &prepared.content.items["channels"];
    for (channel, expected) in channels
        .iter()
        .zip([(0.0, "0%"), (0.5, "50%"), (1.0, "100%")])
    {
        let bar_id = format!("r.{}.channels.{}.reading", prepared.instance_id, channel.id);
        let label_id = format!("r.{}.channels.{}.number", prepared.instance_id, channel.id);
        let bar = scene
            .layers
            .iter()
            .find(|layer| layer.id == bar_id)
            .unwrap();
        let label = scene
            .layers
            .iter()
            .find(|layer| layer.id == label_id)
            .unwrap();
        assert_eq!(bar.transform.scale_x, expected.0);
        let rve_scene::Content::Text { text, .. } = &label.content else {
            panic!("expected text")
        };
        assert_eq!(text, expected.1);
    }
}

#[test]
fn invalid_or_oversized_inputs_are_rejected() {
    let mut input = request();
    input.recipe.id = "other".into();
    assert_eq!(
        style::prepare_orbital_readings(&input).unwrap_err(),
        OrbitalReadingError::WrongRecipe
    );
    let mut input = request();
    input.content.items.get_mut("channels").unwrap().clear();
    assert_eq!(
        style::prepare_orbital_readings(&input).unwrap_err(),
        OrbitalReadingError::ChannelCount
    );
    let mut input = request();
    let channels = input.content.items.get_mut("channels").unwrap();
    channels[1].id = channels[0].id.clone();
    assert_eq!(
        style::prepare_orbital_readings(&input).unwrap_err(),
        OrbitalReadingError::ChannelIdentity { index: 1 }
    );
    let mut input = request();
    input.content.items.get_mut("channels").unwrap()[0]
        .text
        .insert("label".into(), " \n".into());
    assert_eq!(
        style::prepare_orbital_readings(&input).unwrap_err(),
        OrbitalReadingError::ChannelIdentity { index: 0 }
    );
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut input = request();
        input.content.items.get_mut("channels").unwrap()[0]
            .numbers
            .insert("value".into(), value);
        assert_eq!(
            style::prepare_orbital_readings(&input).unwrap_err(),
            OrbitalReadingError::ChannelValue { index: 0 }
        );
    }
    let mut input = request();
    input
        .content
        .text
        .insert("unused".into(), "x".repeat(1024 * 1024));
    assert_eq!(
        style::prepare_orbital_readings(&input).unwrap_err(),
        OrbitalReadingError::SourceBudget
    );
    // A valid-size input can grow when the generated reading replaces an empty string.
    let mut input = request();
    input.content.items.get_mut("channels").unwrap()[0]
        .text
        .insert("reading".into(), String::new());
    input.content.text.insert("unused".into(), String::new());
    let initial = serde_json::to_vec(&input).unwrap().len();
    input
        .content
        .text
        .insert("unused".into(), "x".repeat(1024 * 1024 - initial));
    assert_eq!(serde_json::to_vec(&input).unwrap().len(), 1024 * 1024);
    assert_eq!(
        style::prepare_orbital_readings(&input).unwrap_err(),
        OrbitalReadingError::SourceBudget
    );
}
