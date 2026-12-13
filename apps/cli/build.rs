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
    let mut files = vec!["SKILL.md".to_owned()];
    for input in ["skills", "SKILL.md"] {
        println!("cargo:rerun-if-changed=../../{input}");
    }
    for e in fs::read_dir("../../skills").unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() && e.file_name().to_string_lossy().starts_with("rve-") {
            collect(&e.path(), &mut files);
        }
    }
    for name in ["CLI", "MOTION", "SCENE", "COMPOSE"] {
        let path = format!("docs/{name}_REFERENCE.md");
        println!("cargo:rerun-if-changed=../../{path}");
        files.push(path);
    }
    files.sort();
    let mut source = String::from("&[\n");
    for file in files {
        let target = if file == "SKILL.md" {
            file.clone()
        } else {
            format!("references/{file}")
        };
        source.push_str(&format!("({target:?},include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"),\"/../../\",{file:?}))),\n"));
    }
    fs::write(
        Path::new(&env::var_os("OUT_DIR").unwrap()).join("guides.rs"),
        source + "]",
    )
    .unwrap();
}
