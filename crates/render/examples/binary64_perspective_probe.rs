//! Research-only composed CPU-order binary64 perspective interpolation on a native GPU.
// This does not implement full rasterization, clipping, shading, or production parity.
#[cfg(feature = "gpu")]
#[path = "binary64/perspective.rs"]
mod perspective;
#[cfg(feature = "gpu")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    perspective::check(false)
}

#[cfg(not(feature = "gpu"))]
fn main() {
    eprintln!("requires gpu feature");
}
