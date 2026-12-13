# Bounded orbital HUD readings

The Rust API `rve_project::style::prepare_orbital_readings(&request)` prepares
an existing typed Compiler1 `RecipeRequest` for the checked-in
`hud-orbital` revision 1 recipe. It returns a new request and does not modify
its input or extend the frozen Compiler1 wire format. Call `style::compile` with
`presets/recipes/hud-orbital-v1.json` and the returned request as usual.

The request must contain one to three `content.items.channels` with unique,
nonempty IDs, nonempty `text.label` and finite `numbers.value`. The function
rejects the wrong recipe revision, missing fields and a source representation
over the existing 1 MiB Compiler1 budget, including after adding the generated
reading text. Compiler1 still validates all other
request data and scene constraints when compiling.

For each channel, a value below zero becomes `0`, one above one becomes `1`,
and negative zero becomes positive zero. The helper stores that clamped value
as the bar input and derives `text.reading` from the same value: it rounds
`value * 100` to the nearest integer, with half values rounded upward, and adds
`%`. Existing `text.reading` values are replaced. For example, `-0.2`, `0.5`
and `1.4` become `0%`, `50%` and `100%` with bar scales 0, 0.5 and 1.
Arithmetic uses Rust `f64`; ties refer to the actual represented floating-point
value after multiplication, not arbitrary-precision decimal arithmetic.

```rust
use rve_project::style;

fn prepare(definition_bytes: &[u8], request_bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let definition = style::parse_definition(definition_bytes)?;
    let request = style::parse_request(request_bytes)?;
    let prepared = style::prepare_orbital_readings(&request)?;
    let result = style::compile(&definition, &prepared)?;
    // Both values may be passed to your own bounded persistence workflow.
    let prepared_json = serde_json::to_vec_pretty(&prepared)?;
    let _ = (result, prepared_json);
    Ok(())
}
```

Labels naming the channels remain author-supplied. This helper synchronizes the
numeric reading and bar; it does not ensure text fits, provide locale-specific
formatting, create a 3D globe, or imply a visual quality or human approval pass.
Prepared output still obeys Compiler1's existing numeric source round-trip
checks. The API makes no claim that every arbitrary input `f64` is accepted by
those existing checks.

The CLI provides the same preparation with the checked-in recipe:

```sh
rve styles orbital examples/hud-recipes/orbital-a.request.json --output examples/hud-recipes/orbital-prepared.scene.json
```

It reports the normalized request and compiler receipt as JSON and publishes a
new scene without replacing an existing output. Paths in the request, including
fonts and assets, must resolve beside the output scene. The input request file
is not rewritten.
