fn main() {
    // Keep resolver-3 host math on the same audited Rust soft-float path as target audio math.
    assert_eq!(libm::sqrt(4.0), 2.0);
    println!("cargo:rerun-if-changed=build.rs");
}
