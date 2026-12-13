//! Research-only integer binary64 multiplication on a native GPU; not a production rasterizer.
#[cfg(feature = "gpu")]
#[path = "binary64/multiply.rs"]
mod probe;
#[cfg(feature = "gpu")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    probe::check(false)
}
#[cfg(not(feature = "gpu"))]
fn main() {
    eprintln!("requires gpu feature");
}
