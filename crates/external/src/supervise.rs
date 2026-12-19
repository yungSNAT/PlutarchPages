// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Running an external program under supervision: its own process group, no inherited output, a
//! deadline and a cancel flag. When the run ends, its process group (Unix) or process tree
//! (Windows, while the program runs) is ended too. This is best effort, not operating-system
//! containment: a descendant that leaves the group, or outlives its Windows parent, can keep
//! running.

use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::ExternalError;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// How a supervised run ended.
#[derive(Debug)]
pub(crate) enum Ended {
    /// The program exited on its own.
    Exited(ExitStatus),
    /// The caller's `done` check passed; the program was ended.
    Done,
    TimedOut,
    Cancelled,
}

/// Start `cmd` in a new process group, without a console window and with its output discarded.
/// The caller chooses standard input.
pub(crate) fn spawn(mut cmd: Command, what: &str) -> Result<Child, ExternalError> {
    cmd.stdout(Stdio::null());
    spawn_with_stdout(cmd, what)
}

/// [`spawn`], keeping the standard output the caller set on `cmd` (a file, for a short answer).
pub(crate) fn spawn_with_stdout(mut cmd: Command, what: &str) -> Result<Child, ExternalError> {
    cmd.stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    // A program file still open for writing somewhere (being installed or updated, or just
    // written while another thread forks) can't start yet: try again briefly.
    spawn_retrying(|| cmd.spawn(), what, Duration::from_millis(50))
}

fn spawn_retrying(mut spawn: impl FnMut() -> std::io::Result<Child>, what: &str, delay: Duration) -> Result<Child, ExternalError> {
    let mut attempt = 0;
    loop {
        match spawn() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 20 => {
                attempt += 1;
                thread::sleep(delay);
            }
            result => return result.map_err(|e| ExternalError::ProcessFailed(format!("couldn't start {what}: {e}"))),
        }
    }
}

/// Wait for `child` until it exits, `done` returns true, `cancel` is set or `deadline` passes. In
/// every case but a normal exit the process group (Unix) or tree (Windows) is ended and the
/// child reaped before returning; after a normal exit what is left in its group is ended.
pub(crate) fn wait(child: &mut Child, deadline: Instant, cancel: &AtomicBool, done: impl FnMut() -> bool) -> Ended {
    wait_with(
        child,
        deadline,
        cancel,
        done,
        (
            exited,
            |c: &mut Child| {
                end_leftovers(c);
                c.wait().map_or(Ended::Cancelled, Ended::Exited)
            },
            end_tree,
        ),
    )
}

fn wait_with<P>(
    proc: &mut P,
    deadline: Instant,
    cancel: &AtomicBool,
    mut done: impl FnMut() -> bool,
    mut ops: (impl FnMut(&mut P) -> std::io::Result<bool>, impl FnMut(&mut P) -> Ended, impl FnMut(&mut P)),
) -> Ended {
    loop {
        match (ops.0)(proc) {
            Ok(true) => return (ops.1)(proc),
            Ok(false) => {}
            Err(_) => {
                (ops.2)(proc);
                return Ended::Cancelled;
            }
        }
        let ended = if done() {
            Some(Ended::Done)
        } else if cancel.load(Ordering::Relaxed) {
            Some(Ended::Cancelled)
        } else if Instant::now() >= deadline {
            Some(Ended::TimedOut)
        } else {
            None
        };
        if let Some(e) = ended {
            (ops.2)(proc);
            return e;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Whether `child` has exited. On Unix it is left unreaped (a zombie keeps its process id, and
/// so its group id, reserved) until the caller has run [`end_leftovers`] and then reaps it with
/// `child.wait()`; elsewhere this reaps it.
pub(crate) fn exited(child: &mut Child) -> std::io::Result<bool> {
    #[cfg(unix)]
    {
        use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
        let pid = i32::try_from(child.id()).ok().and_then(Pid::from_raw).ok_or_else(|| std::io::Error::other("no process id"))?;
        Ok(waitid(WaitId::Pid(pid), WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT)?.is_some())
    }
    #[cfg(not(unix))]
    {
        child.try_wait().map(|s| s.is_some())
    }
}

/// After `child` exited, before it is reaped (see [`exited`]): end what it left running in its
/// process group (a launcher's background helpers). Best effort: a descendant that started its
/// own group or session is out of reach, and on Windows the tree can only be ended while the
/// parent runs. The unreaped child keeps the group id reserved, so this can't reach an
/// unrelated process group.
pub(crate) fn end_leftovers(child: &Child) {
    #[cfg(unix)]
    {
        let _ = i32::try_from(child.id())
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .map(|pid| rustix::process::kill_process_group(pid, rustix::process::Signal::KILL));
    }
    #[cfg(not(unix))]
    let _ = child;
}

/// End `child` and the processes it started, then reap it: its process group on Unix, its process
/// tree on Windows (`taskkill /T`). Best effort for descendants that left the group (see
/// [`end_leftovers`]).
pub(crate) fn end_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        let _ = i32::try_from(child.id())
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .map(|pid| rustix::process::kill_process_group(pid, rustix::process::Signal::KILL));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // taskkill ends the tree (/T) by force (/F). It is part of every Windows installation.
        let _ = Command::new(crate::windows_system_root().join("System32").join("taskkill.exe"))
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A program that starts a grandchild and then hangs: on timeout the grandchild must be gone too.
    #[test]
    fn timeout_ends_the_whole_tree() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("grandchild.pid");
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg(format!("sleep 30 & echo $! > '{}'; wait", marker.display())).stdin(Stdio::null());
        let mut child = spawn(cmd, "sh").unwrap();
        let cancel = AtomicBool::new(false);
        let ended = wait(&mut child, Instant::now() + Duration::from_millis(800), &cancel, || false);
        assert!(matches!(ended, Ended::TimedOut), "{ended:?}");
        let pid: i32 = std::fs::read_to_string(&marker).unwrap().trim().parse().unwrap();
        // kill -0: the grandchild no longer exists (it may linger a moment as a zombie of init).
        let gone = (0..50).any(|_| {
            let alive = rustix::process::Pid::from_raw(pid).is_some_and(|p| rustix::process::test_kill_process(p).is_ok());
            if alive {
                thread::sleep(Duration::from_millis(50));
            }
            !alive
        });
        assert!(gone, "grandchild {pid} survived");
    }

    /// A launcher that starts a helper and exits at once: the helper is ended with it.
    #[test]
    fn helpers_left_by_an_exiting_launcher_are_ended() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("helper.pid");
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg(format!("sleep 30 & echo $! > '{}'", marker.display())).stdin(Stdio::null());
        let mut child = spawn(cmd, "sh").unwrap();
        let ended = wait(&mut child, Instant::now() + Duration::from_secs(10), &AtomicBool::new(false), || false);
        assert!(matches!(ended, Ended::Exited(_)), "{ended:?}");
        let pid: i32 = std::fs::read_to_string(&marker).unwrap().trim().parse().unwrap();
        let gone = (0..50).any(|_| {
            let alive = rustix::process::Pid::from_raw(pid).is_some_and(|p| rustix::process::test_kill_process(p).is_ok());
            if alive {
                thread::sleep(Duration::from_millis(50));
            }
            !alive
        });
        assert!(gone, "helper {pid} survived its launcher");
    }

    #[test]
    fn cancel_and_done_stop_the_program() {
        for use_done in [false, true] {
            let mut cmd = Command::new("/bin/sh");
            cmd.arg("-c").arg("sleep 30").stdin(Stdio::null());
            let mut child = spawn(cmd, "sh").unwrap();
            let cancel = AtomicBool::new(!use_done);
            let started = Instant::now();
            let ended = wait(&mut child, Instant::now() + Duration::from_secs(20), &cancel, || use_done);
            assert!(started.elapsed() < Duration::from_secs(5));
            assert!(matches!(ended, Ended::Done | Ended::Cancelled), "{ended:?}");
        }
    }

    #[test]
    fn spawn_retries_on_executable_file_busy_and_wait_handles_reaped_child() {
        let mut tries = 0;
        let err = spawn_retrying(
            || {
                tries += 1;
                if tries == 1 {
                    Err(std::io::Error::new(std::io::ErrorKind::ExecutableFileBusy, "busy"))
                } else {
                    Err(std::io::Error::new(std::io::ErrorKind::NotFound, "gone"))
                }
            },
            "fake",
            Duration::ZERO,
        )
        .unwrap_err();
        assert_eq!(tries, 2);
        assert!(matches!(err, ExternalError::ProcessFailed(_)));

        let cleaned = std::cell::Cell::new(false);
        let run = |mode: u8| {
            wait_with(
                &mut (),
                Instant::now() + Duration::from_secs(1),
                &AtomicBool::new(false),
                || mode == 2,
                (
                    |()| match mode {
                        0 => Err(std::io::Error::other("wait failed")),
                        1 => Ok(true),
                        _ => Ok(false),
                    },
                    |()| Ended::Done,
                    |()| cleaned.set(true),
                ),
            )
        };
        assert!(matches!(run(0), Ended::Cancelled));
        assert!(cleaned.get());
        assert!(matches!(run(1), Ended::Done));
        assert!(matches!(run(2), Ended::Done));
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn end_tree_terminates_and_reaps_a_running_windows_child() {
        let mut cmd = Command::new(crate::windows_system_root().join("System32").join("findstr.exe"));
        cmd.arg("^$").stdin(Stdio::piped());
        let mut child = spawn(cmd, "findstr").expect("spawn findstr");
        let _stdin = child.stdin.take();
        assert!(child.try_wait().expect("poll running child").is_none(), "child should wait on open stdin");
        end_tree(&mut child);
        let exited = child.try_wait().expect("poll terminated child").is_some();
        let _ = child.kill();
        let _ = child.wait();
        assert!(exited, "end_tree must terminate and reap the child");
    }
}
