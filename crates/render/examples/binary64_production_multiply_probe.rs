//! Compare the production binary64 multiplication shader with Rust on a native GPU.
#[cfg(feature = "gpu")]
#[path = "binary64/multiply.rs"]
mod probe;
#[cfg(feature = "gpu")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    probe::check(true)
}
#[cfg(not(feature = "gpu"))]
fn main() {
    eprintln!("requires gpu feature");
}
