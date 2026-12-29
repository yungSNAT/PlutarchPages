use super::*;

#[test]
fn startup_migrates_legacy_storage_only_when_current_storage_is_absent() {
    use std::fs;
    use std::os::unix::fs::DirBuilderExt;

    // Cargo's per-target scratch folder, so no other user can plant the path.
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = scratch.path().join("home");
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    for (label, current_exists) in [("fresh", false), ("existing", true)] {
        let home = root.join(label);
        let data = home.join("data");
        let legacy = data.join("printcraft");
        let current = data.join("pdfcraft");
        let runtime = home.join("run");
        fs::create_dir_all(&legacy).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&runtime).unwrap();
        fs::write(legacy.join("prefs.fixture"), b"legacy").unwrap();
        if current_exists {
            fs::create_dir(&current).unwrap();
            fs::write(current.join("prefs.fixture"), b"current").unwrap();
        }
        let out = run_with(
            Command::new(BIN)
                .current_dir(&home)
                .env("HOME", &home)
                .env("XDG_CONFIG_HOME", home.join("config"))
                .env("XDG_DATA_HOME", &data)
                .env("XDG_RUNTIME_DIR", &runtime)
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("WAYLAND_SOCKET"),
            Stdio::null(),
        );
        assert_eq!(out.status.code(), Some(1), "{label}: {}", String::from_utf8_lossy(&out.stderr));
        if current_exists {
            assert_eq!(fs::read(legacy.join("prefs.fixture")).unwrap(), b"legacy");
            assert_eq!(fs::read(current.join("prefs.fixture")).unwrap(), b"current");
        } else {
            assert!(!legacy.exists());
            assert_eq!(fs::read(current.join("prefs.fixture")).unwrap(), b"legacy");
        }
    }
}

/// A launch with no display whose folders, settings and sockets are all in `root`.
fn launch(root: &std::path::Path, args: &[&str]) -> Command {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .current_dir(root)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("RUST_LOG");
    command
}

#[test]
fn missing_control_value_exits_with_an_error_in_the_log() {
    use std::fs;
    use std::os::unix::fs::DirBuilderExt as _;

    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = scratch.path().join("home");
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let legacy = root.join("data/printcraft");
    fs::create_dir_all(legacy.join("logs")).unwrap();
    fs::write(legacy.join("prefs.fixture"), b"legacy").unwrap();
    fs::write(legacy.join("logs/pdfcraft.log"), b"primary log").unwrap();
    fs::write(legacy.join("logs/pdfcraft.1.log"), b"previous log").unwrap();

    let out = run_with(&mut launch(&root, &["--control"]), Stdio::null());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{:?} {stderr}", out.status);
    assert!(stderr.contains("--control requires a file path"), "{stderr}");
    let logs = root.join("data/pdfcraft/logs");
    assert_eq!(fs::read(logs.join("pdfcraft.log")).unwrap(), b"primary log");
    assert_eq!(fs::read(logs.join("pdfcraft.1.log")).unwrap(), b"previous log");
    assert!(!logs.join("pdfcraft.2.log").exists());
    // Windows release builds have no console. The argument error has its own log.
    let log = fs::read_to_string(logs.join("argument-errors/pdfcraft.log")).unwrap();
    assert!(log.contains("--control requires a file path"), "{log}");
    // The new folder didn't get in the way of the former name's settings.
    assert_eq!(fs::read(root.join("data/pdfcraft/prefs.fixture")).unwrap(), b"legacy");

    // Without a log file, standard error still says both.
    fs::rename(&logs, root.join("saved-logs")).unwrap();
    fs::write(&logs, b"not a folder").unwrap();
    let out = run_with(&mut launch(&root, &["--control"]), Stdio::null());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{:?} {stderr}", out.status);
    assert!(stderr.contains("--control requires a file path") && stderr.contains("no log file"), "{stderr}");
}

#[test]
fn handed_off_launch_exits_without_rotating_primary_logs() {
    use std::fs;
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::os::unix::fs::DirBuilderExt as _;
    use std::os::unix::net::UnixListener;

    // Short path under temp_dir so the Unix socket path stays well below Linux's 108-byte sun_path limit.
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("home");
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let logs = root.join("data/pdfcraft/logs");
    let runtime = root.join("run");
    let sock_dir = runtime.join("pdfcraft");
    fs::create_dir_all(&logs).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&runtime).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&sock_dir).unwrap();
    fs::write(logs.join("pdfcraft.log"), b"primary log").unwrap();

    let sock = sock_dir.join("instance.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let (sent, requests) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        // Nobody listens from here on: the socket stays behind, as after a crash.
        drop(listener);
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
        stream.write_all(b"ok\n").unwrap();
        sent.send(line).unwrap();
    });

    let out = run_with(&mut launch(&root, &["report.pdf"]), Stdio::null());
    assert!(out.status.success(), "{:?} {}", out.status, String::from_utf8_lossy(&out.stderr));
    // With a time limit: a launch that exits without connecting must fail this test, not hang it.
    let request = requests.recv_timeout(Duration::from_secs(10)).expect("the launch hands its file over");
    assert!(request.contains("report.pdf"), "{request}");
    assert_eq!(fs::read(logs.join("pdfcraft.log")).unwrap(), b"primary log");
    assert!(!logs.join("pdfcraft.1.log").exists());

    // The leftover socket doesn't stop the next launch: it takes over as the first instance and
    // starts, with a log of its own (and fails here with no display).
    let first = run_with(&mut launch(&root, &["report.pdf"]), Stdio::null());
    let stderr = String::from_utf8_lossy(&first.stderr);
    assert_eq!(first.status.code(), Some(1), "{stderr}");
    assert!(!stderr.contains("single instance off"), "{stderr}");
    assert_eq!(fs::read(logs.join("pdfcraft.1.log")).unwrap(), b"primary log");

    // Without XDG_RUNTIME_DIR, claim returns Alone and proceeds normally (fails here with no display).
    let alone = run_with(launch(&root, &[]).env_remove("XDG_RUNTIME_DIR"), Stdio::null());
    assert_eq!(alone.status.code(), Some(1), "{}", String::from_utf8_lossy(&alone.stderr));
}
