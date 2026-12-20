//! Pictures in templates and data: JPEG (embedded as is), PNG, GIF, BMP and TIFF (decoded to
//! 8-bit samples with a soft mask for transparency). Sizes are read from the headers without
//! decoding, so layout stays cheap; decoding happens once, when the PDF is written.

/// Most pixels an image may have once decoded: decoding keeps up to 8 bytes per pixel alive
/// (the decoder's buffer, the colour samples and the coverage), so this is 160 MB at most.
pub const MAX_PIXELS: u64 = 20_000_000;
/// Widest or tallest an image may be (PNG headers can claim billions).
const MAX_SIDE: u32 = 65_535;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Jpeg,
    Png,
    Gif,
    Bmp,
    Tiff,
}

/// What the bytes are, by their signature (the declared content type is often wrong).
pub fn kind(data: &[u8]) -> Option<Kind> {
    if data.starts_with(&[0xFF, 0xD8]) {
        Some(Kind::Jpeg)
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(Kind::Png)
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some(Kind::Gif)
    } else if is_bmp(data) {
        Some(Kind::Bmp)
    } else if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") {
        Some(Kind::Tiff)
    } else {
        None
    }
}

/// "BM" alone is two letters of text: the info header that follows must have one of the sizes
/// the BMP versions define.
fn is_bmp(data: &[u8]) -> bool {
    data.starts_with(b"BM")
        && data.get(14..18).is_some_and(|b| matches!(u32::from_le_bytes([b[0], b[1], b[2], b[3]]), 12 | 16 | 40 | 52 | 56 | 64 | 108 | 124))
}

/// `data` with a BMP's pixel-data offset (`bfOffBits`) corrected when it points into the file or
/// info header or at its end with masks or a colour table still to come, as some writers leave it at 0: the rows then start after the headers, the colour
/// masks and the colour table. The `image` decoder seeks to the declared offset unchecked, so
/// such a picture would be read from the wrong place, shifted and wrapped. Anything else,
/// including a header too short to measure, is returned as it is.
pub fn bmp_with_pixel_offset(data: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    match bmp_pixel_offset_repair(data) {
        Some(offset) => {
            let mut fixed = data.to_vec();
            if let Some(field) = fixed.get_mut(10..14) {
                field.copy_from_slice(&offset.to_le_bytes());
            }
            std::borrow::Cow::Owned(fixed)
        }
        None => std::borrow::Cow::Borrowed(data),
    }
}

/// Where a BMP's rows start when its declared offset lies inside its headers, else `None`.
fn bmp_pixel_offset_repair(data: &[u8]) -> Option<u32> {
    let le16 = |at: usize| data.get(at..at + 2).map(|b| u32::from(u16::from_le_bytes([b[0], b[1]])));
    let le32 = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if !is_bmp(data) {
        return None;
    }
    let (declared, info_size) = (le32(10)?, le32(14)?);
    let headers_end = info_size.checked_add(14)?;
    // At the end of the headers is right only when no masks or colour table follow.
    if declared > headers_end {
        return None;
    }
    let (bpp, masks, used, entry) = if info_size == 12 {
        // BITMAPCOREHEADER: 16-bit fields, no colour count, 3-byte table entries.
        (le16(24)?, 0, 0, 3)
    } else if info_size < 40 {
        // OS/2's 16-byte header ends before the colour count; leave it to the decoder.
        return None;
    } else {
        // BI_BITFIELDS and BI_ALPHABITFIELDS put their masks after a 40-byte header; the larger
        // headers hold them inside.
        let masks = match (info_size, le32(30)?) {
            (40, 3) => 12,
            (40, 6) => 16,
            _ => 0,
        };
        (le16(28)?, masks, le32(46)?, 4)
    };
    let entries = match (used, bpp) {
        (0, 1..=8) => 1 << bpp,
        (0, _) => 0,
        (n, _) => n,
    };
    let offset = entries.checked_mul(entry)?.checked_add(masks)?.checked_add(headers_end)?;
    (offset != declared && usize::try_from(offset).ok()? <= data.len()).then_some(offset)
}

/// The pixel size, from the header alone; `None` when it can't be read or the image is bigger
/// than can be decoded (so layout gives such a picture its box, not a page-high strip).
pub fn size(data: &[u8]) -> Option<(u32, u32)> {
    header_size(data).filter(|&(w, h)| fits(w, h))
}

fn fits(w: u32, h: u32) -> bool {
    w <= MAX_SIDE && h <= MAX_SIDE && u64::from(w) * u64::from(h) <= MAX_PIXELS
}

/// What the header claims, unchecked.
fn header_size(data: &[u8]) -> Option<(u32, u32)> {
    match kind(data)? {
        Kind::Jpeg => crate::pdf::jpeg_size(data),
        Kind::Png => {
            // The IHDR chunk is first: length, "IHDR", width, height (big-endian).
            if data.get(12..16)? != b"IHDR" {
                return None;
            }
            let be = |at: usize| data.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
            let (w, h) = (be(16)?, be(20)?);
            (w > 0 && h > 0).then_some((w, h))
        }
        Kind::Gif => {
            let le = |at: usize| data.get(at..at + 2).map(|b| u32::from(u16::from_le_bytes([b[0], b[1]])));
            let (w, h) = (le(6)?, le(8)?);
            (w > 0 && h > 0).then_some((w, h))
        }
        // The decoders read only the headers (TIFF: the first IFD) until asked for pixels.
        Kind::Bmp => craft_image_codecs::probe_size(&bmp_with_pixel_offset(data)).ok().filter(|&(w, h)| w > 0 && h > 0),
        Kind::Tiff => {
            let info = craft_image_codecs::tiff_info(data).ok()?;
            let page = info.default_page().and_then(|i| info.pages.get(i))?;
            // Shown turned a quarter: the size viewers show is the stored one swapped.
            let turned = (5..=8).contains(&craft_image_codecs::tiff_orientation(data));
            let (w, h) = if turned { (page.height, page.width) } else { (page.width, page.height) };
            (w > 0 && h > 0).then_some((w, h))
        }
    }
}

fn decode_limits() -> craft_image_codecs::Limits {
    craft_image_codecs::Limits { max_width: MAX_SIDE, max_height: MAX_SIDE, max_pixels: MAX_PIXELS, max_alloc: MAX_PIXELS * 4 }
}

/// Samples ready for an image XObject.
#[derive(Debug)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    /// `DeviceGray` or `DeviceRGB`.
    pub color_space: &'static str,
    /// 8-bit samples, row by row.
    pub samples: Vec<u8>,
    /// 8-bit coverage per pixel when any pixel is not opaque.
    pub alpha: Option<Vec<u8>>,
}

fn too_big() -> String {
    format!("an image has more than {} million pixels and is left out", MAX_PIXELS / 1_000_000)
}

/// Decode a PNG, GIF (its first frame), BMP or TIFF (its first page). JPEGs are embedded as they
/// are and are not decoded here. The error is the warning to show.
pub fn decode(data: &[u8]) -> Result<Decoded, String> {
    let bad = |m: String| format!("an image could not be decoded and is left out: {m}");
    let (w, h) = header_size(data).ok_or_else(|| bad("unreadable header".into()))?;
    if !fits(w, h) {
        return Err(too_big());
    }
    match kind(data) {
        Some(Kind::Png) => {
            let opts = craft_image_codecs::DecodeOptions { keep_orientation: true, limits: decode_limits() };
            let img = craft_image_codecs::decode_as_with(craft_image_codecs::Format::Png, data, &opts).map_err(|e| match e {
                craft_image_codecs::CodecError::LimitExceeded(_) => too_big(),
                other => bad(other.to_string()),
            })?;
            let (fw, fh) = (img.width(), img.height());
            if !fits(fw, fh) {
                return Err(too_big());
            }
            let (channels, color_space) = match img.layout() {
                craft_image_codecs::ChannelLayout::Gray => (1, "DeviceGray"),
                craft_image_codecs::ChannelLayout::GrayA => (2, "DeviceGray"),
                craft_image_codecs::ChannelLayout::Rgb => (3, "DeviceRGB"),
                craft_image_codecs::ChannelLayout::Rgba => (4, "DeviceRGB"),
                _ => return Err(bad("unexpected PNG colour layout".into())),
            };
            let samples: std::borrow::Cow<'_, [u8]> = if let Some(u8s) = img.as_u8() {
                std::borrow::Cow::Borrowed(u8s)
            } else if let Some(u16s) = img.to_u16_samples() {
                std::borrow::Cow::Owned(u16s.into_iter().map(|v| (v >> 8) as u8).collect())
            } else {
                return Err(bad("expected 8-bit or 16-bit samples".into()));
            };
            let has_alpha = channels == 2 || channels == 4;
            let colour_n = channels - usize::from(has_alpha);
            let mut colour = Vec::with_capacity(samples.len() / channels * colour_n);
            let mut alpha = Vec::with_capacity(if has_alpha { samples.len() / channels } else { 0 });
            for px in samples.chunks_exact(channels) {
                colour.extend_from_slice(px.get(..colour_n).unwrap_or_default());
                if has_alpha && let Some(&a) = px.get(colour_n) {
                    alpha.push(a);
                }
            }
            let alpha = (has_alpha && alpha.iter().any(|a| *a != 255)).then_some(alpha);
            Ok(Decoded { width: fw, height: fh, color_space, samples: colour, alpha })
        }
        Some(k @ (Kind::Gif | Kind::Bmp | Kind::Tiff)) => {
            let format = match k {
                Kind::Gif => craft_image_codecs::Format::Gif,
                Kind::Bmp => craft_image_codecs::Format::Bmp,
                _ => craft_image_codecs::Format::Tiff,
            };
            let data = if k == Kind::Bmp { bmp_with_pixel_offset(data) } else { std::borrow::Cow::Borrowed(data) };
            let opts = craft_image_codecs::DecodeOptions { keep_orientation: false, limits: decode_limits() };
            let img = craft_image_codecs::decode_as_with(format, &data, &opts).map_err(|e| match e {
                craft_image_codecs::CodecError::LimitExceeded(_) => too_big(),
                other => bad(other.to_string()),
            })?;
            let raw = img.to_rgba8();
            let (width, height) = (img.width(), img.height());
            if !fits(width, height) {
                return Err(too_big());
            }
            let px = raw.as_chunks::<4>().0;
            let gray = px.iter().all(|p| p[0] == p[1] && p[1] == p[2]);
            let samples: Vec<u8> = if gray { px.iter().map(|p| p[0]).collect() } else { px.iter().flat_map(|p| [p[0], p[1], p[2]]).collect() };
            let alpha = px.iter().any(|p| p[3] != 255).then(|| px.iter().map(|p| p[3]).collect());
            Ok(Decoded { width, height, color_space: if gray { "DeviceGray" } else { "DeviceRGB" }, samples, alpha })
        }
        Some(Kind::Jpeg) | None => Err(bad("not a PNG, GIF, BMP or TIFF".into())),
    }
}

#[cfg(test)]
mod cov_tests {
    use super::{bmp_pixel_offset_repair, decode, header_size};

    #[test]
    fn bmp_offset_png_header_and_unsupported_decode_edges() {
        // OS/2 BMP (info_size = 16 < 40, != 12) returns None; BI_ALPHABITFIELDS (40, 6) adds 16 mask bytes.
        let mut os2 = vec![0u8; 32];
        os2[0..2].copy_from_slice(b"BM");
        os2[14..18].copy_from_slice(&16u32.to_le_bytes());
        assert_eq!(bmp_pixel_offset_repair(&os2), None);

        let mut abf = vec![0u8; 80];
        abf[0..2].copy_from_slice(b"BM");
        abf[14..18].copy_from_slice(&40u32.to_le_bytes());
        abf[28..30].copy_from_slice(&32u16.to_le_bytes());
        abf[30..34].copy_from_slice(&6u32.to_le_bytes());
        assert_eq!(bmp_pixel_offset_repair(&abf), Some(14 + 40 + 16));

        // PNG signature without IHDR chunk returns None in header_size().
        let mut bad_png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0, b'X', b'X', b'X', b'X', 0, 0, 0, 1, 0, 0, 0, 1];
        assert_eq!(header_size(&bad_png), None);
        // Unknown format returns Err in decode().
        bad_png[0] = 0;
        assert!(decode(&bad_png).is_err());
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }

    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    /// A one-row PNG of `width` pixels: `colour_type` and `depth` as the IHDR has them, `row` the
    /// unfiltered samples, stored in an uncompressed deflate block.
    fn png(width: u32, colour_type: u8, depth: u8, row: &[u8]) -> Vec<u8> {
        let mut raw = vec![0u8];
        raw.extend_from_slice(row);
        let mut z = vec![0x78, 0x01, 0x01];
        let len = u16::try_from(raw.len()).unwrap();
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(&raw);
        let (mut a, mut b) = (1u32, 0u32);
        for &x in &raw {
            a = (a + u32::from(x)) % 65_521;
            b = (b + a) % 65_521;
        }
        z.extend_from_slice(&((b << 16) | a).to_be_bytes());
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = width.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&1u32.to_be_bytes());
        ihdr.extend_from_slice(&[depth, colour_type, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &z);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn pngs_of_every_layout_and_depth_decode_to_eight_bit_samples() {
        let grey = decode(&png(2, 0, 8, &[10, 20])).unwrap();
        assert_eq!((grey.color_space, grey.samples.as_slice(), grey.alpha.is_none()), ("DeviceGray", [10u8, 20].as_slice(), true));

        let grey_alpha = decode(&png(2, 4, 8, &[10, 255, 20, 128])).unwrap();
        assert_eq!(grey_alpha.color_space, "DeviceGray");
        assert_eq!(grey_alpha.samples, [10, 20]);
        assert_eq!(grey_alpha.alpha, Some(vec![255, 128]));

        let rgb = decode(&png(1, 2, 8, &[1, 2, 3])).unwrap();
        assert_eq!((rgb.color_space, rgb.samples.as_slice()), ("DeviceRGB", [1u8, 2, 3].as_slice()));

        // 16-bit samples keep their high byte.
        let deep = decode(&png(1, 2, 16, &[0xAB, 0xCD, 0x12, 0x34, 0xFE, 0xDC])).unwrap();
        assert_eq!(deep.samples, [0xAB, 0x12, 0xFE]);
    }

    #[test]
    fn a_jpeg_is_not_decoded_here() {
        let jpeg = [0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x01, 0x00, 0x01, 0x03, 0, 0, 0];
        let err = decode(&jpeg).unwrap_err();
        assert!(err.contains("not a PNG"), "{err}");
    }

    #[test]
    fn png_exceeding_alloc_limit_reports_too_big() {
        // 4000x4000 16-bit RGBA has 16M pixels (<= MAX_PIXELS) but requires 128 MB (> max_alloc 80 MB),
        // exercising CodecError::LimitExceeded inside the PNG decoder.
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = 4_000u32.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&4_000u32.to_be_bytes());
        ihdr.extend_from_slice(&[16, 6, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &[0x78, 0x01, 0x01, 0, 0, 0xFF, 0xFF, 0, 0, 0, 1]);
        chunk(&mut out, b"IEND", &[]);
        let err = decode(&out).unwrap_err();
        assert!(err.contains("million pixels"), "{err}");
    }
}
