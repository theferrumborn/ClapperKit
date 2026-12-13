// Bind resumable jobs to the actual complete owned pipeline and licensed path-patch sources.
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

fn collect(directory: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for item in fs::read_dir(directory)? {
        let item = item?;
        let kind = item.file_type()?;
        if kind.is_symlink() {
            return Err(io::Error::other("pipeline fingerprint source symlink"));
        }
        if kind.is_dir() {
            if !matches!(
                item.file_name().to_str(),
                Some("tests" | "examples" | "benches" | "target")
            ) {
                collect(&item.path(), files)?;
            }
        } else if kind.is_file()
            && (item
                .path()
                .extension()
                .is_some_and(|extension| extension == "rs" || extension == "wgsl")
                || item.file_name() == "Cargo.toml")
        {
            files.push(item.path());
        }
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Canonicalize both sides of strip_prefix, including the Windows verbatim prefix.
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?).canonicalize()?;
    let root = manifest
        .ancestors()
        .nth(2)
        .ok_or_else(|| io::Error::other("missing workspace root"))?;
    let mut files = vec![
        root.join("Cargo.toml"),
        root.join("Cargo.lock"),
        manifest.join("build.rs"),
    ];
    for directory in [
        "core",
        "animation",
        "scene",
        "graphics",
        "render",
        "audio",
        "media",
        "project",
        "miracle",
        "agent",
    ] {
        let path = root.join("crates").join(directory);
        println!("cargo:rerun-if-changed={}", path.display());
        collect(&path.join("src"), &mut files)?;
        files.push(path.join("Cargo.toml"));
        if path.join("build.rs").is_file() {
            files.push(path.join("build.rs"));
        }
    }
    // Resume identity must include every local source fork used by the pipeline.
    for patch in ["muxide", "half", "rubato", "serde-json-exact"] {
        let path = root.join("vendor").join(patch);
        println!("cargo:rerun-if-changed={}", path.display());
        collect(&path.join("src"), &mut files)?;
        files.push(path.join("Cargo.toml"));
        if path.join("build.rs").is_file() {
            files.push(path.join("build.rs"));
        }
    }
    files.sort();
    files.dedup();
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-pipeline-source-identity-v1\0");
    for file in files {
        println!("cargo:rerun-if-changed={}", file.display());
        let path = file.strip_prefix(root)?.to_string_lossy();
        let bytes = fs::read(&file)?;
        hash.update(&(path.len() as u64).to_le_bytes());
        hash.update(path.as_bytes());
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
    for key in [
        "TARGET",
        "PROFILE",
        "OPT_LEVEL",
        "DEBUG",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_CFG_TARGET_FEATURE",
        "CARGO_FEATURE_GPU",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
        hash.update(key.as_bytes());
        hash.update(env::var(key).unwrap_or_default().as_bytes());
        hash.update(&[0]);
    }
    println!(
        "cargo:rustc-env=RVE_ENGINE_BUILD_ID={}",
        hash.finalize().to_hex()
    );
    Ok(())
}
