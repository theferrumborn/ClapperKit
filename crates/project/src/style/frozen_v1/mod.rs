//! Source-compatible public adapters for the permanently frozen authoring1 contract.
mod convert;
mod view;
mod wire;

macro_rules! facade {
    ($($name:ident),* $(,)?) => { $(
        impl serde::Serialize for super::$name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                // Borrowing keeps direct Rust input bounded before any owned wire conversion.
                serde::Serialize::serialize(&view::View(self), serializer)
            }
        }
        impl<'de> serde::Deserialize<'de> for super::$name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                // Direct public Serde routes use the same strict graph as parse_definition/request.
                <wire::$name as serde::Deserialize>::deserialize(deserializer).map(Into::into)
            }
        }
        impl schemars::JsonSchema for super::$name {
            fn schema_name() -> std::borrow::Cow<'static, str> { <wire::$name as schemars::JsonSchema>::schema_name() }
            fn schema_id() -> std::borrow::Cow<'static, str> { <wire::$name as schemars::JsonSchema>::schema_id() }
            fn inline_schema() -> bool { <wire::$name as schemars::JsonSchema>::inline_schema() }
            fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema { <wire::$name as schemars::JsonSchema>::json_schema(generator) }
        }
    )* };
}
facade!(
    Capability,
    RecipeRef,
    NumberParameter,
    RecipeDefinition,
    RecipeCanvas,
    RecipeTimeline,
    RecipeItem,
    RecipeContentInputs,
    RecipeRequest,
    CanvasAxis,
    NumberExpr,
    ColorExpr,
    TextExpr,
    FrameExpr,
    RecipeWindow,
    RecipeTransform,
    RecipeKeyframe,
    RecipeTrack,
    RecipeContent,
    RecipeLayer,
    RecipeRect,
    RecipeNode
);
