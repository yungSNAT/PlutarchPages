// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// A 16 × 2 picture drawn 160 by 20 at the origin, and a mark over the left half of its top row
/// that cuts pixel 7: pixels 0 to 7 of the top row are cleared.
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
        // A pixel of the bottom row, which no mark touches, and the first after the mark in the
        // top row.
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
fn the_check_decodes_nothing_past_the_runs_allowance() {
    // With nothing left the copy is refused before it is read, and doesn't pass.
    let area = Footprint { ctm: &WIDE, rects: &MARK, w: 16, h: 2 };
    let mut spent = ImageBudget::with_work(0);
    assert!(!reads_back(&empty_doc(), &coded(&CLEARED, false), &WHITE, &area, false, 4096, &mut spent));
    assert_eq!(spent.refused(), 1);
}

/// [`coded`]'s white Group 4 picture, or its samples stored as they are (`g4` false), with `/F`
/// set to `file` and parameters for data in another file.
fn with_file(file: Object, g4: bool) -> Stream {
    let mut s = coded(&WHITE, false);
    if !g4 {
        s = Stream::from_raw(s.dict, WHITE.to_vec());
        s.dict.remove(b"Filter");
        s.dict.remove(b"DecodeParms");
    }
    s.dict.set(b"F".to_vec(), file);
    s.dict.set(b"FFilter".to_vec(), Object::name("FlateDecode"));
    s.dict.set(b"FDecodeParms".to_vec(), Object::Dict(Dict::from_iter([(b"Predictor".to_vec(), Object::Int(1))])));
    s
}

/// A cleared copy's data is all in the file: whatever `/F` the original had (null, or a reference
/// to no object, which is null), the copy names no other file and no parameters for one, so no
/// reader can draw anything else instead.
#[test]
fn a_cleared_copy_names_no_other_file() {
    for g4 in [true, false] {
        for file in [Object::Null, Object::Ref(pdfcraft_cos::ObjRef::new(99, 0))] {
            let original = with_file(file, g4);
            let copy = clear(&empty_doc(), &original, &WIDE, &MARK, &mut ImageBudget::with_work(u64::MAX)).unwrap().unwrap();
            for key in [b"F".as_slice(), b"FFilter", b"FDecodeParms"] {
                assert!(!copy.dict.contains(key), "g4 {g4}: {}", String::from_utf8_lossy(key));
            }
            let samples = ImageBudget::with_work(u64::MAX).decode(&empty_doc(), &copy, 4096).unwrap();
            assert_eq!(samples, CLEARED, "g4 {g4}");
        }
    }
}

/// An image whose data is in another file can't be cleared from this one: it is removed whole,
/// before anything of it is decoded, whether or not this file holds samples too.
#[test]
fn an_image_whose_data_is_in_another_file_is_removed_unread() {
    let spec = Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Filespec")), (b"F".to_vec(), Object::name("x"))]));
    for g4 in [true, false] {
        let with_samples = with_file(spec.clone(), g4);
        let without = Stream::from_raw(with_samples.dict.clone(), Vec::new());
        for original in [with_samples, without] {
            let mut budget = ImageBudget::with_work(1 << 20);
            assert_eq!(clear(&empty_doc(), &original, &WIDE, &MARK, &mut budget).err(), Some(Refusal::Remove), "g4 {g4}");
            assert_eq!((budget.work_left(), budget.refused()), (1 << 20, 0), "g4 {g4}: nothing decoded");
        }
    }
}

/// Going through the pixels is paid for, each region against each row and each pixel of a row
/// one touches, when clearing and again when reading a copy back. One step short, the image is
/// refused for want of allowance.
#[test]
fn each_region_against_each_pixel_is_paid_for() {
    // The mark and a region touching no row. A pass: 2 rows × 2 regions, and the row the mark
    // touches, 16 pixels × 2 regions.
    const WALK: u64 = 2 * 2 + 16 * 2;
    let rects = [MARK[0], [500.0, 500.0, 600.0, 600.0]];
    let area = Footprint { ctm: &WIDE, rects: &rects, w: 16, h: 2 };
    let mut budget = ImageBudget::with_work(WALK);
    assert!(area.pay(&mut budget));
    assert_eq!((budget.work_left(), budget.refused()), (0, 0));
    for short in [2 * 2 - 1, WALK - 1] {
        let mut budget = ImageBudget::with_work(short);
        assert!(!area.pay(&mut budget), "{short}");
        assert_eq!(budget.refused(), 1, "{short}");
    }
    assert!(Footprint { ctm: &WIDE, rects: &[], w: 16, h: 2 }.pay(&mut ImageBudget::with_work(0)), "no region, nothing to pay");

    let decoding = |s: &Stream| {
        let mut probe = ImageBudget::with_work(u64::MAX);
        probe.decode(&empty_doc(), s, 4096).unwrap();
        u64::MAX - probe.work_left()
    };
    // Clearing: the original decoded, a pass, and for a Group 4 copy its decoding and a pass.
    let original = coded(&WHITE, false);
    let mut budget = ImageBudget::with_work(u64::MAX);
    let copy = clear(&empty_doc(), &original, &WIDE, &rects, &mut budget).unwrap().unwrap();
    let read_back = if copy.dict.name(b"Filter") == Some(b"CCITTFaxDecode".as_slice()) { decoding(&copy) + WALK } else { 0 };
    let cost = u64::MAX - budget.work_left();
    assert_eq!(cost, decoding(&original) + WALK + read_back);
    let mut budget = ImageBudget::with_work(cost - 1);
    assert_eq!(clear(&empty_doc(), &original, &WIDE, &rects, &mut budget).err(), Some(Refusal::Remove));
    assert_eq!(budget.refused(), 1);

    // Reading a copy back.
    let copy = coded(&CLEARED, false);
    let mut budget = ImageBudget::with_work(decoding(&copy) + WALK);
    assert!(reads_back(&empty_doc(), &copy, &WHITE, &area, false, 4096, &mut budget));
    assert_eq!(budget.work_left(), 0);
    let mut budget = ImageBudget::with_work(decoding(&copy) + WALK - 1);
    assert!(!reads_back(&empty_doc(), &copy, &WHITE, &area, false, 4096, &mut budget));
    assert_eq!(budget.refused(), 1);
}

/// A 256 × 64 bilevel scan whose re-encoded Group 4 and JBIG2 copies are smaller than Flate, so
/// `clear` exercises the `reads_back` verification pass on both codecs.
fn compressible_scan() -> Vec<u8> {
    let mut bits = vec![0xFFu8; 32 * 64];
    let mut prng = 0x2468_ACE1u32;
    let mut xs = [4usize, 20, 36, 52, 68, 84, 100, 116, 132, 148, 164, 180, 196, 212, 228, 240];
    let mut ws = [3usize; 16];
    for row in bits.chunks_mut(32) {
        for (x, w) in xs.iter_mut().zip(&mut ws) {
            prng ^= prng << 13;
            prng ^= prng >> 17;
            prng ^= prng << 5;
            *x = (*x + (prng as usize % 3)).saturating_sub(1).clamp(1, 240);
            *w = (*w + ((prng >> 8) as usize % 3)).saturating_sub(1).clamp(2, 6);
            for bit in *x..*x + *w {
                row[bit >> 3] &= !(0x80 >> (bit & 7));
            }
        }
    }
    bits
}

/// When the budget covers decoding the original and the clearing pixel walk, but expires during
/// `reads_back` on the re-encoded Group 4 or JBIG2 copy, `clear` returns `Refusal::Remove`
/// (not `Refusal::Unproven`) and bumps `budget.refused()`.
#[test]
fn reads_back_budget_exhaustion_after_clearing_returns_remove() {
    let bits = compressible_scan();
    let ctm = Matrix([256.0, 0.0, 0.0, 64.0, 0.0, 0.0]);
    let rect = [[0.5, 40.5, 60.5, 60.5]];
    let area = Footprint { ctm: &ctm, rects: &rect, w: 256, h: 64 };
    let mut walk_probe = ImageBudget::with_work(u64::MAX);
    assert!(area.pay(&mut walk_probe));
    let clear_walk = u64::MAX - walk_probe.work_left();

    let make_g4 = || {
        let mut d = Dict::new();
        d.set(b"Width".to_vec(), Object::Int(256));
        d.set(b"Height".to_vec(), Object::Int(64));
        d.set(b"BitsPerComponent".to_vec(), Object::Int(1));
        d.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        d.set(b"Filter".to_vec(), Object::name("CCITTFaxDecode"));
        let mut parms = Dict::new();
        parms.set(b"K".to_vec(), Object::Int(-1));
        parms.set(b"Columns".to_vec(), Object::Int(256));
        parms.set(b"Rows".to_vec(), Object::Int(64));
        d.set(b"DecodeParms".to_vec(), Object::Dict(parms));
        Stream::from_raw(d, pdfcraft_filters::encode_g4(&bits, 256, 64).unwrap())
    };
    let make_jbig2 = || {
        let mut d = Dict::new();
        d.set(b"Width".to_vec(), Object::Int(256));
        d.set(b"Height".to_vec(), Object::Int(64));
        d.set(b"BitsPerComponent".to_vec(), Object::Int(1));
        d.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        d.set(b"Filter".to_vec(), Object::name("JBIG2Decode"));
        Stream::from_raw(d, pdfcraft_filters::encode_jbig2(&bits, 256, 64).unwrap())
    };

    for (label, original) in [("g4", make_g4()), ("jbig2", make_jbig2())] {
        let doc = empty_doc();
        let mut probe = ImageBudget::with_work(u64::MAX);
        probe.decode(&doc, &original, 1 << 20).unwrap();
        let decode_cost = u64::MAX - probe.work_left();

        // Confirm the full run produces a Group 4 or JBIG2 copy (not Flate).
        let mut unlimited = ImageBudget::with_work(u64::MAX);
        let copy = clear(&doc, &original, &ctm, &rect, &mut unlimited).unwrap().unwrap();
        assert!(matches!(copy.dict.name(b"Filter"), Some(b"CCITTFaxDecode" | b"JBIG2Decode")), "{label}: {:?}", copy.dict.name(b"Filter"));

        // Exact allowance for original decode + clearing walk leaves zero work for `reads_back`.
        let mut tight = ImageBudget::with_work(decode_cost + clear_walk);
        assert_eq!(clear(&doc, &original, &ctm, &rect, &mut tight).err(), Some(Refusal::Remove), "{label}");
        assert_eq!(tight.refused(), 1, "{label}");
    }
}

/// Group 4 with `/BlackIs1 true` and non-mask 1-bit scans with `/Decode [1 0]` preserve exact
/// cleared and untouched sample polarity after re-encoding and pass `reads_back`.
#[test]
fn black_is_1_and_inverted_decode_bilevel_copies_verify_samples() {
    let bits = compressible_scan();
    let inverted_bits: Vec<u8> = bits.iter().map(|b| !b).collect();
    let ctm = Matrix([256.0, 0.0, 0.0, 64.0, 0.0, 0.0]);
    let rect = [[0.5, 40.5, 60.5, 60.5]];
    let doc = empty_doc();

    // Independently compute expected samples after clearing pixels overlapping `rect[0]` to 0.
    let mut expected = bits.clone();
    for j in 0..64usize {
        for i in 0..256usize {
            let pbox = [i as f64, (63 - j) as f64, (i + 1) as f64, (64 - j) as f64];
            if pdfcraft_content::overlaps(rect[0], pbox, 0.0) {
                expected[j * 32 + i / 8] &= !(0x80 >> (i % 8));
            }
        }
    }
    assert_ne!(expected, bits);

    // 1. CCITT Group 4 encoded with inverted bits and `/BlackIs1 true` decodes to `bits`.
    let mut d = Dict::new();
    d.set(b"Width".to_vec(), Object::Int(256));
    d.set(b"Height".to_vec(), Object::Int(64));
    d.set(b"BitsPerComponent".to_vec(), Object::Int(1));
    d.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
    d.set(b"Filter".to_vec(), Object::name("CCITTFaxDecode"));
    let mut parms = Dict::new();
    parms.set(b"K".to_vec(), Object::Int(-1));
    parms.set(b"Columns".to_vec(), Object::Int(256));
    parms.set(b"Rows".to_vec(), Object::Int(64));
    parms.set(b"BlackIs1".to_vec(), Object::Bool(true));
    d.set(b"DecodeParms".to_vec(), Object::Dict(parms));
    let black_is_1 = Stream::from_raw(d, pdfcraft_filters::encode_g4(&inverted_bits, 256, 64).unwrap());
    assert_eq!(ImageBudget::with_work(u64::MAX).decode(&doc, &black_is_1, 1 << 20).unwrap(), bits);

    let copy = clear(&doc, &black_is_1, &ctm, &rect, &mut ImageBudget::with_work(u64::MAX)).unwrap().unwrap();
    assert_eq!(copy.dict.name(b"Filter"), Some(b"CCITTFaxDecode".as_slice()));
    let copy_parms = copy.dict.get(b"DecodeParms").and_then(Object::as_dict).unwrap();
    assert!(copy_parms.get(b"BlackIs1").is_none(), "cleared copy uses standard polarity");
    assert_eq!(ImageBudget::with_work(u64::MAX).decode(&doc, &copy, 1 << 20).unwrap(), expected);

    // 2. Non-mask DeviceGray 1-bit scans with `/Decode [1 0]` (Group 4 and JBIG2).
    for jbig2 in [false, true] {
        let mut d = Dict::new();
        d.set(b"Width".to_vec(), Object::Int(256));
        d.set(b"Height".to_vec(), Object::Int(64));
        d.set(b"BitsPerComponent".to_vec(), Object::Int(1));
        d.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        d.set(b"Decode".to_vec(), Object::Array(vec![Object::Int(1), Object::Int(0)]));
        let stream = if jbig2 {
            d.set(b"Filter".to_vec(), Object::name("JBIG2Decode"));
            Stream::from_raw(d, pdfcraft_filters::encode_jbig2(&bits, 256, 64).unwrap())
        } else {
            d.set(b"Filter".to_vec(), Object::name("CCITTFaxDecode"));
            let mut p = Dict::new();
            p.set(b"K".to_vec(), Object::Int(-1));
            p.set(b"Columns".to_vec(), Object::Int(256));
            p.set(b"Rows".to_vec(), Object::Int(64));
            d.set(b"DecodeParms".to_vec(), Object::Dict(p));
            Stream::from_raw(d, pdfcraft_filters::encode_g4(&bits, 256, 64).unwrap())
        };
        let copy = clear(&doc, &stream, &ctm, &rect, &mut ImageBudget::with_work(u64::MAX)).unwrap().unwrap();
        assert!(matches!(copy.dict.name(b"Filter"), Some(b"CCITTFaxDecode" | b"JBIG2Decode")), "jbig2 {jbig2}: {:?}", copy.dict.name(b"Filter"));
        assert_eq!(copy.dict.get(b"Decode"), Some(&Object::Array(vec![Object::Int(1), Object::Int(0)])), "jbig2 {jbig2}: /Decode must stay intact");
        assert_eq!(ImageBudget::with_work(u64::MAX).decode(&doc, &copy, 1 << 20).unwrap(), expected, "jbig2 {jbig2}");
    }
}
