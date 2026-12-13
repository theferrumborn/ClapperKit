pub fn bt709_transfer_table() -> Vec<f32> {
    // The source transfer depends only on the byte value, not on alpha.
    let linear: [f64; 256] = std::array::from_fn(|value| {
        let srgb = value as f64 / 255.0;
        if srgb <= 0.04045 {
            srgb / 12.92
        } else {
            ((srgb + 0.055) / 1.055).powf(2.4)
        }
    });
    let mut rec709 = Vec::with_capacity(256 * 256);
    for alpha in 0..256 {
        for &linear in &linear {
            // SDR export has no alpha here: flatten onto black in linear light.
            let flattened = linear * f64::from(alpha) / 255.0;
            let rec = if flattened < 0.018 {
                4.5 * flattened
            } else {
                1.099 * flattened.powf(0.45) - 0.099
            };
            rec709.push(rec as f32);
        }
    }
    rec709
}
