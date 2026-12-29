//! Export a PDF ▸ Image ▸ Export all images, and Edit ▸ Save image as: the images that pages
//! use, as files. JPEG images are written unchanged; other images, and JPEG images with
//! transparency or with CMYK samples a viewer would read inverted, are decoded and written as PNG with their soft mask, stencil mask or colour
//! key as alpha. Images PdfCraft can't decode yet (JPEG 2000, separations) are
//! reported, never silently left out.

use std::collections::HashSet;

use pdfcraft_cos::{Dict, Document, ImageBudget, MAX_DECODED, ObjRef, Object, Stream};
use pdfcraft_filters::FilterError;

/// One image, ready to write.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedImage {
    /// 0-based page the image was first found on.
    pub page: usize,
    pub object: ObjRef,
    pub width: u32,
    pub height: u32,
    /// "jpg" or "png".
    pub extension: &'static str,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImageExport {
    pub images: Vec<ExtractedImage>,
    /// Images left out: (page, object, why).
    pub skipped: Vec<(usize, ObjRef, String)>,
}

/// Images larger than this many pixels are skipped (memory).
const MAX_PIXELS: u64 = 100_000_000;

/// What one export may hold of the files it makes: they are all in memory until it ends, and a file
/// of a few KB can make gigabytes of PNG. Images past it are left out, with the reason.
const MAX_EXPORT_BYTES: usize = 2 << 30;

/// What an export of a file of `file_bytes` may hold: twice the file if that is more than
/// [`MAX_EXPORT_BYTES`], so that a file of large images is exported whole.
pub(crate) fn export_bytes(file_bytes: usize) -> usize {
    MAX_EXPORT_BYTES.max(file_bytes.saturating_mul(2))
}

/// The images of `pages` (0-based; each image once, on the first page using it), skipping
/// those with fewer than `min_side` pixels on their shorter side.
pub fn extract_images(doc: &Document, pages: &[usize], min_side: u32) -> ImageExport {
    extract_images_within(doc, pages, min_side, &mut ImageBudget::new(doc), export_bytes(doc.bytes().len()))
}

/// [`extract_images`] within `budget`, and holding `max_bytes` of files. An image past either is
/// left out, with the reason.
pub(crate) fn extract_images_within(doc: &Document, pages: &[usize], min_side: u32, budget: &mut ImageBudget, max_bytes: usize) -> ImageExport {
    let all = pdfcraft_model::pages(doc);
    let mut out = ImageExport::default();
    let mut seen = HashSet::new();
    let mut held = 0usize;
    for &p in pages {
        let Some(page) = all.get(p) else { continue };
        let mut refs = Vec::new();
        if let Some(res) = page.dict.get(b"Resources").map(|r| doc.resolve(r)).and_then(|r| r.as_dict().cloned()) {
            collect(doc, &res, 0, &mut HashSet::new(), &mut refs);
        }
        for r in refs {
            if !seen.insert(r) {
                continue;
            }
            let obj = doc.get(r);
            let Object::Stream(s) = &*obj else { continue };
            let (w, h) = (s.dict.int(b"Width").unwrap_or(0), s.dict.int(b"Height").unwrap_or(0));
            if w <= 0 || h <= 0 || (w.min(h) as u64) < min_side as u64 {
                continue;
            }
            if held >= max_bytes {
                out.skipped.push((p, r, "more images than one export can hold".into()));
                continue;
            }
            match image(doc, s, budget) {
                Ok((extension, data)) => {
                    held = held.saturating_add(data.len());
                    out.images.push(ExtractedImage { page: p, object: r, width: w as u32, height: h as u32, extension, data });
                }
                Err(why) => out.skipped.push((p, r, why)),
            }
        }
    }
    out
}

/// One image XObject as a file: JPEG as is, else PNG ("Save image as").
pub fn image_file(doc: &Document, image: ObjRef) -> Result<(&'static str, Vec<u8>), String> {
    image_file_within(doc, image, &mut ImageBudget::new(doc))
}

/// [`image_file`] within `budget`, for a caller making a file of many images.
pub fn image_file_within(doc: &Document, image: ObjRef, budget: &mut ImageBudget) -> Result<(&'static str, Vec<u8>), String> {
    match &*doc.get(image) {
        Object::Stream(s) if s.dict.name(b"Subtype") == Some(b"Image") => self::image(doc, s, budget),
        _ => Err("not an image".into()),
    }
}

/// The image XObjects reachable from `res`, through form XObjects, in resource order.
fn collect(doc: &Document, res: &Dict, depth: usize, forms: &mut HashSet<ObjRef>, out: &mut Vec<ObjRef>) {
    if depth > 12 {
        return;
    }
    let Some(xobjects) = res.get(b"XObject").map(|x| doc.resolve(x)).and_then(|x| x.as_dict().cloned()) else { return };
    for (_, v) in xobjects.iter() {
        let Some(r) = v.as_ref() else { continue };
        let obj = doc.get(r);
        let Object::Stream(s) = &*obj else { continue };
        match s.dict.name(b"Subtype") {
            Some(b"Image") => out.push(r),
            Some(b"Form") if forms.insert(r) => {
                if let Some(inner) = s.dict.get(b"Resources").map(|x| doc.resolve(x)).and_then(|x| x.as_dict().cloned()) {
                    collect(doc, &inner, depth + 1, forms, out);
                }
            }
            _ => {}
        }
    }
}

fn filters(s: &Stream) -> Vec<Vec<u8>> {
    match s.dict.get(b"Filter") {
        Some(Object::Name(n)) => vec![n.to_vec()],
        Some(Object::Array(a)) => a.iter().filter_map(|f| f.as_name().map(<[u8]>::to_vec)).collect(),
        _ => Vec::new(),
    }
}

/// The samples of image `s`, decoded ([`ImageBudget::decode`]): through its filters, with a
/// `/DecodeParms` dictionary given by reference, or as an array's entry, or with numbers inside by
/// reference, read too (a predictor given so would otherwise be lost); a CCITT fax or JBIG2 image
/// through its decoder too, behind other filters as well, a JBIG2 image with its `/JBIG2Globals`.
/// A JBIG2 page has to be the image's size, which the caller checked against the export's limit,
/// before the page is decoded.
fn decoded(doc: &Document, s: &Stream, budget: &mut ImageBudget) -> Result<Vec<u8>, String> {
    budget.decode(doc, s, MAX_DECODED).map_err(|e| e.to_string())
}

/// The file for one image: its JPEG data as is, or a PNG. An image with transparency (a soft
/// mask, a stencil `/Mask` or a colour-key `/Mask`) is always a PNG with that transparency as
/// alpha, JPEG images included, so cut-out images keep their transparent background.
fn image(doc: &Document, s: &Stream, budget: &mut ImageBudget) -> Result<(&'static str, Vec<u8>), String> {
    let f = filters(s);
    let jpeg = matches!(f.last().map(Vec::as_slice), Some(b"DCTDecode" | b"DCT"));
    if matches!(f.last().map(Vec::as_slice), Some(b"JPXDecode")) {
        return Err("JPEG 2000 images can't be exported yet".into());
    }
    // Decode only the stages before DCT, within the same work budget as other image filters.
    // The JPEG decoder and as-is export below both need the unwrapped JPEG bytes.
    let jpeg_data = if jpeg && f.len() > 1 {
        let direct = doc.with_direct_parms(s);
        let chain = direct.filters();
        let Some(((pdfcraft_filters::Filter::Dct, _), prefix)) = chain.split_last() else { return Err("invalid JPEG filter chain".into()) };
        std::borrow::Cow::Owned(budget.decode_chain(prefix, &s.raw, MAX_DECODED).map_err(|e| e.to_string())?)
    } else {
        std::borrow::Cow::Borrowed(s.raw.as_ref())
    };
    let as_is = || Ok(("jpg", jpeg_data.to_vec()));
    let (w, h) = (s.dict.int(b"Width").unwrap_or(0), s.dict.int(b"Height").unwrap_or(0));
    let Some((w, h)) = size(w, h) else {
        return match () {
            _ if jpeg => as_is(),
            _ if w <= 0 || h <= 0 => Err("the image has no size".into()),
            _ => Err(format!("{w} × {h} is too large to export")),
        };
    };
    let mask = s.dict.get(b"ImageMask").is_some_and(|m| matches!(&*doc.resolve(m), Object::Bool(true)));
    // A stencil mask (`ImageMask true`) has no /SMask or /Mask of its own (8.9.6.2).
    let refused = budget.refused();
    let mut alpha = if mask { None } else { soft_mask(doc, s, w, h, budget).or_else(|| stencil_mask(doc, s, w, h, budget)) };
    // Without its mask the image would come out opaque, showing what the mask hides.
    if budget.refused() > refused {
        return Err(FilterError::Spent.to_string());
    }
    let key = if mask { None } else { colour_key(doc, s) };
    // Keep the existing JPEG and stencil-mask Decode handling separate from lossless colour images.
    let endpoint = |value: Option<&Object>| value.map(|v| doc.resolve(v)).and_then(|v| v.as_f64()).filter(|v| v.is_finite());
    let inverted = (jpeg || mask)
        && s.dict
            .get(b"Decode")
            .map(|d| doc.resolve(d))
            // Both ends have to be finite numbers, as for lossless images, or the default mapping stands.
            .and_then(|d| {
                let a = d.as_array()?;
                Some(endpoint(a.first())? > endpoint(a.get(1))?)
            })
            .unwrap_or(false);
    // In a PDF a CMYK JPEG's samples are ink amounts unless /Decode inverts them, while image
    // viewers read a CMYK JPEG file as inverted (Adobe's convention): as is, it would show as
    // a negative. The space is read once: an indexed one's lookup table is paid for each time.
    let read = (jpeg && !inverted).then(|| space(doc, s.dict.get(b"ColorSpace"), budget));
    let as_is_negative = matches!(read, Some(Ok(Space::Cmyk)));
    if jpeg && alpha.is_none() && key.is_none() && !as_is_negative {
        return as_is();
    }
    let mut space = match read {
        _ if mask => Space::Gray,
        Some(read) => read?,
        None => space(doc, s.dict.get(b"ColorSpace"), budget)?,
    };
    let (samples, bpc) = if jpeg {
        if !budget.pay_jpeg((w as u64).saturating_mul(h as u64).saturating_mul(space.components() as u64), &jpeg_data) {
            return Err(FilterError::Spent.to_string());
        }
        // Grey, RGB or CMYK samples (YCCK is converted); a JPEG that doesn't decode, or an
        // indexed one (not valid), is written as is, without its transparency.
        let Some((samples, decoded)) = jpeg_samples(&jpeg_data, &space, w, h) else { return as_is() };
        space = decoded;
        (samples, 8)
    } else {
        let data = decoded(doc, s, budget)?;
        let bpc = if mask { 1 } else { s.dict.int(b"BitsPerComponent").unwrap_or(8) };
        let bpc = match bpc {
            1 => 1,
            2 => 2,
            4 => 4,
            8 => 8,
            16 => 16,
            other => return Err(format!("{other} bits per component isn't supported")),
        };
        (unpack(&data, w, h, space.components(), bpc).ok_or("the image data is shorter than its size says")?, bpc)
    };
    let n = space.components();
    let decode = if jpeg || mask { None } else { decode(doc, s, n) };
    if alpha.is_none() {
        alpha = key.and_then(|k| keyed_alpha(&samples, n, bpc, &k));
    }
    if jpeg && alpha.is_none() && !as_is_negative {
        return as_is();
    }
    let invert = inverted ^ mask; // a stencil mask paints its 0 samples
    // `unpack` keeps only the high byte at 16 bits, so Decode uses an effective maximum of 255 too.
    let max = (1u32 << bpc.min(8)) - 1;
    let mut rgb = Vec::with_capacity(w * h * 3);
    for px in samples.chunks_exact(n) {
        let decoded = |i: usize| {
            decode.as_ref().and_then(|pairs| pairs.get(i)).map(|&[lo, hi]| {
                let t = f64::from(px.get(i).copied().unwrap_or(0)) / f64::from(max);
                // Avoid overflowing hi - lo for finite endpoints with opposite signs.
                (1.0 - t) * lo + t * hi
            })
        };
        let v = |i: usize| {
            if let Some(value) = decoded(i) {
                return (value.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
            let x = (px.get(i).copied().unwrap_or(0) as u32 * 255 / max) as u8;
            if invert { 255 - x } else { x }
        };
        match &space {
            Space::Gray => rgb.extend_from_slice(&[v(0); 3]),
            Space::Rgb => rgb.extend_from_slice(&[v(0), v(1), v(2)]),
            Space::Cmyk => rgb.extend_from_slice(&cmyk(v(0), v(1), v(2), v(3))),
            Space::Indexed(base, hival, table) => {
                // Explicit Decode maps into index units, rounded then clipped (8.6.6.3).
                // Without Decode, retain raw indices rather than normalizing to hival.
                let i = match decoded(0) {
                    Some(value) => value.round().clamp(0.0, f64::from(*hival)) as usize,
                    None => px.first().copied().unwrap_or(0).min(*hival) as usize,
                };
                let k = base.components();
                let e = table.get(i * k..i * k + k).unwrap_or(&[0, 0, 0, 0][..k]);
                rgb.extend_from_slice(&match **base {
                    Space::Gray => [e[0]; 3],
                    Space::Cmyk => cmyk(e[0], e[1], e[2], e[3]),
                    _ => [e[0], e[1], e[2]],
                });
            }
        }
    }
    if let (Some(a), Some(matte)) = (alpha.as_deref(), matte(doc, s, &space)) {
        unpremultiply(&mut rgb, a, matte);
    }
    png(w as u32, h as u32, &rgb, alpha.as_deref()).map(|p| ("png", p))
}

/// The explicit Decode intervals for a lossless colour image (8.9.5.2, Table 90).
///
/// A malformed array (not an array, the wrong length, a non-number or non-finite entry) gives
/// the default mapping, so the image still exports.
fn decode(doc: &Document, s: &Stream, n: usize) -> Option<Vec<[f64; 2]>> {
    let value = doc.resolve(s.dict.get(b"Decode")?);
    let values = value.as_array()?;
    if Some(values.len()) != n.checked_mul(2) {
        return None;
    }
    let endpoint = |value: &Object| doc.resolve(value).as_f64().filter(|v| v.is_finite());
    let mut pairs = Vec::with_capacity(n);
    for [lo, hi] in values.as_chunks::<2>().0 {
        pairs.push([endpoint(lo)?, endpoint(hi)?]);
    }
    Some(pairs)
}

/// Width and height as sizes, when both are positive and the image is at most `MAX_PIXELS`.
fn size(w: i64, h: i64) -> Option<(usize, usize)> {
    let (w, h) = (usize::try_from(w).ok()?, usize::try_from(h).ok()?);
    let pixels = (w as u64).checked_mul(h as u64)?;
    (w > 0 && h > 0 && pixels <= MAX_PIXELS).then_some((w, h))
}

#[cfg(test)]
thread_local! {
    /// JPEGs decoded whole, for the tests that keep one from being decoded for nothing.
    pub(crate) static JPEGS_DECODED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The size a JPEG's header gives, which is what decoding it goes by, whatever its dictionary
/// says: an image of one pixel can hold a header of 500 megapixels. `None`, as for a JPEG that
/// can't be read, when its metadata would take the decoder quadratic time
/// ([`decodable_metadata`](crate::upright_image::decodable_metadata)).
fn jpeg_size(data: &[u8]) -> Option<(usize, usize)> {
    if !crate::upright_image::decodable_metadata(data) {
        return None;
    }
    let mut size = None;
    let _ = craft_image_codecs::jpeg_probe::walk_jpeg_segments(data, |marker, _span, seg| {
        if craft_image_codecs::jpeg_probe::is_sof_marker(marker) {
            if let Some(&[_, h0, h1, w0, w1, ..]) = seg.get(..5) {
                size = Some((usize::from(u16::from_be_bytes([w0, w1])), usize::from(u16::from_be_bytes([h0, h1]))));
            }
            return Ok(craft_image_codecs::jpeg_probe::JpegVisit::Stop);
        }
        Ok(craft_image_codecs::jpeg_probe::JpegVisit::Continue)
    });
    size
}

/// JPEG `data`, decoded, if its header says it is `w` × `h` and within [`MAX_PIXELS`].
fn jpeg_of_size(data: &[u8], w: usize, h: usize, transform: Option<u8>) -> Option<craft_jpeg::Decoded> {
    if jpeg_size(data)? != (w, h) {
        return None;
    }
    let pixels = (w as u64) * (h as u64);
    if pixels > MAX_PIXELS {
        return None;
    }
    #[cfg(test)]
    JPEGS_DECODED.with(|n| n.set(n.get() + 1));
    let mut limits = craft_jpeg::Limits::default();
    limits.max_pixels = pixels;
    craft_jpeg::decode(data, &limits, transform).ok()
}

fn convert_jpeg_samples(samples: craft_jpeg::Samples, components: u8, space: &Space) -> Option<(Vec<u8>, Space)> {
    let craft_jpeg::Samples::U8(px) = samples else { return None };
    Some(match space {
        Space::Gray => {
            let gray = match components {
                1 => px,
                3 => px.as_chunks::<3>().0.iter().copied().map(luma).collect(),
                4 => px.as_chunks::<4>().0.iter().map(|&p| luma(cmyk_subtractive(p))).collect(),
                _ => return None,
            };
            (gray, Space::Gray)
        }
        _ => {
            let rgb = match components {
                3 => px,
                1 => px.into_iter().flat_map(|g| [g, g, g]).collect(),
                4 => px.as_chunks::<4>().0.iter().copied().flat_map(cmyk_subtractive).collect(),
                _ => return None,
            };
            (rgb, Space::Rgb)
        }
    })
}

/// Strip excess Extended XMP chunks when `data` exceeds the JPEG decoder's metadata bound.
fn jpeg_without_excess_xmp(data: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if crate::upright_image::decodable_metadata(data) {
        std::borrow::Cow::Borrowed(data)
    } else {
        std::borrow::Cow::Owned(crate::upright_image::without_extended_xmp(data))
    }
}

/// A JPEG's samples (8 bits): grey for a grey image, CMYK as stored for a CMYK one, else RGB,
/// with the space they are in.
fn jpeg_samples(data: &[u8], space: &Space, w: usize, h: usize) -> Option<(Vec<u8>, Space)> {
    match space {
        Space::Indexed(..) => return None,
        Space::Cmyk => return cmyk_jpeg_samples(data, w, h).map(|px| (px, Space::Cmyk)),
        _ => {}
    }
    // Past the decoder's metadata bound, drop the Extended XMP chunks rather than the mask:
    // decoded as it stands, an over-chunked JPEG is written as is, without its /SMask.
    let data = jpeg_without_excess_xmp(data);
    let dec = jpeg_of_size(&data, w, h, None)?;
    convert_jpeg_samples(dec.samples, dec.components, space)
}

/// A four-component JPEG's CMYK samples as the page reads them: as stored, not inverted the way
/// a decoder converting to RGB inverts them, with YCCK converted to CMYK.
fn adobe_transform(data: &[u8]) -> Option<u8> {
    let mut transform = None;
    let _ = craft_image_codecs::jpeg_probe::walk_jpeg_segments(data, |marker, _span, seg| {
        if marker == 0xEE && seg.starts_with(b"Adobe") && seg.len() >= 12 {
            transform = Some(seg[11]);
            return Ok(craft_image_codecs::jpeg_probe::JpegVisit::Stop);
        }
        Ok(craft_image_codecs::jpeg_probe::JpegVisit::Continue)
    });
    transform
}

fn finish_cmyk_samples(decoded: craft_jpeg::Decoded, w: usize, h: usize) -> Option<Vec<u8>> {
    if decoded.width as usize != w || decoded.height as usize != h || decoded.components != 4 {
        return None;
    }
    let craft_jpeg::Samples::U8(mut px) = decoded.samples else { return None };
    if px.len() != w.checked_mul(h)?.checked_mul(4)? {
        return None;
    }
    for b in &mut px {
        *b = 255 - *b;
    }
    Some(px)
}

fn cmyk_jpeg_samples(data: &[u8], w: usize, h: usize) -> Option<Vec<u8>> {
    // Past the decoder's metadata bound, decode the image without its Extended XMP chunks
    // rather than not at all: written out as stored, a CMYK JPEG shows inverted colours.
    let data = jpeg_without_excess_xmp(data);
    let transform = adobe_transform(&data);
    let decoded = jpeg_of_size(&data, w, h, transform)?;
    finish_cmyk_samples(decoded, w, h)
}

/// The colour-key `/Mask` (8.9.6.4): a [min max] pair per colour component, in sample values.
fn colour_key(doc: &Document, s: &Stream) -> Option<Vec<(u32, u32)>> {
    let m = doc.resolve(s.dict.get(b"Mask")?);
    let a = m.as_array()?;
    let v: Vec<u32> = a.iter().map(|o| doc.resolve(o).as_f64().map(|f| f.clamp(0.0, 65_535.0) as u32)).collect::<Option<_>>()?;
    (!v.is_empty() && v.len().is_multiple_of(2)).then(|| v.as_chunks::<2>().0.iter().map(|&[lo, hi]| (lo, hi)).collect())
}

/// Alpha from a colour key: pixels whose every component falls in its range are transparent.
fn keyed_alpha(samples: &[u8], n: usize, bpc: usize, key: &[(u32, u32)]) -> Option<Vec<u8>> {
    if key.len() != n {
        return None;
    }
    // 16-bit samples keep their high byte (see `unpack`), so compare the ranges' high bytes.
    let shift = if bpc == 16 { 8 } else { 0 };
    Some(
        samples
            .chunks_exact(n)
            .map(|px| {
                let hidden = px.iter().zip(key).all(|(&c, &(lo, hi))| (lo >> shift..=hi >> shift).contains(&(c as u32)));
                if hidden { 0 } else { 255 }
            })
            .collect(),
    )
}

/// The `/Matte` colour of the image's soft mask (11.6.5.3), for grey and RGB images: the colour
/// the image samples were pre-blended with.
fn matte(doc: &Document, s: &Stream, space: &Space) -> Option<Vec<u8>> {
    let r = s.dict.get(b"SMask")?.as_ref()?;
    let obj = doc.get(r);
    let Object::Stream(m) = &*obj else { return None };
    let a = doc.resolve(m.dict.get(b"Matte")?);
    let v: Vec<u8> =
        a.as_array()?.iter().map(|o| doc.resolve(o).as_f64().map(|f| (f.clamp(0.0, 1.0) * 255.0).round() as u8)).collect::<Option<_>>()?;
    match (space, v.len()) {
        (Space::Gray, 1) => Some(vec![v[0]; 3]),
        (Space::Rgb, 3) => Some(v),
        _ => None,
    }
}

/// Undo a pre-blend with `matte`: c = m + (c′ − m) / α.
fn unpremultiply(rgb: &mut [u8], alpha: &[u8], matte: Vec<u8>) {
    for (px, &a) in rgb.as_chunks_mut::<3>().0.iter_mut().zip(alpha) {
        if a == 0 {
            continue;
        }
        for (c, &m) in px.iter_mut().zip(&matte) {
            let v = m as i32 + (*c as i32 - m as i32) * 255 / a as i32;
            *c = v.clamp(0, 255) as u8;
        }
    }
}

#[derive(Clone, Debug)]
enum Space {
    Gray,
    Rgb,
    Cmyk,
    /// Base space, highest valid palette index, and lookup table.
    Indexed(Box<Space>, u8, Vec<u8>),
}

impl Space {
    fn components(&self) -> usize {
        match self {
            Space::Gray | Space::Indexed(..) => 1,
            Space::Rgb => 3,
            Space::Cmyk => 4,
        }
    }
}

/// A lookup table holds at most 256 entries of 4 bytes; decoding stops well past that.
const MAX_LOOKUP: usize = 64 << 10;

/// The colour space `cs` names; an indexed one's lookup table is read within `budget`, as the
/// image's samples are, since each image reads it again and its filters can do work that makes
/// nothing.
fn space(doc: &Document, cs: Option<&Object>, budget: &mut ImageBudget) -> Result<Space, String> {
    let Some(cs) = cs else { return Err("the image has no colour space".into()) };
    let cs = doc.resolve(cs);
    let unsupported = |n: &[u8]| Err(format!("{} images can't be exported yet", String::from_utf8_lossy(n)));
    match &*cs {
        Object::Name(n) => match n.as_slice() {
            b"DeviceGray" | b"G" | b"CalGray" => Ok(Space::Gray),
            b"DeviceRGB" | b"RGB" | b"CalRGB" => Ok(Space::Rgb),
            b"DeviceCMYK" | b"CMYK" => Ok(Space::Cmyk),
            other => unsupported(other),
        },
        Object::Array(a) => match a.first().and_then(Object::as_name) {
            Some(b"ICCBased") => match a.get(1).map(|s| doc.resolve(s)).as_deref() {
                Some(Object::Stream(icc)) => match icc.dict.int(b"N") {
                    Some(1) => Ok(Space::Gray),
                    Some(3) => Ok(Space::Rgb),
                    Some(4) => Ok(Space::Cmyk),
                    _ => Err("an ICC colour space with an unusual number of components".into()),
                },
                _ => Err("a damaged ICC colour space".into()),
            },
            Some(b"CalGray") => Ok(Space::Gray),
            Some(b"CalRGB") => Ok(Space::Rgb),
            Some(b"Indexed" | b"I") => {
                // Checked before recursing: Indexed is the only space that recurses, so refusing
                // an Indexed base here also ends a cyclic base reference.
                let nested = match a.get(1).map(|b| doc.resolve(b)).as_deref() {
                    Some(Object::Array(b)) => matches!(b.first().and_then(Object::as_name), Some(b"Indexed" | b"I")),
                    Some(Object::Name(n)) => matches!(n.as_slice(), b"Indexed" | b"I"),
                    _ => false,
                };
                if nested {
                    return Err("nested indexed colour spaces aren't valid".into());
                }
                let base = space(doc, a.get(1), budget)?;
                let hival = match a.get(2).map(|value| doc.resolve(value)).as_deref() {
                    Some(Object::Int(value)) if (0..=255).contains(value) => *value as u8,
                    _ => return Err("an indexed colour space with an invalid hival".into()),
                };
                let table = match a.get(3).map(|t| doc.resolve(t)).as_deref() {
                    Some(Object::String(s)) => s.bytes.clone(),
                    // Through its parameters given by reference too, as the image's samples.
                    Some(Object::Stream(t)) => {
                        let refused = budget.refused();
                        match budget.decode_filters(doc, t, MAX_LOOKUP) {
                            Ok(table) => table,
                            Err(_) if budget.refused() > refused => return Err(FilterError::Spent.to_string()),
                            Err(_) => return Err("an indexed colour space with an oversized or damaged lookup table".into()),
                        }
                    }
                    _ => return Err("an indexed colour space without a lookup table".into()),
                };
                Ok(Space::Indexed(Box::new(base), hival, table))
            }
            Some(other) => unsupported(other),
            None => Err("a damaged colour space".into()),
        },
        _ => Err("a damaged colour space".into()),
    }
}

/// Samples as one byte each (16-bit samples keep their high byte).
fn unpack(data: &[u8], w: usize, h: usize, n: usize, bpc: usize) -> Option<Vec<u8>> {
    let row_bits = w.checked_mul(n)?.checked_mul(bpc)?;
    let row = row_bits.div_ceil(8);
    if data.len() < row.checked_mul(h)? {
        return None;
    }
    let out_len = w.checked_mul(h)?.checked_mul(n)?;
    let mut out = Vec::with_capacity(out_len);
    for y in 0..h {
        let r = &data[y * row..(y + 1) * row];
        match bpc {
            8 => out.extend_from_slice(&r[..w * n]),
            16 => out.extend(r.as_chunks::<2>().0.iter().take(w * n).map(|c| c[0])),
            _ => {
                let per = 8 / bpc;
                let m = (1u8 << bpc) - 1;
                for i in 0..w * n {
                    let shift = 8 - bpc * (i % per + 1);
                    out.push((r[i / per] >> shift) & m);
                }
            }
        }
    }
    Some(out)
}

fn cmyk(c: u8, m: u8, y: u8, k: u8) -> [u8; 3] {
    let f = |x: u8| ((255 - x as u32) * (255 - k as u32) / 255) as u8;
    [f(c), f(m), f(y)]
}

/// A JPEG's CMYK sample as RGB by subtraction; unlike `cmyk`, which multiplies.
fn cmyk_subtractive([c, m, y, k]: [u8; 4]) -> [u8; 3] {
    [255 - c.saturating_add(k), 255 - m.saturating_add(k), 255 - y.saturating_add(k)]
}

/// Rec. 709 luma, rounded.
fn luma([r, g, b]: [u8; 3]) -> u8 {
    ((2126 * u32::from(r) + 7152 * u32::from(g) + 722 * u32::from(b) + 5000) / 10_000) as u8
}

/// The soft mask (`/SMask`) as 8-bit alpha, scaled to the image's size when it has another.
fn soft_mask(doc: &Document, s: &Stream, w: usize, h: usize, budget: &mut ImageBudget) -> Option<Vec<u8>> {
    let r = s.dict.get(b"SMask")?.as_ref()?;
    let obj = doc.get(r);
    let Object::Stream(m) = &*obj else { return None };
    gray_plane(doc, m, w, h, budget)
}

/// A stencil `/Mask` (an image mask stream, 8.9.6.3) as 8-bit alpha: its 1 samples (0 with
/// `/Decode [1 0]`) hide the image.
fn stencil_mask(doc: &Document, s: &Stream, w: usize, h: usize, budget: &mut ImageBudget) -> Option<Vec<u8>> {
    let r = s.dict.get(b"Mask")?.as_ref()?;
    let obj = doc.get(r);
    let Object::Stream(m) = &*obj else { return None };
    Some(gray_plane(doc, m, w, h, budget)?.into_iter().map(|v| 255 - v).collect())
}

/// A one-component mask image as 8-bit values (its `/Decode` interval applied), scaled to
/// `w` × `h`. `None` when it can't be decoded (JPEG 2000 masks).
fn gray_plane(doc: &Document, m: &Stream, w: usize, h: usize, budget: &mut ImageBudget) -> Option<Vec<u8>> {
    let (mw, mh) = size(m.dict.int(b"Width")?, m.dict.int(b"Height")?)?;
    let stencil = m.dict.get(b"ImageMask").is_some_and(|v| matches!(&*doc.resolve(v), Object::Bool(true)));
    let f = filters(m);
    let mut px = match f.last().map(Vec::as_slice) {
        Some(b"DCTDecode" | b"DCT") if f.len() == 1 => {
            // Past the allowance the image goes too: `image` sees this one refused.
            if !budget.pay_jpeg((mw as u64).saturating_mul(mh as u64), &m.raw) {
                return None;
            }
            let dec = jpeg_of_size(&m.raw, mw, mh, None)?;
            let craft_jpeg::Samples::U8(px) = dec.samples else { return None };
            match dec.components {
                1 => px,
                3 => px.as_chunks::<3>().0.iter().copied().map(luma).collect(),
                _ => return None,
            }
        }
        Some(b"DCTDecode" | b"DCT" | b"JPXDecode") => return None,
        _ => {
            let bpc = if stencil { 1 } else { m.dict.int(b"BitsPerComponent").unwrap_or(8) };
            let bpc = match bpc {
                1 => 1,
                2 => 2,
                4 => 4,
                8 => 8,
                16 => 16,
                _ => return None,
            };
            let max = (1u32 << bpc.min(8)) - 1;
            unpack(&decoded(doc, m, budget).ok()?, mw, mh, 1, bpc)?.into_iter().map(|v| (v as u32 * 255 / max) as u8).collect()
        }
    };
    if let Some([lo, hi]) = decode(doc, m, 1).and_then(|pairs| pairs.first().copied()) {
        for value in &mut px {
            let t = f64::from(*value) / 255.0;
            *value = (((1.0 - t) * lo + t * hi).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    if (mw, mh) == (w, h) {
        return Some(px);
    }
    let img = image::GrayImage::from_raw(mw as u32, mh as u32, px)?;
    Some(scaled(&img, w as u32, h as u32).into_raw())
}

/// `img` scaled to `w` × `h`. Scaling goes down first, through a buffer of `img`'s width by `h` at
/// 16 bytes a pixel, which a mask of other proportions than its image can make larger than any
/// machine: 100,000 × 1 on an image of 1 × 100,000 asks for 160 GB, and that aborts the process.
/// Such a mask is scaled across first, which holds no more pixels than one of the two has. Past a
/// quarter over the larger of them, so that rounding leaves a mask of its image's shape as it was.
pub(crate) fn scaled(img: &image::GrayImage, w: u32, h: u32) -> image::GrayImage {
    use image::imageops::{FilterType, resize};
    let (mw, mh) = (u64::from(img.width()), u64::from(img.height()));
    let largest = (mw * mh).max(u64::from(w) * u64::from(h));
    if (mw * u64::from(h)).saturating_mul(4) > largest.saturating_mul(5) {
        resize(&resize(img, w, img.height(), FilterType::Triangle), w, h, FilterType::Triangle)
    } else {
        resize(img, w, h, FilterType::Triangle)
    }
}

fn png(w: u32, h: u32, rgb: &[u8], alpha: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let (layout, data) = match alpha {
        Some(a) => (
            craft_image_codecs::ChannelLayout::Rgba,
            rgb.as_chunks::<3>().0.iter().zip(a).flat_map(|(c, a)| [c[0], c[1], c[2], *a]).collect::<Vec<u8>>(),
        ),
        None => (craft_image_codecs::ChannelLayout::Rgb, rgb.to_vec()),
    };
    let img = craft_image_codecs::Image::from_u8(w, h, layout, data).map_err(|e| e.to_string())?;
    let opts = craft_image_codecs::EncodeOptions { png_compression: craft_image_codecs::PngCompression::Fast, ..Default::default() };
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &opts).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpeg_samples_converts_mismatched_components_and_rgb_mask() {
        let rgb_img = craft_image_codecs::Image::from_u8(8, 8, craft_image_codecs::ChannelLayout::Rgb, [120, 200, 40].repeat(64)).unwrap();
        let rgb_jpeg = craft_image_codecs::encode(&rgb_img, craft_image_codecs::Format::Jpeg, &craft_image_codecs::EncodeOptions::default()).unwrap();
        let cmyk_jpeg = crate::tests::flat_four_component_jpeg([0, 100, 200, 20], 0);

        let (gray_from_rgb, space) = jpeg_samples(&rgb_jpeg, &Space::Gray, 8, 8).unwrap();
        assert!(matches!(space, Space::Gray));
        assert_eq!(gray_from_rgb.len(), 64);

        let (gray_from_cmyk, space) = jpeg_samples(&cmyk_jpeg, &Space::Gray, 8, 8).unwrap();
        assert!(matches!(space, Space::Gray));
        assert_eq!(gray_from_cmyk.len(), 64);

        let (rgb_from_cmyk, space) = jpeg_samples(&cmyk_jpeg, &Space::Rgb, 8, 8).unwrap();
        assert!(matches!(space, Space::Rgb));
        assert_eq!(rgb_from_cmyk.len(), 64 * 3);

        let doc = Document::new_empty();
        let mut dict = Dict::new();
        dict.set(b"Width".to_vec(), Object::Int(8));
        dict.set(b"Height".to_vec(), Object::Int(8));
        dict.set(b"Filter".to_vec(), Object::name("DCTDecode"));
        let stream = Stream::from_raw(dict, rgb_jpeg);
        let mut budget = ImageBudget::new(&doc);
        let plane = gray_plane(&doc, &stream, 8, 8, &mut budget).unwrap();
        assert_eq!(plane.len(), 64);
    }

    #[test]
    fn extract_collect_and_image_file_edge_cases() {
        let mut doc = Document::new_empty();
        // Non-image object is rejected by image_file.
        let not_img = doc.add(Object::Int(1));
        assert!(image_file(&doc, not_img).is_err());

        // Oversized lossless image (> MAX_PIXELS).
        let mut big = Dict::new();
        big.set(b"Subtype".to_vec(), Object::name("Image"));
        big.set(b"Width".to_vec(), Object::Int(20_000));
        big.set(b"Height".to_vec(), Object::Int(20_000));
        big.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        let big_ref = doc.add(Object::Stream(Stream::from_raw(big, vec![])));
        assert!(image_file(&doc, big_ref).unwrap_err().contains("too large"));

        // Unsupported BitsPerComponent = 3.
        let mut bad_bpc = Dict::new();
        bad_bpc.set(b"Subtype".to_vec(), Object::name("Image"));
        bad_bpc.set(b"Width".to_vec(), Object::Int(1));
        bad_bpc.set(b"Height".to_vec(), Object::Int(1));
        bad_bpc.set(b"BitsPerComponent".to_vec(), Object::Int(3));
        bad_bpc.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        let bad_bpc_ref = doc.add(Object::Stream(Stream::from_raw(bad_bpc, vec![0])));
        assert!(image_file(&doc, bad_bpc_ref).unwrap_err().contains("bits per component"));

        // Indexed CMYK image exports to PNG.
        let mut idx_cmyk = Dict::new();
        idx_cmyk.set(b"Subtype".to_vec(), Object::name("Image"));
        idx_cmyk.set(b"Width".to_vec(), Object::Int(1));
        idx_cmyk.set(b"Height".to_vec(), Object::Int(1));
        idx_cmyk.set(b"BitsPerComponent".to_vec(), Object::Int(8));
        idx_cmyk.set(
            b"ColorSpace".to_vec(),
            Object::Array(vec![
                Object::name("Indexed"),
                Object::name("DeviceCMYK"),
                Object::Int(0),
                Object::String(pdfcraft_cos::PdfString::literal(vec![0, 128, 255, 0])),
            ]),
        );
        let idx_ref = doc.add(Object::Stream(Stream::from_raw(idx_cmyk, vec![0])));
        assert_eq!(image_file(&doc, idx_ref).unwrap().0, "png");

        // RGB JPEG with wrong-length colour-key /Mask falls back to as_is ("jpg").
        let rgb_img = craft_image_codecs::Image::from_u8(8, 8, craft_image_codecs::ChannelLayout::Rgb, [120, 200, 40].repeat(64)).unwrap();
        let rgb_jpeg = craft_image_codecs::encode(&rgb_img, craft_image_codecs::Format::Jpeg, &craft_image_codecs::EncodeOptions::default()).unwrap();
        let mut keyed_jpg = Dict::new();
        keyed_jpg.set(b"Subtype".to_vec(), Object::name("Image"));
        keyed_jpg.set(b"Width".to_vec(), Object::Int(8));
        keyed_jpg.set(b"Height".to_vec(), Object::Int(8));
        keyed_jpg.set(b"ColorSpace".to_vec(), Object::name("DeviceRGB"));
        keyed_jpg.set(b"Filter".to_vec(), Object::name("DCTDecode"));
        keyed_jpg.set(b"Mask".to_vec(), Object::Array(vec![Object::Int(0), Object::Int(10)]));
        let keyed_ref = doc.add(Object::Stream(Stream::from_raw(keyed_jpg, rgb_jpeg.clone())));
        assert_eq!(image_file(&doc, keyed_ref).unwrap().0, "jpg");

        // Collect: Form XObject containing a form-only image + duplicate ref + unknown Subtype + depth > 12 guard.
        let mut form_only = Dict::new();
        form_only.set(b"Subtype".to_vec(), Object::name("Image"));
        form_only.set(b"Width".to_vec(), Object::Int(1));
        form_only.set(b"Height".to_vec(), Object::Int(1));
        form_only.set(b"BitsPerComponent".to_vec(), Object::Int(8));
        form_only.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        let form_only_ref = doc.add(Object::Stream(Stream::from_raw(form_only, vec![128])));
        let mut other_stream = Dict::new();
        other_stream.set(b"Subtype".to_vec(), Object::name("Other"));
        let other_ref = doc.add(Object::Stream(Stream::from_raw(other_stream, vec![])));
        let mut form_xobj = Dict::new();
        form_xobj.set(b"Im".to_vec(), Object::Ref(idx_ref));
        form_xobj.set(b"ImFormOnly".to_vec(), Object::Ref(form_only_ref));
        let mut form_res = Dict::new();
        form_res.set(b"XObject".to_vec(), Object::Dict(form_xobj));
        let mut form_dict = Dict::new();
        form_dict.set(b"Subtype".to_vec(), Object::name("Form"));
        form_dict.set(b"Resources".to_vec(), Object::Dict(form_res));
        let form_ref = doc.add(Object::Stream(Stream::from_raw(form_dict, vec![])));
        let mut page_xobj = Dict::new();
        page_xobj.set(b"F0".to_vec(), Object::Ref(form_ref));
        page_xobj.set(b"ImDup".to_vec(), Object::Ref(idx_ref));
        page_xobj.set(b"Other".to_vec(), Object::Ref(other_ref));
        let mut page_res = Dict::new();
        page_res.set(b"XObject".to_vec(), Object::Dict(page_xobj));
        let mut tree = crate::Pages::of(&doc).unwrap();
        tree.add(&mut doc, 100.0, 100.0, page_res.clone(), None);
        tree.finish(&mut doc).unwrap();
        let exported = extract_images(&doc, &[0], 1);
        let objects: Vec<ObjRef> = exported.images.iter().map(|i| i.object).collect();
        assert_eq!(objects.len(), 2, "{objects:?}");
        assert_eq!(objects.into_iter().collect::<HashSet<_>>(), HashSet::from([idx_ref, form_only_ref]));
        let mut deep_out = Vec::new();
        collect(&doc, &page_res, 13, &mut HashSet::new(), &mut deep_out);
        assert!(deep_out.is_empty());
    }

    #[test]
    fn extract_spaces_masks_and_jpeg_edge_cases() {
        let mut doc = Document::new_empty();
        let rgb_img = craft_image_codecs::Image::from_u8(8, 8, craft_image_codecs::ChannelLayout::Rgb, [120, 200, 40].repeat(64)).unwrap();
        let rgb_jpeg = craft_image_codecs::encode(&rgb_img, craft_image_codecs::Format::Jpeg, &craft_image_codecs::EncodeOptions::default()).unwrap();

        // JPEG helper edge cases: short SOF, gray->RGB, adobe_transform without APP14, bad components/U16/short CMYK.
        assert_eq!(jpeg_size(&[0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x04, 0x08, 0x00]), None);
        let gray_img = craft_image_codecs::Image::from_u8(8, 8, craft_image_codecs::ChannelLayout::Gray, vec![100; 64]).unwrap();
        let gray_jpeg =
            craft_image_codecs::encode(&gray_img, craft_image_codecs::Format::Jpeg, &craft_image_codecs::EncodeOptions::default()).unwrap();
        assert_eq!(jpeg_samples(&gray_jpeg, &Space::Rgb, 8, 8).unwrap().0.len(), 64 * 3);
        assert_eq!(adobe_transform(&rgb_jpeg), None);
        assert!(cmyk_jpeg_samples(&rgb_jpeg, 8, 8).is_none());
        assert!(convert_jpeg_samples(craft_jpeg::Samples::U16(vec![]), 3, &Space::Rgb).is_none());
        assert!(convert_jpeg_samples(craft_jpeg::Samples::U8(vec![0; 4]), 2, &Space::Gray).is_none());
        assert!(convert_jpeg_samples(craft_jpeg::Samples::U8(vec![0; 4]), 2, &Space::Rgb).is_none());
        let fake_cmyk = |samples| craft_jpeg::Decoded { width: 1, height: 1, components: 4, samples, damaged: false };
        assert!(finish_cmyk_samples(fake_cmyk(craft_jpeg::Samples::U16(vec![])), 1, 1).is_none());
        assert!(finish_cmyk_samples(fake_cmyk(craft_jpeg::Samples::U8(vec![0; 2])), 1, 1).is_none());

        // Matte (RGB & mismatched) and unpremultiply with alpha == 0.
        let mut smask_d = Dict::new();
        smask_d.set(b"Matte".to_vec(), Object::Array(vec![Object::Real(1.0), Object::Real(0.5), Object::Real(0.0)]));
        let smask_ref = doc.add(Object::Stream(Stream::from_raw(smask_d, vec![])));
        let mut img_d = Dict::new();
        img_d.set(b"SMask".to_vec(), Object::Ref(smask_ref));
        let img_s = Stream::from_raw(img_d, vec![]);
        assert_eq!(matte(&doc, &img_s, &Space::Rgb), Some(vec![255, 128, 0]));
        assert_eq!(matte(&doc, &img_s, &Space::Cmyk), None);
        let mut px = [100u8, 100, 100];
        unpremultiply(&mut px, &[0], vec![255, 255, 255]);
        assert_eq!(px, [100, 100, 100]);

        // Space variants: unsupported name/array, ICCBased (N=1, 4, 2, non-stream), Indexed malformed, damaged.
        let mut budget = ImageBudget::new(&doc);
        assert!(space(&doc, Some(&Object::name("Pattern")), &mut budget).is_err());
        let icc_n = |doc: &mut Document, n: i64| {
            let mut d = Dict::new();
            d.set(b"N".to_vec(), Object::Int(n));
            let r = doc.add(Object::Stream(Stream::from_raw(d, vec![])));
            Object::Array(vec![Object::name("ICCBased"), Object::Ref(r)])
        };
        let icc1 = icc_n(&mut doc, 1);
        let icc4 = icc_n(&mut doc, 4);
        let icc2 = icc_n(&mut doc, 2);
        assert!(matches!(space(&doc, Some(&icc1), &mut budget), Ok(Space::Gray)));
        assert!(matches!(space(&doc, Some(&icc4), &mut budget), Ok(Space::Cmyk)));
        assert!(space(&doc, Some(&icc2), &mut budget).is_err());
        assert!(space(&doc, Some(&Object::Array(vec![Object::name("ICCBased"), Object::Int(0)])), &mut budget).is_err());
        assert!(
            space(&doc, Some(&Object::Array(vec![Object::name("Indexed"), Object::Int(42), Object::Int(0), Object::Int(0)])), &mut budget).is_err()
        );
        assert!(
            space(&doc, Some(&Object::Array(vec![Object::name("Indexed"), Object::name("DeviceRGB"), Object::Int(0), Object::Int(42)])), &mut budget)
                .is_err()
        );
        assert!(space(&doc, Some(&Object::Array(vec![Object::name("Separation")])), &mut budget).is_err());
        assert!(space(&doc, Some(&Object::Array(vec![Object::Int(42)])), &mut budget).is_err());
        assert!(space(&doc, Some(&Object::Int(42)), &mut budget).is_err());

        // gray_plane: multi-filter DCT, 4-component DCT, and invalid bpc = 3.
        let mut multi_dct = Dict::new();
        multi_dct.set(b"Width".to_vec(), Object::Int(8));
        multi_dct.set(b"Height".to_vec(), Object::Int(8));
        multi_dct.set(b"Filter".to_vec(), Object::Array(vec![Object::name("FlateDecode"), Object::name("DCTDecode")]));
        assert!(gray_plane(&doc, &Stream::from_raw(multi_dct, vec![]), 8, 8, &mut budget).is_none());

        let cmyk_jpeg = crate::tests::flat_four_component_jpeg([0, 100, 200, 20], 0);
        let mut cmyk_mask = Dict::new();
        cmyk_mask.set(b"Width".to_vec(), Object::Int(8));
        cmyk_mask.set(b"Height".to_vec(), Object::Int(8));
        cmyk_mask.set(b"Filter".to_vec(), Object::name("DCTDecode"));
        assert!(gray_plane(&doc, &Stream::from_raw(cmyk_mask, cmyk_jpeg), 8, 8, &mut budget).is_none());

        let mut bpc3_mask = Dict::new();
        bpc3_mask.set(b"Width".to_vec(), Object::Int(1));
        bpc3_mask.set(b"Height".to_vec(), Object::Int(1));
        bpc3_mask.set(b"BitsPerComponent".to_vec(), Object::Int(3));
        assert!(gray_plane(&doc, &Stream::from_raw(bpc3_mask, vec![0]), 1, 1, &mut budget).is_none());
    }

    #[test]
    fn cmyk_jpeg_refuses_mismatched_size_and_caps_max_pixels() {
        // cmyk_jpeg_samples refuses mismatched SOF dimensions without decoding, and jpeg_of_size caps at MAX_PIXELS.
        let cmyk_8x8 = crate::tests::flat_four_component_jpeg([0, 100, 200, 20], 0);
        JPEGS_DECODED.with(|n| n.set(0));
        assert!(cmyk_jpeg_samples(&cmyk_8x8, 1, 1).is_none());
        assert_eq!(JPEGS_DECODED.with(std::cell::Cell::get), 0);

        let sof_header = |w: u16, h: u16| {
            let [hb0, hb1] = h.to_be_bytes();
            let [wb0, wb1] = w.to_be_bytes();
            // Lossless SOF3 (0xC3): accepted by `jpeg_size` and rejected before buffer allocation by `craft_jpeg::decode`.
            vec![0xFF, 0xD8, 0xFF, 0xC3, 0x00, 0x0B, 0x08, hb0, hb1, wb0, wb1, 0x01, 0x01, 0x11, 0x00]
        };
        JPEGS_DECODED.with(|n| n.set(0));
        assert!(jpeg_of_size(&sof_header(10_001, 10_000), 10_001, 10_000, None).is_none());
        assert_eq!(JPEGS_DECODED.with(std::cell::Cell::get), 0);
        assert!(jpeg_of_size(&sof_header(10_000, 10_000), 10_000, 10_000, None).is_none());
        assert_eq!(JPEGS_DECODED.with(std::cell::Cell::get), 1);
    }

    #[test]
    fn a_form_without_resources_and_a_short_named_dct_mask() {
        let mut doc = Document::new_empty();
        let mut form = Dict::new();
        form.set(b"Subtype".to_vec(), Object::name("Form"));
        let form_ref = doc.add(Object::Stream(Stream::from_raw(form, vec![])));
        let mut xobjects = Dict::new();
        xobjects.set(b"Fm".to_vec(), Object::Ref(form_ref));
        let mut res = Dict::new();
        res.set(b"XObject".to_vec(), Object::Dict(xobjects));
        let (mut forms, mut out) = (HashSet::new(), Vec::new());
        collect(&doc, &res, 0, &mut forms, &mut out);
        assert!(out.is_empty());
        assert!(forms.contains(&form_ref));

        // `/DCT` is the inline-image abbreviation of `/DCTDecode`.
        let gray_img = craft_image_codecs::Image::from_u8(8, 8, craft_image_codecs::ChannelLayout::Gray, vec![90; 64]).unwrap();
        let gray_jpeg =
            craft_image_codecs::encode(&gray_img, craft_image_codecs::Format::Jpeg, &craft_image_codecs::EncodeOptions::default()).unwrap();
        let mut mask = Dict::new();
        mask.set(b"Width".to_vec(), Object::Int(8));
        mask.set(b"Height".to_vec(), Object::Int(8));
        mask.set(b"Filter".to_vec(), Object::name("DCT"));
        let mut budget = ImageBudget::new(&doc);
        assert_eq!(gray_plane(&doc, &Stream::from_raw(mask, gray_jpeg), 8, 8, &mut budget).map(|p| p.len()), Some(64));

        // unpack refuses overflowing dimensions before allocating.
        assert!(unpack(&[], usize::MAX, 1, 2, 1).is_none());
        assert!(unpack(&[], usize::MAX, 2, 1, 8).is_none());
        assert!(unpack(&[], 1, usize::MAX, 2, 8).is_none());
        // Exactly the bytes the size needs are enough, more are ignored and fewer are refused.
        assert_eq!(unpack(&[7, 8], 2, 1, 1, 8), Some(vec![7, 8]));
        assert_eq!(unpack(&[7, 8, 9], 2, 1, 1, 8), Some(vec![7, 8]));
        assert_eq!(unpack(&[7], 2, 1, 1, 8), None);
    }
}
