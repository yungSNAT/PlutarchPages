//! Clearing the pixels of an image under redaction regions. The image is decoded, every pixel
//! whose footprint intersects a region is set to zero (no ink for image masks), and the result is
//! written as a new image, Flate, or for a one-bit image of one component Group 4, or JBIG2 when it
//! was JBIG2, whichever is smallest; the original object is untouched (other pages may use it).
//! CCITT fax and JBIG2 images decode through `ImageBudget::decode`, but for Group 3 on
//! bytes, which PdfCraft's renderer may draw as other rows, and a JBIG2 page of other rows than the
//! image's. Images whose codec PdfCraft can't decode (DCT, JPX), and those, return `None`, and the
//! caller removes the whole image instead; that is fail-closed. A copy stored as Group 4 or JBIG2
//! is decoded again, as a reader decodes it, and must give every pixel cleared that was to be and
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

/// `Ok(Some(copy))` with the covered pixels cleared, `Ok(None)` when no pixel intersects.
pub(crate) fn clear(doc: &Document, s: &Stream, ctm: &Matrix, rects: &[[f64; 4]], budget: &mut ImageBudget) -> Result<Option<Stream>, Refusal> {
    decode_and_clear(doc, s, ctm, rects, budget).ok_or(Refusal::Remove)?.transpose()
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

    /// Sets each sample bit of every pixel a region touches in `data` (rows `row_bits` apart,
    /// pixels `bits_per_pixel` wide) to `clear_bit`. Gives the pixels cleared, or `None` when one
    /// lies past `data`. The caller checks that `data`'s size in bits fits, so no index overflows.
    fn clear(&self, data: &mut [u8], row_bits: usize, bits_per_pixel: usize, clear_bit: bool) -> Option<usize> {
        let mut cleared = 0usize;
        for (j, v) in (0..self.h).filter_map(|j| Some((j, self.row(j)?))) {
            for i in (0..self.w).filter(|&i| self.pixel(i, v)) {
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
/// unchanged. A copy that can't be decoded, or decodes to fewer rows, doesn't.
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

fn decode_and_clear(
    doc: &Document,
    s: &Stream,
    ctm: &Matrix,
    rects: &[[f64; 4]],
    budget: &mut ImageBudget,
) -> Option<Option<Result<Stream, Refusal>>> {
    // Separate masks can retain the original image data.
    if s.dict.contains(b"SMask") || s.dict.contains(b"Mask") {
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
    // `bytes * 8` fits, and every bit index is below it.
    if area.clear(&mut data, row_bits, bits_per_pixel, clear_bit)? == 0 {
        return Some(None);
    }
    let mut dict = s.dict.clone();
    // `/Metadata` holds the original image's XMP packet and must not carry over onto a
    // partly redacted image.
    for key in [b"Length".as_slice(), b"DecodeParms", b"DP", b"Alternates", b"Metadata"] {
        dict.remove(key);
    }
    if !data_elsewhere(doc, s) {
        // Parameters for data in another file mean nothing without `/F`, but may name a dictionary.
        dict.remove(b"FFilter");
        dict.remove(b"FDecodeParms");
    }
    let copy = smallest(dict, &data, w, h, bilevel, is_jbig2);
    // The encoders aren't trusted to have kept to the cleared samples: a copy they made is read
    // back through the decoders a reader uses.
    let proven = match (original, copy.dict.name(b"Filter")) {
        (Some(original), Some(b"CCITTFaxDecode" | b"JBIG2Decode")) => reads_back(doc, &copy, &original, &area, clear_bit, allowance, budget),
        _ => true,
    };
    Some(Some(if proven { Ok(copy) } else { Err(Refusal::Unproven) }))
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

    /// A 16 × 2 picture drawn 160 by 20 at the origin, and a mark over the left half of its top
    /// row that cuts pixel 7: pixels 0 to 7 of the top row are cleared.
    const WIDE: Matrix = Matrix([160.0, 0.0, 0.0, 20.0, 0.0, 0.0]);
    const MARK: [[f64; 4]; 1] = [[0.0, 12.0, 75.0, 18.0]];
    const WHITE: [u8; 4] = [0xFF; 4];
    const CLEARED: [u8; 4] = [0x00, 0xFF, 0xFF, 0xFF];

    /// A 16 × 2 one-bit grey copy whose samples are `bits`, stored as Group 4 or as JBIG2.
    fn coded(bits: &[u8], jbig2: bool) -> Stream {
        let mut d = Dict::new();
        d.set(b"Width".to_vec(), Object::Int(16));
        d.set(b"Height".to_vec(), Object::Int(2));
        d.set(b"BitsPerComponent".to_vec(), Object::Int(1));
        d.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        if jbig2 {
            d.set(b"Filter".to_vec(), Object::name("JBIG2Decode"));
            return Stream::from_raw(d, pdfcraft_filters::encode_jbig2_generic(bits, 16, 2).unwrap());
        }
        let mut parms = Dict::new();
        parms.set(b"K".to_vec(), Object::Int(-1));
        parms.set(b"Columns".to_vec(), Object::Int(16));
        parms.set(b"Rows".to_vec(), Object::Int(2));
        d.set(b"Filter".to_vec(), Object::name("CCITTFaxDecode"));
        d.set(b"DecodeParms".to_vec(), Object::Dict(parms));
        Stream::from_raw(d, pdfcraft_filters::encode_g4(bits, 16, 2).unwrap())
    }

    /// Whether `copy` reads back as `original` cleared to `clear_bit` under `rects` drawn with `ctm`.
    fn reads(copy: &Stream, original: &[u8], ctm: Matrix, rects: &[[f64; 4]], clear_bit: bool) -> bool {
        let area = Footprint { ctm: &ctm, rects, w: 16, h: 2 };
        reads_back(&empty_doc(), copy, original, &area, clear_bit, 4096, &mut ImageBudget::with_work(u64::MAX))
    }

    #[test]
    fn a_copy_whose_covered_pixels_were_not_cleared_fails_verification() {
        for jbig2 in [false, true] {
            assert!(reads(&coded(&CLEARED, jbig2), &WHITE, WIDE, &MARK, false), "jbig2 {jbig2}: the cleared copy reads back");
            // The original coded again, as an encoder that ignored the clearing would, and a copy
            // with one covered pixel left.
            assert!(!reads(&coded(&WHITE, jbig2), &WHITE, WIDE, &MARK, false), "jbig2 {jbig2}");
            assert!(!reads(&coded(&[0x01, 0xFF, 0xFF, 0xFF], jbig2), &WHITE, WIDE, &MARK, false), "jbig2 {jbig2}");
            // A mask's cleared bits are 1, which paints nothing.
            assert!(reads(&coded(&[0xFF, 0x00, 0x00, 0x00], jbig2), &[0x00; 4], WIDE, &MARK, true), "jbig2 {jbig2}");
            assert!(!reads(&coded(&[0x00; 4], jbig2), &[0x00; 4], WIDE, &MARK, true), "jbig2 {jbig2}");
        }
    }

    #[test]
    fn a_copy_that_changes_pixels_outside_the_marks_fails_verification() {
        for jbig2 in [false, true] {
            // A pixel of the bottom row, which no mark touches, and the first after the mark in
            // the top row.
            for damaged in [[0x00, 0xFF, 0xFF, 0xFE], [0x00, 0x7F, 0xFF, 0xFF]] {
                assert!(!reads(&coded(&damaged, jbig2), &WHITE, WIDE, &MARK, false), "jbig2 {jbig2}: {damaged:02X?}");
            }
        }
    }

    #[test]
    fn the_check_maps_pixels_through_a_flipped_or_turned_matrix_and_rounds_outward() {
        // Mirrored, the mark covers the right half of the top row, pixel 8, which it cuts, included.
        let flipped = Matrix([-160.0, 0.0, 0.0, 20.0, 160.0, 0.0]);
        assert!(reads(&coded(&[0xFF, 0x00, 0xFF, 0xFF], false), &WHITE, flipped, &MARK, false));
        assert!(!reads(&coded(&CLEARED, false), &WHITE, flipped, &MARK, false), "cleared as if not flipped");
        assert!(!reads(&coded(&[0xFF, 0x80, 0xFF, 0xFF], false), &WHITE, flipped, &MARK, false), "the pixel the mark cuts kept");
        // Turned a quarter: the top row lies at x 0 to 10, each pixel 10 high.
        let turned = Matrix([0.0, 160.0, -20.0, 0.0, 20.0, 0.0]);
        let left = [[0.0, 0.0, 8.0, 75.0]];
        assert!(reads(&coded(&CLEARED, false), &WHITE, turned, &left, false));
        assert!(!reads(&coded(&[0xFF, 0xFF, 0x00, 0xFF], false), &WHITE, turned, &left, false), "the other row cleared");
    }

    #[test]
    fn a_copy_that_cannot_be_decoded_fails_verification_without_a_panic() {
        let g4 = coded(&CLEARED, false);
        let cut = Stream::from_raw(g4.dict.clone(), g4.raw.get(..1).unwrap().to_vec());
        let whole = coded(&CLEARED, true);
        let jbig2 = Stream::from_raw(whole.dict.clone(), whole.raw.get(..whole.raw.len() / 2).unwrap().to_vec());
        for damaged in [cut, jbig2, Stream::from_raw(g4.dict.clone(), Vec::new()), Stream::from_raw(g4.dict.clone(), vec![0xFF; 64])] {
            assert!(!reads(&damaged, &WHITE, WIDE, &MARK, false), "{} bytes", damaged.raw.len());
        }
    }

    #[test]
    fn the_check_decodes_nothing_past_the_runs_allowance_or_the_size_limit() {
        // With nothing left the copy is refused before it is read, and doesn't pass.
        let area = Footprint { ctm: &WIDE, rects: &MARK, w: 16, h: 2 };
        let mut spent = ImageBudget::with_work(0);
        assert!(!reads_back(&empty_doc(), &coded(&CLEARED, false), &WHITE, &area, false, 4096, &mut spent));
        assert_eq!(spent.refused(), 1);
        // An image past the pixels redaction decodes is removed whole, and nothing is decoded.
        let mut big = coded(&WHITE, false);
        big.dict.set(b"Width".to_vec(), Object::Int(1 << 14));
        big.dict.set(b"Height".to_vec(), Object::Int(1 << 13));
        let mut budget = ImageBudget::with_work(1 << 20);
        assert_eq!(clear(&empty_doc(), &big, &WIDE, &MARK, &mut budget).err(), Some(Refusal::Remove));
        assert_eq!(budget.work_left(), 1 << 20);
    }
}
