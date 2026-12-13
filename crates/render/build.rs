// Bind the renderer to every Rust source and manifest in the selected local half patch.
fn half_source_identity(root: &std::path::Path) -> std::io::Result<Vec<u8>> {
    fn collect(dir: &std::path::Path, files: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
        println!("cargo:rerun-if-changed={}", dir.display());
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                return Err(std::io::Error::other("half source contains a symlink"));
            }
            if kind.is_dir() {
                collect(&entry.path(), files)?;
            } else if kind.is_file() {
                files.push(entry.path());
            }
        }
        Ok(())
    }
    let mut files = vec![root.join("Cargo.toml"), root.join("build.rs")];
    collect(&root.join("src"), &mut files)?;
    files.sort();
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-half-source-tree-v1\0");
    for file in files {
        println!("cargo:rerun-if-changed={}", file.display());
        let relative = file.strip_prefix(root).map_err(std::io::Error::other)?;
        let name = relative
            .to_str()
            .ok_or_else(|| std::io::Error::other("non-UTF-8 half source path"))?;
        let bytes = std::fs::read(&file)?;
        hash.update(&(name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
    Ok(hash.finalize().as_bytes().to_vec())
}

fn main() {
    // Keep a real host dependency so Vello/Naga build-time libm also uses Rust soft-float paths.
    assert_eq!(libm::sqrt(4.0), 2.0);
    println!("cargo:rerun-if-changed=build.rs");

    // Only the original workspace layout provides these exact cache-identity inputs.
    // Standalone consumers cannot safely infer their resolved graph from a packaged lockfile.
    let manifest = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("manifest directory"),
    );
    let root = manifest.parent().and_then(std::path::Path::parent);
    let workspace =
        root.filter(|root| root.join("crates/render/Cargo.toml") == manifest.join("Cargo.toml"));
    let out =
        std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("build output directory"));
    let (scope, lock, half) = if let Some(root) = workspace {
        let lock = root.join("Cargo.lock");
        let half = root.join("vendor/half");
        println!("cargo:rerun-if-changed={}", lock.display());
        println!("cargo:rerun-if-changed={}", half.display());
        // Do not trust workspace paths when Cargo selected a different half package.
        let actual = std::env::var_os("DEP_RVE_HALF_IDENTITY_SOURCE_ROOT")
            .and_then(|path| std::fs::canonicalize(path).ok());
        let expected = std::fs::canonicalize(root.join("vendor/half")).ok();
        match (
            actual,
            expected,
            std::fs::read(&lock),
            half_source_identity(&half),
        ) {
            (Some(actual), Some(expected), Ok(lock), Ok(half)) if actual == expected => {
                ("workspace", lock, half)
            }
            _ => ("process", Vec::new(), Vec::new()),
        }
    } else {
        ("process", Vec::new(), Vec::new())
    };
    std::fs::write(out.join("renderer-lock.bin"), lock).expect("write renderer lock identity");
    std::fs::write(out.join("renderer-half.bin"), half).expect("write renderer half identity");
    println!("cargo:rustc-env=RVE_RENDER_DEPENDENCY_SCOPE={scope}");

    // Build choices may change arithmetic even when all source files are identical.
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-render-build-context-v1\0");
    // Path-patched Vello keeps its upstream version across coverage revisions.
    if let Some(root) = workspace.filter(|_| std::env::var_os("CARGO_FEATURE_GPU").is_some()) {
        let fine = root.join("vendor/vello_shaders/shader/fine.wgsl");
        println!("cargo:rerun-if-changed={}", fine.display());
        if let Ok(src) = std::fs::read(fine) {
            hash.update(&src);
        }
    }
    for key in [
        "TARGET",
        "HOST",
        "PROFILE",
        "OPT_LEVEL",
        "DEBUG",
        // Cargo exposes these separately from its debug-info setting.
        "CARGO_CFG_DEBUG_ASSERTIONS",
        "CARGO_CFG_PANIC",
        "CARGO_CFG_TARGET_FEATURE",
        "CARGO_ENCODED_RUSTFLAGS",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
        hash.update(&(key.len() as u64).to_le_bytes());
        hash.update(key.as_bytes());
        match std::env::var(key) {
            Ok(value) => {
                hash.update(&[1]);
                hash.update(&(value.len() as u64).to_le_bytes());
                hash.update(value.as_bytes());
            }
            Err(std::env::VarError::NotPresent) => {
                hash.update(&[0]);
            }
            Err(error) => panic!("invalid build context {key}: {error}"),
        }
    }
    // Fail closed if the compiler cannot identify itself; an unknown compiler
    // must not silently reuse another compiler's persistent frames.
    let rustc = std::env::var_os("RUSTC").expect("Cargo provides RUSTC");
    let version = std::process::Command::new(rustc)
        .args(["--version", "--verbose"])
        .output()
        .expect("query rustc version");
    assert!(version.status.success(), "rustc version query failed");
    hash.update(&(version.stdout.len() as u64).to_le_bytes());
    hash.update(&version.stdout);
    println!(
        "cargo:rustc-env=RVE_RENDER_BUILD_CONTEXT={}",
        hash.finalize().to_hex()
    );
}
