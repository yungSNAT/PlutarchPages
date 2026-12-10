//! A bad control configuration stops the launch with clap's usage error and status, before any window opens.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn a_control_port_that_is_not_a_port_is_a_usage_error() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_pdfcraft"))
        .args(["--control", "not-a-port"])
        .env_remove("PDFCRAFT_CONTROL_TOKEN")
        .env_remove("PDFCRAFT_CONTROL_TOKEN_FILE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("pdfcraft --control not-a-port did not exit: it started the app instead");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let out = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.starts_with("error: "), "{stderr}");
    assert!(stderr.contains("not-a-port"), "the message names the bad value: {stderr}");
    assert!(stderr.trim_end().ends_with("For more information, try '--help'."), "{stderr}");
}
