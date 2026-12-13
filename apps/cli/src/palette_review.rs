//! Check a flat sRGB palette before assigning colors to captions, maps or props.
use clap::Args;
use serde_json::{Value, json};
use std::error::Error;

#[derive(Args)]
pub struct PaletteReview {
    /// Opaque foreground swatch in six-digit sRGB hex.
    #[arg(long, value_parser = opaque_srgb)]
    foreground: [u8; 3],
    /// Repeat for each opaque background the foreground crosses.
    #[arg(long, required = true, value_parser = opaque_srgb)]
    background: Vec<[u8; 3]>,
}

fn opaque_srgb(value: &str) -> Result<[u8; 3], String> {
    let hex = value.strip_prefix('#').unwrap_or(value);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("expected six hexadecimal digits for an opaque sRGB color".into());
    }
    Ok(std::array::from_fn(|i| {
        u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).expect("validated hex")
    }))
}

fn luminance(rgb: [u8; 3]) -> f64 {
    // Linearize each sRGB channel before weighting it for relative luminance.
    let [r, g, b] = rgb.map(|v| {
        let x = f64::from(v) / 255.0;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn swatch([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub fn run(args: PaletteReview) -> Result<Value, Box<dyn Error>> {
    let foreground = luminance(args.foreground);
    let mut worst = f64::INFINITY;
    let mut backgrounds = Vec::new();
    for color in args.background {
        let background = luminance(color);
        let ratio = (foreground.max(background) + 0.05) / (foreground.min(background) + 0.05);
        worst = worst.min(ratio);
        backgrounds.push(json!({"background":swatch(color),"ratio":ratio,"at_least_4_5":ratio>=4.5,"at_least_3":ratio>=3.0}));
    }
    Ok(
        json!({"foreground":swatch(args.foreground),"backgrounds":backgrounds,"minimum_ratio":worst,
        "scope":"Opaque sRGB swatches. Assess the actual composite, typography and decoded footage separately."}),
    )
}
