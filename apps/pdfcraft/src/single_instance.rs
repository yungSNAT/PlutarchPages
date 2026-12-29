//! One PdfCraft per Windows sign-in or Linux/BSD display: a launch that only names files hands them
//! to the PdfCraft that is already running, where they open as tabs, and exits (#282, #317, #1726).
//!
//! Outlook attachments, Explorer double-clicks and Open With all start `pdfcraft.exe "<file>"`, and
//! a file manager or `xdg-open` starts `pdfcraft <file>` the same way, so until now every file got
//! its own process and window. The first PdfCraft listens on a Unix domain socket. On Windows (10
//! 1803 and later) it is in `%LOCALAPPDATA%\PdfCraft` (a portable copy's too, as
//! `portable-instance-…` and never in its own folder, #889) and is named after the Windows
//! session (`instance-s1.sock` for session 1), so two sign-ins of the same
//! user never open files in each other's windows. On Linux and the BSDs it is in
//! `$XDG_RUNTIME_DIR/pdfcraft` and is named after the display (`instance-wayland-0.sock`), so a
//! launch on another display or seat opens its own window there. Either way it lives in a folder
//! only the user can reach, so other accounts can't create, replace or reach it: nobody else can
//! intercept a launch or open files in this user's window. Inside a Flatpak, `$XDG_RUNTIME_DIR` is
//! the app's own and is shared by every run of it, so the handoff works there too. The exchange is
//! one line each way, a JSON request naming absolute paths and `ok`, and the running app opens the
//! paths exactly as File ▸ Open would. A `--combine` launch (File Explorer's "Combine files in
//! PdfCraft", #585, one launch per selected file) hands them over the same way with
//! `"combine": true`, and the running app adds them to its Combine files tab instead.
//!
//! Every failure falls back to the old behaviour: a launch that can't hand its files over within
//! a few seconds opens its own window. `--new-window`, any other option, or no files at all also
//! starts a window of its own, as before. macOS keeps its current behaviour (it already routes
//! Finder opens to the running app through Apple events).
//!
//! On Windows the socket comes from `uds_windows`, already in the lockfile through zbus: `std` has
//! no Unix sockets on Windows, and calling Winsock directly would need `unsafe`, which the
//! workspace forbids.

use std::sync::{Arc, Mutex, PoisonError};
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
use std::time::Duration;

#[cfg(all(unix, not(target_os = "macos")))]
use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(windows)]
use uds_windows::{UnixListener, UnixStream};

use pdfcraft_ui_egui::{OsEvent, OsEventsFn};

/// Longest request read: one line of JSON, far longer than any real list of paths.
#[cfg_attr(not(any(windows, all(unix, not(target_os = "macos")))), allow(dead_code))]
const MAX_REQUEST: usize = 1 << 20;

/// Most paths kept queued before the UI drains them, so also the most one request may carry.
#[cfg_attr(not(any(windows, all(unix, not(target_os = "macos")))), allow(dead_code))]
const MAX_QUEUED_PATHS: usize = 1024;

/// How long either side waits for the other before giving up.
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
const TIMEOUT: Duration = Duration::from_secs(5);

/// What this launch should do.
#[cfg_attr(not(any(windows, all(unix, not(target_os = "macos")))), allow(dead_code))]
pub enum Claim {
    /// The running PdfCraft took the files: exit without a window.
    HandedOff,
    /// This is the first PdfCraft: open a window and accept later launches' files.
    Primary(Server),
    /// Open a window of its own and accept nothing (the behaviour before #282).
    Alone,
}

/// Files that later launches handed over, and how to wake the UI for them.
#[derive(Default)]
struct Inbox {
    /// The requests in the order they arrived: [`OsEvent::Open`] or, for `--combine`,
    /// [`OsEvent::Combine`]. One queue, so the UI handles an Open that came after a Combine after
    /// it, and that Open comes to the front instead of opening behind the Combine files tab.
    events: Vec<OsEvent>,
    queued_paths: usize,
    wake: Option<Box<dyn Fn() + Send>>,
}

/// The first PdfCraft's end of the socket. A background thread accepts launches until the
/// process exits; the UI picks their files up through [`Server::connect`].
pub struct Server {
    inbox: Arc<Mutex<Inbox>>,
}

impl Server {
    #[cfg_attr(not(any(windows, all(unix, not(target_os = "macos")))), allow(dead_code))]
    fn new() -> Self {
        Self { inbox: Arc::default() }
    }

    /// Queue files from another launch (to open, or to combine) and wake the UI.
    /// Returns `false` without modifying the queue if accepting `paths` would exceed
    /// [`MAX_QUEUED_PATHS`], so the caller opens its own window instead of dropping files.
    #[cfg_attr(not(any(windows, all(unix, not(target_os = "macos")))), allow(dead_code))]
    fn deliver(&self, paths: Vec<String>, combine: bool) -> bool {
        if paths.is_empty() {
            return true;
        }
        let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        if paths.len() > MAX_QUEUED_PATHS.saturating_sub(inbox.queued_paths) {
            return false;
        }
        inbox.queued_paths = inbox.queued_paths.saturating_add(paths.len());
        // A run of requests of one kind (File Explorer starts one launch per selected file) stays
        // one event; a request of the other kind starts a new one after it.
        match (inbox.events.last_mut(), combine) {
            (Some(OsEvent::Combine(queued)), true) | (Some(OsEvent::Open(queued)), false) => queued.extend(paths),
            (_, true) => inbox.events.push(OsEvent::Combine(paths)),
            (_, false) => inbox.events.push(OsEvent::Open(paths)),
        }
        if let Some(wake) = &inbox.wake {
            wake();
        }
        true
    }

    /// The queue the UI drains every frame (`PdfCraftApp::os_events`). Files that arrived before
    /// the window existed are in the first batch. A batch also brings the window forward, as the
    /// new window it replaces would have been. A Wayland window can't bring itself forward (winit
    /// ignores `Focus` there), so on `native_wayland` it asks for the user's attention instead,
    /// which desktops show by highlighting it in the taskbar.
    pub fn connect(&self, ctx: &egui::Context, native_wayland: bool) -> OsEventsFn {
        let wake = ctx.clone();
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner).wake = Some(Box::new(move || wake.request_repaint()));
        let inbox = Arc::clone(&self.inbox);
        let ctx = ctx.clone();
        Box::new(move || {
            let mut guard = inbox.lock().unwrap_or_else(PoisonError::into_inner);
            guard.queued_paths = 0;
            let events = std::mem::take(&mut guard.events);
            drop(guard);
            if events.is_empty() {
                return Vec::new();
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            if native_wayland {
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
            }
            events
        })
    }
}

/// The request a launch sends: `{"open":[…]}` (with `"combine":true` for `--combine`) and a
/// newline.
#[cfg_attr(not(any(windows, all(unix, not(target_os = "macos")))), allow(dead_code))]
pub fn request(paths: &[String], combine: bool) -> String {
    let mut value = serde_json::json!({ "open": paths });
    if combine {
        value["combine"] = serde_json::Value::Bool(true);
    }
    let mut line = value.to_string();
    line.push('\n');
    line
}

/// The paths a request names and whether they are for Combine files, or `None` when it isn't a
/// request: anything but one JSON object whose `open` is a non-empty list of non-empty strings
/// (`combine`, when there, must be a boolean).
#[cfg_attr(not(any(windows, all(unix, not(target_os = "macos")))), allow(dead_code))]
pub fn parse_request(line: &str) -> Option<(Vec<String>, bool)> {
    let value: serde_json::Value = serde_json::from_str(line.trim_end()).ok()?;
    let open = value.get("open")?.as_array()?;
    if open.is_empty() {
        return None;
    }
    let paths = open.iter().map(|p| p.as_str().filter(|s| !s.is_empty()).map(str::to_string)).collect::<Option<Vec<String>>>()?;
    let combine = match value.get("combine") {
        None => false,
        Some(c) => c.as_bool()?,
    };
    Some((paths, combine))
}

/// File arguments made absolute against this launch's working folder, which the running app
/// doesn't share. A path that can't be made absolute is sent as it is. Of a file named with open
/// parameters (`manual.pdf#nameddest=Intro`, #3425), only the file is made absolute and the
/// parameters are sent as given: as part of the path, `//` and `/./` in a destination name were
/// folded, and on Windows `/` became `\`, `..` took the file name with it and a trailing dot went.
pub fn absolute(paths: &[String]) -> Vec<String> {
    let made = |p: &str| std::path::absolute(p).map_or_else(|_| p.to_string(), |a| a.to_string_lossy().into_owned());
    paths
        .iter()
        .map(|p| match pdfcraft_engine::open_parameters::split(p, |f| std::path::Path::new(f).is_file()) {
            // `file` is what comes before one of `p`'s `#`, so the rest starts at that `#`.
            Some((file, _)) => format!("{}{}", made(&file), p.get(file.len()..).unwrap_or_default()),
            None => made(p),
        })
        .collect()
}

/// Decide what this launch does. `files` are absolute ([`absolute`]); `may_hand_off` is false
/// when the launch asked for anything besides opening (or, with `combine`, combining) files, so
/// it gets its own window.
pub fn claim(files: &[String], may_hand_off: bool, combine: bool) -> Claim {
    #[cfg(any(windows, all(unix, not(target_os = "macos"))))]
    {
        match socket_path() {
            Some(path) => claim_at(&path, files, may_hand_off, combine),
            None => Claim::Alone,
        }
    }
    #[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
    {
        let _ = (files, may_hand_off, combine);
        Claim::Alone
    }
}

/// Build `<base>/<subdir>/<name>` only when `base` is an absolute path, so a relative
/// `XDG_RUNTIME_DIR` can never place the socket in an untrusted folder.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn runtime_socket_path(base: Option<std::path::PathBuf>, subdir: &str, name: &str) -> Option<std::path::PathBuf> {
    base.filter(|p| p.is_absolute()).map(|d| d.join(subdir).join(name))
}

/// The socket in `%LOCALAPPDATA%\PdfCraft` (beside the crash-recovery folder); none when
/// `%LOCALAPPDATA%` is unset.
#[cfg(windows)]
fn socket_path() -> Option<std::path::PathBuf> {
    let name = socket_name(session_id(), std::env::var("SESSIONNAME").ok().as_deref());
    // %LOCALAPPDATA% is private to the user's sign-in, so other accounts can't receive this
    // user's file paths or send it files to open. A portable copy uses it too (#889), under its
    // own name so it never hands files to an installed copy (which keeps its settings elsewhere).
    // Never the portable folder itself: it may sit where other accounts can write (`C:\Tools`).
    let name = if pdfcraft_ui_egui::portable::data_dir().is_some() { format!("portable-{name}") } else { name };
    std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(|d| std::path::PathBuf::from(d).join("PdfCraft").join(name))
}

/// The socket in `$XDG_RUNTIME_DIR/pdfcraft`; none when `$XDG_RUNTIME_DIR` is unset, relative or
/// not private to this user. Never `/tmp` instead: other accounts can create files there, and so
/// could listen in this user's place.
#[cfg(all(unix, not(target_os = "macos")))]
fn socket_path() -> Option<std::path::PathBuf> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let name = display_socket_name(var("WAYLAND_DISPLAY").or_else(|| var("DISPLAY")).as_deref());
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
    validated_unix_socket_path(base, &name)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn validated_unix_socket_path(base: Option<std::path::PathBuf>, name: &str) -> Option<std::path::PathBuf> {
    let path = runtime_socket_path(base, "pdfcraft", name)?;
    let runtime_dir = path.parent()?.parent()?;
    check_unix_private_dir(runtime_dir, false).ok()?;
    Some(path)
}

/// Why a Unix socket directory cannot be trusted, if it cannot.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn unix_dir_problem(owner: u32, user: u32, mode: u32) -> Option<&'static str> {
    if owner != user {
        return Some("socket directory belongs to another user");
    }
    if mode & 0o777 != 0o700 {
        return Some("socket directory must have mode 0700");
    }
    None
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_unix_private_dir(dir: &std::path::Path) -> std::io::Result<std::fs::File> {
    use rustix::fs::{Mode, OFlags, open};
    let flags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
    Ok(std::fs::File::from(open(dir, flags, Mode::empty())?))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn check_unix_private_dir(dir: &std::path::Path, tighten: bool) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    // Inspect and tighten the same directory, never the target of a substituted link.
    let handle = open_unix_private_dir(dir)?;
    let user = rustix::process::geteuid().as_raw();
    let mut meta = handle.metadata()?;
    if tighten && meta.uid() == user && unix_dir_problem(meta.uid(), user, meta.mode()).is_some() {
        handle.set_permissions(std::fs::Permissions::from_mode(0o700))?;
        meta = handle.metadata()?;
    }
    if let Some(problem) = unix_dir_problem(meta.uid(), user, meta.mode()) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, problem));
    }
    Ok(())
}

/// Create `dir`, and on Unix verify that it is a real directory only the user can reach, after
/// tightening one that an earlier release left with looser permissions to `0o700`. On Windows a
/// junction is followed: some users move `%LOCALAPPDATA%\PdfCraft` to another drive that way.
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
fn ensure_private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    #[cfg(all(unix, not(target_os = "macos")))]
    check_unix_private_dir(dir, true)?;
    Ok(())
}

/// The socket's file name for a display (`WAYLAND_DISPLAY`, else `DISPLAY`): a launch opens its
/// files on the display it was started on, never in a window on another seat, a nested
/// compositor or a remote X display. Letters, digits, `-`, `_` and `.` are kept, and of those the
/// last 32, where an absolute `WAYLAND_DISPLAY` (`/run/user/1000/wayland-1`) differs.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn display_socket_name(display: Option<&str>) -> String {
    let kept: Vec<char> = display.unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).collect();
    let display: String = kept.get(kept.len().saturating_sub(32)..).unwrap_or_default().iter().collect();
    if display.is_empty() { "instance.sock".to_string() } else { format!("instance-{display}.sock") }
}

/// The Windows session this process runs in, from its access token: the console, each Remote
/// Desktop sign-in and session 0 (services) each have their own. `None` if Windows won't say.
#[cfg(windows)]
fn session_id() -> Option<u32> {
    use winsafe::{HACCESSTOKEN, TokenInfo, co::TOKEN_INFORMATION_CLASS};
    match HACCESSTOKEN::GetCurrentProcessToken().GetTokenInformation(TOKEN_INFORMATION_CLASS::SessionId) {
        Ok(TokenInfo::SessionId(id)) => Some(*id),
        _ => None,
    }
}

/// The socket's file name for a Windows session. The same user signed in twice (at the console
/// and over Remote Desktop) gets one socket per session, so a file never opens in a window on the
/// other screen. The session is the token's session id (`session`): a launch from Task Scheduler,
/// a service or a remote shell has no `SESSIONNAME` but still runs in a session, so it finds the
/// window of the session it runs in (#3338), and never one in another session (review on #3340).
/// Only if the id can't be read does `SESSIONNAME` (`Console`, `RDP-Tcp#3`…) name it, letters,
/// digits and `-` kept.
#[cfg_attr(not(windows), allow(dead_code))]
fn socket_name(session: Option<u32>, session_name: Option<&str>) -> String {
    if let Some(id) = session {
        return format!("instance-s{id}.sock");
    }
    let name: String = session_name.unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(32).collect();
    if name.is_empty() { "instance.sock".to_string() } else { format!("instance-{name}.sock") }
}

/// Held while a launch finds out whether it is the first, so launches that start together (several
/// files selected in Explorer and opened at once) take turns: the first one is listening before
/// the next one looks. Without it a launch could find the socket bound but not yet listening,
/// fail to clear it ("Access is denied") and open a window of its own. The lock is on a file
/// beside the socket, which is never deleted; the system releases it when the process ends,
/// however it ends. Best effort: without the lock the launch goes on as before.
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
fn election(socket: &std::path::Path) -> Option<std::fs::File> {
    let lock = socket.with_extension("lock");
    if let Ok(meta) = std::fs::symlink_metadata(&lock)
        && !meta.file_type().is_file()
    {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let file = options.open(&lock).ok()?;
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => {
                log::info!("single instance: no election lock ({e})");
                return None;
            }
        }
    }
}

/// Whether a failed `connect` indicates a dead socket left behind by a previous run (safe to
/// unlink) rather than a busy or unreachable live primary.
#[cfg(any(test, windows, all(unix, not(target_os = "macos"))))]
fn is_stale_socket_error(kind: std::io::ErrorKind) -> bool {
    kind == std::io::ErrorKind::ConnectionRefused
}

#[cfg(all(unix, not(target_os = "macos")))]
fn path_is_non_socket(path: &std::path::Path) -> bool {
    use std::os::unix::fs::FileTypeExt as _;
    std::fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_socket())
}

/// [`claim`] with the socket at `path`.
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
fn claim_at(path: &std::path::Path, files: &[String], may_hand_off: bool, combine: bool) -> Claim {
    if let Some(dir) = path.parent()
        && let Err(e) = ensure_private_dir(dir)
    {
        log::info!("single instance off: unsafe socket directory {} ({e})", dir.display());
        return Claim::Alone;
    }
    // Released once this launch listens or connects to a live primary.
    let election_guard = election(path);
    // Two launches can start together: the one that loses the race to bind hands over to the
    // one that won. A third round is for a socket that vanishes in between.
    for _ in 0..3 {
        if let Ok(meta) = std::fs::symlink_metadata(path)
            && meta.file_type().is_symlink()
        {
            return Claim::Alone;
        }
        match UnixStream::connect(path) {
            Ok(stream) => {
                drop(election_guard);
                if !may_hand_off {
                    return Claim::Alone;
                }
                return match hand_off(&stream, files, combine) {
                    Ok(()) => Claim::HandedOff,
                    Err(e) => {
                        log::warn!("couldn't hand the files to the running PlutarchPages ({e}); opening a new window");
                        Claim::Alone
                    }
                };
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            // A busy primary (`WouldBlock`, `TimedOut`, `Interrupted`) or access error must not
            // have its socket unlinked.
            Err(e) if !is_stale_socket_error(e.kind()) => {
                log::info!("single instance off: can't reach {} ({e})", path.display());
                return Claim::Alone;
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            Err(_) if path_is_non_socket(path) => return Claim::Alone,
            // Nobody is listening: no socket yet, or one left by a PdfCraft that didn't exit
            // cleanly (connecting to it is refused). Clear it and become the first. Removed
            // without asking `path.exists()` first: on Windows that follows the socket's reparse
            // point, which can fail, and a leftover socket would then block every later start.
            Err(_) => match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                // Another launch has bound the socket and is about to listen: try it again.
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Err(e) => {
                    log::info!("single instance off: can't clear {} ({e})", path.display());
                    return Claim::Alone;
                }
            },
        }
        match UnixListener::bind(path) {
            Ok(listener) => return serve(listener),
            // Another launch bound it first: hand over to that one on the next round.
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => continue,
            // Older Windows, a path too long for a socket address, a file system without socket
            // support (some network or removable drives): this launch works as before.
            Err(e) => {
                log::info!("single instance off: can't listen at {} ({e})", path.display());
                return Claim::Alone;
            }
        }
    }
    Claim::Alone
}

/// `stream` read before wall-clock `deadline`, defeating slow-drip peers that send one byte every
/// few seconds to reset a per-read timeout.
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
struct UntilDeadline<'a> {
    stream: &'a UnixStream,
    deadline: std::time::Instant,
}

#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
impl std::io::Read for UntilDeadline<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let remaining = self
            .deadline
            .checked_duration_since(std::time::Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out waiting for single-instance message"))?;
        let mut stream = self.stream;
        stream.set_read_timeout(Some(remaining))?;
        stream.read(buf)
    }
}

/// Read one newline-delimited UTF-8 message of up to `max_bytes`. `read_line` retries a read that
/// a signal interrupted, so a signal during the reply doesn't open the files here as well.
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
fn read_message(reader: impl std::io::Read, max_bytes: usize) -> std::io::Result<String> {
    use std::io::BufRead as _;
    let mut line = String::new();
    std::io::BufReader::new(reader.take(max_bytes.saturating_add(1) as u64)).read_line(&mut line)?;
    if line.len() > max_bytes {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "single-instance message too large"));
    }
    Ok(line)
}

/// Send `files` over `stream` and wait for the running app's `ok`.
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
fn hand_off(stream: &UnixStream, files: &[String], combine: bool) -> std::io::Result<()> {
    use std::io::Write;
    let deadline = std::time::Instant::now() + TIMEOUT;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let mut writer = stream;
    writer.write_all(request(files, combine).as_bytes())?;
    let reply = read_message(UntilDeadline { stream, deadline }, 16)?;
    if reply == "ok\n" { Ok(()) } else { Err(std::io::Error::other("the running PlutarchPages didn't confirm")) }
}

/// Accept launches on a background thread for as long as the process runs.
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
fn serve(listener: UnixListener) -> Claim {
    let server = Server::new();
    let inbox = Server { inbox: Arc::clone(&server.inbox) };
    let started = std::thread::Builder::new().name("single-instance".into()).spawn(move || {
        for stream in listener.incoming() {
            let result = stream.and_then(|s| receive(&s, &inbox));
            if let Err(e) = result {
                log::warn!("single instance: a launch's request failed ({e})");
                // Don't spin if accepting keeps failing.
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
    match started {
        Ok(_) => Claim::Primary(server),
        Err(e) => {
            log::warn!("single instance off: no listener thread ({e})");
            Claim::Alone
        }
    }
}

/// Read one launch's request, queue its files and confirm.
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
fn receive(stream: &UnixStream, server: &Server) -> std::io::Result<()> {
    use std::io::Write;
    let deadline = std::time::Instant::now() + TIMEOUT;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let line = read_message(UntilDeadline { stream, deadline }, MAX_REQUEST)?;
    // A launch that wanted its own window only checked that this one is running.
    if line.is_empty() {
        return Ok(());
    }
    let (paths, combine) = parse_request(&line).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "not an open request"))?;
    if !server.deliver(paths, combine) {
        return Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "single-instance queue full"));
    }
    let mut writer = stream;
    writer.write_all(b"ok\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_names_the_paths_and_round_trips() {
        let paths = vec![r"C:\Users\me\Documents\Quote.pdf".to_string(), r"D:\Scans\Plan „A“ 1.pdf".to_string()];
        let line = request(&paths, false);
        assert!(line.ends_with('\n') && !line.trim_end().contains('\n'), "one line");
        assert_eq!(parse_request(&line), Some((paths.clone(), false)));
        assert!(!line.contains("combine"), "an open request says nothing about combining");
        let line = request(&paths, true);
        assert_eq!(parse_request(&line), Some((paths, true)), "a --combine launch's request");
    }

    #[test]
    fn anything_but_a_list_of_paths_is_refused() {
        for line in [
            "",
            "ok\n",
            "{}",
            r#"{"open":[]}"#,
            r#"{"open":[""]}"#,
            r#"{"open":["a.pdf",3]}"#,
            r#"{"open":"a.pdf"}"#,
            "[\"a.pdf\"]",
            r#"{"open":["a.pdf"],"combine":"yes"}"#,
            r#"{"open":["a.pdf"],"combine":1}"#,
        ] {
            assert_eq!(parse_request(line), None, "{line:?}");
        }
        assert_eq!(parse_request(r#"{"open":["a.pdf"],"combine":false}"#), Some((vec!["a.pdf".to_string()], false)));
    }

    #[test]
    fn relative_paths_are_made_absolute_against_this_launch() {
        let out = absolute(&["Quote.pdf".to_string()]);
        assert_eq!(out, vec![std::env::current_dir().unwrap().join("Quote.pdf").to_string_lossy().into_owned()]);
        let already = std::env::current_dir().unwrap().join("x.pdf").to_string_lossy().into_owned();
        assert_eq!(absolute(std::slice::from_ref(&already)), vec![already]);
    }

    /// #3425: the open parameters after a file reach the running app as they were given. Made
    /// absolute with the file, `a//b/./c` became `a/b/c` (`a\b\c` on Windows), and on Windows
    /// `x/../y` lost the file name and `Intro.` its dot.
    #[test]
    fn only_the_file_before_open_parameters_is_made_absolute() {
        let scratch = tempfile::tempdir().unwrap();
        let dir = scratch.path();
        let (manual, notes) = (dir.join("manual.pdf"), dir.join("notes#2.pdf"));
        std::fs::write(&manual, b"%PDF-1.7").unwrap();
        std::fs::write(&notes, b"%PDF-1.7").unwrap();
        let made = |p: &std::path::Path| std::path::absolute(p).unwrap().to_string_lossy().into_owned();
        for parameters in ["#nameddest=a//b/./c", "#nameddest=x/../y", "#Intro.", "#page=2"] {
            let given = format!("{}{parameters}", manual.to_string_lossy());
            assert_eq!(absolute(&[given]), vec![format!("{}{parameters}", made(&manual))], "{parameters}");
        }
        // A file with `#` in its name is made absolute whole, as before.
        assert_eq!(absolute(&[notes.to_string_lossy().into_owned()]), vec![made(&notes)]);
    }

    #[test]
    fn each_windows_session_gets_its_own_socket_name() {
        // The session id decides: #3338, a launch from Task Scheduler (no SESSIONNAME) in the
        // console's session finds the window opened from Explorer there...
        assert_eq!(socket_name(Some(1), None), socket_name(Some(1), Some("Console")));
        // ...and (review on #3340) one in a Remote Desktop session never reaches the console's.
        assert_ne!(socket_name(Some(2), None), socket_name(Some(1), Some("Console")));
        assert_ne!(socket_name(Some(2), Some("RDP-Tcp#3")), socket_name(Some(3), Some("RDP-Tcp#3")));
        assert_eq!(socket_name(Some(4_000_000_000), None), "instance-s4000000000.sock");
        // Only without an id does SESSIONNAME name it.
        assert_eq!(socket_name(None, Some("Console")), "instance-Console.sock");
        assert_eq!(socket_name(None, Some("RDP-Tcp#3")), "instance-RDP-Tcp3.sock");
        assert_ne!(socket_name(None, Some("RDP-Tcp#3")), socket_name(None, Some("RDP-Tcp#4")));
        assert_eq!(socket_name(None, Some(r"..\x/y:z")), "instance-xyz.sock", "never a path");
        assert_eq!(socket_name(None, None), "instance.sock");
        assert_eq!(socket_name(None, Some("")), "instance.sock");
    }

    #[test]
    fn delivered_files_reach_the_ui_once_wake_it_and_bring_the_window_forward() {
        let server = Server::new();
        // Before the window exists: queued, nothing to wake yet.
        server.deliver(vec!["a.pdf".into()], false);
        let ctx = egui::Context::default();
        let mut poll = server.connect(&ctx, false);
        server.deliver(vec!["b.pdf".into()], false);
        let events = poll();
        assert!(matches!(events.as_slice(), [OsEvent::Open(p)] if p == &["a.pdf", "b.pdf"]));
        assert!(poll().is_empty(), "each file is delivered once");
        // Files to combine (one launch each, from File Explorer) arrive as one Combine event,
        // apart from files to open.
        server.deliver(vec!["c.pdf".into()], true);
        server.deliver(vec!["e.pdf".into()], true);
        let events = poll();
        assert!(matches!(events.as_slice(), [OsEvent::Combine(c)] if c == &["c.pdf", "e.pdf"]), "{events:?}");
        // #2503 review: requests reach the UI in the order they arrived, so an Open after a
        // Combine is handled after it and comes to the front instead of opening behind the
        // Combine files tab.
        server.deliver(vec!["f.pdf".into()], true);
        server.deliver(vec!["g.pdf".into()], false);
        server.deliver(vec!["h.pdf".into()], true);
        let events = poll();
        assert!(
            matches!(events.as_slice(), [OsEvent::Combine(f), OsEvent::Open(g), OsEvent::Combine(h)] if f == &["f.pdf"] && g == &["g.pdf"] && h == &["h.pdf"]),
            "{events:?}"
        );
        assert!(poll().is_empty());
    }

    #[test]
    fn each_display_gets_its_own_socket_name() {
        assert_eq!(display_socket_name(Some("wayland-0")), "instance-wayland-0.sock");
        assert_eq!(display_socket_name(Some(":0")), "instance-0.sock");
        assert_ne!(display_socket_name(Some(":1.0")), display_socket_name(Some(":10")));
        assert_ne!(display_socket_name(Some("wayland-0")), display_socket_name(Some("wayland-1")));
        // An absolute WAYLAND_DISPLAY keeps the end of its path, where nested compositors differ.
        let nested = display_socket_name(Some("/home/someone/.cache/nested-compositor/run/wayland-1"));
        assert!(nested.ends_with("wayland-1.sock") && !nested.contains('/'), "{nested}");
        assert_eq!(display_socket_name(Some("../../x/y")), "instance-....xy.sock", "never a path");
        assert_eq!(display_socket_name(None), "instance.sock");
        assert_eq!(display_socket_name(Some("")), "instance.sock");
    }

    /// The socket is named by the session the process runs in, which Windows always gives.
    #[cfg(windows)]
    #[test]
    fn this_process_has_a_session_id() {
        let id = super::session_id();
        assert!(id.is_some(), "the access token names the session");
        let name = socket_name(id, None);
        assert!(socket_path().is_none_or(|p| p.file_name().is_some_and(|f| f.to_string_lossy().ends_with(&name))), "{name}");
    }

    #[cfg(any(windows, all(unix, not(target_os = "macos"))))]
    fn socket() -> (tempfile::TempDir, std::path::PathBuf) {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("run").join(socket_name(None, None));
        (scratch, path)
    }

    #[cfg(any(windows, all(unix, not(target_os = "macos"))))]
    #[test]
    fn a_second_launch_hands_its_files_to_the_first() {
        let (_scratch, path) = socket();
        let Claim::Primary(first) = claim_at(&path, &[], true, false) else { panic!("the first launch listens") };
        let mut poll = first.connect(&egui::Context::default(), false);
        assert!(matches!(claim_at(&path, &["C:\\a.pdf".into()], true, false), Claim::HandedOff));
        assert!(matches!(poll().as_slice(), [OsEvent::Open(p)] if p == &["C:\\a.pdf"]));
        // A --combine launch hands its file over for the Combine files tab (#585).
        assert!(matches!(claim_at(&path, &["C:\\c.pdf".into()], true, true), Claim::HandedOff));
        assert!(matches!(poll().as_slice(), [OsEvent::Combine(p)] if p == &["C:\\c.pdf"]));
        // A launch with options keeps its own window and doesn't take over the socket.
        assert!(matches!(claim_at(&path, &["C:\\b.pdf".into()], false, false), Claim::Alone));
        assert!(poll().is_empty());
    }

    #[cfg(any(windows, all(unix, not(target_os = "macos"))))]
    #[test]
    fn launches_started_together_share_one_window() {
        // Several files selected in Explorer or a file manager and opened at once: one process per file.
        let (_scratch, path) = socket();
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let launches: Vec<_> = (0..8)
            .map(|i| {
                let (path, barrier) = (path.clone(), Arc::clone(&barrier));
                std::thread::spawn(move || {
                    barrier.wait();
                    claim_at(&path, &[format!("C:\\{i}.pdf")], true, false)
                })
            })
            .collect();
        // The first launch's listener lives until every other launch has handed over.
        let claims: Vec<Claim> = launches.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(claims.iter().filter(|c| matches!(c, Claim::Primary(_))).count(), 1, "one window");
        assert_eq!(claims.iter().filter(|c| matches!(c, Claim::HandedOff)).count(), 7, "the rest hand over");
    }

    #[cfg(any(windows, all(unix, not(target_os = "macos"))))]
    #[test]
    fn a_socket_left_by_a_crashed_instance_is_replaced() {
        let (_scratch, path) = socket();
        // Bind and drop: the file stays, nobody listens.
        drop(UnixListener::bind({
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            &path
        }));
        // `symlink_metadata`, not `exists`, which follows the socket's reparse point and can fail.
        assert!(std::fs::symlink_metadata(&path).is_ok(), "the socket file stays behind");
        assert!(matches!(claim_at(&path, &["C:\\a.pdf".into()], true, false), Claim::Primary(_)));
    }

    #[test]
    fn the_inbox_queue_is_bounded_and_refuses_a_request_whole() {
        let server = Server::new();
        let mut poll = server.connect(&egui::Context::default(), false);
        assert!(server.deliver(Vec::new(), false));
        let mut paths: Vec<String> = (0..=MAX_QUEUED_PATHS).map(|i| format!("{i}.pdf")).collect();
        // One path too many: none is queued, so the launch that keeps them opens them all.
        assert!(!server.deliver(paths.clone(), false));
        assert!(poll().is_empty());
        // As many as the queue holds arrive in one request (257 files to combine, say).
        paths.pop();
        assert_eq!(parse_request(&request(&paths, true)), Some((paths.clone(), true)));
        assert!(server.deliver(paths.clone(), true));
        // The queue is full: any further request is refused without losing files.
        assert!(!server.deliver(vec!["overflow.pdf".into()], false));
        assert!(matches!(poll().as_slice(), [OsEvent::Combine(p)] if *p == paths));
        // Draining resets the queue budget so later launches are accepted again.
        assert!(server.deliver(vec!["after.pdf".into()], false));
        assert!(matches!(poll().as_slice(), [OsEvent::Open(p)] if p == &["after.pdf"]));
    }

    #[test]
    fn socket_path_and_stale_error_helpers_enforce_invariants() {
        assert_eq!(runtime_socket_path(None, "pdfcraft", "a.sock"), None);
        assert_eq!(runtime_socket_path(Some(std::path::PathBuf::new()), "pdfcraft", "a.sock"), None);
        assert_eq!(runtime_socket_path(Some(std::path::PathBuf::from("relative")), "pdfcraft", "a.sock"), None);
        let abs = std::env::temp_dir();
        assert_eq!(runtime_socket_path(Some(abs.clone()), "pdfcraft", "a.sock"), Some(abs.join("pdfcraft").join("a.sock")));

        assert!(is_stale_socket_error(std::io::ErrorKind::ConnectionRefused));
        assert!(!is_stale_socket_error(std::io::ErrorKind::NotFound));
        assert!(!is_stale_socket_error(std::io::ErrorKind::WouldBlock));
        assert!(!is_stale_socket_error(std::io::ErrorKind::TimedOut));
        assert!(!is_stale_socket_error(std::io::ErrorKind::Interrupted));
        assert!(!is_stale_socket_error(std::io::ErrorKind::PermissionDenied));

        assert_eq!(unix_dir_problem(7, 7, 0o40700), None);
        assert_eq!(unix_dir_problem(7, 7, 0o700), None);
        assert!(unix_dir_problem(8, 7, 0o700).is_some());
        assert!(unix_dir_problem(7, 7, 0o500).is_some());
        assert!(unix_dir_problem(7, 7, 0o750).is_some());
        assert!(unix_dir_problem(7, 7, 0o705).is_some());
    }

    #[cfg(any(windows, all(unix, not(target_os = "macos"))))]
    #[test]
    fn unsafe_directory_non_regular_lock_and_non_stale_connect_fail_closed() {
        let scratch = tempfile::tempdir().unwrap();
        let dir = scratch.path().join("guard");
        // A regular file where the socket directory should be fails ensure_private_dir.
        std::fs::write(&dir, b"not a dir").unwrap();
        assert!(matches!(claim_at(&dir.join("instance.sock"), &["a.pdf".into()], true, false), Claim::Alone));
        let _ = std::fs::remove_file(&dir);

        // A directory at the `.lock` path is refused by `election`.
        ensure_private_dir(&dir).unwrap();
        let sock = dir.join("instance.sock");
        std::fs::create_dir(sock.with_extension("lock")).unwrap();
        assert!(election(&sock).is_none());

        // An overlong socket path fails `connect` with a non-stale error (InvalidInput) and returns Alone.
        let long_sock = dir.join(format!("{}.sock", "a".repeat(200)));
        assert!(matches!(claim_at(&long_sock, &["a.pdf".into()], true, false), Claim::Alone));
    }

    #[cfg(any(windows, all(unix, not(target_os = "macos"))))]
    #[test]
    fn the_election_lock_is_exclusive_and_a_leftover_lock_file_is_taken_again() {
        let (_scratch, path) = socket();
        ensure_private_dir(path.parent().unwrap()).unwrap();
        let held = election(&path).expect("the first launch takes the lock");
        let other = std::fs::File::open(path.with_extension("lock")).unwrap();
        assert!(matches!(other.try_lock(), Err(std::fs::TryLockError::WouldBlock)), "a second launch waits its turn");
        drop((held, other));
        // The file stays behind, as after a crash.
        assert!(path.with_extension("lock").is_file());
        assert!(election(&path).is_some());
    }

    /// `%LOCALAPPDATA%\PdfCraft` moved to another drive behind a junction still holds the socket.
    #[cfg(windows)]
    #[test]
    fn a_junction_to_the_socket_folder_is_followed() {
        let (_scratch, path) = socket();
        let dir = path.parent().unwrap();
        let moved = dir.with_extension("moved");
        std::fs::create_dir_all(&moved).unwrap();
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(dir).arg(&moved).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        assert!(matches!(claim_at(&path, &[], true, false), Claim::Primary(_)));
        let _ = std::fs::remove_dir(dir);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn unix_socket_validation_rejects_shared_runtime_dir_and_non_socket_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let scratch = tempfile::tempdir().unwrap();
        let dir = scratch.path().join("runtime");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(validated_unix_socket_path(Some(dir.clone()), "instance.sock"), None);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let handle = open_unix_private_dir(&dir).unwrap();
        assert!(rustix::io::fcntl_getfd(&handle).unwrap().contains(rustix::io::FdFlags::CLOEXEC));
        drop(handle);
        assert_eq!(validated_unix_socket_path(Some(dir.clone()), "instance.sock"), Some(dir.join("pdfcraft/instance.sock")));
        let file_0700 = dir.join("not-a-dir");
        std::fs::write(&file_0700, b"").unwrap();
        std::fs::set_permissions(&file_0700, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(check_unix_private_dir(&file_0700, false).is_err());
        assert!(check_unix_private_dir(&file_0700, true).is_err());

        // An existing 0o755 subdir is tightened to 0o700 by ensure_private_dir; a symlink to a dir is refused.
        let sock_dir = dir.join("pdfcraft");
        std::fs::create_dir_all(&sock_dir).unwrap();
        std::fs::set_permissions(&sock_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        ensure_private_dir(&sock_dir).unwrap();
        assert_eq!(std::fs::symlink_metadata(&sock_dir).unwrap().permissions().mode() & 0o777, 0o700);
        let linked = dir.join("linked");
        std::fs::create_dir(&linked).unwrap();
        std::fs::set_permissions(&linked, std::fs::Permissions::from_mode(0o755)).unwrap();
        let dir_link = dir.join("pdfcraft-link");
        std::os::unix::fs::symlink(&linked, &dir_link).unwrap();
        assert!(ensure_private_dir(&dir_link).is_err());
        assert_eq!(std::fs::metadata(&linked).unwrap().permissions().mode() & 0o777, 0o755, "the folder it leads to is left alone");

        // A regular file or symlink at the socket path must not be unlinked or connected to.
        let regular = sock_dir.join("regular.sock");
        std::fs::write(&regular, b"keep").unwrap();
        assert!(matches!(claim_at(&regular, &["a.pdf".into()], true, false), Claim::Alone));
        assert_eq!(std::fs::read(&regular).unwrap(), b"keep");

        let link = sock_dir.join("link.sock");
        std::os::unix::fs::symlink(&regular, &link).unwrap();
        assert!(matches!(claim_at(&link, &["a.pdf".into()], true, false), Claim::Alone));
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());

        // Nor is a link followed to a lock file.
        std::os::unix::fs::symlink(&regular, sock_dir.join("linked.lock")).unwrap();
        assert!(election(&sock_dir.join("linked.sock")).is_none());

        // A socket that refuses this launch without being dead (here one of another type) stays.
        let busy = sock_dir.join("busy.sock");
        let _datagram = std::os::unix::net::UnixDatagram::bind(&busy).unwrap();
        assert!(matches!(claim_at(&busy, &["a.pdf".into()], true, false), Claim::Alone));
        assert!(std::fs::symlink_metadata(&busy).is_ok(), "only a dead socket is cleared");
    }

    #[cfg(any(windows, all(unix, not(target_os = "macos"))))]
    #[test]
    fn receive_refuses_when_queue_is_full_without_confirming() {
        use std::io::Write as _;
        let (_scratch, path) = socket();
        ensure_private_dir(path.parent().unwrap()).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let server = Server::new();
        assert!(server.deliver((0..MAX_QUEUED_PATHS).map(|i| format!("b{i}.pdf")).collect(), false));
        let mut client = UnixStream::connect(&path).unwrap();
        let (peer, _) = listener.accept().unwrap();
        client.write_all(request(&["extra.pdf".into()], false).as_bytes()).unwrap();
        let err = receive(&peer, &server).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::WouldBlock);
    }

    #[cfg(any(windows, all(unix, not(target_os = "macos"))))]
    #[test]
    fn bounded_deadline_reader_rejects_oversized_invalid_utf8_and_slow_drip() {
        use std::io::Write as _;
        let (_scratch, path) = socket();
        ensure_private_dir(path.parent().unwrap()).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let pair = || {
            let client = UnixStream::connect(&path).unwrap();
            let (server, _) = listener.accept().unwrap();
            (client, server)
        };

        let soon = || std::time::Instant::now() + TIMEOUT;

        // Exact limit with newline succeeds; one byte over fails with InvalidData.
        let (mut client, server) = pair();
        client.write_all(b"1234\n").unwrap();
        assert_eq!(read_message(UntilDeadline { stream: &server, deadline: soon() }, 5).unwrap(), "1234\n");

        let (mut client, server) = pair();
        client.write_all(b"12345\n").unwrap();
        assert_eq!(read_message(UntilDeadline { stream: &server, deadline: soon() }, 5).unwrap_err().kind(), std::io::ErrorKind::InvalidData);

        // Invalid UTF-8 fails with InvalidData; immediate EOF returns empty string.
        let (mut client, server) = pair();
        client.write_all(b"\xff\n").unwrap();
        assert_eq!(read_message(UntilDeadline { stream: &server, deadline: soon() }, 16).unwrap_err().kind(), std::io::ErrorKind::InvalidData);

        let (client, server) = pair();
        drop(client);
        assert_eq!(read_message(UntilDeadline { stream: &server, deadline: soon() }, 16).unwrap(), "");

        // An already-expired deadline times out immediately without waiting on the socket.
        let (_client, server) = pair();
        let deadline = std::time::Instant::now().checked_sub(Duration::from_secs(1)).unwrap_or_else(std::time::Instant::now);
        assert_eq!(read_message(UntilDeadline { stream: &server, deadline }, 16).unwrap_err().kind(), std::io::ErrorKind::TimedOut);

        // Slow-drip peer sending one byte every 25ms hits the 60ms wall-clock deadline.
        let (mut client, server) = pair();
        let drip = std::thread::spawn(move || {
            for _ in 0..8 {
                if client.write_all(b"a").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        });
        let deadline = std::time::Instant::now() + Duration::from_millis(60);
        let err = read_message(UntilDeadline { stream: &server, deadline }, 64).unwrap_err();
        assert!(matches!(err.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock), "{err:?}");
        drop(server);
        let _ = drip.join();
    }

    #[cfg(any(windows, all(unix, not(target_os = "macos"))))]
    #[test]
    fn a_read_interrupted_by_a_signal_is_retried() {
        /// Every other read is interrupted; the rest give one byte.
        struct Interrupted {
            left: &'static [u8],
            signal: bool,
        }
        impl std::io::Read for Interrupted {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.signal = !self.signal;
                if self.signal { Err(std::io::ErrorKind::Interrupted.into()) } else { self.left.read(&mut buf[..1]) }
            }
        }
        assert_eq!(read_message(Interrupted { left: b"ok\n", signal: false }, 16).unwrap(), "ok\n");
    }
}
