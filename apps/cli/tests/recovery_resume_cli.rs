//! Exercise explicit CLI recovery against two real process losses.

use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn persisted(root: &Path, id: &str) -> Option<Value> {
    let data = fs::read(root.join(".rve/jobs").join(format!("{id}.json"))).ok()?;
    serde_json::from_slice::<Value>(&data)
        .ok()
        .map(|record| record["status"].clone())
}

fn wait_checkpoint(root: &Path, id: &str) {
    let started = Instant::now();
    loop {
        if let Some(status) = persisted(root, id) {
            let checkpoint = &status["checkpoint"];
            if checkpoint["frames_encoded"].as_u64().unwrap_or(0) >= 30
                && checkpoint["source_identity"].is_string()
                && status["state"] == "running"
            {
                return;
            }
            assert_ne!(
                status["state"], "completed",
                "job completed before process-loss test"
            );
            assert_ne!(status["state"], "failed", "job failed: {status}");
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "checkpoint timeout"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn resume_rejects_duplicate_request_fields_before_opening_registry() {
    let root =
        std::env::temp_dir().join(format!("rve-cli-duplicate-resume-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let request_path = root.join("request.json");
    for (request, duplicate) in [
        (
            r#"{"scene":"missing.json","output":"out.mp4","backend":"cpu","backend":"cpu","resume_job_id":"0123456789abcdef0123456789abcdef","options":{"speed":10,"quantizer":120,"threads":2,"fragment_frames":4,"frame_cache":true,"pipeline":false}}"#,
            "backend",
        ),
        (
            r#"{"scene":"missing.json","output":"out.mp4","backend":"cpu","resume_job_id":"0123456789abcdef0123456789abcdef","options":{"speed":10,"quantizer":120,"threads":1,"threads":2,"fragment_frames":4,"frame_cache":true,"pipeline":false}}"#,
            "threads",
        ),
    ] {
        fs::write(&request_path, request).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("resume-job")
            .arg(&request_path)
            .arg("--root")
            .arg(&root)
            .output()
            .unwrap();
        assert!(!output.status.success());
        let error = String::from_utf8(output.stderr).unwrap();
        // Invalid typed input must be rejected before the job registry can be created.
        assert!(
            error.contains(&format!("duplicate field `{duplicate}`")),
            "{error}"
        );
        assert!(!root.join(".rve").exists());
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn ordinary_foreground_start_and_resume_sigint_wait_for_cancelled_cleanup() {
    // Keep failed-test cleanup bounded to the exact child this test started.
    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
    fs::create_dir_all(&parent).unwrap();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    {
        let root = parent.join(format!("foreground-sigint-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        // 1,000 / 30 seconds stays below the 300-second video-output limit.
        let scene = json!({"schema_version":2,"name":"foreground cancellation",
            "width":64,"height":64,"fps":{"numerator":30,"denominator":1},
            "duration_frames":1000,"background":[0,0,0,1],"fonts":[],
            "layers":[{"id":"moving","content":{"type":"circle","radius":8},
                "color":[1,0,0,1],"transform":{"y":20},
                "animations":[{"property":"x","keyframes":[{"frame":0,"value":8},
                    {"frame":999,"value":50}]}]}]});
        let scene_bytes = serde_json::to_vec(&scene).unwrap();
        fs::write(root.join("scene.json"), &scene_bytes).unwrap();
        let request_path = root.join("request.json");
        let mut request = json!({"scene":"scene.json","output":"result.mp4","backend":"cpu",
            "options":{"speed":10,"quantizer":120,"threads":1,"fragment_frames":4,
                "frame_cache":true,"pipeline":false}});
        for (command, prefix) in [
            ("start-job", "started job "),
            ("resume-job", "resumed job "),
        ] {
            fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
            if command == "resume-job" && rve_render::renderer_fingerprint_is_process_scoped() {
                // Unattested builds intentionally have a different identity after
                // exec. Verify refusal without weakening production resume checks.
                let stderr_path = root.join("process-scope-resume.stderr");
                let mut child = ChildGuard(
                    Command::new(env!("CARGO_BIN_EXE_rve"))
                        .arg(command)
                        .arg(&request_path)
                        .arg("--root")
                        .arg(&root)
                        .stdout(Stdio::null())
                        .stderr(Stdio::from(fs::File::create(&stderr_path).unwrap()))
                        .spawn()
                        .unwrap(),
                );
                let deadline = Instant::now();
                let exit = loop {
                    if let Some(exit) = child.0.try_wait().unwrap() {
                        break exit;
                    }
                    assert!(
                        deadline.elapsed() < Duration::from_secs(60),
                        "resume refusal timed out"
                    );
                    thread::sleep(Duration::from_millis(10));
                };
                assert!(!exit.success());
                let mut error = String::new();
                {
                    use std::io::Read;
                    fs::File::open(&stderr_path)
                        .unwrap()
                        .take(16 * 1024)
                        .read_to_string(&mut error)
                        .unwrap();
                }
                assert!(error.contains("resume inputs, paths, settings, backend, dimensions, timing or engine build changed"), "{error}");
                assert!(!root.join("result.mp4").exists());
                assert_eq!(fs::read(root.join("scene.json")).unwrap(), scene_bytes);
                eprintln!(
                    "SKIP resume-SIGINT runtime: renderer dependency identity is process-scoped; ordinary start cancellation and fail-closed resume rejection were checked. Workspace-scoped resume cancellation remains required."
                );
                break;
            }
            rve_project::FrameCache::new(&root, 1024 * 1024).unwrap();
            let cache_lock = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(root.join(".rve/cache/.write.lock"))
                .unwrap();
            // The existing cache writer lock gates the first miss, regardless of
            // render speed. No production-only test hook or extra CLI option is used.
            cache_lock.lock().unwrap();
            let mut child = ChildGuard(
                Command::new(env!("CARGO_BIN_EXE_rve"))
                    .arg(command)
                    .arg(&request_path)
                    .arg("--root")
                    .arg(&root)
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap(),
            );
            let stderr = child.0.stderr.take().unwrap();
            let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
            let reader = thread::spawn(move || {
                use std::io::Read;
                let mut stderr = BufReader::new(stderr);
                let mut started = String::new();
                let result = (&mut stderr)
                    .take(4097)
                    .read_line(&mut started)
                    .and_then(|_| {
                        if started.len() > 4096 || !started.ends_with('\n') {
                            Err(std::io::Error::other("invalid bounded startup line"))
                        } else {
                            Ok(started)
                        }
                    });
                let _ = started_tx.send(result);
                // Keep draining after the startup line so the child cannot block
                // on a full stderr pipe while it reports cancellation.
                let mut remainder = [0u8; 4096];
                while matches!(stderr.read(&mut remainder), Ok(n) if n > 0) {}
            });
            let started = match started_rx.recv_timeout(Duration::from_secs(60)) {
                Ok(result) => result.unwrap(),
                Err(error) => {
                    // A stuck child cannot leave the stderr read waiting forever.
                    let _ = child.0.kill();
                    let _ = child.0.wait();
                    reader.join().unwrap();
                    panic!("job identifier timeout: {error}");
                }
            };
            let id = started
                .strip_prefix(prefix)
                .expect(&started)
                .trim()
                .to_owned();
            let deadline = Instant::now();
            let child_prefix = format!(".rve-bundle-{}-", child.0.id());
            let owned_stages = loop {
                let status = persisted(&root, &id).expect("admitted job record");
                assert!(
                    !matches!(status["state"].as_str(), Some("failed" | "completed")),
                    "{status}"
                );
                let stages: Vec<_> = fs::read_dir(&root)
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .filter(|path| {
                        path.file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with(&child_prefix)
                    })
                    .collect();
                if status["state"] == "running"
                    && status["checkpoint"]["source_identity"].is_string()
                    && !stages.is_empty()
                {
                    // Record only authenticated bundle stages owned by this child.
                    for stage in &stages {
                        let name = stage.file_name().unwrap().to_str().unwrap();
                        assert_eq!(
                            fs::read(stage.join("owner.lock")).unwrap(),
                            format!("RVE_PRIVATE_STAGE_V1\nbundle\n{name}\n").as_bytes()
                        );
                    }
                    break stages;
                }
                assert!(
                    deadline.elapsed() < Duration::from_secs(60),
                    "gated job readiness timeout"
                );
                thread::sleep(Duration::from_millis(10));
            };
            assert!(
                Command::new("/bin/kill")
                    .args(["-INT", &child.0.id().to_string()])
                    .status()
                    .unwrap()
                    .success()
            );
            // Keep the gate until the CLI has forwarded SIGINT into the durable
            // job, then release it so cooperative worker cleanup can finish.
            let deadline = Instant::now();
            let mut early_exit = None;
            loop {
                if persisted(&root, &id).unwrap()["cancellation_requested"] == true {
                    break;
                }
                if let Some(exit) = child.0.try_wait().unwrap() {
                    // Cancellation may finish between the status read and
                    // try_wait, before the worker reaches the cache write gate.
                    let terminal = persisted(&root, &id).expect("terminal job record");
                    assert_eq!(terminal["state"], "cancelled", "{terminal}");
                    assert_eq!(terminal["cancellation_requested"], true, "{terminal}");
                    early_exit = Some(exit);
                    break;
                }
                assert!(
                    deadline.elapsed() < Duration::from_secs(60),
                    "cancellation forwarding timeout"
                );
                thread::sleep(Duration::from_millis(10));
            }
            drop(cache_lock);
            let deadline = Instant::now();
            let exit = loop {
                if let Some(exit) = early_exit.take() {
                    break exit;
                }
                if let Some(exit) = child.0.try_wait().unwrap() {
                    break exit;
                }
                assert!(
                    deadline.elapsed() < Duration::from_secs(60),
                    "SIGINT cleanup timed out"
                );
                thread::sleep(Duration::from_millis(10));
            };
            reader.join().unwrap();
            assert!(!exit.success());
            let record = persisted(&root, &id).expect("durable terminal record");
            assert_eq!(record["state"], "cancelled", "{record}");
            assert_eq!(record["cancellation_requested"], true, "{record}");
            assert!(!root.join("result.mp4").exists());
            for stage in owned_stages {
                assert!(
                    !stage.exists(),
                    "owned stage survived cancellation: {}",
                    stage.display()
                );
            }
            assert_eq!(fs::read(root.join("scene.json")).unwrap(), scene_bytes);
            // The source identity checkpoint permits a verified cached resume.
            request["resume_job_id"] = json!(id);
        }
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn ordinary_uncached_foreground_sigint_observes_stopped_start_and_resume() {
    use std::io::Read;

    fn control_command(
        program: &str,
        args: &[&str],
        capture: bool,
    ) -> std::io::Result<(std::process::ExitStatus, Vec<u8>)> {
        struct CommandGuard(std::process::Child);
        impl Drop for CommandGuard {
            fn drop(&mut self) {
                // This is only the ps/kill subprocess created by this helper.
                // A reaped PID may already belong to an unrelated process.
                if matches!(self.0.try_wait(), Ok(None)) {
                    let _ = self.0.kill();
                    let deadline = Instant::now();
                    while matches!(self.0.try_wait(), Ok(None))
                        && deadline.elapsed() < Duration::from_secs(2)
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        }
        let mut child = CommandGuard(
            Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .stdout(if capture {
                    Stdio::piped()
                } else {
                    Stdio::null()
                })
                .stderr(Stdio::null())
                .spawn()?,
        );
        let output = if capture {
            let stdout = child.0.stdout.take().expect("captured control stdout");
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            thread::spawn(move || {
                let mut bytes = Vec::new();
                let result = stdout.take(4097).read_to_end(&mut bytes).and_then(|_| {
                    if bytes.len() > 4096 {
                        Err(std::io::Error::other(
                            "control command output exceeded 4096 bytes",
                        ))
                    } else {
                        Ok(bytes)
                    }
                });
                let _ = tx.send(result);
            });
            Some(rx)
        } else {
            None
        };
        let started = Instant::now();
        let budget = Duration::from_secs(10);
        let exit = loop {
            if let Some(exit) = child.0.try_wait()? {
                break exit;
            }
            if started.elapsed() >= budget {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "control subprocess timed out",
                ));
            }
            thread::sleep(Duration::from_millis(5));
        };
        let bytes = match output {
            Some(rx) => rx
                .recv_timeout(budget.saturating_sub(started.elapsed()))
                .map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "control output read timed out",
                    )
                })??,
            None => Vec::new(),
        };
        Ok((exit, bytes))
    }

    struct OwnedChild {
        child: std::process::Child,
        reader: Option<thread::JoinHandle<()>>,
    }
    impl Drop for OwnedChild {
        fn drop(&mut self) {
            // A panic while the test-owned process is stopped must not strand it.
            // Never signal a reaped PID which the OS may already have reused.
            if matches!(self.child.try_wait(), Ok(None)) {
                let _ =
                    control_command("/bin/kill", &["-CONT", &self.child.id().to_string()], false);
                let _ = self.child.kill();
                // Do not hang the test if the OS cannot reap even after kill.
                let deadline = Instant::now();
                while matches!(self.child.try_wait(), Ok(None))
                    && deadline.elapsed() < Duration::from_secs(2)
                {
                    thread::sleep(Duration::from_millis(5));
                }
            }
            if let Some(reader) = self.reader.take() {
                // A descendant retaining stderr or a failed child wait must not
                // make cleanup wait indefinitely for the drain thread.
                if reader.is_finished() {
                    let _ = reader.join();
                }
            }
        }
    }
    enum Outcome {
        Cancelled(String),
        CompletedBeforeCancellation,
    }
    fn wait_exit(child: &mut OwnedChild) -> std::process::ExitStatus {
        let deadline = Instant::now();
        loop {
            if let Some(exit) = child.child.try_wait().unwrap() {
                return exit;
            }
            assert!(
                deadline.elapsed() < Duration::from_secs(60),
                "owned child exit timeout"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
    fn signal(child: &OwnedChild, value: &str) {
        assert!(
            control_command("/bin/kill", &[value, &child.child.id().to_string()], false)
                .expect("bounded kill subprocess failed")
                .0
                .success(),
            "could not signal test-owned child"
        );
    }
    fn attempt(root: &Path, request: &Value, command: &str) -> Outcome {
        let request_path = root.join("request.json");
        fs::write(&request_path, serde_json::to_vec(request).unwrap()).unwrap();
        let mut child = OwnedChild {
            child: Command::new(env!("CARGO_BIN_EXE_rve"))
                .arg(command)
                .arg(&request_path)
                .arg("--root")
                .arg(root)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
            reader: None,
        };
        let stderr = child.child.stderr.take().unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        child.reader = Some(thread::spawn(move || {
            let mut stderr = BufReader::new(stderr);
            let mut first = String::new();
            let line = (&mut stderr)
                .take(4097)
                .read_line(&mut first)
                .and_then(|_| {
                    if first.len() > 4096 || !first.ends_with('\n') {
                        Err(std::io::Error::other("invalid bounded startup line"))
                    } else {
                        Ok(first)
                    }
                });
            let _ = tx.send(line);
            let mut buffer = [0u8; 4096];
            while matches!(stderr.read(&mut buffer), Ok(n) if n > 0) {}
        }));
        let first = rx
            .recv_timeout(Duration::from_secs(60))
            .expect("owned child startup timeout")
            .unwrap();
        let prefix = if command == "start-job" {
            "started job "
        } else {
            "resumed job "
        };
        let id = first.strip_prefix(prefix).expect(&first).trim().to_owned();
        let deadline = Instant::now();
        loop {
            let record = persisted(root, &id).expect("admitted job record");
            if record["state"] == "completed" {
                assert!(wait_exit(&mut child).success());
                return Outcome::CompletedBeforeCancellation;
            }
            assert_ne!(record["state"], "failed", "{record}");
            if record["state"] == "running" && record["checkpoint"]["source_identity"].is_string() {
                break;
            }
            if let Some(exit) = child.child.try_wait().unwrap() {
                let terminal = persisted(root, &id).unwrap();
                assert_eq!(terminal["state"], "completed", "{terminal}");
                assert!(exit.success());
                return Outcome::CompletedBeforeCancellation;
            }
            assert!(
                deadline.elapsed() < Duration::from_secs(60),
                "source readiness timeout"
            );
            thread::sleep(Duration::from_millis(5));
        }
        signal(&child, "-STOP");
        let deadline = Instant::now();
        loop {
            if child.child.try_wait().unwrap().is_some() {
                let record = persisted(root, &id).unwrap();
                assert_eq!(record["state"], "completed", "{record}");
                return Outcome::CompletedBeforeCancellation;
            }
            // A successful STOP request alone is not proof that all child threads stopped.
            let (status, output) = control_command(
                "/bin/ps",
                &["-p", &child.child.id().to_string(), "-o", "stat="],
                true,
            )
            .expect("ps observation unavailable; uncached SIGINT remains unverified");
            if !status.success() {
                if let Some(exit) = child.child.try_wait().unwrap() {
                    let terminal = persisted(root, &id).unwrap();
                    assert_eq!(terminal["state"], "completed", "{terminal}");
                    assert!(exit.success());
                    return Outcome::CompletedBeforeCancellation;
                }
                panic!("ps stat observation unsupported; uncached SIGINT remains unverified");
            }
            if String::from_utf8(output).unwrap().contains('T') {
                break;
            }
            assert!(
                deadline.elapsed() < Duration::from_secs(60),
                "owned child STOP observation timeout"
            );
            thread::sleep(Duration::from_millis(5));
        }
        // Re-read only after STOP was observed. Terminal completion is a bounded
        // retry, never evidence that cancellation worked.
        let stopped = persisted(root, &id).unwrap();
        if stopped["state"] == "completed" {
            signal(&child, "-CONT");
            assert!(wait_exit(&mut child).success());
            return Outcome::CompletedBeforeCancellation;
        }
        assert_eq!(stopped["state"], "running", "{stopped}");
        assert!(stopped["checkpoint"]["source_identity"].is_string());
        let prefix = format!(".rve-bundle-{}-", child.child.id());
        let stages: Vec<_> = fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(&prefix)
            })
            .collect();
        if stages.is_empty() && root.join("result.mp4").exists() {
            // Publication can precede the terminal record by a few instructions.
            signal(&child, "-CONT");
            assert!(wait_exit(&mut child).success());
            assert_eq!(persisted(root, &id).unwrap()["state"], "completed");
            return Outcome::CompletedBeforeCancellation;
        }
        assert!(
            !stages.is_empty(),
            "no live owned bundle stage at stopped readiness"
        );
        for stage in &stages {
            let name = stage.file_name().unwrap().to_str().unwrap();
            assert_eq!(
                fs::read(stage.join("owner.lock")).unwrap(),
                format!("RVE_PRIVATE_STAGE_V1\nbundle\n{name}\n").as_bytes()
            );
        }
        // SIGINT is pending while this exact child is stopped; CONT lets the
        // installed handler and ordinary uncached worker observe cancellation.
        signal(&child, "-INT");
        signal(&child, "-CONT");
        let exit = wait_exit(&mut child);
        let terminal = persisted(root, &id).unwrap();
        if terminal["state"] == "completed" {
            assert!(exit.success());
            return Outcome::CompletedBeforeCancellation;
        }
        assert!(!exit.success());
        assert_eq!(terminal["state"], "cancelled", "{terminal}");
        assert_eq!(terminal["cancellation_requested"], true, "{terminal}");
        assert!(!root.join("result.mp4").exists());
        for stage in stages {
            assert!(
                !stage.exists(),
                "owned stage survived uncached cancellation: {}",
                stage.display()
            );
        }
        Outcome::Cancelled(id)
    }
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
    fs::create_dir_all(&parent).unwrap();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    for retry in 0..3 {
        let root = parent.join(format!(
            "uncached-sigint-{}-{nonce}-{retry}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        // Each possible output is 900/30 = 30 seconds, including completion-race retries.
        let scene = json!({"schema_version":2,"name":"uncached signal observation","width":320,"height":180,
            "fps":{"numerator":30,"denominator":1},"duration_frames":900,"background":[0,0,0,1],"fonts":[],
            "layers":[{"id":"moving","content":{"type":"circle","radius":8},"color":[1,0,0,1],"transform":{"y":20},
                "animations":[{"property":"x","keyframes":[{"frame":0,"value":8},{"frame":899,"value":300}]}]}]});
        let original = serde_json::to_vec(&scene).unwrap();
        fs::write(root.join("scene.json"), &original).unwrap();
        let mut request = json!({"scene":"scene.json","output":"result.mp4","backend":"cpu",
            "options":{"speed":10,"quantizer":120,"threads":1,"fragment_frames":4,"frame_cache":false,"pipeline":false}});
        let Outcome::Cancelled(id) = attempt(&root, &request, "start-job") else {
            fs::remove_dir_all(&root).unwrap();
            continue;
        };
        request["resume_job_id"] = json!(id);
        if rve_render::renderer_fingerprint_is_process_scoped() {
            // Process-scoped provenance must refuse exec-based resume; it cannot
            // be bypassed to make the resumed-cancellation half appear verified.
            fs::write(
                root.join("request.json"),
                serde_json::to_vec(&request).unwrap(),
            )
            .unwrap();
            let error_path = root.join("resume-refusal.stderr");
            let mut child = OwnedChild {
                child: Command::new(env!("CARGO_BIN_EXE_rve"))
                    .arg("resume-job")
                    .arg(root.join("request.json"))
                    .arg("--root")
                    .arg(&root)
                    .stdout(Stdio::null())
                    .stderr(Stdio::from(fs::File::create(&error_path).unwrap()))
                    .spawn()
                    .unwrap(),
                reader: None,
            };
            assert!(!wait_exit(&mut child).success());
            let mut error = String::new();
            fs::File::open(error_path)
                .unwrap()
                .take(16 * 1024)
                .read_to_string(&mut error)
                .unwrap();
            assert!(error.contains("resume inputs, paths, settings, backend, dimensions, timing or engine build changed"), "{error}");
            assert!(!root.join("result.mp4").exists());
            assert_eq!(fs::read(root.join("scene.json")).unwrap(), original);
            drop(child);
            fs::remove_dir_all(&root).unwrap();
            eprintln!(
                "SKIP uncached resume-SIGINT runtime: process-scoped renderer; uncached start cancellation and resume refusal verified. Workspace-scoped resume cancellation remains required."
            );
            return;
        }
        match attempt(&root, &request, "resume-job") {
            Outcome::Cancelled(_) => {
                assert_eq!(fs::read(root.join("scene.json")).unwrap(), original);
                fs::remove_dir_all(&root).unwrap();
                return;
            }
            Outcome::CompletedBeforeCancellation => {
                fs::remove_dir_all(&root).unwrap();
            }
        }
    }
    panic!("uncached jobs won all three completion races; SIGINT cancellation was not verified");
}

#[test]
fn explicit_resume_survives_two_process_losses_and_rejects_changed_settings() {
    let retain = std::env::var_os("RVE_KEEP_BATCH_RECOVERY_ARTIFACTS").is_some();
    let root = if retain {
        // Keep the real resumed movie for an independent decoder verification.
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../artifacts/protected-batch-recovery-v1/project")
    } else {
        std::env::temp_dir().join(format!("rve-cli-resume-{}", std::process::id()))
    };
    fs::create_dir(&root).unwrap();
    let scene = json!({"schema_version":2,"name":"CLI loss test","width":64,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1000,"background":[0,0,0,1],"fonts":[],
        "layers":[{"id":"moving","content":{"type":"circle","radius":8},"color":[1,0,0,1],
        "transform":{"y":20},"animations":[{"property":"x","keyframes":[{"frame":0,"value":8},{"frame":999,"value":50}]}]}]});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    let mut agent = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["agent", "--root"])
        .arg(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = agent.stdin.take().unwrap();
    let mut output = BufReader::new(agent.stdout.take().unwrap());
    let mut request = json!({"scene":"scene.json","output":"result.mp4","backend":"cpu",
        "options":{"speed":10,"quantizer":120,"threads":2,"fragment_frames":4,"frame_cache":true,"pipeline":false}});
    writeln!(
        input,
        "{}",
        json!({"id":1,"op":"render_video","args":request})
    )
    .unwrap();
    input.flush().unwrap();
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    let response: Value = serde_json::from_str(&line).unwrap();
    let initial = response["result"]["job_id"]
        .as_str()
        .expect("job submitted")
        .to_owned();
    wait_checkpoint(&root, &initial);
    // Kill the process that owns the running worker, rather than simulating a status.
    agent.kill().unwrap();
    agent.wait().unwrap();
    request["resume_job_id"] = json!(initial);
    let request_path = root.join("request.json");
    fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
    // Batch recovery is an explicit preservation policy, not a new default.
    let denied_batch = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("resume-job")
        .arg(&request_path)
        .arg("--root")
        .arg(&root)
        .args(["--cache-batch-size", "8"])
        .output()
        .unwrap();
    assert!(!denied_batch.status.success());
    assert!(!root.join("result.mp4").exists());
    let mut resumed = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("resume-job")
        .arg(&request_path)
        .arg("--root")
        .arg(&root)
        .arg("--preserve-recovery-cache")
        .args(["--cache-batch-size", "8"])
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(resumed.stderr.take().unwrap());
    let mut started = String::new();
    stderr.read_line(&mut started).unwrap();
    let second = started
        .strip_prefix("resumed job ")
        .expect("durable resumed id")
        .trim()
        .to_owned();
    wait_checkpoint(&root, &second);
    resumed.kill().unwrap();
    resumed.wait().unwrap();
    request["resume_job_id"] = json!(second);
    let mut incomplete = request.clone();
    incomplete["options"]
        .as_object_mut()
        .unwrap()
        .remove("threads");
    fs::write(&request_path, serde_json::to_vec(&incomplete).unwrap()).unwrap();
    let missing = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("resume-job")
        .arg(&request_path)
        .arg("--root")
        .arg(&root)
        .arg("--preserve-recovery-cache")
        .output()
        .unwrap();
    assert!(!missing.status.success());
    assert!(!root.join("result.mp4").exists());
    let mut changed = request.clone();
    changed["options"]["quantizer"] = json!(119);
    fs::write(&request_path, serde_json::to_vec(&changed).unwrap()).unwrap();
    let denied = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("resume-job")
        .arg(&request_path)
        .arg("--root")
        .arg(&root)
        .arg("--preserve-recovery-cache")
        .output()
        .unwrap();
    assert!(!denied.status.success());
    assert!(!root.join("result.mp4").exists());
    fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
    let final_run = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("resume-job")
        .arg(&request_path)
        .arg("--root")
        .arg(&root)
        .arg("--preserve-recovery-cache")
        .args(["--cache-batch-size", "8"])
        .output()
        .unwrap();
    assert!(
        final_run.status.success(),
        "{}",
        String::from_utf8_lossy(&final_run.stderr)
    );
    let result: Value = serde_json::from_slice(&final_run.stdout).unwrap();
    assert_eq!(result["state"], "completed");
    assert_eq!(result["cache_batch_size"], 8);
    assert_eq!(result["resume_from"], second);
    assert_eq!(result["stats"]["frames_encoded"], 1000);
    assert!(result["stats"]["cache_hits"].as_u64().unwrap() > 0);
    assert!(root.join("result.mp4").is_file());
    let before = fs::read(root.join("result.mp4")).unwrap();
    // A repeated resume cannot overwrite an already published movie.
    let repeated = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("resume-job")
        .arg(&request_path)
        .arg("--root")
        .arg(&root)
        .arg("--preserve-recovery-cache")
        .output()
        .unwrap();
    assert!(!repeated.status.success());
    assert_eq!(fs::read(root.join("result.mp4")).unwrap(), before);
    if retain {
        eprintln!("BATCH_RECOVERY_ARTIFACTS={}", root.display());
    } else {
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn scene20_cli_start_and_two_resumes_keep_protocol_isolation() {
    let root = std::env::temp_dir().join(format!("rve-cli-scene20-resume-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let scene = json!({"schema_version":20,"name":"exact CLI loss test","width":64,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1000,"background":[0,0,0,1],"fonts":[],
        "layers":[{"id":"moving","content":{"type":"circle","radius":8},"color":[1,0,0,1],
        "transform":{"y":20},"animations":[{"property":"x","keyframes":[{"frame":0,"value":8},{"frame":999,"value":50}]}]},
        {"id":"precise","content":{"type":"rect","width":1,"height":1},"color":[1,1,1,1],"transform":{"x":99999999.99999999}}]});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    let decoded =
        rve_scene::parse_scene_bytes(&fs::read(root.join("scene.json")).unwrap()).unwrap();
    assert_eq!(
        decoded.layers[1].transform.x.to_bits(),
        100_000_000_f64.to_bits() - 1
    );
    let mut request = json!({"scene":"scene.json","output":"result.mp4","backend":"cpu",
        "options":{"speed":10,"quantizer":120,"threads":2,"fragment_frames":4,"frame_cache":true,"pipeline":false}});
    let request_path = root.join("request.json");
    fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
    let mut first = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("start-job")
        .arg(&request_path)
        .arg("--root")
        .arg(&root)
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(first.stderr.take().unwrap());
    let mut started = String::new();
    stderr.read_line(&mut started).unwrap();
    let first_id = started
        .strip_prefix("started job ")
        .expect("durable job ID")
        .trim()
        .to_owned();
    wait_checkpoint(&root, &first_id);
    first.kill().unwrap();
    first.wait().unwrap();

    request["resume_job_id"] = json!(first_id);
    fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
    let mut second = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("resume-job")
        .arg(&request_path)
        .arg("--root")
        .arg(&root)
        .arg("--preserve-recovery-cache")
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(second.stderr.take().unwrap());
    let mut started = String::new();
    stderr.read_line(&mut started).unwrap();
    let second_id = started
        .strip_prefix("resumed job ")
        .expect("durable resumed ID")
        .trim()
        .to_owned();
    wait_checkpoint(&root, &second_id);
    second.kill().unwrap();
    second.wait().unwrap();

    request["resume_job_id"] = json!(second_id);
    fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("resume-job")
        .arg(&request_path)
        .arg("--root")
        .arg(&root)
        .arg("--preserve-recovery-cache")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let result: Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(result["state"], "completed");
    assert_eq!(result["stats"]["frames_encoded"], 1000);
    assert!(result["stats"]["cache_hits"].as_u64().unwrap() > 0);
    let before = fs::read(root.join("result.mp4")).unwrap();
    let repeated = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("resume-job")
        .arg(&request_path)
        .arg("--root")
        .arg(&root)
        .output()
        .unwrap();
    assert!(!repeated.status.success());
    assert_eq!(fs::read(root.join("result.mp4")).unwrap(), before);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rf64_job_resume_requires_explicit_budget_and_matching_snapshot() {
    let retain = std::env::var_os("RVE_KEEP_RF64_RECOVERY_ARTIFACTS").is_some();
    let root = if retain {
        // Artifact mode creates an exclusive, predictable directory on the project SSD.
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/rf64-job-recovery-v1")
    } else {
        std::env::temp_dir().join(format!("rve-cli-rf64-resume-{}", std::process::id()))
    };
    fs::create_dir(&root).unwrap();
    let samples = 100_000u64;
    let data_bytes = samples * 2;
    let mut wav = Vec::new();
    // A small real RF64 source exercises the same parser and snapshot identity as a large file.
    wav.extend_from_slice(b"RF64");
    wav.extend_from_slice(&u32::MAX.to_le_bytes());
    wav.extend_from_slice(b"WAVEds64");
    wav.extend_from_slice(&28u32.to_le_bytes());
    wav.extend_from_slice(&(data_bytes + 72).to_le_bytes());
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    wav.extend_from_slice(&samples.to_le_bytes());
    wav.extend_from_slice(&0u32.to_le_bytes());
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1000u32.to_le_bytes());
    wav.extend_from_slice(&2000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&u32::MAX.to_le_bytes());
    for _ in 0..samples {
        wav.extend_from_slice(&16384i16.to_le_bytes());
    }
    let audio_path = root.join("input.wav");
    fs::write(&audio_path, &wav).unwrap();
    let scene = json!({"schema_version":3,"name":"RF64 recovery","width":64,"height":64,
        "fps":{"numerator":10,"denominator":1},"duration_frames":1000,"background":[0,0,0,1],"fonts":[],
        "layers":[{"id":"moving","content":{"type":"circle","radius":8},"color":[1,0,0,1],
        "transform":{"y":20},"animations":[{"property":"x","keyframes":[{"frame":0,"value":8},{"frame":999,"value":50}]}]}],
        "audio":{"sample_rate":1000,"channels":1,"assets":[{"id":"voice","path":"input.wav"}],
        "tracks":[{"id":"voice","asset":"voice","start_frame":0,"end_frame":1000,"channel_map":[[1]]}],"word_cues":[]}});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    let mut request = json!({"scene":"scene.json","output":"result.mp4","audio_output":"result.wav","sync_manifest":"sync.json","backend":"cpu",
        "options":{"speed":10,"quantizer":120,"threads":2,"fragment_frames":4,"frame_cache":false,"pipeline":false}});
    let request_path = root.join("request.json");
    fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
    let mut first = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("start-job")
        .arg(&request_path)
        .arg("--root")
        .arg(&root)
        .args(["--rf64-input-max-bytes", "1048576"])
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(first.stderr.take().unwrap());
    let mut started = String::new();
    stderr.read_line(&mut started).unwrap();
    let id = started
        .strip_prefix("started job ")
        .expect(&started)
        .trim()
        .to_owned();
    wait_checkpoint(&root, &id);
    // SIGKILL tests recovery of a genuinely interrupted worker and its owned stages.
    first.kill().unwrap();
    first.wait().unwrap();
    request["resume_job_id"] = json!(id);
    fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
    let resume = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("resume-job")
            .arg(&request_path)
            .arg("--root")
            .arg(&root)
            .args(args)
            .output()
            .unwrap()
    };
    assert!(!resume(&[]).status.success());
    assert!(!resume(&["--rf64-input-max-bytes", "100"]).status.success());
    let mut changed = wav.clone();
    *changed.last_mut().unwrap() ^= 1;
    fs::write(&audio_path, &changed).unwrap();
    let stale = resume(&["--rf64-input-max-bytes", "2097152"]);
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("resume inputs"));
    assert!(!root.join("result.mp4").exists());
    fs::write(&audio_path, &wav).unwrap();
    #[cfg(unix)]
    {
        // A signal after admission requests cooperative cancellation and leaves no bundle.
        let mut second = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("resume-job")
            .arg(&request_path)
            .arg("--root")
            .arg(&root)
            .args(["--rf64-input-max-bytes", "2097152"])
            .stderr(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut stderr = BufReader::new(second.stderr.take().unwrap());
        let mut started = String::new();
        stderr.read_line(&mut started).unwrap();
        let second_id = started
            .strip_prefix("resumed job ")
            .expect(&started)
            .trim()
            .to_owned();
        wait_checkpoint(&root, &second_id);
        assert!(
            Command::new("/bin/kill")
                .args(["-INT", &second.id().to_string()])
                .status()
                .unwrap()
                .success()
        );
        let start = Instant::now();
        let exit = loop {
            if let Some(status) = second.try_wait().unwrap() {
                break status;
            }
            if start.elapsed() > Duration::from_secs(60) {
                second.kill().unwrap();
                panic!("SIGINT did not stop the running job");
            }
            thread::sleep(Duration::from_millis(10));
        };
        assert!(!exit.success());
        assert_eq!(persisted(&root, &second_id).unwrap()["state"], "cancelled");
        assert!(!root.join("result.mp4").exists() && !root.join("result.wav").exists());
        request["resume_job_id"] = json!(second_id);
        fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
    }
    // A larger per-attempt quota is allowed when the captured source identity is unchanged.
    let result = resume(&["--rf64-input-max-bytes", "2097152"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let status: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(status["state"], "completed");
    assert_eq!(status["resume_from"], request["resume_job_id"]);
    assert_eq!(status["stats"]["frames_encoded"], 1000);
    let mut reader = rve_audio::WavSource::new(
        fs::File::open(root.join("result.wav")).unwrap(),
        &rve_audio::AudioLimits::default(),
    )
    .unwrap();
    assert_eq!(reader.total_samples(), samples);
    let mut read = 0usize;
    while let Some(block) = rve_audio::AudioSource::read_block(&mut reader, 4096).unwrap() {
        assert!(
            block
                .samples
                .iter()
                .all(|sample| (*sample - 0.5).abs() < 1.0 / 32768.0)
        );
        read += block.samples.len();
    }
    assert_eq!(read as u64, samples);
    let manifest: Value =
        serde_json::from_slice(&fs::read(root.join("sync.json")).unwrap()).unwrap();
    assert_eq!(manifest["audio"]["sample_frames"], samples);
    assert_eq!(manifest["video"]["frames"], 1000);
    let before = fs::read(root.join("result.mp4")).unwrap();
    assert!(
        !resume(&["--rf64-input-max-bytes", "2097152"])
            .status
            .success()
    );
    assert_eq!(fs::read(root.join("result.mp4")).unwrap(), before);
    if retain {
        eprintln!("RF64_JOB_RECOVERY_ARTIFACTS={}", root.display());
    } else {
        fs::remove_dir_all(root).unwrap();
    }
}
