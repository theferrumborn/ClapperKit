//! Assemble the portable CLI subset from a locked build. Run at the workspace root.
use std::{env, fs, io, path::Path, process::Command};

fn copy(src: &Path, dst: &Path) -> io::Result<()> {
    let kind = fs::symlink_metadata(src)?.file_type();
    if kind.is_dir() {
        fs::create_dir_all(dst)?;
        for item in fs::read_dir(src)? {
            let item = item?;
            let name = item.file_name();
            // Skip hidden files and per-project caches created while reviewing a scene.
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            copy(&item.path(), &dst.join(name))?;
        }
    } else if kind.is_file() {
        fs::create_dir_all(dst.parent().unwrap())?;
        fs::copy(src, dst)?;
    } else {
        return Err(io::Error::other(format!(
            "non-regular input {}",
            src.display()
        )));
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    let [build, dest] = args.as_slice() else {
        return Err(io::Error::other("expected BUILD_DIR NEW_OUTPUT_DIR"));
    };
    let dest = Path::new(dest);
    fs::create_dir(dest)?;
    let root = dest.join("rustvideo");
    for binary in ["rve", "rve-media-oracle"] {
        let file = format!("{}{}", binary, env::consts::EXE_SUFFIX);
        let target = root.join("bin").join(&file);
        copy(&Path::new(build).join(&file), &target)?;
        #[cfg(target_os = "macos")]
        {
            // Mach-O linker debug maps can retain private toolchain paths after rustc remapping.
            for (tool, args) in [
                ("/usr/bin/strip", &["-S", "-x"][..]),
                (
                    "/usr/bin/codesign",
                    &["--force", "--sign", "-", "--timestamp=none"][..],
                ),
                ("/usr/bin/codesign", &["--verify", "--strict"][..]),
            ] {
                if !Command::new(tool)
                    .args(args)
                    .arg(&target)
                    .status()?
                    .success()
                {
                    return Err(io::Error::other(format!(
                        "failed to prepare {file} with {tool}"
                    )));
                }
            }
        }
        let bytes = fs::read(&target)?;
        for var in ["HOME", "CARGO_HOME", "CARGO_TARGET_DIR"] {
            if let Ok(value) = env::var(var) {
                if value.len() > 4
                    && Path::new(&value).is_absolute()
                    && bytes.windows(value.len()).any(|s| s == value.as_bytes())
                {
                    return Err(io::Error::other(format!(
                        "{file} retains a local {var} path"
                    )));
                }
            }
        }
    }
    for name in [
        "LICENSE-MIT",
        "LICENSE-APACHE",
        "NOTICE.md",
        "THIRD_PARTY_NOTICES.txt",
        "DEPENDENCIES.tsv",
        "SECURITY.md",
        "CHANGELOG.md",
        "README.md",
        // Keep setup instructions and the offline player next to the editable scenes.
        "INSTALL.md",
        "gallery",
        "CONTRIBUTING.md",
        "SKILL.md",
        "skills",
        "docs",
        "examples/gallery",
        "benchmarks",
        "tools/compose/examples/sky_steps.rs",
        "examples/vector-study",
        "assets/fonts/OFL.txt",
    ] {
        copy(Path::new(name), &root.join(name))?;
    }
    // Prove that the packed binary can discover the embedded workflows away from the source.
    let exe = fs::canonicalize(
        root.join("bin")
            .join(format!("rve{}", env::consts::EXE_SUFFIX)),
    )?;
    for args in [
        vec!["skills", "list"],
        vec!["inspect", "examples/gallery/motion/scene.json"],
    ] {
        let result = Command::new(&exe).current_dir(&root).args(args).output()?;
        if !result.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&result.stderr).to_string(),
            ));
        }
    }
    Ok(())
}
