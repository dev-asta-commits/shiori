//! Runs the PTY smoke driver (python3) against the built binary.

use std::path::Path;
use std::process::Command;

#[test]
fn pty_lifecycle_smoke() {
    let bin = env!("CARGO_BIN_EXE_shiori");
    let vault = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/vault");
    let driver = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pty_driver.py");
    let out = Command::new("python3")
        .arg(&driver)
        .arg(bin)
        .arg(&vault)
        .output()
        .expect("python3 is required for the PTY smoke test");
    println!("stdout:\n{}", String::from_utf8_lossy(&out.stdout));
    println!("stderr:\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "PTY smoke driver failed");
    let stdout = String::from_utf8_lossy(&out.stdout);
    for marker in [
        "pty basic ok",
        "pty ctrl+c ok",
        "pty modals ok",
        "pty resize ok",
        "pty editor ok",
        "pty suspend ok",
    ] {
        assert!(
            stdout.contains(marker),
            "missing `{marker}` in PTY driver output:\n{stdout}"
        );
    }
}
