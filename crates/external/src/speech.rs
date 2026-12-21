// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Read Out Loud through the system's speech command. The text goes to the program's standard
//! input, never into its command line, and is spoken as plain text (no markup):
//!
//! - Windows: Windows PowerShell running a fixed, encoded script that reads standard input and
//!   speaks it with System.Speech;
//! - macOS: `/usr/bin/say -f -`, with `[[` (its embedded-command marker) broken up;
//! - Linux and others: `espeak-ng --stdin` without markup, when installed. Speech Dispatcher's
//!   `spd-say` is not used: in pipe mode it reads lines starting `!-!` as commands.
//!
//! One utterance at a time; Stop (or starting another) ends the program and its process group
//! (Unix) or process tree (Windows), best effort as in `supervise`.

use base64::Engine as _;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use crate::{ExternalError, supervise};

/// The most text spoken in one go, in bytes.
pub const MAX_SPEECH: usize = 1 << 20;

/// The speech program in use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeechBackend {
    WindowsPowerShell(PathBuf),
    MacSay(PathBuf),
    EspeakNg(PathBuf),
}

/// The fixed PowerShell script: read UTF-8 text from standard input and speak it as plain text.
const PS_SCRIPT: &str = "$ErrorActionPreference='Stop'\n\
Add-Type -AssemblyName System.Speech\n\
$reader = New-Object System.IO.StreamReader([Console]::OpenStandardInput(), (New-Object System.Text.UTF8Encoding $false))\n\
$text = $reader.ReadToEnd()\n\
$s = New-Object System.Speech.Synthesis.SpeechSynthesizer\n\
$s.SetOutputToDefaultAudioDevice()\n\
$s.Speak($text)\n\
$s.Dispose()\n";

/// PowerShell's `-EncodedCommand` form of [`PS_SCRIPT`]: base64 of its UTF-16LE bytes.
fn encoded_script() -> String {
    let utf16: Vec<u8> = PS_SCRIPT.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64::engine::general_purpose::STANDARD.encode(utf16)
}

impl SpeechBackend {
    /// The speech program this system has, if any.
    pub fn detect() -> Option<SpeechBackend> {
        #[cfg(windows)]
        {
            let ps = crate::windows_system_root().join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
            ps.is_file().then_some(SpeechBackend::WindowsPowerShell(ps))
        }
        #[cfg(target_os = "macos")]
        {
            let say = PathBuf::from("/usr/bin/say");
            say.is_file().then_some(SpeechBackend::MacSay(say))
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let path = std::env::var_os("PATH")?;
            std::env::split_paths(&path).filter(|d| d.is_absolute()).map(|d| d.join("espeak-ng")).find(|p| p.is_file()).map(SpeechBackend::EspeakNg)
        }
    }

    /// The program's name, for messages.
    pub fn name(&self) -> &'static str {
        match self {
            SpeechBackend::WindowsPowerShell(_) => "Windows speech",
            SpeechBackend::MacSay(_) => "macOS speech",
            SpeechBackend::EspeakNg(_) => "eSpeak NG",
        }
    }

    /// The command (fixed arguments only) and the bytes to send on its standard input.
    pub(crate) fn command(&self, text: &str) -> (Command, Vec<u8>) {
        match self {
            SpeechBackend::WindowsPowerShell(ps) => {
                let mut c = Command::new(ps);
                c.args(["-NoProfile", "-NonInteractive", "-NoLogo", "-EncodedCommand"]).arg(encoded_script());
                (c, text.as_bytes().to_vec())
            }
            SpeechBackend::MacSay(say) => {
                let mut c = Command::new(say);
                c.args(["-f", "-"]);
                // `say` reads `[[...]]` as embedded commands; break the marker up.
                (c, text.replace("[[", "[ [").into_bytes())
            }
            SpeechBackend::EspeakNg(e) => {
                let mut c = Command::new(e);
                c.arg("--stdin");
                (c, text.as_bytes().to_vec())
            }
        }
    }
}

/// The speech in progress: at most one program at a time.
#[derive(Default)]
pub struct Speech {
    child: Option<Child>,
    writer: Option<JoinHandle<()>>,
    /// Set by Stop: the writer gives up.
    stop_writing: Arc<AtomicBool>,
}

impl Speech {
    /// Speak `text` with `backend`, stopping anything already being spoken. Text past
    /// [`MAX_SPEECH`] bytes is cut at a character boundary.
    pub fn start(&mut self, backend: &SpeechBackend, text: &str) -> Result<(), ExternalError> {
        self.stop();
        let text = text.get(..text.floor_char_boundary(MAX_SPEECH)).unwrap_or_default();
        if text.trim().is_empty() {
            return Err(ExternalError::InvalidInput("there is no text to read".into()));
        }
        let (mut cmd, input) = backend.command(text);
        cmd.stdin(Stdio::piped());
        let mut child = supervise::spawn(cmd, backend.name())?;
        // Writing on a thread: a program that stops reading can't block the caller. Closing the
        // pipe afterwards tells programs that read to the end that the text is complete.
        let stop_writing = Arc::new(AtomicBool::new(false));
        self.stop_writing = stop_writing.clone();
        self.writer = child.stdin.take().map(|pipe| std::thread::spawn(move || write_until_stopped(pipe, &input, &stop_writing)));
        self.child = Some(child);
        Ok(())
    }

    /// Stop speaking: end the program and what it started, and tell the text writer to give up.
    /// Never waits on the writer, so Stop can't hang the caller.
    pub fn stop(&mut self) {
        self.stop_writing.store(true, Ordering::Relaxed);
        if let Some(mut child) = self.child.take() {
            match supervise::exited(&mut child) {
                Ok(true) => {
                    supervise::end_leftovers(&child);
                    let _ = child.wait();
                }
                _ => supervise::end_tree(&mut child),
            }
        }
    }

    /// Whether something is being spoken now.
    pub fn speaking(&mut self) -> bool {
        match self.child.as_mut().map(supervise::exited) {
            Some(Ok(false)) => true,
            Some(_) => {
                self.stop();
                false
            }
            None => false,
        }
    }
}

/// Write `input` to the speech program, giving up once `stop` is set. On Unix the pipe is made
/// non-blocking, so a helper that holds it open without reading can't keep this thread alive;
/// on Windows a full pipe can still block a write until its readers are gone.
fn write_until_stopped(pipe: std::process::ChildStdin, input: &[u8], stop: &AtomicBool) {
    #[cfg(unix)]
    {
        use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
        let _ = fcntl_getfl(&pipe).and_then(|flags| fcntl_setfl(&pipe, flags | OFlags::NONBLOCK));
    }
    write_all_until_stopped(pipe, input, stop);
}

fn write_all_until_stopped(mut pipe: impl Write, input: &[u8], stop: &AtomicBool) {
    let mut rest = input;
    while !rest.is_empty() && !stop.load(Ordering::Relaxed) {
        match pipe.write(rest) {
            Ok(0) => break,
            Ok(n) => rest = rest.get(n..).unwrap_or_default(),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
}

impl Drop for Speech {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text that looks like commands to PowerShell, a shell or Speech Dispatcher stays on standard
    /// input and never reaches the command line.
    /// `-EncodedCommand` takes base64 of the script's UTF-16LE bytes.
    #[test]
    fn the_encoded_script_is_utf16le_base64() {
        let bytes = base64::engine::general_purpose::STANDARD.decode(encoded_script()).unwrap();
        let units: Vec<u16> = bytes.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(String::from_utf16(&units).unwrap(), PS_SCRIPT);
    }

    #[test]
    fn text_never_reaches_the_command_line() {
        let text = "$(Remove-Item C:\\x) `whoami` ; rm -rf / !-!SET SELF RATE 100 [[rate 500]] \u{0}";
        for b in [
            SpeechBackend::WindowsPowerShell(PathBuf::from("powershell.exe")),
            SpeechBackend::MacSay(PathBuf::from("/usr/bin/say")),
            SpeechBackend::EspeakNg(PathBuf::from("/usr/bin/espeak-ng")),
        ] {
            let (cmd, input) = b.command(text);
            let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
            assert!(args.iter().all(|a| !a.contains("whoami") && !a.contains("!-!") && !a.contains("rate")), "{b:?}: {args:?}");
            assert!(String::from_utf8_lossy(&input).contains("whoami"), "{b:?}: the text goes to stdin");
            if matches!(b, SpeechBackend::MacSay(_)) {
                assert!(!String::from_utf8_lossy(&input).contains("[["), "say's command marker is broken up");
            }
        }
    }

    /// Final-review finding F4: a program that exits at once while a helper holds its input pipe
    /// without reading must not make Stop (or dropping the speech) hang.
    #[cfg(unix)]
    #[test]
    fn stop_does_not_hang_on_a_helper_holding_the_input() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("espeak-ng");
        std::fs::write(&fake, "#!/bin/sh\nsleep 60 <&0 &\nexit 0\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let backend = SpeechBackend::EspeakNg(fake);
        let mut s = Speech::default();
        s.start(&backend, &"word ".repeat(200_000)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let started = std::time::Instant::now();
        s.stop();
        drop(s);
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "stop took {:?}", started.elapsed());
    }

    /// Final-review finding N2: a helper that leaves the process group and holds the input pipe
    /// without reading can't keep the text writer alive after Stop.
    #[cfg(unix)]
    #[test]
    fn stop_ends_the_writer_when_a_helper_escapes_the_group() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("helper.pid");
        let fake = dir.path().join("espeak-ng");
        let script = format!("#!/bin/sh\nsetsid sh -c 'echo $$ > \"{}\"; exec sleep 60' <&0 &\nsleep 0.3\nexit 0\n", pid_file.display());
        std::fs::write(&fake, script).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut s = Speech::default();
        s.start(&SpeechBackend::EspeakNg(fake), &"word ".repeat(200_000)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(600));
        s.stop();
        let ended = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            s.writer.as_ref().is_none_or(JoinHandle::is_finished)
        });
        let _ = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|p| p.trim().parse().ok())
            .and_then(rustix::process::Pid::from_raw)
            .map(|pid| rustix::process::kill_process(pid, rustix::process::Signal::KILL));
        assert!(ended, "the writer is still blocked on the helper's pipe");
    }

    #[cfg(unix)]
    #[test]
    fn stop_ends_a_program_that_never_finishes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("espeak-ng");
        // Reads its input, then keeps "speaking".
        std::fs::write(&fake, "#!/bin/sh\ncat > /dev/null\nsleep 30\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let backend = SpeechBackend::EspeakNg(fake);
        let mut s = Speech::default();
        s.start(&backend, "hello, friend").unwrap();
        assert!(s.speaking());
        let started = std::time::Instant::now();
        s.stop();
        assert!(!s.speaking() && started.elapsed() < std::time::Duration::from_secs(5));
        assert!(matches!(s.start(&backend, "   "), Err(ExternalError::InvalidInput(_))));
        // Starting again replaces the first utterance.
        s.start(&backend, "one").unwrap();
        s.start(&backend, "two").unwrap();
        assert!(s.speaking());
    }

    /// A fake `espeak-ng` that copies its input to `heard` in `dir`.
    #[cfg(unix)]
    fn copying_backend(dir: &std::path::Path) -> SpeechBackend {
        use std::os::unix::fs::PermissionsExt;
        let fake = dir.join("espeak-ng");
        std::fs::write(&fake, format!("#!/bin/sh\ncat > \"{}\"\n", dir.join("heard").display())).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        SpeechBackend::EspeakNg(fake)
    }

    /// What the program read once it has finished.
    #[cfg(unix)]
    fn heard(s: &mut Speech, dir: &std::path::Path) -> Vec<u8> {
        let finished = (0..250).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            !s.speaking()
        });
        assert!(finished, "still speaking");
        std::fs::read(dir.join("heard")).unwrap()
    }

    /// The whole text reaches the program, and over-length text is cut before a character that
    /// straddles MAX_SPEECH.
    #[cfg(unix)]
    #[test]
    fn the_program_reads_the_text_cut_at_a_character_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let backend = copying_backend(dir.path());
        let mut s = Speech::default();
        s.start(&backend, "hello, friend").unwrap();
        assert_eq!(heard(&mut s, dir.path()), b"hello, friend");
        let mut long = "a".repeat(MAX_SPEECH - 1);
        long.push('é');
        s.start(&backend, &long).unwrap();
        assert_eq!(heard(&mut s, dir.path()), long.as_bytes().get(..MAX_SPEECH - 1).unwrap());
        long.truncate(MAX_SPEECH - 1);
        long.push_str("bc");
        s.start(&backend, &long).unwrap();
        assert_eq!(heard(&mut s, dir.path()), long.as_bytes().get(..MAX_SPEECH).unwrap());
    }

    /// Dropping the speech ends a program that is still speaking.
    #[cfg(unix)]
    #[test]
    fn dropping_the_speech_ends_the_program() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("espeak-ng");
        std::fs::write(&fake, "#!/bin/sh\ncat > /dev/null\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut s = Speech::default();
        s.start(&SpeechBackend::EspeakNg(fake), "hello").unwrap();
        let pid = s.child.as_ref().and_then(|c| rustix::process::Pid::from_raw(i32::try_from(c.id()).unwrap())).unwrap();
        drop(s);
        let gone = rustix::process::test_kill_process(pid).is_err();
        if !gone {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
        assert!(gone, "the program outlived the speech");
    }

    /// The pipe is made non-blocking: once stopped, the writer gives up on a reader that never
    /// reads instead of blocking on the full pipe.
    #[cfg(unix)]
    #[test]
    fn the_writer_gives_up_on_a_full_pipe_once_stopped() {
        let mut reader = Command::new("sleep").arg("60").stdin(Stdio::piped()).spawn().unwrap();
        let pipe = reader.stdin.take().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let input = vec![b'a'; 1 << 20];
        let writer = std::thread::spawn(move || write_until_stopped(pipe, &input, &flag));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!writer.is_finished(), "the reader never reads, so the writer waits");
        stop.store(true, Ordering::Relaxed);
        let ended = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            writer.is_finished()
        });
        let _ = reader.kill();
        let _ = reader.wait();
        assert!(ended, "the writer is still blocked on the full pipe");
    }

    #[test]
    fn backend_names() {
        let _ = SpeechBackend::detect();
        assert_eq!(SpeechBackend::WindowsPowerShell(PathBuf::from("ps")).name(), "Windows speech");
        assert_eq!(SpeechBackend::MacSay(PathBuf::from("say")).name(), "macOS speech");
        assert_eq!(SpeechBackend::EspeakNg(PathBuf::from("espeak-ng")).name(), "eSpeak NG");
    }

    /// Set in a child run of this test binary: the path `detect` should find, or empty for none.
    #[cfg(not(any(windows, target_os = "macos")))]
    const EXPECT_ESPEAK: &str = "PDFCRAFT_TEST_SPEECH_EXPECT";

    /// Run by `detect_takes_the_first_espeak_ng_file_in_an_absolute_path_folder` in a child
    /// process with its own `PATH`; does nothing otherwise.
    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn detect_in_a_child_process() {
        let Some(expected) = std::env::var_os(EXPECT_ESPEAK) else { return };
        let expected = (!expected.is_empty()).then(|| SpeechBackend::EspeakNg(PathBuf::from(expected)));
        assert_eq!(SpeechBackend::detect(), expected);
    }

    /// `detect` on Linux, with fake `espeak-ng` files that are never run. Each case runs in a
    /// child process so that no test changes this process's environment.
    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn detect_takes_the_first_espeak_ng_file_in_an_absolute_path_folder() {
        let root = tempfile::tempdir().unwrap();
        let [empty, first, second, folder, relative] = ["empty", "first", "second", "folder", "relative"].map(|name| root.path().join(name));
        for dir in [&empty, &first, &second, &folder, &relative] {
            std::fs::create_dir(dir).unwrap();
        }
        for dir in [&first, &second, &relative] {
            std::fs::write(dir.join("espeak-ng"), "").unwrap();
        }
        // A folder named espeak-ng is not a program.
        std::fs::create_dir(folder.join("espeak-ng")).unwrap();
        // Found from the child's working folder, `root`, if relative entries counted.
        let relative = PathBuf::from("relative");
        let path = |dirs: &[&PathBuf]| Some(std::env::join_paths(dirs).unwrap());
        let found = first.join("espeak-ng");
        for (path, expected) in [
            (None, None),
            (path(&[]), None),
            (path(&[&empty]), None),
            (path(&[&folder]), None),
            (path(&[&relative, &empty]), None),
            (path(&[&relative, &empty, &first, &second]), Some(&found)),
            (path(&[&first, &first]), Some(&found)),
        ] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", "speech::tests::detect_in_a_child_process"]).current_dir(root.path());
            child.env(EXPECT_ESPEAK, expected.map_or(std::ffi::OsStr::new(""), |p| p.as_os_str()));
            match &path {
                Some(p) => child.env("PATH", p),
                None => child.env_remove("PATH"),
            };
            let output = child.output().unwrap();
            assert!(output.status.success(), "PATH {path:?}: {output:?}");
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed;"), "PATH {path:?}: {output:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn detect_resolves_windows_powershell_under_system_root() {
        let expected = crate::windows_system_root().join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        assert!(expected.is_file(), "expected Windows PowerShell at {}", expected.display());
        assert_eq!(SpeechBackend::detect(), Some(SpeechBackend::WindowsPowerShell(expected)));
    }

    #[test]
    fn speech_retries_an_interruption_or_a_full_pipe_but_stops_on_zero_a_broken_pipe_or_stop() {
        use std::io::{BufWriter, ErrorKind, Result};

        struct Writer {
            first: Option<Result<usize>>,
            output: BufWriter<Vec<u8>>,
        }
        impl Write for Writer {
            fn write(&mut self, bytes: &[u8]) -> Result<usize> {
                self.first.take().unwrap_or_else(|| self.output.write(bytes))
            }

            fn flush(&mut self) -> Result<()> {
                self.output.flush()
            }
        }

        let text = b"Hello, friend.";
        for (first, expected) in [
            (Err(ErrorKind::Interrupted.into()), text.as_slice()),
            (Err(ErrorKind::WouldBlock.into()), text),
            (Ok(0), &[]),
            (Err(ErrorKind::BrokenPipe.into()), &[]),
        ] {
            let mut pipe = Writer { first: Some(first), output: BufWriter::new(Vec::new()) };
            write_all_until_stopped(&mut pipe, text, &AtomicBool::new(false));
            assert!(pipe.first.is_none());
            pipe.flush().unwrap();
            assert_eq!(pipe.output.get_ref(), expected);
        }
        // Once stopped, nothing more is written.
        let mut pipe = Writer { first: None, output: BufWriter::new(Vec::new()) };
        write_all_until_stopped(&mut pipe, text, &AtomicBool::new(true));
        pipe.flush().unwrap();
        assert!(pipe.output.get_ref().is_empty());
    }
}
