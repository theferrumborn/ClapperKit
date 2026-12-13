use std::{env, fs, path::Path};

// Bundle only portable Markdown. A standalone CLI never needs the build checkout.
fn collect(dir: &Path, files: &mut Vec<String>) {
    for item in fs::read_dir(dir).unwrap() {
        let item = item.unwrap();
        let path = item.path();
        if item.file_type().unwrap().is_dir() {
            collect(&path, files);
        } else if item.file_type().unwrap().is_file() && path.extension().is_some_and(|s| s == "md")
        {
            files.push(
                path.strip_prefix("../..")
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .replace('\\', "/"),
            );
        }
    }
}
fn main() {
    // Debug builds of the nested CLI parser exceed the Windows main stack.
    // Reserve address space for rve only. Windows commits pages on demand.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        match env::var("CARGO_CFG_TARGET_ENV").as_deref() {
            Ok("msvc") => println!("cargo:rustc-link-arg-bin=rve=/STACK:16777216"),
            Ok("gnu") => println!("cargo:rustc-link-arg-bin=rve=-Wl,--stack,16777216"),
            _ => {}
        }
    }
    let mut files = vec!["SKILL.md".to_owned(), "skills/README.md".to_owned()];
    for input in ["skills", "SKILL.md"] {
        println!("cargo:rerun-if-changed=../../{input}");
    }
    for e in fs::read_dir("../../skills").unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() && e.file_name().to_string_lossy().starts_with("rve-") {
            collect(&e.path(), &mut files);
        }
    }
    // Include the public, curated guides with the installed workflows.
    println!("cargo:rerun-if-changed=../../docs");
    collect(Path::new("../../docs"), &mut files);
    files.sort();
    let mut source = String::from("&[\n");
    for file in files {
        let target = if file == "SKILL.md" {
            file.clone()
        } else {
            format!("references/{file}").replace("/SKILL.md", "/guide.md")
        };
        source.push_str(&format!("({target:?},include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"),\"/../../\",{file:?}))),\n"));
    }
    fs::write(
        Path::new(&env::var_os("OUT_DIR").unwrap()).join("guides.rs"),
        source + "]",
    )
    .unwrap();
}
