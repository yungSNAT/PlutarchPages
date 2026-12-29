//! Options and replies the other command tests don't reach: the full `--version` text, `edit`'s
//! `--password` and `--author`, `split --before`, `combine` without `--out`, and `ui` talking to a
//! stand-in for the app.

use super::split::fixture as pages;
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_pdfcraft-cli");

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
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let (input, output) = (d.join("in.pdf"), d.join("out.pdf"));
    std::fs::write(&input, pages(1)).unwrap();
    let out =
        Command::new(BIN).arg("edit").arg(&input).args(["--password", "unused", "--author", "Plutarch", "--out"]).arg(&output).output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let info = pdfcraft_render::inspect(std::sync::Arc::new(std::fs::read(output).unwrap()), None).unwrap();
    assert_eq!(info.author.as_deref(), Some("Plutarch"));
}

#[test]
fn split_before_a_page_and_combine_without_out() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let input = d.join("doc.pdf");
    std::fs::write(&input, pages(3)).unwrap();
    let out = Command::new(BIN).arg("split").arg(&input).args(["--before", "2", "--out-dir"]).arg(d).output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(d.join("doc-p1.pdf").is_file() && d.join("doc-p2-3.pdf").is_file(), "{}", String::from_utf8_lossy(&out.stdout));

    let out = run(&[os("combine"), input.as_os_str(), input.as_os_str()]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("combine: missing --out"), "{}", stderr(&out));
}

#[test]
fn ui_refuses_a_control_path_that_is_a_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let out = run(&[os("ui"), os("--control"), d.as_os_str(), os("state")]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("not a regular file"), "{}", stderr(&out));
}

/// A control file naming `port`, private to this user as the app writes it.
#[cfg(unix)]
fn control_file(d: &std::path::Path, port: u16) -> std::path::PathBuf {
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
        use std::time::{Duration, Instant};
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) => {
                    assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock);
                    assert!(Instant::now() < deadline, "the CLI did not connect");
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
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
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    // A parameter that isn't key=value is refused before anything is sent.
    let file = control_file(d, 9);
    let out = run(&[os("ui"), os("--control"), file.as_os_str(), os("click"), os("nokey")]);
    assert!(stderr(&out).contains("ui: expected key=value, got \"nokey\""), "{}", stderr(&out));

    let (port, app) = stand_in_app(r#"{"jsonrpc":"2.0","id":2,"error":{"code":-1,"message":"no such control"}}"#);
    let file = control_file(d, port);
    let out = run(&[os("ui"), os("--control"), file.as_os_str(), os("click"), os("id=7")]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("no such control"), "{}", stderr(&out));
    assert!(app.join().unwrap().contains(r#""method":"ui.click""#));

    let (port, app) = stand_in_app(r#"{"jsonrpc":"2.0","id":2,"result":{"png_base64":"*not base64*"}}"#);
    let file = control_file(d, port);
    let png = d.join("shot.png");
    let out = run(&[os("ui"), os("--control"), file.as_os_str(), os("--out"), png.as_os_str(), os("screenshot")]);
    assert!(!out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    let reason = base64::DecodeError::InvalidByte(0, b'*').to_string();
    assert!(stderr(&out).contains(&reason), "{}", stderr(&out));
    assert!(!png.exists(), "nothing is written for a reply that isn't base64");
    assert!(app.join().unwrap().contains(r#""method":"ui.screenshot""#));

    // A valid base64 screenshot writes the decoded bytes atomically; a missing parent directory fails cleanly.
    let (port, app) = stand_in_app(r#"{"jsonrpc":"2.0","id":2,"result":{"png_base64":"iVBORw0K"}}"#);
    let file = control_file(d, port);
    let out = run(&[os("ui"), os("--control"), file.as_os_str(), os("--out"), png.as_os_str(), os("screenshot")]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(String::from_utf8_lossy(&out.stdout).contains("written to"), "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(std::fs::read(&png).unwrap(), b"\x89PNG\r\n");
    assert!(app.join().unwrap().contains(r#""method":"ui.screenshot""#));

    // A symbolic link, as `/dev/stdout` is, is written through rather than replaced.
    #[cfg(unix)]
    {
        let (port, app) = stand_in_app(r#"{"jsonrpc":"2.0","id":2,"result":{"png_base64":"iVBORw0K"}}"#);
        let file = control_file(d, port);
        let (link, target) = (d.join("link.png"), d.join("target.png"));
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let out = run(&[os("ui"), os("--control"), file.as_os_str(), os("--out"), link.as_os_str(), os("screenshot")]);
        assert!(out.status.success(), "{}", stderr(&out));
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read(&target).unwrap(), b"\x89PNG\r\n");
        assert!(app.join().unwrap().contains(r#""method":"ui.screenshot""#));
    }

    let (port, app) = stand_in_app(r#"{"jsonrpc":"2.0","id":2,"result":{"png_base64":"iVBORw0K"}}"#);
    let file = control_file(d, port);
    let bad_png = d.join("missing-dir").join("shot.png");
    let out = run(&[os("ui"), os("--control"), file.as_os_str(), os("--out"), bad_png.as_os_str(), os("screenshot")]);
    assert!(!out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(stderr(&out).contains("shot.png"), "{}", stderr(&out));
    assert!(app.join().unwrap().contains(r#""method":"ui.screenshot""#));
}
