//! A native build has nothing to run; it says how to build the web app and exits cleanly.

#![cfg(not(target_arch = "wasm32"))]

#[test]
fn a_native_build_points_at_trunk() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pdfcraft-web")).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("pdfcraft-web targets wasm32") && text.contains("trunk serve"), "{text}");
}
