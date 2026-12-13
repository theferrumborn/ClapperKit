//! Optional host entry point. Keep experimental GPU consent outside the
//! safe engine. The binary and embedded host parse the exact same CLI.
#![cfg(all(feature = "embedded-cli", not(test)))]

include!("main.rs");

/// Execute the CLI with the current process arguments, including its exit policy.
/// Initialize any experimental adapter before calling this entry point.
pub fn run_from_process() {
    main();
}
