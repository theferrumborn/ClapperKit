#![cfg(unix)]

use std::{
    fs,
    os::unix::fs::symlink,
    path::PathBuf,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        // Clean up even when a timed subprocess or an assertion fails.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_with_timeout(mut command: Command) -> Output {
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() >= deadline {
            // Terminate only the test's own blocked child before failing.
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("CLI did not reject its input before the timeout");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn fifo_recipe_input_fails_without_publishing() {
    let root = std::env::temp_dir().join(format!("rve-cli-fifo-e2e-{}", std::process::id()));
    // Install the cleanup guard only after creating a directory we own.
    fs::create_dir(&root).unwrap();
    let fixture = Fixture(root);
    let fifo = fixture.0.join("recipe.fifo");
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRUSR).unwrap();
    let alias = fixture.0.join("alias");
    symlink(&fifo, &alias).unwrap();
    let request = fixture.0.join("request.json");
    let output = fixture.0.join("output.json");
    let regular_scene = fixture.0.join("regular.scene.json");
    // A real regular scene is a positive control for the project reader.
    fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/layer-stagger/scene.json"),
        &regular_scene,
    )
    .unwrap();
    let mut regular = Command::new(env!("CARGO_BIN_EXE_rve"));
    regular.arg("validate").arg(&regular_scene);
    assert!(run_with_timeout(regular).status.success());
    // A writer is deliberately absent; following a symlink must not reintroduce a hang.
    for input in [&fifo, &alias] {
        let mut compile = Command::new(env!("CARGO_BIN_EXE_rve"));
        compile
            .args(["styles", "compile"])
            .arg(input)
            .arg(&request)
            .arg("--output")
            .arg(&output);
        let result = run_with_timeout(compile);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("regular file"));
        assert!(!output.exists());
        // Scene validation uses a separate project-level bounded reader.
        let mut validate = Command::new(env!("CARGO_BIN_EXE_rve"));
        validate.arg("validate").arg(input);
        let result = run_with_timeout(validate);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("regular file"));
    }
}
