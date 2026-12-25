//! Clearing the pixels of an image under redaction regions. The image is decoded, every pixel
//! whose footprint intersects a region is set to zero (no ink for image masks), and the result is
//! written as a new image, Flate, or for a one-bit image of one component Group 4, or JBIG2 when it
//! was JBIG2, whichever is smallest; the original object is untouched (other pages may use it).
//! CCITT fax and JBIG2 images decode through `ImageBudget::decode`, but for Group 3 on
//! bytes, which PdfCraft's renderer may draw as other rows, and a JBIG2 page of other rows than the
//! image's. Images whose codec PdfCraft can't decode (DCT, JPX), and those, return `None`, and the
//! caller removes the whole image instead; that is fail-closed. So do images whose data is in
//! another file (`/F`), and those whose pixels the run's allowance can't go through for every
//! region (each region against each pixel is paid for). A copy stored as Group 4 or JBIG2 is
//! decoded again, as a reader decodes it, and must give every pixel cleared that was to be and
//! every other as the original had it; one that doesn't stops the redaction ([`Refusal::Unproven`]).

use pdfcraft_content::{Matrix, overlaps};
use pdfcraft_cos::{Dict, Document, ImageBudget, Object, Stream};

/// Most pixels an image may have to be cleared in place (larger ones are removed), or to be stored
/// again without shared `/JBIG2Globals` (see [`crate::globals::without_dictionary`]).
pub(crate) const MAX_PIXELS: u64 = pdfcraft_cos::MAX_REDACTED_IMAGE_PIXELS;

/// The components of image `s`'s colour space, through any references (`None` when unknown).
pub(crate) fn components(doc: &Document, s: &Stream) -> Option<usize> {
    let cs = crate::globals::followed(doc, s.dict.get(b"ColorSpace")?);
    let cs = &*cs;
    let name = match cs {
        Object::Name(n) => n.as_slice(),
        Object::Array(a) => a.first()?.as_name()?,
        _ => return None,
    };
    Some(match name {
        b"DeviceGray" | b"G" | b"CalGray" | b"Indexed" | b"I" | b"Separation" => 1,
        b"DeviceRGB" | b"RGB" | b"CalRGB" | b"Lab" => 3,
        b"DeviceCMYK" | b"CMYK" => 4,
        b"ICCBased" => {
            // /N lives in the ICC profile stream, and shall be 1, 3 or 4 (ISO 32000-2 §8.6.5.5).
            match &*crate::globals::followed(doc, cs.as_array()?.get(1)?) {
                Object::Stream(icc) => usize::try_from(icc.dict.int(b"N")?).ok().filter(|n| matches!(n, 1 | 3 | 4))?,
                _ => return None,
            }
        }
        _ => return None,
    })
}

/// Why [`clear`] gives no copy.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The image can't be cleared: the caller removes it whole.
    Remove,
    /// Its copy, stored as Group 4 or JBIG2, doesn't decode to the original with exactly the
    /// covered pixels cleared, or can't be decoded again: nothing shows the redaction worked.
    Unproven,
}

/// What clearing an image that can be cleared comes to.
enum Cleared {
    /// No pixel intersects a region.
    Untouched,
    /// The copy with the covered pixels cleared.
    Copy(Stream),
    /// A copy that doesn't read back as cleared ([`Refusal::Unproven`]).
    Unproven,
}

/// `Ok(Some(copy))` with the covered pixels cleared, `Ok(None)` when no pixel intersects.
pub(crate) fn clear(doc: &Document, s: &Stream, ctm: &Matrix, rects: &[[f64; 4]], budget: &mut ImageBudget) -> Result<Option<Stream>, Refusal> {
    match decode_and_clear(doc, s, ctm, rects, budget) {
        None => Err(Refusal::Remove),
        Some(Cleared::Untouched) => Ok(None),
        Some(Cleared::Copy(copy)) => Ok(Some(copy)),
        Some(Cleared::Unproven) => Err(Refusal::Unproven),
    }
}

#[cfg(test)]
thread_local! {
    /// Set by tests to stand in an encoder that ignores the clearing: the copy is coded from the
    /// original samples.
    pub(crate) static IGNORE_CLEARING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The pixels of a `w` × `h` image drawn with `ctm` that `rects` touch: those [`clear`] clears and
/// [`reads_back`] checks.
struct Footprint<'a> {
    ctm: &'a Matrix,
    rects: &'a [[f64; 4]],
    w: usize,
    h: usize,
}

impl Footprint<'_> {
    /// Row `j`'s bounds in image space, which has its origin at the bottom left (row 0 is at the
    /// top), when a region touches the row.
    fn row(&self, j: usize) -> Option<(f64, f64)> {
        let (v0, v1) = (1.0 - (j + 1) as f64 / self.h as f64, 1.0 - j as f64 / self.h as f64);
        let row_box = self.ctm.bbox([0.0, v0, 1.0, v1]);
        self.rects.iter().any(|r| overlaps(*r, row_box, 0.0)).then_some((v0, v1))
    }

    /// Whether a region touches pixel `i` of the row [`Footprint::row`] bounds by `(v0, v1)`. The
    /// bounding box may cover extra pixels for a rotated or skewed image; that conservative
    /// over-clear prevents a touched sample surviving in the file.
    fn pixel(&self, i: usize, (v0, v1): (f64, f64)) -> bool {
        let (u0, u1) = (i as f64 / self.w as f64, (i + 1) as f64 / self.w as f64);
        let pixel_box = self.ctm.bbox([u0, v0, u1, v1]);
        self.rects.iter().any(|r| overlaps(*r, pixel_box, 0.0))
    }

    /// Pays the run's `budget` for going through the pixels once, as [`Footprint::clear`] and
    /// [`reads_back`] do: every region against each row, and against each pixel of a row one
    /// touches. Decoding paid for the pixels alone, which a few bytes of a large image ask for, so
    /// with many regions this is the work that counts. `false` once the allowance is spent: the
    /// image is then refused, as one past it is.
    fn pay(&self, budget: &mut ImageBudget) -> bool {
        let regions = self.rects.len() as u64;
        if !budget.pay_pixels((self.h as u64).saturating_mul(regions)) {
            return false;
        }
        let touched = (0..self.h).filter(|&j| self.row(j).is_some()).count() as u64;
        budget.pay_pixels(touched.saturating_mul(self.w as u64).saturating_mul(regions))
    }

    /// Sets each sample bit of every pixel a region touches in `data` (rows `row_bits` apart,
    /// pixels `bits_per_pixel` wide) to `clear_bit`. Gives the pixels cleared, or `None` when one
    /// lies past `data`. The caller checks that `data`'s size in bits fits, so no index overflows.
    fn clear(&self, data: &mut [u8], row_bits: usize, bits_per_pixel: usize, clear_bit: bool) -> Option<usize> {
        let mut cleared = 0usize;
        for j in 0..self.h {
            let Some(v) = self.row(j) else { continue };
            for i in 0..self.w {
                if !self.pixel(i, v) {
                    continue;
                }
                cleared += 1;
                let start = j * row_bits + i * bits_per_pixel;
                for bit in start..start + bits_per_pixel {
                    let (byte, shift) = (bit / 8, 7 - bit % 8);
                    let b = data.get_mut(byte)?;
                    if clear_bit {
                        *b |= 1 << shift;
                    } else {
                        *b &= !(1 << shift);
                    }
                }
            }
        }
        Some(cleared)
    }
}

/// Whether `copy`, decoded as a reader decodes it (within `allowance` and the run's `budget`),
/// gives the one-bit `original` with every pixel `area` touches set to `clear_bit` and every other
/// unchanged. A copy that can't be decoded, or decodes to fewer rows, doesn't, nor does one whose
/// pixels the allowance can't go through ([`Footprint::pay`]).
fn reads_back(
    doc: &Document,
    copy: &Stream,
    original: &[u8],
    area: &Footprint<'_>,
    clear_bit: bool,
    allowance: usize,
    budget: &mut ImageBudget,
) -> bool {
    let Ok(decoded) = budget.decode(doc, copy, allowance) else { return false };
    if !area.pay(budget) {
        return false;
    }
    let row = area.w.div_ceil(8);
    (0..area.h).all(|j| {
        let touched = area.row(j);
        (0..area.w).all(|i| {
            // Below the raster's size, which the caller checked fits.
            let (byte, shift) = (j * row + i / 8, 7 - i % 8);
            let (Some(got), Some(was)) = (decoded.get(byte), original.get(byte)) else { return false };
            let want = if touched.is_some_and(|v| area.pixel(i, v)) { clear_bit } else { (was >> shift) & 1 == 1 };
            (got >> shift) & 1 == u8::from(want)
        })
    })
}

fn decode_and_clear(doc: &Document, s: &Stream, ctm: &Matrix, rects: &[[f64; 4]], budget: &mut ImageBudget) -> Option<Cleared> {
    // Separate masks can retain the original image data.
    // Data in another file can't be cleared from this one, and a reader may draw it instead of
    // what is here: the image goes whole.
    if s.dict.contains(b"SMask") || s.dict.contains(b"Mask") || data_elsewhere(doc, s) {
        return None;
    }
    let supported = |n: &[u8]| {
        matches!(
            n,
            b"FlateDecode" | b"Fl" | b"LZWDecode" | b"LZW" | b"ASCII85Decode" | b"A85" | b"ASCIIHexDecode" | b"AHx" | b"RunLengthDecode" | b"RL"
        )
    };
    // A CCITT fax or JBIG2 image (its last filter) decodes through `ImageBudget::decode`,
    // after the filters before it, so a scan stored as Group 4 or JBIG2 is cleared like any other
    // image.
    let fax = |f: &Object| f.as_name().is_some_and(|n| matches!(n, b"CCITTFaxDecode" | b"CCF"));
    let jbig2 = |f: &Object| f.as_name() == Some(b"JBIG2Decode".as_slice());
    let readable = |f: &Object| f.as_name().is_some_and(supported);
    // `/Crypt` was undone when the object was loaded (ISO 32000-2 §7.4.10), and decoding leaves it
    // out wherever it stands.
    let crypt = |f: &Object| f.as_name() == Some(b"Crypt".as_slice());
    let (ok, is_fax, is_jbig2) = match s.dict.get(b"Filter") {
        None => (true, false, false),
        Some(f @ Object::Name(_)) => (readable(f) || crypt(f) || fax(f) || jbig2(f), fax(f), jbig2(f)),
        Some(Object::Array(a)) => {
            let chain: Vec<&Object> = a.iter().filter(|f| !crypt(f)).collect();
            match chain.split_last() {
                Some((last, before)) if fax(last) || jbig2(last) => (before.iter().all(|f| readable(f)), fax(last), jbig2(last)),
                _ => (chain.iter().all(|f| readable(f)), false, false),
            }
        }
        _ => (false, false, false),
    };
    if !ok {
        return None;
    }
    // Group 3 on bytes is removed whole for now. The decoder reads it by its end-of-line codes
    // when the data starts with one, but PdfCraft's renderer draws such rows (the fill ending
    // each code on a byte) as other rows, so the pixels a mark covers on screen needn't be the
    // ones cleared.
    if is_fax && doc.fax_params(s).is_none_or(|p| p.k >= 0 && p.encoded_byte_align) {
        return None;
    }
    let (w, h) = (s.dict.int(b"Width")?, s.dict.int(b"Height")?);
    // Checked: two dimensions of 2^32 or more would overflow the product.
    if w <= 0 || h <= 0 || (w as u64).checked_mul(h as u64).is_none_or(|n| n > MAX_PIXELS) {
        return None;
    }
    let (w, h) = (w as usize, h as usize);
    let mask = matches!(s.dict.get(b"ImageMask"), Some(Object::Bool(true)));
    let (ncomp, bpc) = if mask { (1, 1) } else { (components(doc, s)?, s.dict.int(b"BitsPerComponent")? as usize) };
    // JBIG2 codes one-bit images of one component (ISO 32000-2 §7.4.7).
    if !matches!(bpc, 1 | 2 | 4 | 8 | 16) || (is_jbig2 && (ncomp, bpc) != (1, 1)) {
        return None;
    }
    // Every size comes from the file: multiply checked, so an overflowing product refuses the image
    // instead of sizing the writes below.
    let bits_per_pixel = ncomp.checked_mul(bpc)?;
    let row = w.checked_mul(bits_per_pixel)?.div_ceil(8);
    let bytes = row.checked_mul(h)?;
    let row_bits = row.checked_mul(8)?;
    bytes.checked_mul(8)?;
    // Decode no further than the raster can need: a filter stage may legitimately produce up to
    // three bytes for each of it and a PNG predictor's byte per row (ASCIIHex text under Flate,
    // two digits a byte broken into lines or spaced), as the optimizer allows. A fax image's
    // code, which the filters before its decoder produce, takes at most about a byte per pixel
    // plus each row's end. Data past that can only be a decompression bomb; the image is then
    // removed whole.
    let allowance = if is_fax {
        w.checked_mul(h)?.checked_add(h.checked_mul(4)?)?.checked_add(4096)?
    } else {
        bytes.checked_add(h)?.checked_mul(3)?.checked_add(4096)?
    };
    // Through the document, which reads `/DecodeParms` given by reference (`Stream::decoded*`
    // alone would skip such a predictor, and the cleared bytes would then miss the covered pixels),
    // and refuses a JBIG2 page of another size than the image: the renderer draws the whole page
    // into the image, so the rows cleared wouldn't be the ones a mark covers on screen.
    let mut data = budget.decode(doc, s, allowance).ok()?;
    if data.len() < bytes {
        return None;
    }
    data.truncate(bytes);
    // Image masks: a sample of 0 paints unless /Decode is [1 0]; cleared samples must not paint.
    let clear_bit = if mask {
        // The array, and its first number, given by reference too, through any references.
        let decode = s.dict.get(b"Decode").map(|d| crate::globals::followed(doc, d));
        let first = decode.as_deref().and_then(Object::as_array).and_then(|d| d.first()).map(|v| crate::globals::followed(doc, v));
        let inverted = first.as_deref().and_then(Object::as_f64) == Some(1.0);
        !inverted
    } else {
        false
    };
    let bilevel = ncomp == 1 && bpc == 1;
    // What a copy stored as Group 4 or JBIG2 is checked against.
    let original = bilevel.then(|| data.clone());
    let area = Footprint { ctm, rects, w, h };
    // Past the allowance, as an image it can't decode is: removed, and `apply` refuses the run.
    if !area.pay(budget) {
        return None;
    }
    // `bytes * 8` fits, and every bit index is below it.
    if area.clear(&mut data, row_bits, bits_per_pixel, clear_bit)? == 0 {
        return Some(Cleared::Untouched);
    }
    let mut dict = s.dict.clone();
    // `/Metadata` holds the original image's XMP packet and must not carry over onto a
    // partly redacted image. The copy's data is all here: `/F` (null, or a reference to no
    // object, as the original's can only be) and the parameters of data in another file go, so
    // that nothing can point a reader elsewhere.
    for key in [b"Length".as_slice(), b"DecodeParms", b"DP", b"Alternates", b"Metadata", b"OPI", b"F", b"FFilter", b"FDecodeParms"] {
        dict.remove(key);
    }
    #[cfg(test)]
    let data = if IGNORE_CLEARING.with(std::cell::Cell::get) { original.clone().unwrap_or(data) } else { data };
    let copy = smallest(dict, &data, w, h, bilevel, is_jbig2);
    // The encoders aren't trusted to have kept to the cleared samples: a copy they made is read
    // back through the decoders a reader uses.
    let coded = matches!(copy.dict.name(b"Filter"), Some(b"CCITTFaxDecode" | b"JBIG2Decode"));
    let Some(original) = original.filter(|_| coded) else { return Some(Cleared::Copy(copy)) };
    let refused = budget.refused();
    if reads_back(doc, &copy, &original, &area, clear_bit, allowance, budget) {
        Some(Cleared::Copy(copy))
    } else if budget.refused() > refused {
        // Past the run's allowance, as an image the allowance can't decode is: removed, and
        // `apply` then refuses the run for want of allowance.
        None
    } else {
        Some(Cleared::Unproven)
    }
}

/// Whether `s`'s data is in another file, which a reader may draw instead of what is here: a `/F`
/// that isn't null, through any references (a null entry is as if absent, and a reference to no
/// object is null, ISO 32000-2 §7.3.7 and §7.3.10). A ring of references counts as a file.
pub(crate) fn data_elsewhere(doc: &Document, s: &Stream) -> bool {
    s.dict.get(b"F").is_some_and(|f| !matches!(&*crate::globals::followed(doc, f), Object::Null))
}

/// The cleared samples `data` of a `w` × `h` image as a stream with `dict`: Flate, or, for one bit
/// of one component (`bilevel`, a scan as a rule, which Flate stores several times larger), CCITT
/// Group 4, or JBIG2 when the image was JBIG2 (`jbig2`; JBIG2 is PDF 1.4, which such a file already
/// is), whichever is smallest as stored, dictionary included (a tiny image can lose by Group 4's
/// parameters). Both decode to `data`, cleared before it is coded, so nothing of the original's
/// code is carried over; Group 4 or JBIG2 that can't code the rows (too wide) is left out.
pub(crate) fn smallest(dict: Dict, data: &[u8], w: usize, h: usize, bilevel: bool, jbig2: bool) -> Stream {
    let flate = Stream::flate(dict.clone(), data);
    let Some((columns, rows)) = u32::try_from(w).ok().zip(u32::try_from(h).ok()).filter(|_| bilevel) else { return flate };
    let g4 = pdfcraft_filters::encode_g4(data, columns, rows).ok().map(|coded| {
        let mut dict = dict.clone();
        let mut parms = Dict::new();
        parms.set(b"K".to_vec(), Object::Int(-1));
        parms.set(b"Columns".to_vec(), Object::Int(i64::from(columns)));
        parms.set(b"Rows".to_vec(), Object::Int(i64::from(rows)));
        dict.set(b"Filter".to_vec(), Object::name("CCITTFaxDecode"));
        dict.set(b"DecodeParms".to_vec(), Object::Dict(parms));
        Stream::from_raw(dict, coded)
    });
    let jbig = jbig2.then(|| pdfcraft_filters::encode_jbig2(data, columns, rows).ok()).flatten().map(|coded| {
        let mut dict = dict.clone();
        dict.set(b"Filter".to_vec(), Object::name("JBIG2Decode"));
        Stream::from_raw(dict, coded)
    });
    [g4, jbig].into_iter().flatten().fold(flate, |best, s| if stored_len(&s) < stored_len(&best) { s } else { best })
}

/// The bytes stream `s` takes in a file: its data and its dictionary as written.
fn stored_len(s: &Stream) -> usize {
    let mut dict = Vec::new();
    pdfcraft_cos::serialize(&Object::Dict(s.dict.clone()), &mut dict);
    dict.len().saturating_add(s.raw.len())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    mod fork_tests;

    fn empty_doc() -> Document {
        let bytes = pdfcraft_testkit::Pdf::new().objs(vec![b"<< /Type /Catalog >>".to_vec()]).build();
        Document::open(Arc::new(bytes)).unwrap()
    }

    #[test]
    fn components_handles_cmyk_and_invalid_colour_spaces() {
        let doc = empty_doc();
        let make = |cs: Object| {
            let mut d = Dict::new();
            d.set(b"ColorSpace".to_vec(), cs);
            Stream::from_raw(d, Vec::new())
        };
        assert_eq!(components(&doc, &make(Object::name("DeviceCMYK"))), Some(4));
        assert_eq!(components(&doc, &make(Object::Int(1))), None);
        assert_eq!(components(&doc, &make(Object::Array(vec![Object::name("ICCBased"), Object::Int(1)]))), None);
        assert_eq!(components(&doc, &make(Object::name("UnknownCS"))), None);
    }

    #[test]
    fn clear_rejects_bad_filter_bad_dims_and_returns_none_when_missed() {
        let doc = empty_doc();
        let mut budget = ImageBudget::with_work(1024 * 1024);

        let mut d = Dict::new();
        d.set(b"Filter".to_vec(), Object::Int(1));
        assert!(clear(&doc, &Stream::from_raw(d, Vec::new()), &Matrix::IDENTITY, &[[0.0, 0.0, 1.0, 1.0]], &mut budget).is_err());

        let mut d = Dict::new();
        d.set(b"Width".to_vec(), Object::Int(0));
        d.set(b"Height".to_vec(), Object::Int(1));
        assert!(clear(&doc, &Stream::from_raw(d, Vec::new()), &Matrix::IDENTITY, &[[0.0, 0.0, 1.0, 1.0]], &mut budget).is_err());

        let mut d = Dict::new();
        d.set(b"Width".to_vec(), Object::Int(1));
        d.set(b"Height".to_vec(), Object::Int(1));
        d.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        d.set(b"BitsPerComponent".to_vec(), Object::Int(8));
        let s = Stream::from_raw(d, vec![0xFF]);
        let res = clear(&doc, &s, &Matrix::IDENTITY, &[[10.0, 10.0, 20.0, 20.0]], &mut budget).unwrap();
        assert!(res.is_none());
    }
}
