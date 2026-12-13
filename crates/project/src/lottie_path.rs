//! Convert bounded static Lottie Bézier paths to native vector geometry.
use rve_scene::vector::{FillRule, PathCommand, VectorLimits, VectorPath};
use serde_json::{Value, json};

const MAX_VERTICES: usize = 4096;

fn fields(value: &Value, allowed: &[&str], name: &str) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("{name} must be an object"))?;
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unsupported {name} field {key}"));
        }
    }
    Ok(())
}

fn points(value: &Value, name: &str) -> Result<Vec<[f64; 2]>, String> {
    let input = value
        .as_array()
        .ok_or_else(|| format!("{name} must be an array"))?;
    if !(2..=MAX_VERTICES).contains(&input.len()) {
        return Err(format!(
            "{name} vertex count must be between 2 and {MAX_VERTICES}"
        ));
    }
    input
        .iter()
        .map(|point| {
            let coordinates = point
                .as_array()
                .filter(|coordinates| coordinates.len() == 2)
                .ok_or_else(|| format!("{name} points need two coordinates"))?;
            let component = |index: usize| {
                coordinates[index]
                    .as_f64()
                    .filter(|value| value.is_finite() && value.abs() <= 1_000_000.0)
                    .ok_or_else(|| format!("{name} coordinates must be bounded finite numbers"))
            };
            Ok([component(0)?, component(1)?])
        })
        .collect()
}

/// Return native vector content. The caller supplies layer color and fill rule.
pub(crate) fn shape(item: &Value, width: u32, height: u32) -> Result<Value, String> {
    fields(
        item,
        &["ty", "ks", "nm", "mn", "hd", "ix", "ind", "d"],
        "path shape",
    )?;
    if item.get("ty").and_then(Value::as_str) != Some("sh") {
        return Err("expected a Lottie path shape".into());
    }
    if !matches!(item.get("hd"), None | Some(Value::Bool(false))) {
        return Err("hidden or invalid path shape is unsupported".into());
    }
    if item.get("d").is_some_and(|value| value.as_u64() != Some(1)) {
        return Err("unsupported path direction".into());
    }
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 16_777_216 {
        return Err("Lottie path surface dimensions exceed budget".into());
    }
    let property = item.get("ks").ok_or("path shape lacks ks")?;
    fields(property, &["a", "k", "ix", "l"], "path property")?;
    if property
        .get("a")
        .is_some_and(|value| value.as_u64() != Some(0))
    {
        return Err("animated Lottie paths are unsupported".into());
    }
    let path = property.get("k").ok_or("path property lacks k")?;
    fields(path, &["i", "o", "v", "c"], "path")?;
    let vertices = points(path.get("v").ok_or("path lacks vertices")?, "vertices")?;
    let incoming = points(
        path.get("i").ok_or("path lacks incoming tangents")?,
        "incoming tangents",
    )?;
    let outgoing = points(
        path.get("o").ok_or("path lacks outgoing tangents")?,
        "outgoing tangents",
    )?;
    if incoming.len() != vertices.len() || outgoing.len() != vertices.len() {
        return Err("path vertex and tangent counts must match".into());
    }
    let closed = path
        .get("c")
        .and_then(Value::as_bool)
        .ok_or("path closure must be boolean")?;
    let inside = |point: [f64; 2]| {
        point[0] >= 0.0
            && point[1] >= 0.0
            && point[0] <= f64::from(width)
            && point[1] <= f64::from(height)
    };
    if vertices.iter().copied().any(|point| !inside(point)) {
        return Err("path vertices must fit inside the layer surface".into());
    }
    let mut commands = Vec::with_capacity(vertices.len() + usize::from(closed) + 1);
    commands.push(PathCommand::Move { to: vertices[0] });
    let segments = vertices.len() - 1 + usize::from(closed);
    for index in 0..segments {
        let next = (index + 1) % vertices.len();
        // Bodymovin tangents are offsets from their respective vertices.
        let control1 = [
            vertices[index][0] + outgoing[index][0],
            vertices[index][1] + outgoing[index][1],
        ];
        let control2 = [
            vertices[next][0] + incoming[next][0],
            vertices[next][1] + incoming[next][1],
        ];
        if !inside(control1) || !inside(control2) {
            return Err("path control points must fit inside the layer surface".into());
        }
        commands.push(PathCommand::Cubic {
            control1,
            control2,
            to: vertices[next],
        });
    }
    if closed {
        commands.push(PathCommand::Close {});
    }
    let path = VectorPath {
        commands,
        fill_rule: FillRule::NonZero,
    };
    path.validate(&VectorLimits::default())
        .map_err(|error| error.to_string())?;
    // A single open contour retains open topology. Native fill implicitly closes it.
    Ok(json!({"type":"vector","shape":{"source":{"type":"inline","path":path},"fill":true}}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_scene::Content;

    fn fixture(closed: bool) -> Value {
        json!({"ty":"sh","ks":{"a":0,"k":{
            "v":[[10,10],[30,10],[30,30]],
            "o":[[5,0],[0,5],[-5,0]],
            "i":[[0,5],[-5,0],[0,-5]],
            "c":closed
        }}})
    }

    #[test]
    fn relative_cubic_handles_and_closed_seam_are_preserved() {
        let value = shape(&fixture(true), 40, 40).unwrap();
        // Paint and alpha belong to the enclosing layer, never to path geometry.
        assert!(value.get("color").is_none());
        let Content::Vector { shape } = serde_json::from_value(value).unwrap() else {
            panic!("expected vector");
        };
        let rve_scene::VectorSource::Inline { path } = shape.source else {
            panic!("expected inline path");
        };
        assert!(shape.fill && shape.stroke.is_none());
        assert_eq!(
            path.commands,
            vec![
                PathCommand::Move { to: [10.0, 10.0] },
                PathCommand::Cubic {
                    control1: [15.0, 10.0],
                    control2: [25.0, 10.0],
                    to: [30.0, 10.0],
                },
                PathCommand::Cubic {
                    control1: [30.0, 15.0],
                    control2: [30.0, 25.0],
                    to: [30.0, 30.0],
                },
                PathCommand::Cubic {
                    control1: [25.0, 30.0],
                    control2: [10.0, 15.0],
                    to: [10.0, 10.0],
                },
                PathCommand::Close {},
            ]
        );
    }

    #[test]
    fn open_path_retains_topology_and_rejects_outside_or_animated_geometry() {
        let value = shape(&fixture(false), 40, 40).unwrap();
        let commands = value["shape"]["source"]["path"]["commands"]
            .as_array()
            .unwrap();
        assert_eq!(commands.len(), 3);
        assert_eq!(commands.last().unwrap()["type"], "cubic");
        assert_eq!(value["shape"]["source"]["path"]["fill_rule"], "non_zero");
        let mut invalid = fixture(true);
        invalid["ks"]["a"] = json!(1);
        assert!(shape(&invalid, 40, 40).is_err());
        invalid = fixture(true);
        invalid["ks"]["k"]["o"][0] = json!([-11, 0]);
        assert!(shape(&invalid, 40, 40).is_err());
        invalid = fixture(true);
        invalid["ks"]["k"]["i"] = json!([[0, 0]]);
        assert!(shape(&invalid, 40, 40).is_err());
        invalid = fixture(true);
        invalid["ks"]["k"]["v"][0] = json!([1, 2, 0]);
        assert!(shape(&invalid, 40, 40).is_err());
        invalid = fixture(true);
        invalid["ks"]["x"] = json!("dynamic expression");
        assert!(shape(&invalid, 40, 40).is_err());
        invalid = fixture(true);
        invalid["ks"]["k"]["v"][1] = json!([41, 10]);
        assert!(shape(&invalid, 40, 40).is_err());
        assert!(shape(&fixture(true), 0, 40).is_err());
        invalid = fixture(true);
        invalid["ks"]["k"]["v"] = json!(vec![[10, 10]; MAX_VERTICES + 1]);
        assert!(shape(&invalid, 40, 40).is_err());
    }
}
