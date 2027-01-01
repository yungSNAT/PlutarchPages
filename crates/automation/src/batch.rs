//! One-shot folder jobs shared by CLI and MCP. Discovery finishes before any output is made.

use std::collections::{BTreeMap, HashMap, HashSet};
#[cfg(windows)]
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pdfcraft_engine::{Session, ocr, optimize};
use serde_json::{Value, json};

use crate::{Args, Automation, Result, failed};

const MAX_ENTRIES: usize = 10_000;
const MAX_DEPTH: usize = 64;
const MAX_INPUT: u64 = 512 * 1024 * 1024;

struct Recipe<'a> {
    steps: Vec<&'a str>,
    images: optimize::ImageSettings,
    mono: optimize::MonoSettings,
    ocr: ocr::OcrSettings,
    /// The calling session's JavaScript preference, carried into each file's own session.
    javascript: bool,
}

impl<'a> Recipe<'a> {
    /// Read and validate `doc_batch`'s steps and settings, taking the JavaScript preference from
    /// `auto`'s session.
    fn parse(auto: &Automation, args: &'a Args) -> Result<Self> {
        let steps = args.strs("steps")?;
        if steps.is_empty() || steps.len() > 3 {
            return Err(Args::wrong("steps", "one to three unique steps: convert, ocr, optimize"));
        }
        let mut seen = HashSet::new();
        for (i, step) in steps.iter().enumerate() {
            if !matches!(*step, "convert" | "ocr" | "optimize") || !seen.insert(*step) || (*step == "convert" && i != 0) {
                return Err(Args::wrong("steps", "unique convert/ocr/optimize steps, with convert first when present"));
            }
        }
        for (keys, step) in [(&["ppi", "quality"][..], "optimize"), (&["dpi", "language", "skip_text_pages"][..], "ocr")] {
            if !steps.contains(&step) && keys.iter().any(|k| args.get(k).is_some()) {
                return Err(failed(format!("{} settings need the {step} step", keys.join("/"))));
            }
        }
        let mut images = optimize::ImageSettings::REDUCE;
        let mut mono = optimize::MonoSettings::REDUCE;
        if let Some(ppi) = args.opt_num("ppi")? {
            if !(9.0..=1600.0).contains(&ppi) {
                return Err(Args::wrong("ppi", "9 to 1600"));
            }
            images.target_ppi = ppi;
            images.above_ppi = ppi * 1.5;
            // Black-and-white images keep Reduce File Size's higher resolution, at which text
            // stays legible, and are never taken below a higher `ppi` asked for.
            mono.target_ppi = mono.target_ppi.max(ppi);
            mono.above_ppi = mono.target_ppi * 1.5;
        }
        if let Some(q) = args.opt_int("quality")? {
            if !(1..=100).contains(&q) {
                return Err(Args::wrong("quality", "1 to 100"));
            }
            images.compression = optimize::Compression::Jpeg(q as u8);
        }
        if args.opt_num("dpi")?.is_some_and(|dpi| !(72.0..=600.0).contains(&dpi)) {
            return Err(Args::wrong("dpi", "72 to 600"));
        }
        Ok(Self { steps, images, mono, ocr: auto.ocr_settings(args)?, javascript: auto.session.javascript() })
    }

    fn accepts(&self, path: &Path) -> bool {
        let extension = path.extension().and_then(std::ffi::OsStr::to_str).unwrap_or("").to_ascii_lowercase();
        extension == "pdf" || (self.steps.contains(&"convert") && pdfcraft_engine::CONVERTIBLE.contains(&extension.as_str()))
    }

    /// Run the recipe's steps on the file at `path` in a fresh session; returns the output bytes
    /// and a report entry per step.
    fn process(&self, path: &Path) -> Result<(Arc<Vec<u8>>, Vec<Value>)> {
        // A fresh session per file bounds retained document state and never touches caller tabs.
        // It keeps the caller's JavaScript preference, set before any open runs open-time scripts.
        let mut session = Session::new();
        session.set_javascript(self.javascript);
        let mut input = Vec::new();
        std::fs::File::open(path).map_err(failed)?.take(MAX_INPUT + 1).read_to_end(&mut input).map_err(failed)?;
        if input.len() as u64 > MAX_INPUT {
            return Err(failed("input exceeds 512 MiB"));
        }
        let name = path.file_name().and_then(std::ffi::OsStr::to_str).ok_or_else(|| failed("input name is not UTF-8"))?;
        let mut bytes = Arc::new(input);
        let mut log = Vec::new();
        for step in &self.steps {
            let before = bytes.len();
            match *step {
                "convert" => bytes = session.convert_to_pdf(name, &bytes)?.1,
                "ocr" => {
                    let recognizers = ocr::recognizers(&self.ocr).map_err(failed)?;
                    let result =
                        ocr::recognize_file(name, bytes, None, self.ocr.clone(), &recognizers, self.javascript, |_, _| true).map_err(failed)?;
                    log.push(
                        json!({"step":"ocr","words":result.words(),"skipped_pages":result.pages.iter().filter(|p| p.skipped.is_some()).count()}),
                    );
                    bytes = result.bytes;
                    continue;
                }
                "optimize" => {
                    let id = session.open(name, None, bytes.clone(), None).map_err(failed)?;
                    let settings = optimize::Settings { color: self.images, gray: self.images, mono: self.mono, ..Default::default() };
                    let (candidate, _) = session.optimized_bytes(id, &settings, &[])?;
                    session.close(id);
                    if candidate.len() < bytes.len() {
                        bytes = candidate;
                    }
                }
                _ => return Err(failed("unknown batch step")),
            }
            log.push(json!({"step":step,"bytes_before":before,"bytes_after":bytes.len()}));
        }
        Ok((bytes, log))
    }
}

// Windows junctions are reparse points too; do not descend into them as ordinary folders.
fn linked(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Canonicalize the existing ancestor, including when the requested output does not exist yet.
pub(crate) fn absolute(path: &Path) -> Result<PathBuf> {
    let mut ancestor = path;
    let mut tail = Vec::new();
    while !ancestor.exists() {
        if ancestor.symlink_metadata().is_ok() {
            return Err(failed("broken link in batch path"));
        }
        tail.push(ancestor.file_name().ok_or_else(|| failed("invalid batch path"))?);
        ancestor = ancestor.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    }
    let mut path = ancestor.canonicalize().map_err(failed)?;
    path.extend(tail.iter().rev());
    crate::lexical(&path).ok_or_else(|| failed("invalid batch path"))
}

struct Discovery {
    files: BTreeMap<PathBuf, PathBuf>,
    skipped: Vec<Value>,
    seen: HashSet<PathBuf>,
    visited: usize,
}

impl Discovery {
    fn walk(&mut self, path: &Path, relative: &Path, out: &Path, recursive: bool, depth: usize) -> Result<()> {
        self.visited += 1;
        if self.visited > MAX_ENTRIES || depth > MAX_DEPTH {
            return Err(failed("batch discovery exceeds 10000 entries or 64 folder levels"));
        }
        if depth > 0 && path.starts_with(out) {
            return Ok(());
        }
        let metadata = path.symlink_metadata().map_err(|e| failed(format!("{}: {e}", path.display())))?;
        if linked(&metadata) || (!metadata.is_file() && !metadata.is_dir()) {
            self.skipped.push(json!({"path":path.to_string_lossy(),"status":"skipped","reason":"link or special file"}));
        } else if (metadata.is_file() || depth == 0 || recursive) && self.seen.insert(path.to_path_buf()) {
            if metadata.is_file() {
                self.files.insert(path.to_path_buf(), relative.to_path_buf());
            } else if depth == 0 || recursive {
                // Bound the list before sorting it; never collect an unbounded folder listing.
                let mut entries = Vec::new();
                for entry in std::fs::read_dir(path).map_err(failed)? {
                    if entries.len() >= MAX_ENTRIES.saturating_sub(self.visited) {
                        return Err(failed("batch discovery exceeds 10000 entries"));
                    }
                    entries.push(entry.map_err(failed)?.path());
                }
                entries.sort();
                for child in entries {
                    let name = child.file_name().ok_or_else(|| failed("entry has no name"))?;
                    self.walk(&child, &relative.join(name), out, recursive, depth + 1)?;
                }
            }
        }
        Ok(())
    }
}

impl Automation {
    pub(crate) fn doc_batch(&self, args: &Args) -> Result<Value> {
        let recipe = Recipe::parse(self, args)?;
        let recursive = args.opt_bool("recursive")?.unwrap_or(false);
        let stop = args.opt_bool("stop_on_error")?.unwrap_or(false);
        let dry_run = args.opt_bool("dry_run")?.unwrap_or(false);
        let paths = args.strs("paths")?;
        if paths.is_empty() || paths.len() > 1000 {
            return Err(Args::wrong("paths", "1 to 1000 files or folders"));
        }
        let out = absolute(&self.resolve(args.str("out_dir")?, true)?)?;
        let mut roots = Vec::new();
        for path in paths {
            let resolved = self.resolve(path, false)?;
            let original = self.root.as_ref().map_or_else(|| PathBuf::from(path), |root| root.join(path));
            if linked(&original.symlink_metadata().map_err(failed)?) {
                return Err(failed("input roots must be regular files or folders, not links"));
            }
            let real = absolute(&resolved)?;
            if real.is_dir() && real.starts_with(&out) {
                return Err(failed("out_dir must not contain an input folder or equal it"));
            }
            roots.push(real);
        }
        let mut discovery = Discovery { files: BTreeMap::new(), skipped: Vec::new(), seen: HashSet::new(), visited: 0 };
        for root in roots {
            let relative = if root.is_dir() { PathBuf::new() } else { PathBuf::from(root.file_name().ok_or_else(|| failed("input has no name"))?) };
            discovery.walk(&root, &relative, &out, recursive, 0)?;
        }
        let mut files = discovery.skipped;
        let (mut completed, mut failed_count) = (0, 0);
        let mut stopped = false;
        let mut planned_outputs: HashSet<PathBuf> = HashSet::new();
        let mut next_suffix: HashMap<(PathBuf, String), u32> = HashMap::new();
        for (path, relative) in discovery.files {
            if stopped || !recipe.accepts(&path) {
                files.push(json!({"path":path.to_string_lossy(),"status":"skipped","reason":if stopped {"stopped after error"} else {"unsupported input extension"}}));
                continue;
            }
            if dry_run {
                let planned: Result<PathBuf> = (|| {
                    let target = out.join(&relative).with_extension("pdf");
                    let target = self.resolve(target.to_str().ok_or_else(|| failed("output path is not UTF-8"))?, true)?;
                    if !target.starts_with(&out) {
                        return Err(failed("output path leaves out_dir"));
                    }
                    let dir = target.parent().ok_or_else(|| failed("output has no parent"))?;
                    let stem = target.file_stem().ok_or_else(|| failed("output has no stem"))?.to_string_lossy().into_owned();
                    let candidate =
                        next_free_output(&mut next_suffix, &target, dir, &stem, |c| c.symlink_metadata().is_ok() || planned_outputs.contains(c))?;
                    planned_outputs.insert(candidate.clone());
                    Ok(candidate)
                })();
                match planned {
                    Ok(target) => files.push(json!({"path":path.to_string_lossy(),"status":"planned","output":target.to_string_lossy().replace('\\', "/"),"steps":recipe.steps})),
                    Err(e) => {
                        failed_count += 1;
                        files.push(json!({"path":path.to_string_lossy(),"status":"error","error":e.to_string()}));
                        stopped = stop;
                    }
                }
                continue;
            }
            // Recheck confinement and links before reading a discovered file.
            let result: Result<_> = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let current = self.resolve(path.to_str().ok_or_else(|| failed("input path is not UTF-8"))?, false)?;
                if linked(&path.symlink_metadata().map_err(failed)?) || absolute(&current)? != path {
                    return Err(failed("input path changed after discovery"));
                }
                let (bytes, log) = recipe.process(&current)?;
                let target = out.join(relative).with_extension("pdf");
                let target = self.resolve(target.to_str().ok_or_else(|| failed("output path is not UTF-8"))?, true)?;
                if !target.starts_with(&out) {
                    return Err(failed("output path leaves out_dir"));
                }
                let output = batch_publish(&target, &bytes, &mut next_suffix)?;
                Ok((output, bytes.len(), log))
            }))
            .unwrap_or_else(|_| Err(failed("batch conversion panicked; no output was published")));
            match result {
                Ok((output, bytes, steps)) => {
                    completed += 1;
                    files.push(json!({"path":path.to_string_lossy(),"status":"ok","output":output.to_string_lossy(),"bytes":bytes,"steps":steps}));
                }
                Err(e) => {
                    failed_count += 1;
                    files.push(json!({"path":path.to_string_lossy(),"status":"error","error":e.to_string()}));
                    stopped = stop;
                }
            }
        }
        let skipped = files.iter().filter(|file| file["status"] == "skipped").count();
        Ok(json!({"dry_run":dry_run,"completed":completed,"failed":failed_count,"skipped":skipped,"stopped":stopped,"files":files}))
    }
}

fn next_free_output(
    next_suffix: &mut HashMap<(PathBuf, String), u32>,
    target: &Path,
    dir: &Path,
    stem: &str,
    mut is_taken: impl FnMut(&Path) -> bool,
) -> Result<PathBuf> {
    let key = (dir.to_path_buf(), stem.to_owned());
    let start = next_suffix.get(&key).copied().unwrap_or(1);
    for n in start..=10_000 {
        let candidate = if n == 1 { target.to_path_buf() } else { dir.join(format!("{stem} ({n}).pdf")) };
        if is_taken(&candidate) {
            continue;
        }
        next_suffix.insert(key, n + 1);
        return Ok(candidate);
    }
    Err(failed("all 10000 output names are occupied"))
}

fn batch_publish(target: &Path, bytes: &[u8], next_suffix: &mut HashMap<(PathBuf, String), u32>) -> Result<PathBuf> {
    let dir = target.parent().ok_or_else(|| failed("output has no parent"))?;
    let stem = target.file_stem().ok_or_else(|| failed("output has no stem"))?.to_string_lossy().into_owned();
    let key = (dir.to_path_buf(), stem);
    let start = next_suffix.get(&key).copied().unwrap_or(1);
    let (output, used) = publish_from(target, bytes, start)?;
    next_suffix.insert(key, used + 1);
    Ok(output)
}

/// Publish atomically without replacing any existing name, even if another writer wins a race.
///
/// `target` is the absolute path the caller checked. Its folder is opened from the file system
/// root one name at a time, refusing a link at every step and making missing folders on the way,
/// and the file is written through that open folder, so a folder swapped for a link after the
/// check cannot redirect the write.
pub(crate) fn publish(target: &Path, bytes: &[u8]) -> Result<PathBuf> {
    publish_from(target, bytes, 1).map(|(path, _)| path)
}

fn publish_from(target: &Path, bytes: &[u8], start: u32) -> Result<(PathBuf, u32)> {
    let dir = target.parent().ok_or_else(|| failed("output has no parent"))?;
    let name = target.file_name().ok_or_else(|| failed("output has no name"))?;
    let stem = target.file_stem().ok_or_else(|| failed("output has no stem"))?.to_string_lossy();
    let mut tried = start;
    let names = (start..=10_000).map(|n| {
        tried = n;
        if n == 1 { name.to_os_string() } else { format!("{stem} ({n}).pdf").into() }
    });
    let chosen = Folder::open_checked(dir)?.publish(bytes, names)?;
    Ok((dir.join(chosen), tried))
}

#[cfg(any(unix, windows))]
const LINKED_FOLDER: &str = "the output folder is a link, passes through one or is not a folder; nothing was written";
#[cfg(all(unix, not(any(target_os = "linux", target_os = "android", target_os = "freebsd"))))]
const UNREADABLE_FOLDER: &str = "a folder on the way to the output folder can't be searched, read or written; on macOS 12 and earlier and other systems without O_PATH the output folder and every folder above it must be readable, and a folder that has to be made needs a writable parent: fix the permissions or choose another output folder; nothing was written";

/// The output folder, held open from the file system root down.
///
/// Unix: a descriptor reached with `openat` and `O_NOFOLLOW` one name at a time, and the file is
/// made and named relative to it, so later moves of any folder on the path cannot redirect it.
#[cfg(unix)]
struct Folder(std::os::fd::OwnedFd);

/// A temporary name in a [`Folder`], removed on drop unless a rename already took it.
#[cfg(unix)]
struct Temp<'a>(&'a std::os::fd::OwnedFd, String, bool);

#[cfg(unix)]
impl Drop for Temp<'_> {
    fn drop(&mut self) {
        if !self.2 {
            let _ = rustix::fs::unlinkat(self.0, self.1.as_str(), rustix::fs::AtFlags::empty());
        }
    }
}

#[cfg(unix)]
impl Folder {
    fn open_checked(dir: &Path) -> Result<Self> {
        use rustix::fs::{Mode, OFlags, mkdirat, openat};
        use rustix::io::Errno;
        use std::path::Component;
        // `O_PATH` (Linux, Android, FreeBSD 14) and `O_SEARCH` (macOS 13 and later) need only search
        // permission on each folder, as writing by path did. rustix names no `O_SEARCH`, so it is
        // built from `O_EXEC` (0x40000000 in `<sys/fcntl.h>` and the libc crate) and `O_DIRECTORY`;
        // macOS 12 and earlier ignore that bit and open for reading. There, and on the other systems,
        // which open each folder for reading, the output folder and each folder above it must also be
        // readable: a known limit, refused with a message saying what to do rather than written by
        // path. A link met with `O_NOFOLLOW` fails with ELOOP (EMLINK on FreeBSD, ENOTDIR
        // with `O_PATH`).
        #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
        let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        #[cfg(target_vendor = "apple")]
        let flags = OFlags::from_bits_retain(0x4000_0000) | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "freebsd", target_vendor = "apple")))]
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let refused = |e: Errno| match e {
            Errno::LOOP | Errno::NOTDIR | Errno::MLINK => failed(LINKED_FOLDER),
            #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "freebsd")))]
            Errno::ACCESS => failed(UNREADABLE_FOLDER),
            e => failed(std::io::Error::from(e)),
        };
        let mut components = dir.components();
        if components.next() != Some(Component::RootDir) {
            return Err(failed("output folder is not absolute"));
        }
        let mut fd = rustix::fs::open("/", flags, Mode::empty()).map_err(refused)?;
        for component in components {
            let Component::Normal(name) = component else { return Err(failed(LINKED_FOLDER)) };
            fd = match openat(&fd, name, flags, Mode::empty()) {
                Err(Errno::NOENT) => {
                    // A name made since is opened the same way, so it cannot be a link either.
                    mkdirat(&fd, name, Mode::from_raw_mode(0o777)).or_else(|e| if e == Errno::EXIST { Ok(()) } else { Err(e) }).map_err(refused)?;
                    openat(&fd, name, flags, Mode::empty())
                }
                opened => opened,
            }
            .map_err(refused)?;
        }
        Ok(Self(fd))
    }

    /// Write `bytes` to a temporary file in the folder, then give it the first free name.
    fn publish(&self, bytes: &[u8], names: impl Iterator<Item = std::ffi::OsString>) -> Result<std::ffi::OsString> {
        use rustix::fs::{AtFlags, Mode, OFlags, linkat, openat};
        use rustix::io::Errno;
        use std::hash::BuildHasher;
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut made = None;
        for _ in 0..64 {
            let name = format!(".tmp{:016x}", std::collections::hash_map::RandomState::new().hash_one(0u8));
            match openat(&self.0, name.as_str(), flags, Mode::from_raw_mode(0o600)) {
                Ok(fd) => {
                    made = Some((Temp(&self.0, name, false), std::fs::File::from(fd)));
                    break;
                }
                Err(Errno::EXIST) => {}
                Err(e) => return Err(failed(std::io::Error::from(e))),
            }
        }
        let (mut temp, mut file) = made.ok_or_else(|| failed("no free temporary name in the output folder"))?;
        file.write_all(bytes).map_err(failed)?;
        file.sync_all().map_err(failed)?;
        drop(file);
        for name in names {
            // As `tempfile` does: rename without replacing where the system can, else hard-link
            // (which never replaces) and drop the temporary name.
            #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
            match rustix::fs::renameat_with(&self.0, temp.1.as_str(), &self.0, name.as_os_str(), rustix::fs::RenameFlags::NOREPLACE) {
                Ok(()) => {
                    temp.2 = true;
                    return Ok(name);
                }
                Err(Errno::EXIST) => continue,
                Err(Errno::NOSYS | Errno::INVAL) => {}
                Err(e) => return Err(failed(std::io::Error::from(e))),
            }
            match linkat(&self.0, temp.1.as_str(), &self.0, name.as_os_str(), AtFlags::empty()) {
                Ok(()) => return Ok(name),
                Err(Errno::EXIST) => {}
                Err(e) => return Err(failed(std::io::Error::from(e))),
            }
        }
        Err(failed("all 10000 output names are occupied"))
    }
}

/// Windows: every folder from the drive root down is held open without `FILE_SHARE_DELETE`, so
/// none can be renamed, moved or deleted until the file is named, and each is opened as itself
/// (`FILE_FLAG_OPEN_REPARSE_POINT`) and refused if it is a link, including a volume mounted at a
/// folder. A held folder can still be turned into a link in place whilst it is empty, and a
/// relative symbolic link set that way is followed by a create relative to the folder, so:
///
/// - nothing is taken on trust from where it was asked for: each folder held, and each file or
///   folder made relative to its held parent, must be an entry of that parent by the final path
///   of its own handle (`GetFinalPathNameByHandleW`); one made elsewhere is deleted again by its
///   own handle, unless another process keeps it, and the publish fails;
/// - a held folder whose entry is held in turn can no longer be emptied, so never converted (NTFS
///   and ReFS refuse a reparse point on a folder with an entry); an anchor file held without
///   delete sharing does the same for the output folder whilst the file is named by path;
/// - the bytes are written through a handle held without delete or write sharing, so the file
///   cannot be moved or written by another process meanwhile, then read back under a handle that
///   shares no writing until the file is named; it must not have been turned into a link whilst it was
///   empty, and the name taken must then hold that file;
/// - clean-up deletes only what publish made, each by its own handle, never by name.
///
/// Elsewhere (wasm) the folder is only made.
#[cfg(windows)]
struct Folder {
    path: PathBuf,
    /// From the drive root down, each with its final path; the last is the output folder.
    held: Vec<(File, PathBuf)>,
}

/// A file or folder publish made, deleted by its own handle on drop unless kept.
#[cfg(windows)]
struct Made(Option<File>);

#[cfg(windows)]
impl Made {
    fn get(&self) -> Result<&File> {
        self.0.as_ref().ok_or_else(|| failed("the file made was already closed"))
    }

    /// Close the handle and keep what it refers to.
    fn keep(mut self) {
        self.0 = None;
    }

    /// A second handle to the same file (no name is looked up).
    fn reopen(file: &File, access: winx::file::AccessMode, share: winx::file::ShareMode) -> std::io::Result<File> {
        use std::os::windows::io::AsHandle;
        winx::file::reopen_file(file.as_handle(), access, share, winx::file::Flags::FILE_FLAG_OPEN_REPARSE_POINT)
    }
}

#[cfg(windows)]
impl Drop for Made {
    fn drop(&mut self) {
        use fs_at::os::windows::FileExt;
        use winx::file::{AccessMode, ShareMode};
        if let Some(file) = self.0.take() {
            let all = ShareMode::FILE_SHARE_READ | ShareMode::FILE_SHARE_WRITE | ShareMode::FILE_SHARE_DELETE;
            // Directly when the handle has DELETE access (a folder made), else through a second
            // handle to the same file that has it.
            if let Err((file, _)) = file.delete_by_handle()
                && let Ok(deleting) = Self::reopen(&file, AccessMode::DELETE, all)
            {
                let _ = deleting.delete_by_handle();
            }
        }
    }
}

#[cfg(windows)]
impl Folder {
    const SHARE_READ_WRITE: u32 = 0x1 | 0x2;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const READ_ATTRIBUTES: u32 = 0x80;

    /// `path` opened as itself, by path, without `FILE_SHARE_DELETE`. A folder another batch has
    /// just made is open with delete access until that batch has checked it, so a sharing
    /// violation is tried again for about a second.
    fn hold_path(path: &Path) -> std::io::Result<File> {
        use std::os::windows::fs::OpenOptionsExt;
        const ERROR_SHARING_VIOLATION: i32 = 32;
        let mut tries = 0;
        loop {
            match std::fs::OpenOptions::new()
                .read(true)
                .share_mode(Self::SHARE_READ_WRITE)
                .custom_flags(Self::BACKUP_SEMANTICS | Self::OPEN_REPARSE_POINT)
                .open(path)
            {
                Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) && tries < 200 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                held => return held,
            }
        }
    }

    fn refused(e: std::io::Error) -> crate::ToolError {
        // `ERROR_DIRECTORY`, or `ERROR_CANT_RESOLVE_FILENAME`: a link met relative to a held
        // folder, or a held folder turned into one.
        const ERROR_DIRECTORY: i32 = 267;
        const ERROR_CANT_RESOLVE_FILENAME: i32 = 1921;
        match e.raw_os_error() {
            Some(ERROR_DIRECTORY | ERROR_CANT_RESOLVE_FILENAME) => failed(LINKED_FOLDER),
            _ => failed(e),
        }
    }

    /// Where `file` is now, by its own handle, which must be an entry of the held folder whose
    /// final path is `parent`.
    fn placed_in(file: &File, parent: &Path) -> Result<PathBuf> {
        let at = winx::file::get_file_path(file).map_err(failed)?;
        if at.file_name().is_some() && at.parent() == Some(parent) { Ok(at) } else { Err(failed(LINKED_FOLDER)) }
    }

    fn leaf(&self) -> Result<&(File, PathBuf)> {
        self.held.last().ok_or_else(|| failed("output folder is not absolute"))
    }

    fn open_checked(dir: &Path) -> Result<Self> {
        use std::path::Component;
        let mut folder = Self { path: PathBuf::new(), held: Vec::new() };
        for component in dir.components() {
            match component {
                Component::Prefix(_) => folder.path.push(component),
                Component::RootDir => {
                    folder.path.push(component);
                    let root = Self::hold_path(&folder.path).map_err(failed)?;
                    if !root.metadata().map_err(failed)?.is_dir() {
                        return Err(failed(LINKED_FOLDER));
                    }
                    let at = winx::file::get_file_path(&root).map_err(failed)?;
                    folder.held.push((root, at));
                }
                Component::Normal(name) => folder.enter_checked(name)?,
                Component::CurDir | Component::ParentDir => return Err(failed(LINKED_FOLDER)),
            }
        }
        if folder.held.len() < 2 {
            return Err(failed("output folder is not absolute"));
        }
        Ok(folder)
    }

    /// Hold the folder `name` in the current one, making it there if it is missing.
    fn enter_checked(&mut self, name: &std::ffi::OsStr) -> Result<()> {
        let (parent, parent_at) = self.leaf()?;
        let path = self.path.join(name);
        let pinned = match Self::hold_path(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                match fs_at::OpenOptions::default().mkdir_at(parent, name) {
                    Ok(made) => {
                        // Made through a parent turned into a relative symbolic link, it is
                        // elsewhere: `made` deletes it again.
                        let made = Made(Some(made));
                        Self::placed_in(made.get()?, parent_at)?;
                        made.keep();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(Self::refused(e)),
                }
                Self::hold_path(&path)
            }
            held => held,
        }
        .map_err(failed)?;
        // Not a directory, or a name surrogate (symbolic link, junction or mount point); or the
        // path no longer leads to an entry of the held parent.
        if !pinned.metadata().map_err(failed)?.is_dir() {
            return Err(failed(LINKED_FOLDER));
        }
        let at = Self::placed_in(&pinned, parent_at)?;
        self.held.push((pinned, at));
        self.path = path;
        Ok(())
    }

    /// The current user's SID ([`pdfcraft_platform::owner_only::current_user_sid`], which starts
    /// `whoami`) as the words of a binary SID, read once per process.
    fn current_user() -> Result<&'static [u32]> {
        static SID: std::sync::Mutex<Option<&'static [u32]>> = std::sync::Mutex::new(None);
        cached_user_sid(&SID, pdfcraft_platform::owner_only::current_user_sid)
    }

    /// Permissions for a file the batch makes: owned by `owner`, the account that ran the batch,
    /// with a DACL, protected from inheritance, whose one entry gives the file's owner (OWNER
    /// RIGHTS, S-1-3-4) full access. Without the owner an elevated run's file can be owned by the
    /// Administrators group, which the same account's unelevated processes hold deny-only, so they
    /// could not open it. A process that made the output folder owns it, and permissions inherited
    /// from it would let that process read and change the output; Unix makes outputs mode 0600 for
    /// the same reason.
    ///
    /// Only `SE_DACL_PRESENT | SE_DACL_PROTECTED` is set, not `SE_SACL_PROTECTED`: `NtCreateFile`
    /// fails with `ERROR_PRIVILEGE_NOT_HELD` (1314) when `SE_SACL_PROTECTED` is set without
    /// `SeSecurityPrivilege`, which ordinary unelevated tokens lack. An inheritable mandatory
    /// integrity label on the output folder therefore still propagates onto created files (for
    /// example, a High mandatory label with default `NO_WRITE_UP` blocks medium-integrity writes
    /// from the same user, though not reads unless `NO_READ_UP` is also set), depending on the
    /// excluded output folder's SACL.
    fn owner_only(owner: &'static [u32]) -> fs_at::os::windows::SECURITY_DESCRIPTOR {
        // An ACL holding one ACCESS_ALLOWED_ACE, as the little-endian words Windows reads; the
        // kernel copies it when the file is made and never writes to it.
        static OWNER_ONLY: [u32; 7] = [
            u32::from_le_bytes([2, 0, 28, 0]), // ACL_REVISION; the ACL is 28 bytes
            1,                                 // 1 entry
            u32::from_le_bytes([0, 0, 20, 0]), // ACCESS_ALLOWED_ACE_TYPE, no flags; the entry is 20 bytes
            0x001F_01FF,                       // FILE_ALL_ACCESS
            u32::from_le_bytes([1, 1, 0, 0]),  // SID revision 1, 1 sub-authority; authority 0, 0,
            u32::from_le_bytes([0, 0, 0, 3]),  // 0, 0, 0, 3 (SECURITY_CREATOR_SID_AUTHORITY)
            4,                                 // SECURITY_CREATOR_OWNER_RIGHTS_RID
        ];
        const SE_DACL_PRESENT: u16 = 0x0004;
        const SE_DACL_PROTECTED: u16 = 0x1000;
        fs_at::os::windows::SECURITY_DESCRIPTOR {
            Revision: 1,
            Sbz1: 0,
            Control: SE_DACL_PRESENT | SE_DACL_PROTECTED,
            // The kernel only reads the SID, which lives for the whole program.
            Owner: owner.as_ptr().cast_mut().cast(),
            Group: std::ptr::null_mut(),
            Sacl: std::ptr::null_mut(),
            Dacl: OWNER_ONLY.as_ptr().cast_mut().cast(),
        }
    }

    /// A new, empty file with a free temporary name, made relative to the output folder; the
    /// handle reads attributes only and shares everything, so it pins nothing.
    fn make_temporary(&self) -> Result<Made> {
        use fs_at::os::windows::OpenOptionsExt;
        use std::hash::BuildHasher;
        let (leaf, _) = self.leaf()?;
        let descriptor = Self::owner_only(Self::current_user()?);
        for _ in 0..64 {
            let name = format!(".tmp{:016x}", std::collections::hash_map::RandomState::new().hash_one(0u8));
            let mut options = fs_at::OpenOptions::default();
            options.create_new(true).desired_access(Self::READ_ATTRIBUTES).security_descriptor(descriptor);
            match options.open_at(leaf, &name) {
                Ok(file) => return Ok(Made(Some(file))),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(Self::refused(e)),
            }
        }
        Err(failed("no free temporary name in the output folder"))
    }

    /// `made` held without delete or write sharing, once it is shown to be in the output folder.
    /// Fails if another process already has it open for writing.
    fn pin(&self, made: &Made, access: winx::file::AccessMode) -> Result<File> {
        let (_, leaf_at) = self.leaf()?;
        let pinned = Made::reopen(made.get()?, access, winx::file::ShareMode::FILE_SHARE_READ).map_err(failed)?;
        Self::placed_in(&pinned, leaf_at)?;
        Ok(pinned)
    }

    /// Write `bytes` to a temporary file in the folder, then give it the first free name.
    fn publish(&self, bytes: &[u8], names: impl Iterator<Item = std::ffi::OsString>) -> Result<std::ffi::OsString> {
        // An empty file can be turned into a link at any time; one with data cannot.
        if bytes.is_empty() {
            return Err(failed("the output is empty, and an empty file could be turned into a link; nothing was written"));
        }
        // The anchor: whilst it is held the output folder has an entry nobody else can remove.
        let anchor = self.make_temporary()?;
        let anchor_pin = self.pin(&anchor, winx::file::AccessMode::GENERIC_READ)?;
        let named = self.make_temporary().and_then(|temp| self.write_named(temp, bytes, names));
        drop(anchor_pin);
        named
    }

    /// Write `bytes` through a pin of `temp`, then name it.
    fn write_named(&self, temp: Made, bytes: &[u8], names: impl Iterator<Item = std::ffi::OsString>) -> Result<std::ffi::OsString> {
        let mut file = self.pin(&temp, winx::file::AccessMode::GENERIC_READ | winx::file::AccessMode::GENERIC_WRITE)?;
        file.write_all(bytes).map_err(failed)?;
        file.sync_all().map_err(failed)?;
        drop(file);
        // The rename needs delete sharing, so a second handle that still shares no writing holds
        // the file until it is named; a writer that got in between makes this fail.
        let mut held = Made::reopen(
            temp.get()?,
            winx::file::AccessMode::GENERIC_READ,
            winx::file::ShareMode::FILE_SHARE_READ | winx::file::ShareMode::FILE_SHARE_DELETE,
        )
        .map_err(failed)?;
        Self::holds_exactly(&mut held, bytes)?;
        let named = self.take_name(temp, names);
        drop(held);
        named
    }

    /// `held`, at its start, is a plain file holding exactly `bytes`.
    fn holds_exactly(held: &mut File, bytes: &[u8]) -> Result<()> {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        // Whilst it was empty another process could turn it into a link, which the pin opened as
        // itself: the bytes went into the link and its name would read as the target. Once it
        // has data, no symbolic link can be set on it.
        if held.metadata().map_err(failed)?.file_attributes() & REPARSE_POINT != 0 {
            return Err(failed("the file was turned into a link whilst it was written; nothing was kept"));
        }
        let mut written = Vec::with_capacity(bytes.len());
        held.read_to_end(&mut written).map_err(failed)?;
        if written != bytes {
            return Err(failed("the file was changed whilst it was written; nothing was kept"));
        }
        Ok(())
    }

    /// Give `temp` the first free name, then check by its handle that the name holds it.
    fn take_name(&self, temp: Made, names: impl Iterator<Item = std::ffi::OsString>) -> Result<std::ffi::OsString> {
        let (_, leaf_at) = self.leaf()?;
        let at = Self::placed_in(temp.get()?, leaf_at)?;
        let from = self.path.join(at.file_name().ok_or_else(|| failed(LINKED_FOLDER))?);
        for name in names {
            let candidate = self.path.join(&name);
            // `MoveFileExW` without replacing, by path: every folder on it is held and has an
            // entry, so none can be a link. The name is never removed by `tempfile`.
            let path = tempfile::TempPath::try_from_path(&from).map_err(failed)?;
            match path.persist_noclobber(&candidate) {
                Ok(()) => {
                    if winx::file::get_file_path(temp.get()?).is_ok_and(|now| now == leaf_at.join(&name)) {
                        temp.keep();
                        return Ok(name);
                    }
                    // Another file was put at the temporary name and took the name; it is left
                    // alone, and `temp` deletes ours wherever it went.
                    return Err(failed("the file was replaced whilst it was being named; nothing was kept"));
                }
                Err(e) => {
                    let _ = e.path.keep();
                    if e.error.kind() != std::io::ErrorKind::AlreadyExists && candidate.symlink_metadata().is_err() {
                        return Err(failed(e.error));
                    }
                }
            }
        }
        Err(failed("all 10000 output names are occupied"))
    }
}

#[cfg(not(any(unix, windows)))]
struct Folder {
    path: PathBuf,
}

#[cfg(not(any(unix, windows)))]
impl Folder {
    fn open_checked(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).map_err(failed)?;
        Ok(Self { path: dir.to_path_buf() })
    }

    fn publish(&self, bytes: &[u8], names: impl Iterator<Item = std::ffi::OsString>) -> Result<std::ffi::OsString> {
        let mut temp = tempfile::NamedTempFile::new_in(&self.path).map_err(failed)?;
        temp.write_all(bytes).map_err(failed)?;
        temp.as_file().sync_all().map_err(failed)?;
        for name in names {
            let candidate = self.path.join(&name);
            match temp.persist_noclobber(&candidate) {
                Ok(_) => return Ok(name),
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists || candidate.symlink_metadata().is_ok() => temp = e.file,
                Err(e) => return Err(failed(e.error)),
            }
        }
        Err(failed("all 10000 output names are occupied"))
    }
}

/// Reads and caches the current user's SID words at most once per `slot`, holding `slot`'s lock
/// across `lookup` so concurrent first callers wait instead of starting several `whoami`
/// processes. Failures are not cached.
#[cfg(any(windows, test))]
fn cached_user_sid(slot: &std::sync::Mutex<Option<&'static [u32]>>, lookup: impl FnOnce() -> std::io::Result<String>) -> Result<&'static [u32]> {
    let mut cached = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(sid) = *cached {
        return Ok(sid);
    }
    let text = lookup().map_err(failed)?;
    let sid = sid_words(&text).ok_or_else(|| failed(format!("the current user's SID {text} can't be read")))?;
    let sid: &'static [u32] = Box::leak(sid.into_boxed_slice());
    *cached = Some(sid);
    Ok(sid)
}

/// `S-1-<authority>-<sub-authority>…` as the little-endian words Windows reads a binary SID
/// from: revision 1 and the number of sub-authorities, the 48-bit authority big-endian, then
/// each sub-authority. `None` for anything that is not a SID with 1 to 15 sub-authorities.
#[cfg(any(windows, test))]
fn sid_words(text: &str) -> Option<Vec<u32>> {
    let mut parts = text.strip_prefix("S-1-")?.split('-');
    let [_, _, a0, a1, a2, a3, a4, a5] = parts.next()?.parse::<u64>().ok().filter(|a| *a < 1 << 48)?.to_be_bytes();
    let subs = parts.map(|part| part.parse::<u32>().ok()).collect::<Option<Vec<_>>>()?;
    let count = u8::try_from(subs.len()).ok().filter(|n| (1..=15).contains(n))?;
    let mut words = vec![u32::from_le_bytes([1, count, a0, a1]), u32::from_le_bytes([a2, a3, a4, a5])];
    words.extend(subs);
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_limits_fail_before_reading_another_entry() {
        let mut discovery = Discovery { files: BTreeMap::new(), skipped: Vec::new(), seen: HashSet::new(), visited: MAX_ENTRIES };
        assert!(discovery.walk(Path::new("absent"), Path::new(""), Path::new("output"), true, 0).unwrap_err().to_string().contains("10000"));
        discovery.visited = 0;
        assert!(discovery.walk(Path::new("absent"), Path::new(""), Path::new("output"), true, MAX_DEPTH + 1).unwrap_err().to_string().contains("64"));
    }

    /// A link `at` to the folder `target`: a symlink on Unix, a junction on Windows (which needs
    /// no privilege).
    fn link_dir(at: &Path, target: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, at).unwrap();
        #[cfg(windows)]
        {
            // Rebuilt from components so every separator is `\` (cmd reads `/x` as a switch).
            let (link, target): (PathBuf, PathBuf) = (at.components().collect(), target.components().collect());
            let status = std::process::Command::new("cmd").arg("/C").arg("mklink").arg("/J").arg(link).arg(target).output().unwrap();
            assert!(status.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&status.stderr));
        }
    }

    /// The canonical temporary folder, as callers pass it, and a folder `outside` in it, named
    /// as created (mklink takes it in that form).
    fn sandbox() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let base = dir.path().canonicalize().unwrap();
        (dir, base, outside)
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn publish_refuses_an_output_folder_swapped_for_a_link() {
        // The caller checked `base/out`; it was then replaced by a link out of the root.
        let (_dir, base, outside) = sandbox();
        link_dir(&base.join("out"), &outside);
        let error = publish(&base.join("out/a.pdf"), b"%PDF-1.7").unwrap_err().to_string();
        assert!(error.contains("link"), "{error}");
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "nothing is written through the link");
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn publish_refuses_a_link_above_the_output_folder() {
        let (_dir, base, outside) = sandbox();
        link_dir(&base.join("up"), &outside);
        let error = publish(&base.join("up/new/sub/a.pdf"), b"%PDF-1.7").unwrap_err().to_string();
        assert!(error.contains("link"), "{error}");
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "no folder is made through the link");
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn a_link_planted_at_the_output_name_is_not_followed() {
        let (_dir, base, outside) = sandbox();
        std::fs::create_dir(base.join("out")).unwrap();
        link_dir(&base.join("out/a.pdf"), &outside);
        assert_eq!(publish(&base.join("out/a.pdf"), b"%PDF-1.7").unwrap(), base.join("out/a (2).pdf"));
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "nothing is written through the link");
    }

    #[test]
    fn publish_makes_missing_folders_and_never_replaces_a_file() {
        let (_dir, base, _) = sandbox();
        let target = base.join("out/x/a.pdf");
        assert_eq!(publish(&target, b"first").unwrap(), target);
        assert_eq!(publish(&target, b"second").unwrap(), base.join("out/x/a (2).pdf"));
        assert_eq!(std::fs::read(&target).unwrap(), b"first");
        assert_eq!(std::fs::read(base.join("out/x/a (2).pdf")).unwrap(), b"second");
        assert_eq!(std::fs::read_dir(base.join("out/x")).unwrap().count(), 2, "no temporary file is left");
    }

    /// Only the account that ran the batch can read or change an output, whoever made its folder,
    /// elevated or not: on Windows the account owns the file and the one entry is for its owner.
    #[cfg(any(unix, windows))]
    #[test]
    fn an_output_is_open_to_its_owner_only() {
        let (_dir, base, _) = sandbox();
        let out = publish(&base.join("out/a.pdf"), b"%PDF-1.7").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&out).unwrap().permissions().mode() & 0o777, 0o600);
        }
        #[cfg(windows)]
        {
            // The DACL is protected from inheritance, with one entry giving the owner (OW, OWNER
            // RIGHTS) full access. On the hosted runner the default owner is already the user, so
            // this checks the SID's encoding and that Windows accepts it as owner, not the
            // Administrators-owned case.
            let (owner, sddl, shown) = owner_and_sddl(&out);
            let me = pdfcraft_platform::owner_only::current_user_sid().unwrap();
            assert_eq!(owner, me, "{shown}");
            assert_eq!(sddl.split_once("D:").map(|(_, dacl)| dacl), Some("P(A;;FA;;;OW)"), "{shown}");
        }
    }

    /// The Administrators group, S-1-5-32-544, as the words of a binary SID.
    static ADMINISTRATORS: [u32; 4] = [0x0201, 0x0500_0000, 32, 544];

    /// The owner of `path` as a full SID (SDDL writes some accounts by alias, the built-in
    /// Administrator as LA), its security descriptor as SDDL, which no locale changes, and all
    /// PowerShell printed, for failure messages.
    #[cfg(windows)]
    fn owner_and_sddl(path: &Path) -> (String, String, String) {
        const SCRIPT: &str = "$a = Get-Acl -LiteralPath $env:PDFCRAFT_TEST_OUT; $a.GetOwner([Security.Principal.SecurityIdentifier]).Value; $a.Sddl";
        let got = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
            .env("PDFCRAFT_TEST_OUT", path)
            .output()
            .unwrap();
        let (stdout, stderr) = (String::from_utf8_lossy(&got.stdout), String::from_utf8_lossy(&got.stderr));
        let mut lines = stdout.lines().map(|line| line.trim().to_owned());
        let (owner, sddl) = (lines.next().unwrap_or_default(), lines.next().unwrap_or_default());
        (owner, sddl, format!("{stdout}{stderr}"))
    }

    /// A file the batch makes takes its owner from the descriptor `owner_only` builds, not from
    /// the token's default owner. Given the Administrators group, which the hosted runner's
    /// elevated token may assign as owner but whose default owner is the user, the file is owned
    /// by the group. A token that can't assign the group (an unelevated one holds it deny-only)
    /// refuses the create with ERROR_INVALID_OWNER, and the test is skipped, except on GitHub
    /// Actions, whose runner must run it: a passing test prints nothing, so a skip there would look
    /// like a pass.
    #[cfg(windows)]
    #[test]
    fn a_file_is_owned_by_the_owner_its_descriptor_names() {
        use fs_at::os::windows::OpenOptionsExt;
        const ERROR_INVALID_OWNER: i32 = 1307;
        let (_dir, base, _) = sandbox();
        let folder = Folder::hold_path(&base).unwrap();
        let mut options = fs_at::OpenOptions::default();
        options.create_new(true).desired_access(Folder::READ_ATTRIBUTES).security_descriptor(Folder::owner_only(&ADMINISTRATORS));
        match options.open_at(&folder, "a.pdf") {
            Err(e) if e.raw_os_error() == Some(ERROR_INVALID_OWNER) && std::env::var_os("GITHUB_ACTIONS").is_none() => {
                eprintln!("skipped: this token can't assign the Administrators group as owner");
            }
            made => {
                drop(made.unwrap());
                let (owner, _, shown) = owner_and_sddl(&base.join("a.pdf"));
                assert_eq!(owner, "S-1-5-32-544", "{shown}");
            }
        }
    }

    #[test]
    fn a_sid_is_read_into_the_words_windows_reads() {
        assert_eq!(sid_words("S-1-5-32-544").as_deref(), Some(&ADMINISTRATORS[..]));
        let sixteen = format!("S-1-5{}", "-1".repeat(16));
        for refused in ["S-1-5", sixteen.as_str(), "S-1-281474976710656-1"] {
            assert_eq!(sid_words(refused), None, "{refused}");
        }
    }

    /// The mandatory integrity label on `path` in SDDL form (`S:…`), read without requiring
    /// `SeSecurityPrivilege` (`LABEL_SECURITY_INFORMATION`).
    #[cfg(windows)]
    fn label_sddl(path: &Path) -> String {
        const SCRIPT: &str = r#"
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class LabelSddl {
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode)]
    static extern uint GetNamedSecurityInfoW(string name, int objType, uint info, out IntPtr o, out IntPtr g, out IntPtr d, out IntPtr s, out IntPtr sd);
    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool ConvertSecurityDescriptorToStringSecurityDescriptorW(IntPtr sd, uint rev, uint info, out IntPtr str, out uint len);
    [DllImport("kernel32.dll")]
    static extern IntPtr LocalFree(IntPtr h);
    public static string Read(string p) {
        IntPtr o, g, d, s, sd;
        uint rc = GetNamedSecurityInfoW(p, 1, 0x10u, out o, out g, out d, out s, out sd);
        if (rc != 0) throw new Exception("GetNamedSecurityInfoW " + rc);
        IntPtr str = IntPtr.Zero; uint len;
        try {
            if (!ConvertSecurityDescriptorToStringSecurityDescriptorW(sd, 1, 0x10u, out str, out len))
                throw new Exception("ConvertSD " + Marshal.GetLastWin32Error());
            return Marshal.PtrToStringUni(str);
        } finally {
            if (str != IntPtr.Zero) LocalFree(str);
            if (sd != IntPtr.Zero) LocalFree(sd);
        }
    }
}
'@
[LabelSddl]::Read($env:PDFCRAFT_TEST_OUT)
"#;
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
            .env("PDFCRAFT_TEST_OUT", path)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    #[cfg(windows)]
    #[test]
    fn an_output_keeps_its_owner_only_dacl_when_its_folder_sets_an_integrity_label() {
        let (_dir, base, _) = sandbox();
        let out = base.join("labeled");
        std::fs::create_dir(&out).unwrap();
        let set = std::process::Command::new("icacls")
            .arg(win(&out).trim_start_matches(r"\\?\"))
            .args(["/setintegritylevel", "(OI)(CI)L"])
            .output()
            .unwrap();
        assert!(set.status.success(), "{}{}", String::from_utf8_lossy(&set.stdout), String::from_utf8_lossy(&set.stderr));
        let file = publish(&out.join("a.pdf"), b"%PDF-1.7").unwrap();
        let (_, sddl, shown) = owner_and_sddl(&file);
        assert_eq!(sddl.split_once("D:").map(|(_, dacl)| dacl), Some("P(A;;FA;;;OW)"), "{shown}");
        let label = label_sddl(&file);
        assert!(label.starts_with("S:") && label.contains("(ML;ID;NW;;;LW)"), "{label}");
        std::fs::OpenOptions::new().read(true).write(true).open(&file).unwrap();
    }

    #[test]
    fn concurrent_first_callers_read_the_current_user_sid_once() {
        use std::sync::{
            Arc, Barrier, Mutex,
            atomic::{AtomicUsize, Ordering},
        };
        let slot: Arc<Mutex<Option<&'static [u32]>>> = Arc::new(Mutex::new(None));
        let calls = Arc::new(AtomicUsize::new(0));
        let start = Arc::new(Barrier::new(4));
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let (slot, calls, start) = (Arc::clone(&slot), Arc::clone(&calls), Arc::clone(&start));
                std::thread::spawn(move || {
                    start.wait();
                    cached_user_sid(&slot, || {
                        calls.fetch_add(1, Ordering::Relaxed);
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        Ok("S-1-5-32-544".to_owned())
                    })
                    .unwrap()
                })
            })
            .collect();
        for worker in workers {
            assert_eq!(worker.join().unwrap(), &ADMINISTRATORS[..]);
        }
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn cached_user_sid_propagates_errors_without_caching_them() {
        let slot = std::sync::Mutex::new(None);
        assert!(cached_user_sid(&slot, || Err(std::io::Error::other("boom"))).is_err());
        let bad = cached_user_sid(&slot, || Ok("bad".to_owned())).unwrap_err().to_string();
        assert!(bad.contains("can't be read"), "{bad}");
        assert_eq!(cached_user_sid(&slot, || Ok("S-1-5-32-544".to_owned())).unwrap(), &ADMINISTRATORS[..]);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_swapped_for_a_link_after_it_was_opened_still_gets_the_file() {
        let (_dir, base, outside) = sandbox();
        let out = base.join("out");
        let folder = Folder::open_checked(&out).unwrap();
        std::fs::rename(&out, base.join("moved")).unwrap();
        link_dir(&out, &outside);
        assert_eq!(folder.publish(b"%PDF-1.7", [std::ffi::OsString::from("a.pdf")].into_iter()).unwrap(), "a.pdf");
        assert_eq!(std::fs::read(base.join("moved/a.pdf")).unwrap(), b"%PDF-1.7");
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd", target_vendor = "apple"))]
    #[test]
    fn publish_needs_only_search_permission_above_the_output_folder() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, base, _) = sandbox();
        let (locked, out) = (base.join("locked"), base.join("locked/out"));
        std::fs::create_dir_all(&out).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o111)).unwrap();
        let result = if std::fs::read_dir(&locked).is_ok() {
            eprintln!("skipping: this user reads the folder anyway (root)");
            None
        } else {
            Some(publish(&out.join("a.pdf"), b"%PDF-1.7"))
        };
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        if let Some(result) = result {
            // macOS 12 and earlier (Darwin 21 and earlier) ignore `O_EXEC` and open for reading, so
            // there the folder is refused with the message that says so.
            #[cfg(target_vendor = "apple")]
            {
                let release = std::process::Command::new("uname").arg("-r").output().unwrap().stdout;
                let darwin = String::from_utf8_lossy(&release).split('.').next().and_then(|major| major.trim().parse::<u32>().ok()).unwrap();
                if darwin < 22 {
                    assert!(result.unwrap_err().to_string().contains("macOS 12 and earlier"));
                    return;
                }
            }
            assert_eq!(result.unwrap(), out.join("a.pdf"));
        }
    }

    #[cfg(windows)]
    #[test]
    fn an_open_output_folder_and_its_parents_cannot_be_moved() {
        let (_dir, base, _) = sandbox();
        let out = base.join("parent/out");
        let folder = Folder::open_checked(&out).unwrap();
        assert!(std::fs::rename(&out, base.join("moved")).is_err(), "the folder is held");
        assert!(std::fs::rename(base.join("parent"), base.join("moved")).is_err(), "its parent is held");
        drop(folder);
        std::fs::rename(&out, base.join("moved")).unwrap();
    }

    /// `path` with every separator `\`, as Windows tools take it.
    #[cfg(windows)]
    fn win(path: &Path) -> String {
        path.components().collect::<PathBuf>().to_string_lossy().into_owned()
    }

    /// Sets a mount-point reparse point on the existing folder `dir`, pointing at `target` (a
    /// folder, which makes a junction, or `Volume{...}\`, which mounts a volume there), as another
    /// process could whilst publish holds it: no rename and no delete, only `FSCTL_SET_REPARSE_POINT`
    /// through a handle opened for `access` (`FILE_WRITE_ATTRIBUTES` is not subject to sharing).
    /// Returns what the script said: `ok`, or the Windows error.
    #[cfg(windows)]
    fn convert_in_place(dir: &Path, target: &str, access: u32) -> String {
        reparse_in_place(dir, target, access, false)
    }

    /// Sets a relative directory symbolic link (`SYMLINK_FLAG_RELATIVE`, `target` such as
    /// `..\outside`) on the existing folder `dir` in place, as [`convert_in_place`] does a junction.
    /// `None`, with a message, when this user may not make symbolic links.
    #[cfg(windows)]
    fn relative_symlink_in_place(dir: &Path, target: &str) -> Option<()> {
        match reparse_in_place(dir, target, FILE_WRITE_ATTRIBUTES, true).as_str() {
            "ok" => Some(()),
            // ERROR_PRIVILEGE_NOT_HELD: no SeCreateSymbolicLinkPrivilege and no Developer Mode.
            "fsctl failed 1314" => {
                eprintln!("skipping: this user cannot make symbolic links");
                None
            }
            said => panic!("{said}"),
        }
    }

    #[cfg(windows)]
    fn reparse_in_place(dir: &Path, target: &str, access: u32, relative_symlink: bool) -> String {
        const SCRIPT: &str = r#"param([string]$Dir, [string]$Target, [uint32]$Access, [string]$Kind)
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;
public static class InPlaceJunction {
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern SafeFileHandle CreateFileW(string name, uint access, uint share, IntPtr sa, uint disposition, uint flags, IntPtr template);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool DeviceIoControl(SafeFileHandle h, uint code, byte[] inBuf, int inLen, IntPtr outBuf, int outLen, out int returned, IntPtr overlapped);
    public static string Make(string dir, string target, uint access, string kind) {
        SafeFileHandle h = CreateFileW(dir, access, 7, IntPtr.Zero, 3, 0x02000000 | 0x00200000, IntPtr.Zero);
        if (h.IsInvalid) return "open failed " + Marshal.GetLastWin32Error();
        byte[] buf;
        if (kind == "symrel") {
            // IO_REPARSE_TAG_SYMLINK: a 20-byte header (with Flags), then the names.
            byte[] name = Encoding.Unicode.GetBytes(target);
            buf = new byte[20 + 2 * name.Length];
            BitConverter.GetBytes(0xA000000Cu).CopyTo(buf, 0);
            BitConverter.GetBytes((ushort)(12 + 2 * name.Length)).CopyTo(buf, 4);
            BitConverter.GetBytes((ushort)name.Length).CopyTo(buf, 10);
            BitConverter.GetBytes((ushort)name.Length).CopyTo(buf, 12);
            BitConverter.GetBytes((ushort)name.Length).CopyTo(buf, 14);
            BitConverter.GetBytes(1u).CopyTo(buf, 16);
            name.CopyTo(buf, 20);
            name.CopyTo(buf, 20 + name.Length);
        } else {
            byte[] sub = Encoding.Unicode.GetBytes("\\??\\" + target);
            int pathLen = sub.Length + 4;
            buf = new byte[16 + pathLen];
            BitConverter.GetBytes(0xA0000003u).CopyTo(buf, 0);
            BitConverter.GetBytes((ushort)(8 + pathLen)).CopyTo(buf, 4);
            BitConverter.GetBytes((ushort)sub.Length).CopyTo(buf, 10);
            BitConverter.GetBytes((ushort)(sub.Length + 2)).CopyTo(buf, 12);
            sub.CopyTo(buf, 16);
        }
        int r;
        bool ok = DeviceIoControl(h, 0x000900A4, buf, buf.Length, IntPtr.Zero, 0, out r, IntPtr.Zero);
        int err = Marshal.GetLastWin32Error();
        h.Close();
        return ok ? "ok" : "fsctl failed " + err;
    }
}
'@
[InPlaceJunction]::Make($Dir, $Target, $Access, $Kind)
"#;
        // pwsh refuses a `\\?\` script path, which the canonical sandbox has.
        let script = PathBuf::from(win(&dir.with_file_name("in-place-junction.ps1")).trim_start_matches(r"\\?\"));
        std::fs::write(&script, SCRIPT).unwrap();
        let out = std::process::Command::new("pwsh")
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(&script)
            .arg(win(dir))
            .arg(target)
            .arg(access.to_string())
            .arg(if relative_symlink { "symrel" } else { "junction" })
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if said.is_empty() { String::from_utf8_lossy(&out.stderr).trim().to_string() } else { said }
    }

    #[cfg(windows)]
    const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
    #[cfg(windows)]
    const GENERIC_WRITE: u32 = 0x4000_0000;

    #[cfg(windows)]
    fn names(dir: &Path) -> Vec<std::ffi::OsString> {
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name()).collect()
    }

    #[cfg(windows)]
    fn a_held_empty_folder_turned_into_a_junction_gets_nothing(access: u32) {
        let (_dir, base, outside) = sandbox();
        let out = base.join("out");
        let folder = Folder::open_checked(&out).unwrap();
        assert_eq!(convert_in_place(&out, &win(&outside), access), "ok");
        let error = folder.publish(b"%PDF-1.7", [std::ffi::OsString::from("a.pdf")].into_iter()).unwrap_err().to_string();
        assert!(error.contains("link"), "{error}");
        assert!(names(&outside).is_empty(), "written outside the checked folder: {:?}", names(&outside));
    }

    #[cfg(windows)]
    #[test]
    fn a_held_empty_folder_turned_into_a_junction_in_place_gets_nothing_written_through_it() {
        a_held_empty_folder_turned_into_a_junction_gets_nothing(FILE_WRITE_ATTRIBUTES);
    }

    #[cfg(windows)]
    #[test]
    fn a_held_empty_folder_turned_into_a_junction_by_a_writer_gets_nothing_written_through_it() {
        a_held_empty_folder_turned_into_a_junction_gets_nothing(GENERIC_WRITE);
    }

    /// The design rests on this: NTFS refuses a reparse point on a folder that has an entry.
    #[cfg(windows)]
    #[test]
    fn a_folder_with_an_entry_cannot_be_turned_into_a_junction() {
        let (_dir, base, outside) = sandbox();
        let out = base.join("out");
        std::fs::create_dir(&out).unwrap();
        std::fs::write(out.join("entry"), b"").unwrap();
        assert_eq!(convert_in_place(&out, &win(&outside), FILE_WRITE_ATTRIBUTES), "fsctl failed 145");
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_just_made_and_turned_into_a_junction_gets_no_folder_made_through_it() {
        let (_dir, base, outside) = sandbox();
        let made = base.join("new");
        let mut folder = Folder::open_checked(&made).unwrap();
        assert_eq!(convert_in_place(&made, &win(&outside), FILE_WRITE_ATTRIBUTES), "ok");
        let error = folder.enter_checked("sub".as_ref()).unwrap_err().to_string();
        assert!(error.contains("link"), "{error}");
        assert!(names(&outside).is_empty(), "made outside the checked folder: {:?}", names(&outside));
    }

    /// The only entry of a held folder is moved out, the emptied folder is turned into a junction
    /// to where the entry went, and the walk goes on by path: the path now leads outside.
    #[cfg(windows)]
    #[test]
    fn an_entry_moved_out_of_a_held_folder_turned_into_a_junction_is_refused() {
        let (_dir, base, outside) = sandbox();
        let out = base.join("out");
        std::fs::create_dir_all(out.join("inner")).unwrap();
        let mut folder = Folder::open_checked(&out).unwrap();
        std::fs::rename(out.join("inner"), outside.join("inner")).unwrap();
        assert_eq!(convert_in_place(&out, &win(&outside), FILE_WRITE_ATTRIBUTES), "ok");
        let error = folder.enter_checked("inner".as_ref()).unwrap_err().to_string();
        assert!(error.contains("link"), "{error}");
        assert!(names(&outside.join("inner")).is_empty());
    }

    /// Moves each temporary file of `out` that another process can move into `to`, and puts a
    /// file of its own at that name.
    #[cfg(windows)]
    fn swap_temporaries(out: &Path, to: &Path) {
        for name in names(out) {
            if std::fs::rename(out.join(&name), to.join(&name)).is_ok() {
                std::fs::write(out.join(&name), b"theirs").unwrap();
            }
        }
    }

    /// Another process moves the temporary file away and puts its own file at the temporary name
    /// just before it is named: the rename then gives the other file the output name. The publish
    /// fails, leaves that file alone and removes only the file it made.
    #[cfg(windows)]
    #[test]
    fn a_temporary_file_swapped_before_it_is_named_is_not_published() {
        let (_dir, base, outside) = sandbox();
        let out = base.join("out");
        let folder = Folder::open_checked(&out).unwrap();
        let taken = std::iter::once(()).map(|()| {
            swap_temporaries(&out, &outside);
            std::ffi::OsString::from("a.pdf")
        });
        let error = folder.publish(b"ours", taken).unwrap_err().to_string();
        assert!(error.contains("replaced"), "{error}");
        assert_eq!(std::fs::read(out.join("a.pdf")).unwrap(), b"theirs", "the other file is not removed");
        assert!(names(&outside).is_empty(), "the file made is not kept: {:?}", names(&outside));
    }

    /// A failed publish removes only what it made: a file another process put at a temporary name
    /// survives, and the folder is left holding only that file.
    #[cfg(windows)]
    #[test]
    fn a_file_put_at_a_temporary_name_survives_a_failed_publish() {
        let (_dir, base, outside) = sandbox();
        let out = base.join("out");
        let folder = Folder::open_checked(&out).unwrap();
        let taken = std::iter::once(()).filter_map(|()| {
            swap_temporaries(&out, &outside);
            None::<std::ffi::OsString>
        });
        let error = folder.publish(b"ours", taken).unwrap_err().to_string();
        assert!(error.contains("occupied"), "{error}");
        let left: Vec<Vec<u8>> = names(&out).iter().map(|name| std::fs::read(out.join(name)).unwrap()).collect();
        assert_eq!(left, [b"theirs".to_vec()]);
        assert!(names(&outside).is_empty(), "the file made is not kept: {:?}", names(&outside));
    }

    /// Whilst the file is named, another process moves out every entry of the output folder it
    /// can: the anchor stays, so the folder cannot be turned into a link.
    #[cfg(windows)]
    #[test]
    fn the_output_folder_keeps_an_entry_whilst_the_file_is_named() {
        let (_dir, base, outside) = sandbox();
        let out = base.join("out");
        let folder = Folder::open_checked(&out).unwrap();
        let said = std::cell::RefCell::new(String::new());
        let taken = std::iter::once(()).map(|()| {
            for name in names(&out) {
                let _ = std::fs::rename(out.join(&name), outside.join(&name));
            }
            *said.borrow_mut() = convert_in_place(&out, &win(&outside), FILE_WRITE_ATTRIBUTES);
            std::ffi::OsString::from("a.pdf")
        });
        let _ = folder.publish(b"%PDF-1.7", taken);
        assert_eq!(said.into_inner(), "fsctl failed 145");
    }

    /// A file made in the output folder is moved out before it is pinned: the pin reports where
    /// the file now is, so it is refused, and the file is then deleted by its handle.
    #[cfg(windows)]
    #[test]
    fn a_file_moved_out_before_it_is_pinned_is_refused_and_deleted() {
        let (_dir, base, outside) = sandbox();
        let out = base.join("out");
        let folder = Folder::open_checked(&out).unwrap();
        let made = folder.make_temporary().unwrap();
        let [name] = names(&out).try_into().unwrap();
        std::fs::rename(out.join(&name), outside.join(&name)).unwrap();
        let error = folder.pin(&made, winx::file::AccessMode::GENERIC_READ).unwrap_err().to_string();
        assert!(error.contains("link"), "{error}");
        drop(made);
        assert!(names(&outside).is_empty(), "{:?}", names(&outside));
    }

    /// The empty temporary file is turned into a relative symbolic link to another file before it
    /// is pinned and written: the output name would read as that file, so the publish fails.
    #[cfg(windows)]
    #[test]
    fn a_temporary_file_turned_into_a_link_before_it_is_written_is_not_published() {
        let (_dir, base, outside) = sandbox();
        std::fs::write(outside.join("x"), b"victim").unwrap();
        let out = base.join("out");
        let folder = Folder::open_checked(&out).unwrap();
        let anchor = folder.make_temporary().unwrap();
        let _pin = folder.pin(&anchor, winx::file::AccessMode::GENERIC_READ).unwrap();
        let before = names(&out);
        let temp = folder.make_temporary().unwrap();
        let [name] = names(&out).into_iter().filter(|n| !before.contains(n)).collect::<Vec<_>>().try_into().unwrap();
        if relative_symlink_in_place(&out.join(name), r"..\outside\x").is_none() {
            return;
        }
        let error = folder.write_named(temp, b"ours", [std::ffi::OsString::from("a.pdf")].into_iter()).unwrap_err().to_string();
        assert!(error.contains("link"), "{error}");
        assert!(std::fs::symlink_metadata(out.join("a.pdf")).is_err(), "no output name was taken");
        assert_eq!(std::fs::read(outside.join("x")).unwrap(), b"victim");
    }

    /// Another process holds the temporary file open for writing before it is pinned: it could
    /// change the bytes, or empty the file and turn it into a link, so the publish fails.
    #[cfg(windows)]
    #[test]
    fn a_temporary_file_another_process_can_write_is_not_published() {
        let (_dir, base, _) = sandbox();
        let out = base.join("out");
        let folder = Folder::open_checked(&out).unwrap();
        let before = names(&out);
        let temp = folder.make_temporary().unwrap();
        let [name] = names(&out).into_iter().filter(|n| !before.contains(n)).collect::<Vec<_>>().try_into().unwrap();
        let writer = std::fs::OpenOptions::new().write(true).open(out.join(&name)).unwrap();
        assert!(folder.write_named(temp, b"ours", [std::ffi::OsString::from("a.pdf")].into_iter()).is_err());
        assert!(std::fs::symlink_metadata(out.join("a.pdf")).is_err(), "no output name was taken");
        drop(writer);
    }

    /// A batch that has just made the output folder holds it with delete access for a moment; a
    /// concurrent publish into it waits for that instead of failing with a sharing violation.
    #[cfg(windows)]
    #[test]
    fn a_folder_another_writer_has_just_made_is_held_once_it_lets_go() {
        use std::os::windows::fs::OpenOptionsExt;
        const DELETE: u32 = 0x0001_0000;
        const SHARE_ALL: u32 = 0x7;
        let (_dir, base, _) = sandbox();
        let out = base.join("out");
        std::fs::create_dir(&out).unwrap();
        let making = std::fs::OpenOptions::new().access_mode(DELETE).share_mode(SHARE_ALL).custom_flags(Folder::BACKUP_SEMANTICS).open(&out).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            drop(making);
        });
        let published = publish(&out.join("a.pdf"), b"%PDF-1.7");
        release.join().unwrap();
        assert_eq!(published.unwrap(), out.join("a.pdf"));
    }

    /// A folder held with delete access for the whole publish fails it after about a second,
    /// instead of making it wait for ever.
    #[cfg(windows)]
    #[test]
    fn a_folder_held_with_delete_access_fails_the_publish_in_bounded_time() {
        use std::os::windows::fs::OpenOptionsExt;
        const DELETE: u32 = 0x0001_0000;
        const SHARE_ALL: u32 = 0x7;
        let (_dir, base, _) = sandbox();
        let out = base.join("out");
        std::fs::create_dir(&out).unwrap();
        let held = std::fs::OpenOptions::new().access_mode(DELETE).share_mode(SHARE_ALL).custom_flags(Folder::BACKUP_SEMANTICS).open(&out).unwrap();
        let started = std::time::Instant::now();
        let error = publish(&out.join("a.pdf"), b"%PDF-1.7").unwrap_err().to_string();
        let took = started.elapsed();
        drop(held);
        assert!(error.contains("os error 32"), "{error}");
        assert!(took < std::time::Duration::from_secs(10), "{took:?}");
        assert!(!out.join("a.pdf").exists());
    }

    /// A file changed between the write and the second handle (written over, cut short or grown)
    /// is refused before it is named.
    #[cfg(windows)]
    #[test]
    fn a_file_whose_bytes_changed_after_the_write_is_refused() {
        let (_dir, base, _) = sandbox();
        let path = base.join("t");
        for other in [&b"theirs"[..], b"our", b"ours and more"] {
            std::fs::write(&path, other).unwrap();
            let error = Folder::holds_exactly(&mut File::open(&path).unwrap(), b"ours").unwrap_err().to_string();
            assert!(error.contains("changed"), "{error}");
        }
        std::fs::write(&path, b"ours").unwrap();
        Folder::holds_exactly(&mut File::open(&path).unwrap(), b"ours").unwrap();
    }

    /// An empty file can be turned into a link at any time, so no empty output is made.
    #[cfg(windows)]
    #[test]
    fn an_empty_output_is_refused_and_nothing_is_made() {
        let (_dir, base, _) = sandbox();
        let error = publish(&base.join("out/a.pdf"), b"").unwrap_err().to_string();
        assert!(error.contains("empty"), "{error}");
        assert_eq!(std::fs::read_dir(base.join("out")).unwrap().count(), 0, "no file is left in the output folder");
    }

    /// A held folder just made is turned in place into a relative symbolic link to `..\outside`;
    /// a relative create resolves that against the folder itself, so it lands in `outside`.
    #[cfg(windows)]
    #[test]
    fn a_folder_just_made_and_turned_into_a_relative_symlink_gets_no_folder_made_through_it() {
        let (_dir, base, outside) = sandbox();
        let made = base.join("new");
        let mut folder = Folder::open_checked(&made).unwrap();
        if relative_symlink_in_place(&made, r"..\outside").is_none() {
            return;
        }
        let error = folder.enter_checked("sub".as_ref()).unwrap_err().to_string();
        assert!(error.contains("link"), "{error}");
        assert!(names(&outside).is_empty(), "made outside the checked folder: {:?}", names(&outside));
    }

    /// The held output folder `b\out` is turned into a relative symbolic link to `..\outside`, and
    /// a junction `outside` beside `b` leads to `b\outside`, so the folder reached by path
    /// (`b\..\outside`) and the one reached relative to the held folder (`out\..\outside`) are the
    /// same: every check that compares the two agrees, and the file must still not land there.
    #[cfg(windows)]
    #[test]
    fn a_held_output_folder_turned_into_a_relative_symlink_gets_nothing_published_through_it() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join(r"b\outside");
        std::fs::create_dir_all(&outside).unwrap();
        link_dir(&dir.path().join("outside"), &outside);
        let out = dir.path().canonicalize().unwrap().join(r"b\out");
        let folder = Folder::open_checked(&out).unwrap();
        if relative_symlink_in_place(&out, r"..\outside").is_none() {
            return;
        }
        let result = folder.publish(b"%PDF-1.7 ours", [std::ffi::OsString::from("a.pdf")].into_iter());
        assert!(names(&outside).is_empty(), "written outside the checked folder: {:?} ({result:?})", names(&outside));
        let error = result.unwrap_err().to_string();
        assert!(error.contains("link"), "{error}");
    }

    #[cfg(windows)]
    #[test]
    fn publish_refuses_an_output_folder_that_is_a_directory_symlink() {
        let (_dir, base, outside) = sandbox();
        match std::os::windows::fs::symlink_dir(&outside, base.join("out")) {
            Ok(()) => {}
            // ERROR_PRIVILEGE_NOT_HELD: no SeCreateSymbolicLinkPrivilege and no Developer Mode.
            Err(e) if e.raw_os_error() == Some(1314) => return eprintln!("skipping: this user cannot make symbolic links"),
            Err(e) => panic!("{e}"),
        }
        let error = publish(&base.join("out/a.pdf"), b"%PDF-1.7").unwrap_err().to_string();
        assert!(error.contains("link"), "{error}");
        assert!(names(&outside).is_empty());
    }

    /// The volume holding the sandbox, as `Volume{...}\`.
    #[cfg(windows)]
    fn volume_of(path: &Path) -> String {
        let Some(std::path::Component::Prefix(prefix)) = path.components().next() else { panic!("no drive in {path:?}") };
        let drive = format!("{}\\", prefix.as_os_str().to_string_lossy().trim_start_matches(r"\\?\"));
        let out = std::process::Command::new("mountvol").arg(&drive).arg("/L").output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        said.trim().trim_start_matches(r"\\?\").to_string()
    }

    #[cfg(windows)]
    #[test]
    fn a_volume_mounted_at_the_output_folder_gets_nothing_written_to_it() {
        let (_dir, base, _) = sandbox();
        let volume = volume_of(&base);
        assert!(volume.starts_with("Volume{"), "{volume}");
        let name = format!("plutarch-mount-test-{}.pdf", std::process::id());
        // Mounted before the walk, and mounted at a held, empty folder after it.
        let early = base.join("early");
        std::fs::create_dir(&early).unwrap();
        assert_eq!(convert_in_place(&early, &volume, FILE_WRITE_ATTRIBUTES), "ok");
        let error = publish(&early.join(&name), b"%PDF-1.7").unwrap_err().to_string();
        assert!(error.contains("link"), "{error}");
        let late = base.join("late");
        let folder = Folder::open_checked(&late).unwrap();
        assert_eq!(convert_in_place(&late, &volume, FILE_WRITE_ATTRIBUTES), "ok");
        let error = folder.publish(b"%PDF-1.7", [std::ffi::OsString::from(&name)].into_iter()).unwrap_err().to_string();
        assert!(error.contains("link"), "{error}");
        assert!(!early.join(&name).exists() && !late.join(&name).exists(), "nothing reached the volume's root");
    }

    #[test]
    fn doc_batch_dry_run_lists_outputs_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("input")).unwrap();
        let pdf = Session::new().create_from_text("Doc", "Hello").unwrap();
        std::fs::write(dir.path().join("input/a.pdf"), &*pdf).unwrap();
        let auto = Automation::new().with_root(dir.path()).unwrap();
        let report = auto.doc_batch(&Args(&json!({"paths":["input"],"steps":["optimize"],"out_dir":"out","dry_run":true}))).unwrap();
        assert_eq!(report["dry_run"], true, "{report}");
        assert_eq!(report["completed"], 0, "{report}");
        assert_eq!(report["failed"], 0, "{report}");
        assert_eq!(report["files"][0]["status"], "planned", "{report}");
        assert!(report["files"][0]["output"].as_str().unwrap().ends_with("out/a.pdf"), "{report}");
        assert!(!dir.path().join("out").exists());
    }

    #[test]
    fn dry_run_gives_no_two_files_the_same_planned_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("input/sub")).unwrap();
        for name in ["a (2).pdf", "a.pdf", "sub/a.pdf"] {
            std::fs::write(dir.path().join("input").join(name), b"unread").unwrap();
        }
        let auto = Automation::new().with_root(dir.path()).unwrap();
        let args = json!({"paths":["input","input/sub"],"steps":["optimize"],"out_dir":"out","dry_run":true});
        let report = auto.doc_batch(&Args(&args)).unwrap();
        let outputs: Vec<&str> =
            report["files"].as_array().unwrap().iter().map(|file| file["output"].as_str().unwrap().rsplit('/').next().unwrap()).collect();
        // Nothing is on disk yet: the second `a.pdf` skips `a (2).pdf` because another file plans it.
        assert_eq!(outputs, ["a (2).pdf", "a.pdf", "a (3).pdf"], "{report}");
    }

    #[test]
    fn next_free_output_and_batch_publish_advance_suffix_cursor_without_rescanning() {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let target = dir.path().join("dup.pdf");
        let mut cursor = HashMap::new();
        let mut probes = 0usize;
        let first = next_free_output(&mut cursor, &target, dir.path(), "dup", |_| {
            probes += 1;
            false
        })
        .unwrap();
        assert_eq!(first, target);
        assert_eq!(probes, 1);

        // Second call starts directly at suffix 2 (1 probe) and skips an occupied suffix 2 -> 3.
        probes = 0;
        let third = next_free_output(&mut cursor, &target, dir.path(), "dup", |p| {
            probes += 1;
            p.ends_with("dup (2).pdf")
        })
        .unwrap();
        assert_eq!(third, dir.path().join("dup (3).pdf"));
        assert_eq!(probes, 2);
        assert_eq!(cursor.get(&(dir.path().to_path_buf(), "dup".to_string())), Some(&4));

        // Suffix 10,000 is the last one.
        cursor.insert((dir.path().to_path_buf(), "dup".to_string()), 10_000);
        assert_eq!(next_free_output(&mut cursor, &target, dir.path(), "dup", |_| false).unwrap(), dir.path().join("dup (10000).pdf"));
        assert!(next_free_output(&mut cursor, &target, dir.path(), "dup", |_| false).is_err());

        // batch_publish honours and advances the per-(dir, stem) cursor on disk.
        let mut pub_cursor = HashMap::new();
        let p1 = batch_publish(&target, b"%PDF-1.4\n", &mut pub_cursor).unwrap();
        assert_eq!(p1, target);
        assert_eq!(pub_cursor.get(&(dir.path().to_path_buf(), "dup".to_string())), Some(&2));
        pub_cursor.insert((dir.path().to_path_buf(), "dup".to_string()), 5);
        let p5 = batch_publish(&target, b"%PDF-1.4\n", &mut pub_cursor).unwrap();
        assert_eq!(p5, dir.path().join("dup (5).pdf"));
        assert_eq!(pub_cursor.get(&(dir.path().to_path_buf(), "dup".to_string())), Some(&6));
        assert!(!dir.path().join("dup (2).pdf").exists());
    }
}
