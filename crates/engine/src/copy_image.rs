//! Copy Image: find the picture under a point and hand it to the clipboard, as pixels or as a
//! file in its original format. A picture drawn through grouped
//! Form artwork (as Word, InDesign and many scanners write them) is found inside the group.

use std::collections::{HashMap, HashSet};

use pdfcraft_cos::{Dict, Document as Cos, ObjRef, Object};

use crate::Document;

/// Clipboards copy the whole bitmap; past this many pixels a pixel copy is refused.
const MAX_COPY_PIXELS: u64 = 64_000_000;
/// How deep Form artwork is searched for its picture.
const MAX_FORM_DEPTH: usize = 12;

/// A picture on a page, with its index in [`Document::page_images`].
pub type PagePicture = (usize, pdfcraft_edit::PageImage);

/// The topmost of `pictures` under user-space point `at` (`[x, y]`). `pictures` is bottom first,
/// as [`Document::page_pictures_job`] lists them, so the last one that holds `at` wins.
pub fn picture_at(pictures: &[PagePicture], at: [f64; 2]) -> Option<&PagePicture> {
    pictures.iter().rev().find(|(_, image)| image.contains(at))
}

/// The pictures on `page`, bottom first: raster images, and Form artwork that holds one.
fn pictures(cos: &Cos, page: usize) -> Vec<PagePicture> {
    let images = pdfcraft_edit::page_images(cos, page).unwrap_or_default();
    // Artwork drawn many times is searched once.
    let mut holds_one: HashMap<ObjRef, bool> = HashMap::new();
    images
        .into_iter()
        .enumerate()
        .filter(|(_, i)| match (i.is_form, i.object) {
            (false, Some(_)) => true,
            (true, Some(form)) => *holds_one.entry(form).or_insert_with(|| picture_in_form(cos, form).is_some()),
            _ => false,
        })
        .collect()
}

impl Document {
    /// The topmost picture on `page` under user-space point `at`, as its index in
    /// [`Document::page_images`]: a raster image, or Form artwork that holds one.
    pub fn page_image_at(&self, page: usize, at: [f64; 2]) -> Option<usize> {
        let editor = self.editor.as_ref()?;
        self.page_images(page).iter().rposition(|i| {
            i.contains(at)
                && match (i.is_form, i.object) {
                    (false, Some(_)) => true,
                    (true, Some(form)) => picture_in_form(&editor.cos, form).is_some(),
                    _ => false,
                }
        })
    }

    /// Work that lists the pictures on `page`, bottom first, for another thread: it reads every
    /// drawing operator on the page, seconds on a dense one, so it must not run on the window
    /// thread. Look a point up with [`picture_at`].
    ///
    /// `None` when the document can't be read. The work reads the document as it is now: later
    /// edits aren't seen (key its answer by [`Document::edit_generation`]). It returns no pictures
    /// for a page that doesn't exist or can't be read.
    pub fn page_pictures_job(&self, page: usize) -> Option<impl FnOnce() -> Vec<PagePicture> + Send + 'static> {
        let cos = self.editor.as_ref()?.cos.clone();
        Some(move || crate::guard(|| pictures(&cos, page)).unwrap_or_default())
    }

    /// Copy Image in Original Format: picture `index` on `page` as a file (extension, bytes):
    /// a JPEG as stored in the PDF, otherwise a lossless PNG.
    pub fn page_image_copy_file(&self, page: usize, index: usize) -> Result<(&'static str, Vec<u8>), String> {
        let editor = self.editor.as_ref().ok_or("the document can't be read")?;
        let img = self.page_images(page).into_iter().nth(index).ok_or_else(|| format!("page {} has no image {}", page + 1, index + 1))?;
        let object = img.object.ok_or("the image has no object")?;
        let picture = if img.is_form { picture_in_form(&editor.cos, object).ok_or("this artwork holds no picture")? } else { object };
        pdfcraft_create::image_file(&editor.cos, picture)
    }

    /// Copy Image: picture `index` on `page` at its own resolution, as straight (unpremultiplied)
    /// RGBA pixels (width, height, pixels) for the clipboard. Soft masks become alpha.
    pub fn page_image_rgba(&self, page: usize, index: usize) -> Result<(u32, u32, Vec<u8>), String> {
        let (_, bytes) = self.page_image_copy_file(page, index)?;
        let opts = craft_image_codecs::DecodeOptions {
            limits: craft_image_codecs::Limits { max_pixels: MAX_COPY_PIXELS, max_alloc: MAX_COPY_PIXELS * 4, ..Default::default() },
            ..Default::default()
        };
        let img = craft_image_codecs::decode_with(&bytes, &opts).map_err(|e| match e {
            craft_image_codecs::CodecError::LimitExceeded(_) => "the image is too large to copy; use Save Image As".to_string(),
            other => other.to_string(),
        })?;
        let (w, h) = (img.width(), img.height());
        let raw = img.to_rgba8();
        Ok((w, h, raw))
    }

    /// Edit ▸ Copy of an added image (`index` among `page`'s added items): its picture as a file
    /// (extension, bytes), a JPEG or JPEG 2000 file as stored, otherwise a lossless PNG, for
    /// [`Edit::PasteContent`](crate::Edit::PasteContent). Refused when the document doesn't allow
    /// copying.
    pub fn added_image_file(&self, page: usize, index: usize) -> Result<(&'static str, Vec<u8>), String> {
        self.check_copying().map_err(|e| e.to_string())?;
        let editor = self.editor.as_ref().ok_or("the document can't be read")?;
        let item = self.added().iter().filter(|a| a.page == page).nth(index);
        let Some(pdfcraft_edit::Content::Image(img)) = item.map(|a| &a.content) else {
            return Err(format!("item {} on page {} is not an added image", index + 1, page + 1));
        };
        picture_file(&editor.cos, img.image)
    }
}

/// An added image's picture as a file: [`pdfcraft_create::image_file`], except that a JPEG 2000
/// picture, which Add Image stores as the file it was given, is that file.
fn picture_file(cos: &Cos, image: ObjRef) -> Result<(&'static str, Vec<u8>), String> {
    match &*cos.get(image) {
        Object::Stream(s) if s.dict.name(b"Subtype") == Some(b"Image") && s.dict.name(b"Filter") == Some(b"JPXDecode") => Ok(("jp2", s.raw.to_vec())),
        _ => pdfcraft_create::image_file(cos, image),
    }
}

/// Whether image object `image` in `cos` is the picture `file` (as [`picture_file`] writes it).
/// The sizes are compared first, so an unrelated image is not re-encoded to find out.
pub(crate) fn is_picture(cos: &Cos, image: ObjRef, file: &[u8]) -> bool {
    let size = |s: &pdfcraft_cos::Stream| Some((u32::try_from(s.dict.int(b"Width")?).ok()?, u32::try_from(s.dict.int(b"Height")?).ok()?));
    // The object at that number now, not one of an earlier generation of it.
    if cos.generation(image.num) != image.generation {
        return false;
    }
    let stored = match &*cos.get(image) {
        // A JPEG 2000 picture is stored as its file.
        Object::Stream(s) if s.dict.name(b"Subtype") == Some(b"Image") && s.dict.name(b"Filter") == Some(b"JPXDecode") => return s.raw[..] == *file,
        Object::Stream(s) if s.dict.name(b"Subtype") == Some(b"Image") => size(s),
        _ => return false,
    };
    let given = craft_image_codecs::probe_size(file).ok().or_else(|| craft_image_codecs::decode(file).ok().map(|img| (img.width(), img.height())));
    stored.is_some() && stored == given && picture_file(cos, image).is_ok_and(|(_, data)| data == file)
}

/// The image object an added image in `cos` already draws picture `file` from, if any: where a
/// second paste from another document finds the first one's.
pub(crate) fn added_picture(cos: &Cos, file: &[u8]) -> Option<ObjRef> {
    let mut seen = std::collections::HashSet::new();
    pdfcraft_edit::list_added(cos).into_iter().find_map(|a| match a.content {
        pdfcraft_edit::Content::Image(img) if seen.insert(img.image) && is_picture(cos, img.image, file) => Some(img.image),
        _ => None,
    })
}

/// The largest raster image Form `form` draws through its resources (nested Forms included).
pub(crate) fn picture_in_form(cos: &Cos, form: ObjRef) -> Option<ObjRef> {
    let mut seen = HashSet::from([form]);
    let mut best: Option<(u64, ObjRef)> = None;
    let res = resources(cos, form)?;
    collect(cos, &res, 0, &mut seen, &mut best);
    best.map(|(_, r)| r)
}

fn resources(cos: &Cos, stream: ObjRef) -> Option<Dict> {
    match &*cos.get(stream) {
        Object::Stream(s) => s.dict.get(b"Resources").map(|r| cos.resolve(r)).and_then(|r| r.as_dict().cloned()),
        _ => None,
    }
}

fn collect(cos: &Cos, res: &Dict, depth: usize, seen: &mut HashSet<ObjRef>, best: &mut Option<(u64, ObjRef)>) {
    if depth > MAX_FORM_DEPTH {
        return;
    }
    let Some(xobjects) = res.get(b"XObject").map(|x| cos.resolve(x)).and_then(|x| x.as_dict().cloned()) else { return };
    for (_, v) in xobjects.iter() {
        let Some(r) = v.as_ref() else { continue };
        if !seen.insert(r) {
            continue;
        }
        let obj = cos.get(r);
        let Object::Stream(s) = &*obj else { continue };
        match s.dict.name(b"Subtype") {
            Some(b"Image") => {
                let px = |k: &[u8]| u64::try_from(s.dict.int(k).unwrap_or(0)).unwrap_or(0);
                let size = px(b"Width").saturating_mul(px(b"Height"));
                if size > 0 && best.is_none_or(|(b, _)| size > b) {
                    *best = Some((size, r));
                }
            }
            Some(b"Form") => {
                if let Some(inner) = resources(cos, r) {
                    collect(cos, &inner, depth + 1, seen, best);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Dict, HashSet, MAX_FORM_DEPTH, ObjRef, collect, is_picture, picture_in_form, resources};
    use std::sync::Arc;

    #[test]
    fn generation_mismatch_form_recursion_and_depth_limit_are_handled() {
        let bytes = Arc::new(
            pdfcraft_testkit::Pdf::new()
                .obj("<< /Type /Catalog /Pages 2 0 R >>")
                .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] >>")
                .obj("<< /Type /Page /Parent 2 0 R >>")
                .stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << /XObject << /Sub 5 0 R /Dup 5 0 R /Other 6 0 R >> >>", b"")
                .stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << /XObject << /Img 7 0 R >> >>", b"")
                .stream("/Type /XObject /Subtype /PS", b"")
                .stream("/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8", b"\x00\x00\x00\x00")
                .build(),
        );
        let cos = pdfcraft_cos::Document::open(bytes).unwrap();
        assert!(!is_picture(&cos, ObjRef::new(7, 1), b""));
        assert!(resources(&cos, ObjRef::new(1, 0)).is_none());
        let mut seen = HashSet::new();
        let mut best = None;
        collect(&cos, &Dict::new(), MAX_FORM_DEPTH + 1, &mut seen, &mut best);
        assert!(best.is_none());
        assert_eq!(picture_in_form(&cos, ObjRef::new(4, 0)), Some(ObjRef::new(7, 0)));
    }

    #[test]
    fn inline_images_decode_errors_limit_exceeded_and_resource_less_form_are_handled() {
        use super::pictures;
        use crate::Session;

        // Nested Form without `/Resources` exercises the None branch in `collect`.
        let no_res_bytes = Arc::new(
            pdfcraft_testkit::Pdf::new()
                .obj("<< /Type /Catalog /Pages 2 0 R >>")
                .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] >>")
                .obj("<< /Type /Page /Parent 2 0 R >>")
                .stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << /XObject << /Empty 5 0 R >> >>", b"")
                .stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10]", b"")
                .build(),
        );
        let no_res_cos = pdfcraft_cos::Document::open(no_res_bytes).unwrap();
        assert_eq!(picture_in_form(&no_res_cos, ObjRef::new(4, 0)), None);

        // Direct stream XObject (no object ref) is ignored by `pictures` and `page_image_at`.
        // Oversized JPEG SOF0 (9000x9000 > MAX_COPY_PIXELS) hits `LimitExceeded`, and corrupt JPEG hits `other`.
        let huge_jpg: &[u8] = &[0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x23, 0x28, 0x23, 0x28, 0x01, 0x01, 0x11, 0x00, 0xFF, 0xD9];
        let bad_jpg: &[u8] = b"\xFF\xD8\xFF\x00notjpeg";
        let page_bytes = Arc::new(
            pdfcraft_testkit::Pdf::new()
                .obj("<< /Type /Catalog /Pages 2 0 R >>")
                .obj("<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 /MediaBox [0 0 100 100] >>")
                .obj("<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>")
                .stream("", b"q 80 0 0 80 10 10 cm /ImDirect Do Q")
                .obj("<< /Type /Page /Parent 2 0 R /Resources << /XObject << /Big 6 0 R /Bad 7 0 R >> >> /Contents 8 0 R >>")
                .stream(
                    "/Type /XObject /Subtype /Image /Width 9000 /Height 9000 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode",
                    huge_jpg,
                )
                .stream("/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode", bad_jpg)
                .stream("", b"q 20 0 0 20 0 0 cm /Big Do Q q 20 0 0 20 30 0 cm /Bad Do Q")
                .build(),
        );
        let attach_direct = |cos: &mut pdfcraft_cos::Document| {
            let page0 = pdfcraft_model::pages(cos)[0].obj;
            let mut img = pdfcraft_cos::Dict::new();
            img.set(b"Type".to_vec(), pdfcraft_cos::Object::name("XObject"));
            img.set(b"Subtype".to_vec(), pdfcraft_cos::Object::name("Image"));
            img.set(b"Width".to_vec(), pdfcraft_cos::Object::Int(2));
            img.set(b"Height".to_vec(), pdfcraft_cos::Object::Int(2));
            img.set(b"ColorSpace".to_vec(), pdfcraft_cos::Object::name("DeviceGray"));
            img.set(b"BitsPerComponent".to_vec(), pdfcraft_cos::Object::Int(8));
            let mut xobj = pdfcraft_cos::Dict::new();
            xobj.set(b"ImDirect".to_vec(), pdfcraft_cos::Object::Stream(pdfcraft_cos::Stream::from_raw(img, vec![255; 4])));
            let mut res = pdfcraft_cos::Dict::new();
            res.set(b"XObject".to_vec(), pdfcraft_cos::Object::Dict(xobj));
            cos.update_dict(page0, |d| d.set(b"Resources".to_vec(), pdfcraft_cos::Object::Dict(res))).unwrap();
        };
        let mut cos = pdfcraft_cos::Document::open(page_bytes.clone()).unwrap();
        attach_direct(&mut cos);
        assert!(pictures(&cos, 0).is_empty());

        let mut s = Session::new();
        let id = s.open("copy.pdf", None, page_bytes, None).unwrap();
        attach_direct(&mut s.doc_mut(id).unwrap().editor.as_mut().unwrap().cos);
        let doc = s.get(id).unwrap();
        assert_eq!(doc.page_image_at(0, [50.0, 50.0]), None);
        let limit_err = doc.page_image_rgba(1, 0).unwrap_err();
        assert!(limit_err.contains("too large"), "{limit_err}");
        let bad_err = doc.page_image_rgba(1, 1).unwrap_err();
        assert!(!bad_err.is_empty());
    }
}
