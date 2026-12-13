//! Research-only integer binary64 division on a native GPU; not a production rasterizer.
#[cfg(feature = "gpu")]
#[path = "binary64/divide.rs"]
mod probe;
#[cfg(feature = "gpu")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    probe::check(false)
}
#[cfg(not(feature = "gpu"))]
fn main() {
    eprintln!("requires gpu feature");
}
