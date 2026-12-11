//! Locating a Chromium-based browser and printing HTML to PDF with it.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

const MAC_CANDIDATES: &[&str] = &[
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
];

/// Find a Chrome/Chromium binary. `explicit` (from `--chrome`) wins, then the
/// `PDFCRAFT_CHROME` / `CHROME` environment variables, then well-known
/// install locations, then `PATH`.
pub fn find(explicit: Option<&Path>) -> Result<PathBuf> {
    find_with(explicit, |var| env::var_os(var), MAC_CANDIDATES)
}

fn find_with(explicit: Option<&Path>, env_var: impl Fn(&str) -> Option<OsString>, mac_candidates: &[&str]) -> Result<PathBuf> {
    if let Some(path) = explicit {
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
        bail!("--chrome {} does not exist", path.display());
    }
    for var in ["PDFCRAFT_CHROME", "CHROME"] {
        if let Some(path) = env_var(var).map(PathBuf::from)
            && path.is_file()
        {
            return Ok(path);
        }
    }

    let mut candidates: Vec<PathBuf> = mac_candidates.iter().map(PathBuf::from).collect();
    if let Some(home) = env_var("HOME") {
        candidates.push(Path::new(&home).join("Applications/Google Chrome.app/Contents/MacOS/Google Chrome"));
    }
    for var in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
        if let Some(base) = env_var(var) {
            let base = PathBuf::from(base);
            candidates.push(base.join(r"Google\Chrome\Application\chrome.exe"));
            candidates.push(base.join(r"Microsoft\Edge\Application\msedge.exe"));
        }
    }
    if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
        return Ok(found);
    }

    let names = ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "chrome", "chrome.exe", "msedge"];
    let path = env_var("PATH").unwrap_or_default();
    for dir in env::split_paths(&path) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    bail!(
        "could not find Google Chrome or Chromium; install one or pass --chrome <path> \
         (or set PDFCRAFT_CHROME)"
    )
}

struct PrintTiming {
    post_exit_timeout: Duration,
    post_exit_poll: Duration,
    post_exit_quiet: usize,
    live_quiet: usize,
    overall_timeout: Duration,
    live_poll: Duration,
    stop_grace: Duration,
}

const DEFAULT_TIMING: PrintTiming = PrintTiming {
    post_exit_timeout: Duration::from_secs(60),
    post_exit_poll: Duration::from_millis(1000),
    post_exit_quiet: 5,
    live_quiet: 10,
    overall_timeout: Duration::from_secs(120),
    live_poll: Duration::from_millis(500),
    stop_grace: Duration::from_secs(5),
};

/// Print `html` to `pdf` with headless Chrome. Chrome emits a tagged PDF and,
/// with `--generate-pdf-document-outline`, bookmarks built from the headings.
///
/// Some Chrome builds finish writing the PDF but linger afterwards, so rather
/// than only waiting for exit we poll for a complete file and then stop Chrome.
pub fn print_to_pdf(chrome: &Path, html: &Path, pdf: &Path, log: &Path) -> Result<()> {
    print_to_pdf_with(chrome, html, pdf, log, &DEFAULT_TIMING)
}

fn print_to_pdf_with(chrome: &Path, html: &Path, pdf: &Path, log: &Path, timing: &PrintTiming) -> Result<()> {
    if pdf.exists() {
        fs::remove_file(pdf).with_context(|| format!("removing stale {}", pdf.display()))?;
    }
    let mut print_arg = OsString::from("--print-to-pdf=");
    print_arg.push(pdf);
    let log_file = fs::File::create(log).with_context(|| format!("creating {}", log.display()))?;

    let profile = TempProfile::new();
    let mut child = Command::new(chrome)
        .args(chrome_args(&profile.0, print_arg, super::file_url(html)))
        .stdout(Stdio::null())
        .stderr(log_file)
        .spawn()
        .with_context(|| format!("running {}", chrome.display()))?;

    let started = Instant::now();
    let mut last_len = None;
    // Chrome's Skia back-end writes the PDF incrementally, and every increment ends with its own
    // `%%EOF`: a stable file that looks complete can still grow while later pages rasterise. Only
    // treat the file as finished after the size has been quiet for several consecutive polls.
    let mut quiet_polls = 0;
    loop {
        if let Some(status) = child.try_wait()? {
            // On Windows the launched `chrome.exe` can exit while its child processes are still
            // writing the PDF, so give the file up to 60 s to appear, and only accept it once the
            // size has been quiet and the file complete for 5 consecutive one-second polls.
            if wait_for_settled_pdf(pdf, timing.post_exit_timeout, timing.post_exit_poll, timing.post_exit_quiet) {
                return Ok(());
            }
            bail!("Chrome exited with {status} without writing {}; see {}", pdf.display(), log.display());
        }
        if poll_settled_pdf(pdf, &mut last_len, &mut quiet_polls, timing.live_quiet) {
            stop(&mut child, timing.stop_grace);
            return Ok(());
        }
        if started.elapsed() > timing.overall_timeout {
            stop(&mut child, timing.stop_grace);
            bail!("Chrome timed out printing {}; see {}", html.display(), log.display());
        }
        thread::sleep(timing.live_poll);
    }
}

/// Command-line arguments for a headless print. `MacAppCodeSignClone` is disabled because on macOS
/// every launch otherwise makes a code-sign clone of the app under `/private/var/folders`, and a
/// browser that is killed never removes it. The profile is a throwaway directory.
fn chrome_args(profile: &Path, print_arg: OsString, url: impl Into<OsString>) -> Vec<OsString> {
    let mut user_data = OsString::from("--user-data-dir=");
    user_data.push(profile);
    vec![
        "--headless=new".into(),
        "--disable-gpu".into(),
        "--disable-features=MacAppCodeSignClone".into(),
        user_data,
        "--no-pdf-header-footer".into(),
        "--generate-pdf-document-outline".into(),
        print_arg,
        url.into(),
    ]
}

/// Ask Chrome to quit (SIGTERM on Unix) so it can clean up after itself, and kill it only if it
/// is still running after `grace`.
fn stop(child: &mut Child, grace: Duration) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill").arg("-TERM").arg(child.id().to_string()).status();
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    #[cfg(not(unix))]
    let _ = grace;
    let _ = child.kill();
    let _ = child.wait();
}

/// A throwaway Chrome profile directory, removed when dropped (also on error paths).
struct TempProfile(PathBuf);

impl TempProfile {
    fn new() -> Self {
        Self(env::temp_dir().join(format!("pdfcraft-chrome-profile-{}", std::process::id())))
    }
}

impl Drop for TempProfile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A PDF is complete once its trailer's `%%EOF` marker has been written.
fn is_complete(pdf: &Path) -> bool {
    fs::read(pdf).map(|bytes| bytes.len() > 1024 && bytes[bytes.len() - 1024..].windows(5).any(|w| w == b"%%EOF")).unwrap_or(false)
}

/// Check whether `pdf` is complete and unchanged since `last_len`, updating `last_len` and
/// `quiet_polls`. Returns `true` once `quiet_polls` reaches `required_quiet_polls`.
fn poll_settled_pdf(pdf: &Path, last_len: &mut Option<u64>, quiet_polls: &mut usize, required_quiet_polls: usize) -> bool {
    let len = fs::metadata(pdf).map(|m| m.len()).ok();
    let settled = if len == *last_len && len.is_some() && is_complete(pdf) {
        *quiet_polls += 1;
        *quiet_polls >= required_quiet_polls.max(1)
    } else {
        *quiet_polls = 0;
        false
    };
    *last_len = len;
    settled
}

/// Poll `pdf` after the top-level Chrome process exits until the file exists, is complete, and
/// keeps the same byte length across `required_quiet_polls` consecutive polls of `poll_interval`,
/// or until `timeout` elapses.
fn wait_for_settled_pdf(pdf: &Path, timeout: Duration, poll_interval: Duration, required_quiet_polls: usize) -> bool {
    let deadline = Instant::now() + timeout;
    let mut last_len = None;
    let mut quiet_polls = 0;
    while Instant::now() < deadline {
        if poll_settled_pdf(pdf, &mut last_len, &mut quiet_polls, required_quiet_polls) {
            return true;
        }
        thread::sleep(poll_interval);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    // The command and the cleanup test use the same per-process profile path.
    static PROFILE_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> Self {
            let dir = env::temp_dir().join(format!("pdfcraft-chrome-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn args_disable_code_sign_clone_and_use_throwaway_profile() {
        let args = chrome_args(Path::new("/tmp/prof"), OsString::from("--print-to-pdf=out.pdf"), "file:///a.html");
        assert!(args.iter().any(|a| a == "--disable-features=MacAppCodeSignClone"));
        assert!(args.iter().any(|a| a == "--user-data-dir=/tmp/prof"));
        assert_eq!(args.last().map(|a| a.as_os_str()), Some(std::ffi::OsStr::new("file:///a.html")));
    }

    #[test]
    fn temp_profile_is_removed_on_drop() {
        let _guard = PROFILE_TEST.lock().unwrap();
        let profile = TempProfile::new();
        let dir = profile.0.clone();
        fs::create_dir_all(dir.join("Default")).unwrap();
        drop(profile);
        assert!(!dir.exists());
    }

    #[test]
    fn explicit_chrome_must_be_a_file() {
        let dir = TestDir::new("explicit-chrome");
        let bin = dir.0.join("chrome");
        let error = find(Some(&bin)).unwrap_err();
        assert!(error.to_string().contains("does not exist"));
        assert!(find(Some(&dir.0)).is_err());
        fs::write(&bin, []).unwrap();
        assert_eq!(find(Some(&bin)).unwrap(), bin);
    }

    #[cfg(unix)]
    #[test]
    fn print_replaces_a_stale_pdf_and_keeps_the_browser_log() {
        use std::os::unix::fs::PermissionsExt;

        let _guard = PROFILE_TEST.lock().unwrap();
        let dir = TestDir::new("headless-print");
        let chrome = dir.0.join("chrome");
        let html = dir.0.join("demo page.html");
        let pdf = dir.0.join("showcase.pdf");
        let log = dir.0.join("chrome.log");
        fs::write(&html, "<title>Demo</title>").unwrap();
        fs::write(&pdf, "previous output").unwrap();
        fs::write(
            &chrome,
            r#"#!/bin/sh
set -eu
for arg do
    case "$arg" in
        --print-to-pdf=*) pdf=${arg#*=} ;;
        --user-data-dir=*) profile=${arg#*=} ;;
        file://*) url=$arg ;;
    esac
done
test ! -e "$pdf"
mkdir -p "$profile"
printf '%s\n' "$url" >&2
{ printf '%s\n' '%PDF-1.4'; printf '%1200s\n' ''; printf '%s\n' '%%EOF'; } > "$pdf"
"#,
        )
        .unwrap();
        fs::set_permissions(&chrome, fs::Permissions::from_mode(0o700)).unwrap();

        print_to_pdf(&chrome, &html, &pdf, &log).unwrap();

        let bytes = fs::read(&pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-1.4"));
        assert!(bytes.ends_with(b"%%EOF\n"));
        assert_eq!(fs::read_to_string(&log).unwrap().trim(), super::super::file_url(&html));
        assert!(!TempProfile::new().0.exists());
    }

    #[test]
    fn post_exit_wait_accepts_pdf_written_and_settled_after_launcher_exits() {
        let dir = TestDir::new("exit-test");
        let pdf = dir.0.join("chrome.pdf");

        let pdf_writer = pdf.clone();
        let writer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            // Partial write without `%%EOF` while child processes are still rendering.
            let partial = vec![b'%'; 1500];
            fs::write(&pdf_writer, &partial).unwrap();

            thread::sleep(Duration::from_millis(20));
            let mut complete = partial;
            complete.extend_from_slice(&[b' '; 512]);
            complete.extend_from_slice(b"\n%%EOF\n");
            fs::write(&pdf_writer, &complete).unwrap();
            complete.len() as u64
        });

        assert!(wait_for_settled_pdf(&pdf, Duration::from_secs(5), Duration::from_millis(10), 5));
        let final_len = fs::metadata(&pdf).unwrap().len();
        let expected_len = writer.join().unwrap();
        assert_eq!(final_len, expected_len);
    }

    #[test]
    fn poll_settled_pdf_resets_quiet_count_when_incremental_eof_grows() {
        let dir = TestDir::new("increment-test");
        let pdf = dir.0.join("chrome.pdf");

        let mut last_len = None;
        let mut quiet_polls = 0;

        // Missing file never settles.
        assert!(!poll_settled_pdf(&pdf, &mut last_len, &mut quiet_polls, 5));
        assert_eq!(quiet_polls, 0);

        // First Skia increment already ends with `%%EOF`.
        let mut first_increment = vec![b'%'; 1500];
        first_increment.extend_from_slice(b"\n%%EOF\n");
        fs::write(&pdf, &first_increment).unwrap();

        // First observation records size; next 4 polls increment `quiet_polls` to 4 (< 5).
        assert!(!poll_settled_pdf(&pdf, &mut last_len, &mut quiet_polls, 5));
        assert_eq!(quiet_polls, 0);
        for expected_quiet in 1..=4 {
            assert!(!poll_settled_pdf(&pdf, &mut last_len, &mut quiet_polls, 5));
            assert_eq!(quiet_polls, expected_quiet);
        }

        // Second Skia increment grows the file before the 5th quiet poll: counter resets to 0.
        let mut final_increment = first_increment;
        final_increment.extend_from_slice(&[b' '; 1024]);
        final_increment.extend_from_slice(b"\n%%EOF\n");
        fs::write(&pdf, &final_increment).unwrap();

        assert!(!poll_settled_pdf(&pdf, &mut last_len, &mut quiet_polls, 5));
        assert_eq!(quiet_polls, 0);

        // Only after 5 consecutive unchanging polls at the new size does it report settled.
        for expected_quiet in 1..=4 {
            assert!(!poll_settled_pdf(&pdf, &mut last_len, &mut quiet_polls, 5));
            assert_eq!(quiet_polls, expected_quiet);
        }
        assert!(poll_settled_pdf(&pdf, &mut last_len, &mut quiet_polls, 5));
        assert_eq!(quiet_polls, 5);
    }

    #[test]
    fn post_exit_wait_times_out_when_pdf_is_never_written() {
        let dir = TestDir::new("timeout-test");
        let pdf = dir.0.join("missing.pdf");

        assert!(!wait_for_settled_pdf(&pdf, Duration::from_millis(50), Duration::from_millis(10), 5));
    }

    #[test]
    fn find_with_checks_env_well_known_locations_path_and_errors() {
        let dir = TestDir::new("find-with");
        let env_bin = dir.0.join("env-chrome");
        fs::write(&env_bin, []).expect("write env bin");
        let found = find_with(None, |k| (k == "PDFCRAFT_CHROME").then(|| env_bin.as_os_str().to_os_string()), &[]).expect("env chrome");
        assert_eq!(found, env_bin);

        let home_bin = dir.0.join("Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
        fs::create_dir_all(home_bin.parent().expect("parent")).expect("create mac path");
        fs::write(&home_bin, []).expect("write home chrome");
        let found = find_with(None, |k| (k == "HOME").then(|| dir.0.as_os_str().to_os_string()), &[]).expect("home chrome");
        assert_eq!(found, home_bin);

        let pf = dir.0.join("pf");
        let path_dir = dir.0.join("bin");
        fs::create_dir_all(&path_dir).expect("create bin");
        let path_bin = path_dir.join("chromium");
        fs::write(&path_bin, []).expect("write chromium");
        let found = find_with(
            None,
            |k| match k {
                "ProgramFiles" => Some(pf.as_os_str().to_os_string()),
                "PATH" => Some(path_dir.as_os_str().to_os_string()),
                _ => None,
            },
            &[],
        )
        .expect("path chrome");
        assert_eq!(found, path_bin);

        let err = find_with(None, |_| None, &[]).expect_err("not found");
        assert!(err.to_string().contains("could not find Google Chrome"), "{err:#}");
    }

    #[cfg(unix)]
    #[test]
    fn print_to_pdf_with_handles_exit_without_pdf_lingering_and_timeout_kill() {
        use std::os::unix::fs::PermissionsExt;

        let _guard = PROFILE_TEST.lock().expect("lock");
        let dir = TestDir::new("print-branches");
        let html = dir.0.join("in.html");
        fs::write(&html, "<p>hi</p>").expect("write html");
        let log = dir.0.join("chrome.log");

        let write_script = |name: &str, body: &str| {
            let p = dir.0.join(name);
            fs::write(&p, format!("#!/bin/sh\n{body}\n")).expect("write script");
            fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).expect("chmod");
            p
        };

        let fast = PrintTiming {
            post_exit_timeout: Duration::from_millis(30),
            post_exit_poll: Duration::from_millis(10),
            post_exit_quiet: 1,
            live_quiet: 1,
            overall_timeout: Duration::from_millis(80),
            live_poll: Duration::from_millis(10),
            stop_grace: Duration::from_millis(60),
        };

        // Missing binary fails spawn.
        assert!(print_to_pdf_with(&dir.0.join("missing"), &html, &dir.0.join("a.pdf"), &log, &fast).is_err());

        // Exits without writing PDF.
        let silent = write_script("silent", "exit 0");
        let err = print_to_pdf_with(&silent, &html, &dir.0.join("b.pdf"), &log, &fast).expect_err("no pdf");
        assert!(err.to_string().contains("without writing"), "{err:#}");

        // Writes PDF and lingers -> settled poll stops it via SIGTERM.
        let linger = write_script(
            "linger",
            "for arg do case \"$arg\" in --print-to-pdf=*) pdf=${arg#*=} ;; esac; done\n\
             { printf '%s\\n' '%PDF-1.4'; printf '%1200s\\n' ''; printf '%s\\n' '%%EOF'; } > \"$pdf\"\n\
             exec sleep 30",
        );
        let c_pdf = dir.0.join("c.pdf");
        print_to_pdf_with(&linger, &html, &c_pdf, &log, &fast).expect("lingering chrome stopped");
        assert!(c_pdf.is_file());

        // Ignores SIGTERM and never writes PDF -> times out and falls back to SIGKILL.
        let stubborn = write_script("stubborn", "trap '' TERM\nwhile :; do sleep 1; done");
        let err = print_to_pdf_with(&stubborn, &html, &dir.0.join("d.pdf"), &log, &fast).expect_err("timeout");
        assert!(err.to_string().contains("timed out"), "{err:#}");
    }
}
