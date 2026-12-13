# Contributing

Use Rust 1.100 or newer. Keep changes scoped. Include a minimal editable reproduction and a regression test. Use local relative paths and synthetic inputs you have rights to redistribute. Give each command argument help and describe the file effect. Preserve CPU reference behavior and report GPU and driver information where relevant.

```sh
cargo build --locked --profile fast-release -p rve-cli --bin rve
cargo test --locked -p rve-cli --bin rve --test docs_lint --test agent_entry
cargo test --locked -p rve-scene --test reference_doc --test documented_limits
cargo test --locked -p rve-compose --test reference_doc
cargo deny check
```

On macOS also run the native_audio_export integration test. Keep local benchmark media out of commits. Record exact commands, skipped checks and observed failures.
