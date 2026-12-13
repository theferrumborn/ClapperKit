//! Explicit forward schema migrations and versioned JSON Schema generation.

use super::*;

pub fn migrate_to_v2(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 2 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "v3 cannot be downgraded to the frozen v2 contract".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 2;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v3(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 3 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v3 does not downgrade newer scenes".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 3;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v4(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 4 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v4 does not downgrade newer scenes".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 4;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v5(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 5 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v5 does not downgrade newer scenes".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 5;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v6(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 6 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v6 does not downgrade newer scenes".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 6;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v7(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 7 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v7 does not downgrade newer scenes".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 7;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v8(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 8 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v8 does not downgrade newer scenes".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 8;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v9(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 9 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v9 does not downgrade newer scenes".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 9;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v10(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 10 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v10 does not downgrade newer scenes".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 10;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v11(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 11 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v11 does not downgrade newer scenes".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 11;
    // Migration enables no geometry modifier and preserves every existing input.
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v12(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 12 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v12 does not downgrade newer scenes".into(),
        }]);
    }
    let mut migrated = scene.clone();
    // Explicit migration enables no sampling modifier, palette or strict pixel canvas.
    migrated.schema_version = 12;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v13(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 13 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v13 does not downgrade newer scenes".into(),
        }]);
    }
    let mut migrated = scene.clone();
    // Migration introduces no brush or changes to authored geometry/materials.
    migrated.schema_version = 13;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v14(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 14 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v14 does not downgrade newer scenes".into(),
        }]);
    }
    let mut migrated = scene.clone();
    // Migration does not introduce a font field, circles or any distance interaction.
    migrated.schema_version = 14;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v15(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 15 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v15 does not downgrade newer scenes".into(),
        }]);
    }
    let mut migrated = scene.clone();
    // Explicit migration adds no native viewport and keeps all authored content and clocks.
    migrated.schema_version = 15;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v16(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 16 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v16 does not downgrade newer scenes".into(),
        }]);
    }
    let mut migrated = scene.clone();
    // Migration keeps authored motion and introduces no audio-driven properties.
    migrated.schema_version = 16;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v17(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 17 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v17 does not downgrade newer scenes".into(),
        }]);
    }
    let mut migrated = scene.clone();
    // Migration grants no recipe ownership or authoring authority.
    migrated.schema_version = 17;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v18(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 18 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v18 does not downgrade newer scenes".into(),
        }]);
    }
    // Whole-scene ownership hashes include the original scene version.
    if scene.schema_version != 18 && scene.authoring.is_some() {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "whole-scene ownership requires source-aware migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    // Merely upgrading a document never claims ownership of another instance.
    migrated.schema_version = 18;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v19(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 19 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v19 does not downgrade newer scenes".into(),
        }]);
    }
    if scene.schema_version != 19 && scene.authoring.is_some() {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "whole-scene ownership requires source-aware migration".into(),
        }]);
    }
    // Scene18 instances use global fonts; Scene19 receipts require isolated aliases.
    if scene.schema_version < 19 && !scene.authoring_instances.is_empty() {
        return Err(vec![ValidationError {
            path: "authoring_instances".into(),
            message: "Scene18 instances require source-aware font migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    // Missing scopes retain the legacy global font visibility.
    migrated.schema_version = 19;
    migrated.validate()?;
    Ok(migrated)
}

/// Opt into exact-decimal byte ingestion while preserving the currently evaluated values.
pub fn migrate_to_v20(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 20 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v20 does not downgrade newer scenes".into(),
        }]);
    }
    if scene.schema_version != 20 && scene.authoring.is_some() {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "whole-scene ownership requires source-aware migration".into(),
        }]);
    }
    if scene.schema_version < 19 && !scene.authoring_instances.is_empty() {
        return Err(vec![ValidationError {
            path: "authoring_instances".into(),
            message: "Scene18 instances require source-aware font migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    // Migration preserves the old parser's values; it cannot recover earlier lost bits.
    migrated.schema_version = 20;
    migrated.validate()?;
    Ok(migrated)
}

/// Opt into ordered fractional-alpha 3D while preserving existing evaluated values.
pub fn migrate_to_v21(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 21 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v21 does not downgrade newer scenes".into(),
        }]);
    }
    if scene.schema_version != 21 && scene.authoring.is_some() {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "whole-scene ownership requires source-aware migration".into(),
        }]);
    }
    if scene.schema_version < 19 && !scene.authoring_instances.is_empty() {
        return Err(vec![ValidationError {
            path: "authoring_instances".into(),
            message: "Scene18 instances require source-aware font migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 21;
    migrated.validate()?;
    Ok(migrated)
}

/// Opt into skinned native meshes without changing existing scene values.
pub fn migrate_to_v22(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    // Preserve this migration's no-downgrade contract when newer versions are admitted.
    if scene.schema_version > 22 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v22 does not downgrade newer scenes".into(),
        }]);
    }
    if scene.schema_version != 22 && scene.authoring.is_some() {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "whole-scene ownership requires source-aware migration".into(),
        }]);
    }
    if scene.schema_version != 22 && !scene.authoring_instances.is_empty() {
        return Err(vec![ValidationError {
            path: "authoring_instances".into(),
            message: "managed instances require source-aware Scene22 migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 22;
    migrated.validate()?;
    Ok(migrated)
}

/// Upgrade a scene without changing its values or claiming authoring ownership.
pub fn migrate_to_v23(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 23 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v23 does not downgrade newer scenes".into(),
        }]);
    }
    // Ownership receipts must be regenerated by the source-aware migration path.
    if scene.schema_version != 23
        && (scene.authoring.is_some() || !scene.authoring_instances.is_empty())
    {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "managed ownership requires source-aware Scene23 migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 23;
    migrated.validate()?;
    Ok(migrated)
}

pub fn migrate_to_v24(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 24 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v24 does not downgrade newer scenes".into(),
        }]);
    }
    // Clip assets/content are new in 24; migration only advances the clock and
    // preserves every declared value. Ownership receipts still require the
    // source-aware path that produced them.
    if scene.schema_version != 24
        && (scene.authoring.is_some() || !scene.authoring_instances.is_empty())
    {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "managed ownership requires source-aware Scene24 migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 24;
    migrated.validate()?;
    Ok(migrated)
}

/// Advance the scene contract without changing any legacy clip or animation clock.
pub fn migrate_to_v25(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 25 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v25 does not downgrade newer scenes".into(),
        }]);
    }
    if scene.schema_version != 25
        && (scene.authoring.is_some() || !scene.authoring_instances.is_empty())
    {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "managed ownership requires source-aware Scene25 migration".into(),
        }]);
    }
    // Legacy scenes retain absent clip clocks and identical owner-time behavior.
    let mut migrated = scene.clone();
    migrated.schema_version = 25;
    migrated.validate()?;
    Ok(migrated)
}

/// Advance the scene contract while preserving legacy unit-rate audio.
pub fn migrate_to_v26(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 26 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v26 does not downgrade newer scenes".into(),
        }]);
    }
    if scene.schema_version != 26
        && (scene.authoring.is_some() || !scene.authoring_instances.is_empty())
    {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "managed ownership requires source-aware Scene26 migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 26;
    migrated.validate()?;
    Ok(migrated)
}

/// Advance the scene contract without changing legacy track fades.
pub fn migrate_to_v27(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 27 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v27 does not downgrade newer scenes".into(),
        }]);
    }
    if scene.schema_version != 27
        && (scene.authoring.is_some() || !scene.authoring_instances.is_empty())
    {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "managed ownership requires source-aware Scene27 migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 27;
    migrated.validate()?;
    Ok(migrated)
}

/// Advance the scene contract without changing legacy full-image sampling.
pub fn migrate_to_v28(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 28 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v28 does not downgrade newer scenes".into(),
        }]);
    }
    if scene.schema_version != 28
        && (scene.authoring.is_some() || !scene.authoring_instances.is_empty())
    {
        // Managed scene digests require migration by the owning authoring compiler.
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "managed ownership requires source-aware Scene28 migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 28;
    migrated.validate()?;
    Ok(migrated)
}

/// Upgrade an unmanaged scene without changing its existing text rendering.
pub fn migrate_to_v29(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 29 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v29 does not downgrade newer scenes".into(),
        }]);
    }
    if scene.schema_version != 29
        && (scene.authoring.is_some() || !scene.authoring_instances.is_empty())
    {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "managed ownership requires source-aware Scene29 migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 29;
    migrated.validate()?;
    Ok(migrated)
}

/// Upgrade an unmanaged scene while preserving its existing Canvas text anchoring.
pub fn migrate_to_v30(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 30 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v30 does not downgrade newer scenes".into(),
        }]);
    }
    if scene.schema_version != 30
        && (scene.authoring.is_some() || !scene.authoring_instances.is_empty())
    {
        // Existing recipe receipts bind their schema version and require source-aware migration.
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "managed ownership requires source-aware Scene30 migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 30;
    migrated.validate()?;
    Ok(migrated)
}

pub fn safe_relative_path(path: &str) -> bool {
    // Both Unix and Windows traversal syntax are rejected before filesystem canonicalization.
    !path.is_empty()
        && path.len() <= 4_096
        && !path.starts_with('/')
        && !path.contains(['\\', ':', '\0'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

pub fn migrate_to_v31(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 31 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "cannot downgrade".into(),
        }]);
    }
    if scene.authoring.is_some() || !scene.authoring_instances.is_empty() {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "requires source-aware migration".into(),
        }]);
    }
    let mut next = scene.clone();
    next.schema_version = 31;
    next.validate()?;
    Ok(next)
}

/// Upgrade an unmanaged scene without changing its existing gradient interpolation.
pub fn migrate_to_v32(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 32 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v32 does not downgrade newer scenes".into(),
        }]);
    }
    if scene.schema_version != 32
        && (scene.authoring.is_some() || !scene.authoring_instances.is_empty())
    {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "managed ownership requires source-aware Scene32 migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 32;
    migrated.validate()?;
    Ok(migrated)
}

/// Upgrade an unmanaged scene without changing its existing gradient stops.
pub fn migrate_to_v33(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 33 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v33 does not downgrade newer scenes".into(),
        }]);
    }
    if scene.schema_version != 33
        && (scene.authoring.is_some() || !scene.authoring_instances.is_empty())
    {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "managed ownership requires source-aware Scene33 migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 33;
    migrated.validate()?;
    Ok(migrated)
}

/// Upgrade an unmanaged scene without changing its origin-based transforms.
pub fn migrate_to_v34(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 34 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v34 does not downgrade newer scenes".into(),
        }]);
    }
    if scene.schema_version != 34
        && (scene.authoring.is_some() || !scene.authoring_instances.is_empty())
    {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "managed ownership requires source-aware Scene34 migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 34;
    migrated.validate()?;
    Ok(migrated)
}

/// Upgrade an unmanaged scene without changing its camera or transforms.
pub fn migrate_to_v35(scene: &Scene) -> Result<Scene, Vec<ValidationError>> {
    scene.validate()?;
    if scene.schema_version > 35 {
        return Err(vec![ValidationError {
            path: "schema_version".into(),
            message: "migrate_to_v35 does not downgrade newer scenes".into(),
        }]);
    }
    if scene.schema_version != 35
        && (scene.authoring.is_some() || !scene.authoring_instances.is_empty())
    {
        return Err(vec![ValidationError {
            path: "authoring".into(),
            message: "managed ownership requires source-aware Scene35 migration".into(),
        }]);
    }
    let mut migrated = scene.clone();
    migrated.schema_version = 35;
    migrated.validate()?;
    Ok(migrated)
}

pub fn schema_json() -> serde_json::Value {
    schema_json_for_version(SCHEMA_VERSION).expect("built-in schema is valid JSON")
}

// Serde synthesizes internally tagged enum fields rather than exposing Rust
// fields to annotate. Describe each generated discriminator from its constant.
fn describe_schema_tags(node: &mut serde_json::Value) {
    match node {
        serde_json::Value::Object(map) => {
            if let Some(properties) = map.get_mut("properties").and_then(|v| v.as_object_mut())
                && let Some(tag) = properties.get_mut("type").and_then(|v| v.as_object_mut())
                && !tag.contains_key("description")
                && let Some(value) = tag.get("const").and_then(|v| v.as_str()).map(str::to_owned)
            {
                tag.insert(
                    "description".into(),
                    serde_json::Value::String(format!("Selects the {value} variant.")),
                );
            }
            for value in map.values_mut() {
                describe_schema_tags(value);
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                describe_schema_tags(value);
            }
        }
        _ => {}
    }
}

// Keep the Rust field's documentation when narrowing an optional schema shape.
fn replace_schema_shape(field: &mut serde_json::Value, mut shape: serde_json::Value) {
    if let Some(description) = field.get("description").cloned() {
        shape["description"] = description;
    }
    *field = shape;
}

pub fn schema_json_for_version(version: u32) -> Result<serde_json::Value, String> {
    match version {
        // Never regenerate v1 from expanded v2 types: its published acceptance contract is frozen.
        1 => serde_json::from_str(include_str!("../../../schema/scene-v1.schema.json"))
            .map_err(|error| error.to_string()),
        2 => serde_json::from_str(include_str!("../../../schema/scene-v2.schema.json"))
            .map_err(|error| error.to_string()),
        3 => serde_json::from_str(include_str!("../../../schema/scene-v3.schema.json"))
            .map_err(|error| error.to_string()),
        4 => serde_json::from_str(include_str!("../../../schema/scene-v4.schema.json"))
            .map_err(|error| error.to_string()),
        5 => serde_json::from_str(include_str!("../../../schema/scene-v5.schema.json"))
            .map_err(|error| error.to_string()),
        6 => serde_json::from_str(include_str!("../../../schema/scene-v6.schema.json"))
            .map_err(|error| error.to_string()),
        7 => serde_json::from_str(include_str!("../../../schema/scene-v7.schema.json"))
            .map_err(|error| error.to_string()),
        8 => serde_json::from_str(include_str!("../../../schema/scene-v8.schema.json"))
            .map_err(|error| error.to_string()),
        9 => serde_json::from_str(include_str!("../../../schema/scene-v9.schema.json"))
            .map_err(|error| error.to_string()),
        10 => serde_json::from_str(include_str!("../../../schema/scene-v10.schema.json"))
            .map_err(|error| error.to_string()),
        11 => serde_json::from_str(include_str!("../../../schema/scene-v11.schema.json"))
            .map_err(|error| error.to_string()),
        12 => serde_json::from_str(include_str!("../../../schema/scene-v12.schema.json"))
            .map_err(|error| error.to_string()),
        13 => serde_json::from_str(include_str!("../../../schema/scene-v13.schema.json"))
            .map_err(|error| error.to_string()),
        14 => serde_json::from_str(include_str!("../../../schema/scene-v14.schema.json"))
            .map_err(|error| error.to_string()),
        15 => serde_json::from_str(include_str!("../../../schema/scene-v15.schema.json"))
            .map_err(|error| error.to_string()),
        16 => serde_json::from_str(include_str!("../../../schema/scene-v16.schema.json"))
            .map_err(|error| error.to_string()),
        17 => serde_json::from_str(include_str!("../../../schema/scene-v17.schema.json"))
            .map_err(|error| error.to_string()),
        18 => serde_json::from_str(include_str!("../../../schema/scene-v18.schema.json"))
            .map_err(|error| error.to_string()),
        // Scene19 remains an immutable historical document after Scene20 ships.
        19 => serde_json::from_str(include_str!("../../../schema/scene-v19.schema.json"))
            .map_err(|error| error.to_string()),
        // Scene20 remains immutable after the blend variant is introduced.
        20 => serde_json::from_str(include_str!("../../../schema/scene-v20.schema.json"))
            .map_err(|error| error.to_string()),
        // Freeze the published Scene21 contract before adding another native mesh variant.
        21 => serde_json::from_str(include_str!("../../../schema/scene-v21.schema.json"))
            .map_err(|error| error.to_string()),
        // Scene22 must remain stable when newer scene types gain fields or variants.
        22 => serde_json::from_str(include_str!("../../../schema/scene-v22.schema.json"))
            .map_err(|error| error.to_string()),
        23 => serde_json::from_str(include_str!("../../../schema/scene-v23.schema.json"))
            .map_err(|error| error.to_string()),
        24 => serde_json::from_str(include_str!("../../../schema/scene-v24.schema.json"))
            .map_err(|error| error.to_string()),
        25 => serde_json::from_str(include_str!("../../../schema/scene-v25.schema.json"))
            .map_err(|error| error.to_string()),
        26 => serde_json::from_str(include_str!("../../../schema/scene-v26.schema.json"))
            .map_err(|error| error.to_string()),
        27 => serde_json::from_str(include_str!("../../../schema/scene-v27.schema.json"))
            .map_err(|error| error.to_string()),
        28 => serde_json::from_str(include_str!("../../../schema/scene-v28.schema.json"))
            .map_err(|error| error.to_string()),
        // Keep the generated Scene29 contract fixed alongside all earlier schema files.
        29 => serde_json::from_str(include_str!("../../../schema/scene-v29.schema.json"))
            .map_err(|error| error.to_string()),
        // The current version is generated from its typed model before its schema is frozen.
        30 => serde_json::from_str(include_str!("../../../schema/scene-v30.schema.json"))
            .map_err(|e| e.to_string()),
        31 => serde_json::from_str(include_str!("../../../schema/scene-v31.schema.json"))
            .map_err(|error| error.to_string()),
        32 => serde_json::from_str(include_str!("../../../schema/scene-v32.schema.json"))
            .map_err(|error| error.to_string()),
        33 => serde_json::from_str(include_str!("../../../schema/scene-v33.schema.json"))
            .map_err(|error| error.to_string()),
        34 => serde_json::from_str(include_str!("../../../schema/scene-v34.schema.json"))
            .map_err(|error| error.to_string()),
        35 => {
            let mut schema = serde_json::to_value(schemars::schema_for!(Scene))
                .map_err(|error| error.to_string())?;
            // Omission means the legacy origin; explicit null is invalid input.
            if let Some(anchor) =
                schema["$defs"]["Transform"]["properties"]["anchor"].as_object_mut()
            {
                anchor.remove("default");
            }
            // Omission selects legacy shading; explicit null is invalid.
            replace_schema_shape(
                &mut schema["$defs"]["Material3d"]["properties"]["pbr"],
                serde_json::json!({"$ref":"#/$defs/PbrMaterial3d"}),
            );
            // Omission disables the lens; null is not a valid authored value.
            replace_schema_shape(
                &mut schema["$defs"]["Camera3d"]["properties"]["depth_of_field"],
                serde_json::json!({"$ref":"#/$defs/DepthOfField3d"}),
            );
            // Tracking is omitted for a static lens and must never accept explicit null.
            replace_schema_shape(
                &mut schema["$defs"]["Camera3d"]["properties"]["focus_object"],
                serde_json::json!({"type":"string","minLength":1,"maxLength":128}),
            );
            describe_schema_tags(&mut schema);
            Ok(schema)
        }
        _ => Err(format!("unsupported schema version {version}")),
    }
}

pub(super) fn new_content(content: &Content) -> bool {
    matches!(
        content,
        Content::Composition { .. }
            | Content::Scene3d { .. }
            | Content::Scene3dTextured { .. }
            | Content::Scene3dAsset(_)
            | Content::VideoClip { .. }
            | Content::Svg { .. }
            | Content::Image { .. }
            | Content::ImageRegion { .. }
            | Content::IndexedImage { .. }
            | Content::Particles { .. }
            | Content::Vector { .. }
            | Content::BrushStroke { .. }
            | Content::GlyphField { .. }
    )
}
pub(super) fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}
pub(super) fn valid_color(color: &[f32; 4]) -> bool {
    color
        .iter()
        .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
}
pub(super) fn transform_fields(transform: Transform) -> [(&'static str, f64); 6] {
    [
        ("x", transform.x),
        ("y", transform.y),
        ("scale_x", transform.scale_x),
        ("scale_y", transform.scale_y),
        ("rotation_degrees", transform.rotation_degrees),
        ("opacity", transform.opacity),
    ]
}
