use std::collections::HashMap;

use super::error::{Result, ToolError, failed};
use super::json::{Args, one_based, summary};
use super::paths::{MAX_INPUT, child, read_input, read_input_bytes, read_input_bytes_within, unused, write_atomic};
use super::{Arc, Automation, CombineSource, Edit, Path, PathBuf, Value, json};

/// The largest table, Markdown, email, HTML or Office file `doc_create` reads.
const MAX_SOURCE: u64 = 256 << 20;
/// Maximum images or files accepted in a single `doc_create` (`from: "images"`) or `doc_combine`.
const MAX_IMAGE_INPUTS: usize = 10_000;
const MAX_COMBINE_PATHS: usize = 10_000;
/// Cumulative raw byte limit across all image inputs in one `doc_create` (`from: "images"`), 1 GiB.
const MAX_IMAGES_TOTAL_BYTES: u64 = 1_073_741_824;

/// Read `path`, refusing it once it passes [`MAX_SOURCE`] bytes (never reading more than that).
fn read_source(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| failed(format!("{}: {e}", path.display())))?;
    let mut bytes = Vec::new();
    file.take(MAX_SOURCE + 1).read_to_end(&mut bytes).map_err(|e| failed(format!("{}: {e}", path.display())))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_SOURCE {
        return Err(failed(format!("{}: larger than {} MB", path.display(), MAX_SOURCE >> 20)));
    }
    Ok(bytes)
}

impl Automation {
    pub(crate) fn doc_create(&mut self, a: &Args) -> Result<Value> {
        let mut notes: Vec<String> = Vec::new();
        let (name, bytes) = match a.str("from")? {
            "blank" => {
                let n = a.opt_int("pages")?.unwrap_or(1).clamp(1, 10_000) as usize;
                let (w, h) = (a.opt_num("width")?.unwrap_or(612.0), a.opt_num("height")?.unwrap_or(792.0));
                ("Untitled.pdf".to_string(), self.session.create_blank(w, h, n).map_err(failed)?)
            }
            "images" => {
                let resolution = a.opt_num("dpi")?.map_or(pdfcraft_engine::ImageResolution::Embedded, pdfcraft_engine::ImageResolution::Dpi);
                let paths = a.strs("paths")?;
                let images = self.read_image_inputs(&paths, MAX_IMAGE_INPUTS, MAX_IMAGES_TOTAL_BYTES)?;
                let name = if images.len() == 1 {
                    format!("{}.pdf", images[0].0.rsplit_once('.').map_or(images[0].0.as_str(), |(s, _)| s))
                } else {
                    "Images.pdf".into()
                };
                (name, self.session.create_from_images_with_resolution(&images, resolution).map_err(failed)?)
            }
            "text" => {
                let (title, text) = match (a.opt_str("text")?, a.opt_str("path")?) {
                    (Some(t), _) => ("Text".to_string(), t.to_string()),
                    (None, Some(p)) => {
                        let path = self.resolve(p, false)?;
                        let t = read_input(&path)?;
                        (path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), pdfcraft_engine::decode_text(&t))
                    }
                    (None, None) => return Err(ToolError::InvalidArgs("text needs `text` or `path`".into())),
                };
                // The page font is Helvetica/WinAnsi, or the bundled Inter face for Latin, Greek and
                // Cyrillic letters WinAnsi lacks: text neither can draw is refused (with its line)
                // by `pdfcraft_create::from_text`, as for every other caller.
                let bytes = self.session.create_from_text(&title, &text).map_err(|e| match e {
                    pdfcraft_engine::EditError::Create(pdfcraft_engine::CreateError::Invalid(m)) => ToolError::InvalidArgs(m),
                    e => failed(e),
                })?;
                (format!("{title}.pdf"), bytes)
            }
            "csv" | "markdown" => {
                let (title, file, text) = match (a.opt_str("text")?, a.opt_str("path")?) {
                    (Some(t), _) => {
                        let csv = a.str("from")? == "csv";
                        ((if csv { "Table" } else { "Text" }).to_string(), (if csv { "table.csv" } else { "text.md" }).to_string(), t.to_string())
                    }
                    (None, Some(p)) => {
                        let path = self.resolve(p, false)?;
                        let t = read_source(&path)?;
                        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                        let file = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                        (stem, file, pdfcraft_engine::decode_text(&t))
                    }
                    (None, None) => return Err(ToolError::InvalidArgs("csv and markdown need `text` or `path`".into())),
                };
                let bytes = if a.str("from")? == "csv" {
                    let (bytes, report) = pdfcraft_engine::guard(|| self.session.create_from_csv(&title, &file, &text))
                        .map_err(|_| failed("the table could not be read"))?
                        .map_err(failed)?;
                    notes = pdfcraft_engine::conversion_notes_csv(&report);
                    bytes
                } else {
                    let (bytes, replaced) = pdfcraft_engine::guard(|| self.session.create_from_markdown(&title, &text))
                        .map_err(|_| failed("the Markdown could not be read"))?
                        .map_err(failed)?;
                    notes = pdfcraft_engine::conversion_note_replaced(replaced).into_iter().collect();
                    bytes
                };
                (format!("{title}.pdf"), bytes)
            }
            "email" => {
                let path = self.resolve(a.str("path")?, false)?;
                let raw = read_source(&path)?;
                let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let embed = a.opt_bool("embed_attachments")?.unwrap_or(false);
                let (bytes, report) = pdfcraft_engine::guard(|| self.session.create_from_email(&stem, &raw, embed))
                    .map_err(|_| failed("the message could not be read"))?
                    .map_err(failed)?;
                notes = pdfcraft_engine::conversion_notes_email(&report);
                (format!("{stem}.pdf"), bytes)
            }
            kind @ ("html" | "office") => {
                let path = self.resolve(a.str("path")?, false)?;
                let raw = read_source(&path)?;
                let file = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let want = if kind == "html" { pdfcraft_engine::SourceKind::Html } else { pdfcraft_engine::SourceKind::Office };
                if pdfcraft_engine::source_kind(&file, &raw) != Some(want) {
                    return Err(ToolError::InvalidArgs(format!("{file}: not an {kind} file this converter takes")));
                }
                let converters = self.session.external_converters().clone();
                let bytes = converters.convert(want, &file, &raw, &std::sync::atomic::AtomicBool::new(false)).map_err(failed)?;
                (format!("{stem}.pdf"), Arc::new(bytes))
            }
            "web_page" => {
                let url = a.str("url")?;
                let name = pdfcraft_engine::external::web_page_name(url).map_err(failed)?;
                let bytes = self.session.create_from_web_page(url).map_err(failed)?;
                (format!("{}.pdf", name.trim_end_matches(".html")), bytes)
            }
            other => return Err(ToolError::InvalidArgs(format!("unknown source {other:?}"))),
        };
        let name = a.opt_str("name")?.map(str::to_owned).unwrap_or(name);
        let id = self.session.open_new(name, bytes).map_err(failed)?;
        let mut out = summary(self.session.get(id).ok_or_else(|| failed("the document vanished"))?);
        if !notes.is_empty()
            && let Some(o) = out.as_object_mut()
        {
            o.insert("notes".into(), json!(notes));
        }
        Ok(out)
    }

    fn read_image_inputs(&self, paths: &[&str], max_count: usize, max_bytes: u64) -> Result<Vec<(String, Vec<u8>)>> {
        if paths.len() > max_count {
            return Err(ToolError::InvalidArgs(format!("at most {max_count} images are allowed")));
        }
        let mut images = Vec::with_capacity(paths.len());
        let mut total = 0u64;
        for &p in paths {
            let path = self.resolve(p, false)?;
            let remaining = max_bytes.saturating_sub(total);
            let bytes = read_input_bytes_within(&path, remaining.min(MAX_INPUT), "input exceeds 512 MiB or cumulative image limit")
                .map_err(|e| failed(format!("{}: {e}", path.display())))?;
            total = total.saturating_add(bytes.len() as u64);
            images.push((path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), bytes));
        }
        Ok(images)
    }

    /// Read Out Loud: speak `pages` (default: all, at most 50) of a document with the system's speech
    /// program. Assistive reading is allowed whatever the copy permission; the text goes only to
    /// the speech program and is never returned.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn speech_start(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let id = doc.id;
        let pages = match a.opt_ints("pages")? {
            Some(_) => self.pages(a, "pages")?,
            None => (0..doc.info.pages.len().min(pdfcraft_engine::external::READ_PAGES)).collect(),
        };
        let read = self.session.speech_pages(id, &pages).map_err(failed)?;
        let backend = self
            .speech_backend
            .clone()
            .or_else(pdfcraft_engine::SpeechBackend::detect)
            .ok_or_else(|| failed("no speech program was found (Windows speech, macOS say, or eSpeak NG on Linux)"))?;
        self.speech.start(&backend, &read.text).map_err(failed)?;
        Ok(json!({
            "speaking": true,
            "program": backend.name(),
            "pages": read.pages.iter().map(|p| p + 1).collect::<Vec<_>>(),
            "characters": read.text.chars().count(),
            "truncated": read.truncated,
        }))
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn speech_start(&mut self, _a: &Args) -> Result<Value> {
        Err(failed("Read Out Loud needs the desktop app"))
    }

    pub(crate) fn speech_stop(&mut self) -> Value {
        #[cfg(not(target_arch = "wasm32"))]
        self.speech.stop();
        json!({ "speaking": false })
    }

    pub(crate) fn speech_status(&mut self) -> Value {
        #[cfg(not(target_arch = "wasm32"))]
        return json!({ "speaking": self.speech.speaking() });
        #[cfg(target_arch = "wasm32")]
        json!({ "speaking": false })
    }

    pub(crate) fn page_transition_set(&mut self, a: &Args) -> Result<Value> {
        use pdfcraft_engine::{Transition, TransitionSpec};
        let n = self.doc(a)?.info.pages.len();
        let pages = match a.opt_ints("pages")? {
            Some(_) => self.pages(a, "pages")?,
            None => (0..n).collect(),
        };
        let transition = match a.opt_str("style")? {
            None | Some("none") => None,
            Some(style) => {
                let mut t = Transition::new(style);
                if let Some(d) = a.opt_num("duration")? {
                    t.duration = d as f32;
                }
                if let Some(dm) = a.opt_str("dimension")? {
                    t.horizontal = match dm {
                        "horizontal" => true,
                        "vertical" => false,
                        other => return Err(ToolError::InvalidArgs(format!("dimension must be horizontal or vertical, not {other:?}"))),
                    };
                }
                if let Some(m) = a.opt_str("motion")? {
                    t.inward = match m {
                        "inward" => true,
                        "outward" => false,
                        other => return Err(ToolError::InvalidArgs(format!("motion must be inward or outward, not {other:?}"))),
                    };
                }
                match a.get("direction") {
                    None => {}
                    Some(Value::String(s)) if s == "none" => t.direction = None,
                    Some(v) => {
                        t.direction = Some(
                            v.as_u64()
                                .and_then(|d| u16::try_from(d).ok())
                                .ok_or_else(|| ToolError::InvalidArgs("direction must be 0, 90, 180, 270, 315 or \"none\"".into()))?,
                        );
                    }
                }
                if let Some(s) = a.opt_num("scale")? {
                    t.scale = s as f32;
                }
                if let Some(b) = a.opt_bool("opaque")? {
                    t.opaque = b;
                }
                Some(t)
            }
        };
        let display = a.opt_num("display")?.map(|s| s as f32);
        self.apply(a, Edit::SetTransition { pages, spec: TransitionSpec { transition, display } })
    }

    pub(crate) fn page_set_box(&mut self, a: &Args) -> Result<Value> {
        use pdfcraft_engine::{BoxSpec, PageBox};
        let doc = self.doc(a)?;
        let n = doc.info.pages.len();
        let pages = match a.opt_ints("pages")? {
            Some(_) => self.pages(a, "pages")?,
            None => (0..n).collect(),
        };
        let which = match a.opt_str("box")? {
            None => PageBox::Crop,
            Some(b) => PageBox::from_name(b).ok_or_else(|| ToolError::InvalidArgs(format!("unknown box {b:?}")))?,
        };
        let spec = match (crate::content::rect_arg(a, "margins")?, crate::content::rect_arg(a, "rect")?) {
            (Some(_), Some(_)) => return Err(ToolError::InvalidArgs("pass margins or rect, not both".into())),
            (Some(m), None) => BoxSpec::Margins(m),
            (None, Some(r)) => {
                // Top-left-origin points on the displayed page → user space (one page at a time).
                if pages.len() != 1 {
                    return Err(ToolError::InvalidArgs("rect applies to a single page; use margins for several".into()));
                }
                let p = &doc.info.pages[pages[0]];
                let (u0, u1) = (p.view_to_user(r[0] as f32, r[1] as f32), p.view_to_user(r[2] as f32, r[3] as f32));
                BoxSpec::Rect([u0[0].min(u1[0]) as f64, u0[1].min(u1[1]) as f64, u0[0].max(u1[0]) as f64, u0[1].max(u1[1]) as f64])
            }
            (None, None) => BoxSpec::Remove,
        };
        let mut out = self.apply(a, Edit::SetPageBox { pages, which, spec })?;
        out["page_sizes"] = json!(self.doc(a)?.info.pages.iter().map(|p| [p.width, p.height]).collect::<Vec<_>>());
        Ok(out)
    }

    pub(crate) fn insert_blank(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let at = self.position(a, "at")?;
        // Default to the size of the neighbouring page, as Acrobat does; Letter for empty files.
        let near = doc.info.pages.get(at.saturating_sub(1)).or(doc.info.pages.first());
        let (w, h) = near.map(|p| (f64::from(p.width), f64::from(p.height))).unwrap_or((612.0, 792.0));
        let width = a.opt_num("width")?.unwrap_or(w);
        let height = a.opt_num("height")?.unwrap_or(h);
        if !(1.0..=14400.0).contains(&width) || !(1.0..=14400.0).contains(&height) {
            return Err(ToolError::InvalidArgs("width and height must be between 1 and 14400 points".into()));
        }
        self.apply(a, Edit::InsertBlankPage { at, width, height })
    }

    pub(crate) fn insert_file(&mut self, a: &Args) -> Result<Value> {
        let at = self.position(a, "at")?;
        let path = self.resolve(a.str("path")?, false)?;
        let bytes = read_input(&path)?;
        let pages = a.opt_ints("pages")?.map(|p| one_based(&p)).transpose()?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.apply(a, Edit::InsertPagesFrom { name, bytes: Arc::new(bytes), pages, at, field_conflicts: pdfcraft_organize::FieldConflicts::Rename })
    }

    /// Write freshly created bytes to `out` and/or open them as a new document.
    pub(crate) fn deliver(&mut self, a: &Args, name: &str, bytes: Arc<Vec<u8>>) -> Result<Value> {
        let mut result = json!({ "bytes": bytes.len() });
        let out = a.opt_str("out")?;
        if let Some(out) = out {
            let path = self.resolve(out, true)?;
            write_atomic(&path, &bytes)?;
            result["path"] = json!(path.to_string_lossy());
        }
        if a.opt_bool("open")?.unwrap_or(out.is_none()) {
            let id = self.session.open_new(name, bytes).map_err(failed)?;
            result["document"] = summary(self.session.get(id).ok_or_else(|| failed("the document vanished"))?);
        }
        Ok(result)
    }

    pub(crate) fn doc_create_multiple(&mut self, a: &Args) -> Result<Value> {
        let paths = a.strs("paths")?;
        if paths.is_empty() {
            return Err(ToolError::InvalidArgs("paths must list at least one file".into()));
        }
        let separate = match a.opt_str("mode")? {
            None | Some("combine") => false,
            Some("separate") => true,
            Some(m) => return Err(ToolError::InvalidArgs(format!("mode must be \"combine\" or \"separate\", not {m:?}"))),
        };
        if separate {
            return self.create_separate(a, &paths);
        }
        let ranges: Vec<Option<String>> = match a.get("pages") {
            None | Some(Value::Null) => vec![None; paths.len()],
            Some(Value::Array(v)) if v.len() == paths.len() => v.iter().map(|x| x.as_str().map(str::to_owned)).collect(),
            Some(_) => return Err(ToolError::InvalidArgs("pages must list a range (or null) for each path".into())),
        };
        // Each file is read, converted and copied in turn, so a long list holds one file at a time.
        let sources = paths.into_iter().zip(ranges).map(|(p, range)| -> std::result::Result<pdfcraft_engine::CombineSource, ToolError> {
            let path = self.resolve(p, false)?;
            let bytes = read_input(&path)?;
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let (_, pdf) = self.session.convert_to_pdf(&name, &Arc::new(bytes)).map_err(failed)?;
            let title = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            Ok((title, pdf, range))
        });
        let bytes = self.session.combine_each(sources)?.ok_or_else(|| ToolError::InvalidArgs("paths must list at least one file".into()))?;
        self.deliver(a, "Combined", bytes)
    }

    /// One PDF per file, written into `out_dir`; a file that fails doesn't stop the others.
    fn create_separate(&mut self, a: &Args, paths: &[&str]) -> Result<Value> {
        let dir = self.resolve(a.str("out_dir").map_err(|_| ToolError::InvalidArgs("mode \"separate\" needs out_dir".into()))?, true)?;
        std::fs::create_dir_all(&dir).map_err(|e| failed(format!("{}: {e}", dir.display())))?;
        let mut out = Vec::new();
        for &p in paths {
            let converted = self.resolve(p, false).map_err(|e| e.to_string()).and_then(|src| {
                let bytes = read_input_bytes(&src).map_err(|e| format!("{}: {e}", src.display()))?;
                let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let stem = src.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "document".into());
                let (kind, pdf) = self.session.convert_to_pdf(&name, &Arc::new(bytes)).map_err(|e| e.to_string())?;
                Ok((kind, stem, pdf))
            });
            out.push(match converted {
                Ok((pdfcraft_engine::SourceKind::Pdf, ..)) => json!({ "path": p, "skipped": "already a PDF" }),
                Ok((_, stem, pdf)) => {
                    let target = unused(&dir, &stem)?;
                    write_atomic(&target, &pdf)?;
                    json!({ "path": p, "output": target.to_string_lossy(), "bytes": pdf.len() })
                }
                Err(e) => json!({ "path": p, "error": e }),
            });
        }
        Ok(json!({ "files": out }))
    }

    /// `page_extract`: the chosen pages as one new PDF, or with `separate` one file per page in
    /// `out_dir`; with `delete` the pages are then removed from the original.
    pub(crate) fn page_extract(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let (id, name) = (doc.id, format!("{} (extract)", doc.name));
        let stem = Path::new(&doc.name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "page".into());
        let pages = self.pages(a, "pages")?;
        let mut out = if a.opt_bool("separate")?.unwrap_or(false) {
            // Each page as its own file.
            let out_dir = a.str("out_dir").map_err(|_| ToolError::InvalidArgs("separate files need out_dir".into()))?;
            json!({ "files": self.extract_separate(id, &pages, out_dir, &stem)? })
        } else {
            let bytes = self.session.extract(id, &pages).map_err(failed)?;
            self.deliver(a, &name, bytes)?
        };
        if a.opt_bool("delete")?.unwrap_or(false) {
            let deleted = self.apply(a, Edit::DeletePages { pages })?;
            out["original"] = deleted;
        }
        Ok(out)
    }

    /// Each of `pages` as its own `<stem>-page<n>.pdf` in `out_dir`, extracted and written one at a
    /// time, so only one page's PDF is held at once. The first page is extracted before `out_dir` is
    /// resolved and made, so a refusal (the permissions refuse every page alike, #5081) leaves nothing
    /// behind; if a later page fails, the files this call created, and the directory if it made it,
    /// are removed.
    fn extract_separate(&self, id: pdfcraft_engine::DocId, pages: &[usize], out_dir: &str, stem: &str) -> Result<Vec<String>> {
        let Some(&first) = pages.first() else { return Ok(Vec::new()) };
        let mut first_bytes = Some(self.session.extract(id, &[first]).map_err(failed)?);
        let dir = self.resolve(out_dir, true)?;
        let made_dir = !dir.exists();
        std::fs::create_dir_all(&dir).map_err(|e| failed(format!("{}: {e}", dir.display())))?;
        let (mut files, mut created) = (Vec::new(), Vec::new());
        let outcome = pages.iter().try_for_each(|&p| -> Result<()> {
            let bytes = match first_bytes.take() {
                Some(bytes) => bytes,
                None => self.session.extract(id, &[p]).map_err(failed)?,
            };
            let path = child(&dir, &format!("{stem}-page{}.pdf", p.saturating_add(1)));
            let existed = path.exists();
            write_atomic(&path, &bytes)?;
            if !existed {
                created.push(path.clone());
            }
            files.push(path.to_string_lossy().into_owned());
            Ok(())
        });
        if let Err(e) = outcome {
            // Best effort: whatever can't be removed stays, and the error reported is the extraction's.
            for path in &created {
                let _ = std::fs::remove_file(path);
            }
            if made_dir {
                let _ = std::fs::remove_dir(&dir);
            }
            return Err(e);
        }
        Ok(files)
    }

    pub(crate) fn doc_combine(&mut self, a: &Args) -> Result<Value> {
        let paths = a.strs("paths")?;
        if paths.len() < 2 || paths.len() > MAX_COMBINE_PATHS {
            return Err(ToolError::InvalidArgs(format!("combine needs between 2 and {MAX_COMBINE_PATHS} files")));
        }
        let ranges: Vec<Option<String>> = match a.get("pages") {
            None | Some(Value::Null) => vec![None; paths.len()],
            Some(Value::Array(v)) if v.len() == paths.len() => v
                .iter()
                .enumerate()
                .map(|(index, value)| match value {
                    Value::Null => Ok(None),
                    Value::String(range) => Ok(Some(range.clone())),
                    _ => Err(ToolError::InvalidArgs(format!("pages[{index}] must be a range string or null"))),
                })
                .collect::<Result<_>>()?,
            Some(_) => return Err(ToolError::InvalidArgs("pages must list a range (or null) for each path".into())),
        };
        let passwords: Vec<Option<String>> = match a.get("passwords") {
            None | Some(Value::Null) => vec![None; paths.len()],
            Some(Value::Array(v)) if v.len() == paths.len() && v.iter().all(|x| x.is_string() || x.is_null()) => {
                v.iter().map(|x| x.as_str().map(str::to_owned)).collect()
            }
            Some(_) => return Err(ToolError::InvalidArgs("passwords must list a password (or null) for each path".into())),
        };
        // Entries sharing a group number are one file split into parts placed apart.
        let groups: Option<Vec<Option<u64>>> = match a.get("groups") {
            None | Some(Value::Null) => None,
            Some(Value::Array(v)) if v.len() == paths.len() && v.iter().all(|x| x.is_u64() || x.is_null()) => {
                Some(v.iter().map(Value::as_u64).collect())
            }
            Some(_) => return Err(ToolError::InvalidArgs("groups must list a number (or null) for each path".into())),
        };
        let field_conflicts = match a.opt_str("field_conflicts")? {
            None | Some("rename") => pdfcraft_organize::FieldConflicts::Rename,
            Some("merge") => pdfcraft_organize::FieldConflicts::Merge,
            Some(other) => {
                return Err(ToolError::InvalidArgs(format!("field_conflicts must be \"rename\" or \"merge\", not {other:?}")));
            }
        };
        let mut sources: Vec<CombineSource> = Vec::new();
        let mut firsts: HashMap<u64, (PathBuf, usize)> = HashMap::new();
        for (i, (p, range)) in paths.into_iter().zip(ranges).enumerate() {
            let path = self.resolve(p, false)?;
            let group = groups.as_ref().and_then(|g| g.get(i).copied().flatten());
            let bytes = match group.and_then(|g| firsts.get(&g).map(|f| (g, f))) {
                Some((g, (first_path, at))) => {
                    if *first_path != path {
                        return Err(ToolError::InvalidArgs(format!("groups[{i}]: group {g} is {}, not {}", first_path.display(), path.display())));
                    }
                    sources.get(*at).map(|s| s.1.clone()).ok_or_else(|| failed("group source missing"))?
                }
                None => {
                    if let Some(g) = group {
                        firsts.insert(g, (path.clone(), sources.len()));
                    }
                    let bytes = Arc::new(read_input(&path)?);
                    // Images and text files are made into PDFs first (#569), as in the Combine files tab.
                    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    self.session.as_pdf(&file_name, &bytes).map_err(failed)?
                }
            };
            let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            sources.push((name, bytes, range));
        }
        let passwords: Vec<Option<&str>> = passwords.iter().map(Option::as_deref).collect();
        let combined = match groups {
            None => self.session.combine_unlocked_reporting(&sources, &passwords, field_conflicts),
            Some(groups) => {
                // A path without a group is a file of its own: give it a key no group uses.
                let mut next = groups.iter().flatten().max().map_or(Some(0), |m| m.checked_add(1));
                let mut keys = Vec::with_capacity(groups.len());
                for g in &groups {
                    keys.push(match g {
                        Some(g) => *g,
                        None => {
                            let own = next.ok_or_else(|| ToolError::InvalidArgs("group numbers are too large".into()))?;
                            next = own.checked_add(1);
                            own
                        }
                    });
                }
                self.session.combine_grouped_reporting(&sources, &keys, &passwords, field_conflicts)
            }
        }
        .map_err(failed)?;
        let mut result = self.deliver(a, "Combined", combined.bytes)?;
        if !combined.renamed_fields.is_empty() {
            result["renamed_fields"] = json!(combined.renamed_fields.iter().map(|(old, new)| json!([old, new])).collect::<Vec<_>>());
        }
        Ok(result)
    }

    pub(crate) fn doc_split(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let id = doc.id;
        let stem = Path::new(&doc.name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "part".into());
        let bookmarks = a.opt_bool("bookmarks")?.unwrap_or(false);
        let max_mb = a.opt_num("max_mb")?;
        let chosen = [a.get("every").is_some(), a.get("before").is_some(), bookmarks, max_mb.is_some()].iter().filter(|x| **x).count();
        if chosen != 1 {
            return Err(ToolError::InvalidArgs(
                "pass exactly one of every (pages per file), before (page numbers), bookmarks: true, or max_mb".into(),
            ));
        }
        let mut titles: Vec<(usize, String)> = Vec::new();
        let parts = if let Some(mb) = max_mb {
            if !mb.is_finite() || mb <= 0.0 {
                return Err(ToolError::InvalidArgs("max_mb must be positive".into()));
            }
            self.session.split_by_size(id, (mb * 1_048_576.0) as usize).map_err(failed)?
        } else {
            let by = match (a.opt_int("every")?, a.opt_ints("before")?) {
                (Some(n), None) if n > 0 => pdfcraft_organize::SplitBy::PageCount(n as usize),
                (None, Some(b)) => pdfcraft_organize::SplitBy::Before(one_based(&b)?),
                _ if bookmarks => {
                    titles = self.session.bookmark_splits(id);
                    if titles.is_empty() {
                        return Err(failed("the document has no top-level bookmarks"));
                    }
                    pdfcraft_organize::SplitBy::Before(titles.iter().map(|t| t.0).collect())
                }
                _ => return Err(ToolError::InvalidArgs("every must be a positive page count".into())),
            };
            self.session.split(id, &by).map_err(failed)?
        };
        let dir = self.resolve(a.str("out_dir")?, true)?;
        std::fs::create_dir_all(&dir).map_err(|e| failed(format!("{}: {e}", dir.display())))?;
        let mut files = Vec::new();
        let mut used = std::collections::HashSet::new();
        for (i, (first, last, bytes)) in parts.iter().enumerate() {
            let safe = |t: &str| t.chars().map(|c| if c.is_alphanumeric() || " -_.,()".contains(c) { c } else { '_' }).collect::<String>();
            let mut base = match titles.iter().find(|t| t.0 + 1 == *first) {
                Some((_, t)) => format!("{stem}-{}", safe(t)),
                None => format!("{stem}-part{}", i + 1),
            };
            // A file name is at most 255 bytes: keep the base to 200, cut between characters, which leaves room for ".pdf" and a -N suffix.
            if let Some((end, _)) = base.char_indices().find(|(at, c)| at + c.len_utf8() > 200) {
                base.truncate(end);
            }
            let file = format!("{base}.pdf");
            // Equal titles (or titles that sanitize alike) get -2, -3, ... so no part overwrites another; compared case-insensitively.
            let mut unique = file;
            let mut n = 1;
            while !used.insert(unique.to_lowercase()) {
                n += 1;
                unique = format!("{base}-{n}.pdf");
            }
            let path = child(&dir, &unique);
            write_atomic(&path, bytes)?;
            files.push(json!({ "path": path.to_string_lossy(), "first_page": first, "last_page": last }));
        }
        Ok(json!({ "files": files }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use crate::{Args, Automation, ToolError};

    fn blank_pages(n: usize) -> Vec<u8> {
        let mut pdf = pdfcraft_testkit::Pdf::new().obj("<< /Type /Catalog /Pages 2 0 R >>");
        let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 3 + i)).collect();
        pdf = pdf.obj(format!("<< /Type /Pages /Kids [{}] /Count {n} /MediaBox [0 0 200 200] >>", kids.join(" ")));
        for _ in 0..n {
            pdf = pdf.obj("<< /Type /Page /Parent 2 0 R >>");
        }
        pdf.build()
    }

    #[test]
    fn assemble_validation_and_split_branches() {
        let mut a = Automation::new();
        assert!(matches!(a.doc_create(&Args(&json!({ "from": "text" }))), Err(ToolError::InvalidArgs(_))));
        assert!(matches!(a.doc_create(&Args(&json!({ "from": "csv" }))), Err(ToolError::InvalidArgs(_))));

        let doc = a.session.open("two.pdf", None, Arc::new(blank_pages(2)), None).unwrap();

        // page_transition_set dimension, motion, direction
        a.page_transition_set(&Args(&json!({ "doc": doc.0, "pages": [1], "style": "Split", "dimension": "horizontal", "motion": "inward" })))
            .unwrap();
        a.page_transition_set(&Args(&json!({ "doc": doc.0, "pages": [1], "style": "Split", "dimension": "vertical" }))).unwrap();
        assert!(a.page_transition_set(&Args(&json!({ "doc": doc.0, "pages": [1], "style": "Split", "dimension": "diag" }))).is_err());
        assert!(a.page_transition_set(&Args(&json!({ "doc": doc.0, "pages": [1], "style": "Split", "motion": "side" }))).is_err());
        assert!(a.page_transition_set(&Args(&json!({ "doc": doc.0, "pages": [1], "style": "Wipe", "direction": "bad" }))).is_err());

        // page_set_box margins + rect conflict
        assert!(a.page_set_box(&Args(&json!({ "doc": doc.0, "page": 1, "margins": [1, 1, 1, 1], "rect": [0, 0, 100, 100] }))).is_err());

        // insert_blank invalid dimensions
        assert!(a.insert_blank(&Args(&json!({ "doc": doc.0, "width": 0.0, "height": 100.0 }))).is_err());

        // doc_create_multiple mismatched pages array
        assert!(a.doc_create_multiple(&Args(&json!({ "paths": ["a.pdf"], "pages": "bad" }))).is_err());

        // doc_split error branches and `before` split
        let dir = tempfile::tempdir().unwrap();
        let out_dir = dir.path().to_string_lossy().into_owned();
        assert!(a.doc_split(&Args(&json!({ "doc": doc.0, "out_dir": out_dir, "max_mb": 0.0 }))).is_err());
        assert!(a.doc_split(&Args(&json!({ "doc": doc.0, "out_dir": out_dir, "bookmarks": true }))).is_err());
        assert!(a.doc_split(&Args(&json!({ "doc": doc.0, "out_dir": out_dir, "every": 0 }))).is_err());
        let split = a.doc_split(&Args(&json!({ "doc": doc.0, "out_dir": out_dir, "before": [2] }))).unwrap();
        assert_eq!(split["files"].as_array().unwrap().len(), 2);

        // read_image_inputs enforces both count and cumulative byte caps; doc_combine caps path count.
        let img1 = dir.path().join("i1.bin");
        let img2 = dir.path().join("i2.bin");
        std::fs::write(&img1, b"12345").unwrap();
        std::fs::write(&img2, b"67890").unwrap();
        let s1 = img1.to_string_lossy().into_owned();
        let s2 = img2.to_string_lossy().into_owned();
        assert_eq!(a.read_image_inputs(&[&s1, &s2], 2, 10).unwrap().len(), 2);
        assert!(matches!(a.read_image_inputs(&[&s1, &s2], 1, 10), Err(ToolError::InvalidArgs(ref m)) if m.contains("at most 1")));
        let over = a.read_image_inputs(&[&s1, &s2], 2, 9).unwrap_err().to_string();
        assert!(over.contains("cumulative image limit"), "{over}");

        let too_many: Vec<&str> = vec!["a.pdf"; super::MAX_COMBINE_PATHS + 1];
        assert!(matches!(a.doc_combine(&Args(&json!({ "paths": too_many }))), Err(ToolError::InvalidArgs(ref m)) if m.contains("between 2")));
    }
}

#[cfg(test)]
mod cov_automation_tests {
    use std::sync::Arc;

    use serde_json::json;

    use crate::{Args, Automation, ToolError};

    #[test]
    fn insert_blank_bounds_and_extract_separate_cleanup_and_existing_file() {
        let mut a = Automation::new();
        let bytes = pdfcraft_testkit::Pdf::new()
            .obj("<< /Type /Catalog /Pages 2 0 R >>")
            .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
            .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>")
            .build();
        let doc = a.session.open("doc.pdf", None, Arc::new(bytes), None).unwrap();

        let err = a.insert_blank(&Args(&json!({ "doc": doc.0, "at": 1, "width": 0.0, "height": 100.0 }))).unwrap_err();
        assert!(matches!(err, ToolError::InvalidArgs(ref m) if m.contains("between 1 and 14400")), "{err:?}");

        let dir = tempfile::tempdir().unwrap();
        let existing_out = dir.path().join("existing");
        std::fs::create_dir_all(&existing_out).unwrap();
        let pre = existing_out.join("doc-page1.pdf");
        std::fs::write(&pre, b"old").unwrap();
        let files = a.extract_separate(doc, &[0], &existing_out.to_string_lossy(), "doc").unwrap();
        assert_eq!(files.len(), 1);

        // Failing on a second page removes newly created files and the newly created directory.
        let new_dir = dir.path().join("fresh_dir");
        assert!(a.extract_separate(doc, &[0, 99], &new_dir.to_string_lossy(), "doc").is_err());
        assert!(!new_dir.exists());

        // Failing in a pre-existing directory removes created files without removing the directory.
        let kept_dir = dir.path().join("kept_dir");
        std::fs::create_dir_all(&kept_dir).unwrap();
        assert!(a.extract_separate(doc, &[0, 99], &kept_dir.to_string_lossy(), "doc").is_err());
        assert!(kept_dir.exists());
        assert!(!kept_dir.join("doc-page1.pdf").exists());
    }

    #[cfg(unix)]
    #[test]
    fn read_source_rejects_stream_exceeding_max_source() {
        let err = super::read_source(std::path::Path::new("/dev/zero")).unwrap_err();
        assert!(err.to_string().contains("larger than"), "{err}");
    }
}
