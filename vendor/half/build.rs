// Report the package Cargo actually resolved; consumers may reject another source.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if let Some(root) = std::env::var_os("CARGO_MANIFEST_DIR")
        .and_then(|path| std::fs::canonicalize(path).ok())
        .and_then(|path| path.to_str().map(str::to_owned))
        .filter(|path| !path.contains(['\n', '\r']))
    {
        println!("cargo:source_root={root}");
    }
}
