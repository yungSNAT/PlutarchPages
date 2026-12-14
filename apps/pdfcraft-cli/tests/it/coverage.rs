//! Options and replies the other command tests don't reach: the full `--version` text, `edit`'s
//! `--password` and `--author`, `split --before`, `combine` without `--out`, and `ui` talking to a
//! stand-in for the app.

use std::path::PathBuf;
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_pdfcraft-cli");

/// A PDF of `n` empty 200 × 300 pt pages.
fn pages(n: usize) -> Vec<u8> {
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 3 + i)).collect();
    let mut objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        format!("<< /Type /Pages /Kids [{}] /Count {n} /MediaBox [0 0 200 300] >>", kids.join(" ")),
    ];
    objs.extend((0..n).map(|_| "<< /Type /Page /Parent 2 0 R >>".to_string()));
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    out
}

/// A fresh folder for one test.
fn dir(test: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pdfcraft-cli-coverage-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn run(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(BIN).args(args).output().unwrap()
}

fn os(s: &str) -> &std::ffi::OsStr {
    std::ffi::OsStr::new(s)
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn version_names_the_issue_tracker_source_and_upstream() {
    let out = Command::new(BIN).arg("--version").output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let text = String::from_utf8_lossy(&out.stdout);
    for label in ["pdfcraft-cli ", "Issues:", "Source:", "Upstream:"] {
        assert!(text.contains(label), "{label} missing from {text:?}");
    }
}

#[test]
fn edit_takes_a_password_and_an_author() {
    let d = dir("edit");
    let (input, output) = (d.join("in.pdf"), d.join("out.pdf"));
    std::fs::write(&input, pages(1)).unwrap();
    let out =
        Command::new(BIN).arg("edit").arg(&input).args(["--password", "unused", "--author", "Plutarch", "--out"]).arg(&output).output().unwrap();
    // Both options are taken; whether an unencrypted file accepts a password is the engine's call.
    assert!(!stderr(&out).contains("unknown option"), "{}", stderr(&out));
    assert_eq!(out.status.success(), output.is_file(), "{}", stderr(&out));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn split_before_a_page_and_combine_without_out() {
    let d = dir("split");
    let input = d.join("doc.pdf");
    std::fs::write(&input, pages(3)).unwrap();
    let out = Command::new(BIN).arg("split").arg(&input).args(["--before", "2", "--out-dir"]).arg(&d).output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(d.join("doc-p1.pdf").is_file() && d.join("doc-p2-3.pdf").is_file(), "{}", String::from_utf8_lossy(&out.stdout));

    let out = run(&[os("combine"), input.as_os_str(), input.as_os_str()]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("combine: missing --out"), "{}", stderr(&out));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn ui_refuses_a_control_path_that_is_a_folder() {
    let d = dir("ui-folder");
    let out = run(&[os("ui"), os("--control"), d.as_os_str(), os("state")]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("not a regular file"), "{}", stderr(&out));
    let _ = std::fs::remove_dir_all(d);
}

/// A control file naming `port`, private to this user as the app writes it.
#[cfg(unix)]
fn control_file(d: &std::path::Path, port: u16) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let file = d.join("control.json");
    std::fs::write(&file, format!(r#"{{"port":{port},"token":"t0ken","pid":1}}"#)).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    file
}

/// Answer the CLI's two requests (auth, then the method) with `reply` to the second, as the app
/// would; returns the method line the CLI sent.
#[cfg(unix)]
fn stand_in_app(reply: &'static str) -> (u16, std::thread::JoinHandle<String>) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut write = stream.try_clone().unwrap();
        let mut lines = BufReader::new(stream).lines();
        let _auth = lines.next().unwrap().unwrap();
        writeln!(write, r#"{{"jsonrpc":"2.0","id":1,"result":true}}"#).unwrap();
        let method = lines.next().unwrap().unwrap();
        writeln!(write, "{reply}").unwrap();
        method
    });
    (port, handle)
}

#[cfg(unix)]
#[test]
fn ui_reports_bad_parameters_app_errors_and_an_undecodable_screenshot() {
    let d = dir("ui-app");
    // A parameter that isn't key=value is refused before anything is sent.
    let file = control_file(&d, 9);
    let out = run(&[os("ui"), os("--control"), file.as_os_str(), os("click"), os("nokey")]);
    assert!(stderr(&out).contains("ui: expected key=value, got \"nokey\""), "{}", stderr(&out));

    let (port, app) = stand_in_app(r#"{"jsonrpc":"2.0","id":2,"error":{"code":-1,"message":"no such control"}}"#);
    let file = control_file(&d, port);
    let out = run(&[os("ui"), os("--control"), file.as_os_str(), os("click"), os("id=7")]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("no such control"), "{}", stderr(&out));
    assert!(app.join().unwrap().contains(r#""method":"ui.click""#));

    let (port, app) = stand_in_app(r#"{"jsonrpc":"2.0","id":2,"result":{"png_base64":"*not base64*"}}"#);
    let file = control_file(&d, port);
    let png = d.join("shot.png");
    let out = run(&[os("ui"), os("--control"), file.as_os_str(), os("--out"), png.as_os_str(), os("screenshot")]);
    assert!(!out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(!png.exists(), "nothing is written for a reply that isn't base64");
    app.join().unwrap();
    let _ = std::fs::remove_dir_all(d);
}
