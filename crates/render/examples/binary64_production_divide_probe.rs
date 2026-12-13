//! Compare a supplied canonical binary64 division shader against Rust on a native GPU.
#[cfg(feature = "gpu")]
#[path = "binary64/divide.rs"]
mod probe;
#[cfg(feature = "gpu")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    probe::check(true)
}
#[cfg(not(feature = "gpu"))]
fn main() {
    eprintln!("requires gpu feature");
}
