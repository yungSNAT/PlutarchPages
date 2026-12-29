//! Print as image (Acrobat's Advanced Print Setup ▸ Print As Image): every page
//! sent to the printer as a picture at a chosen resolution, for printers that skip text,
//! shading or transparency. The pages are rendered the way the viewer shows them (reading
//! colours off, the print's own colours) with only what the print's content choice keeps, made
//! into an image-only document, and that document is imposed on the paper like any other. The
//! print is no longer searchable text. With app-managed colour the pictures are converted into
//! the printer's ICC profile ([`pdfcraft_print::colour`]).
//!
//! [`pictures`] renders only some pages, the same way, for the pages that must not reach the
//! Windows print component as they are (Type 3 text, #2684); the others stay vector.

use std::collections::HashMap;
use std::sync::Arc;

use pdfcraft_cos::{Dict, Object, SaveOptions, Stream, write_incremental};
use pdfcraft_create::ImageResolution;
use pdfcraft_print::{Content, Raster};
use pdfcraft_render::{Layer, PRINT_TAG, PageRenderer, RenderRequest};

use crate::export::{ExportSource, encode_png};
use crate::{guard, print_layer_states};

/// `src`'s pages `pages` (0-based, each once, in the order given) as an image-only PDF, one
/// page per entry, the size of the source page as displayed, drawing what `content` prints with
/// the Print event's layer states over `layers` (the document's, as shown).
/// Every page renders and stamps at `raster.dpi`, or at the lowest resolution any page in `pages`
/// needs to stay within the renderer's pixel limits, so all pages keep their source sizes.
pub fn rasterize(src: &ExportSource, layers: &[Layer], pages: &[usize], raster: &Raster, content: Content) -> Result<Vec<u8>, String> {
    let requested_dpi = raster.dpi.clamp(72.0, 600.0);
    let (bytes, printing) = printed(src, layers, content)?;
    let dpi = shared_dpi(src, pages, requested_dpi)?;
    let mut renderer = renderer(src, bytes, printing.as_deref());
    let mut images: Vec<(String, Vec<u8>)> = Vec::with_capacity(pages.len());
    for &page in pages {
        let mut picture = render(&mut renderer, src, page, dpi, raster.grayscale)?;
        // App-managed colour: the picture's values become the printer's, so it is placed as
        // device colour the driver passes on unconverted.
        if let Some(colour) = &raster.colour {
            colour.convert(&mut picture.rgba).map_err(|e| format!("page {}: {e}", page.saturating_add(1)))?;
        }
        images.push((format!("page-{}.png", page.saturating_add(1)), encode_png(picture.width, picture.height, &picture.rgba)?));
    }
    let doc = pdfcraft_create::from_images_with_resolution(&images, ImageResolution::Dpi(dpi)).map_err(|e| e.to_string())?;
    pdfcraft_cos::write_full(&doc, &pdfcraft_cos::SaveOptions::default()).map_err(|e| e.to_string())
}

/// Pages `pages` (0-based) of `printed`, the print copy already reduced to what prints
/// (`pdfcraft_print::keep_printed`), rendered as [`rasterize`] renders them, each as an image
/// XObject of the page as displayed, keyed by page, for `pdfcraft_print::impose_with_pictures`.
/// Each picture is compressed as soon as it is drawn, so only one page's pixels are held at once.
pub fn pictures(
    src: &ExportSource,
    layers: &[Layer],
    printed: &pdfcraft_cos::Document,
    pages: &[usize],
    raster: &Raster,
) -> Result<HashMap<usize, Stream>, String> {
    if pages.is_empty() {
        return Ok(HashMap::new());
    }
    let dpi = raster.dpi.clamp(72.0, 600.0);
    let bytes = Arc::new(pdfcraft_cos::write_full(printed, &SaveOptions::default()).map_err(|e| e.to_string())?);
    let printing = print_layer_states(printed, layers);
    let mut renderer = renderer(src, bytes, printing.as_deref());
    let mut out = HashMap::with_capacity(pages.len());
    for &page in pages {
        if out.contains_key(&page) {
            continue;
        }
        let picture = render(&mut renderer, src, page, dpi, raster.grayscale)?;
        // Opaque after `over_white`: the alpha goes, and grey pictures keep one channel.
        let channels = if raster.grayscale { 1 } else { 3 };
        let samples: Vec<u8> = picture.rgba.as_chunks::<4>().0.iter().flat_map(|px| px.iter().take(channels).copied()).collect();
        let mut image = Dict::new();
        image.set(b"Type".to_vec(), Object::name("XObject"));
        image.set(b"Subtype".to_vec(), Object::name("Image"));
        image.set(b"Width".to_vec(), Object::Int(i64::from(picture.width)));
        image.set(b"Height".to_vec(), Object::Int(i64::from(picture.height)));
        image.set(b"ColorSpace".to_vec(), Object::name(if raster.grayscale { "DeviceGray" } else { "DeviceRGB" }));
        image.set(b"BitsPerComponent".to_vec(), Object::Int(8));
        out.insert(page, Stream::flate(image, &samples));
    }
    Ok(out)
}

/// A page rendered for printing: opaque RGBA (over white, grey when asked).
struct Picture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// The highest resolution at or below `dpi` that fits every page in `pages` within the renderer's
/// pixel limits, so all pages of the image-only PDF render and stamp at one consistent DPI.
fn shared_dpi(src: &ExportSource, pages: &[usize], dpi: f64) -> Result<f64, String> {
    let requested = (dpi / 72.0) as f32;
    let mut scale = requested;
    for &page in pages {
        let number = page.saturating_add(1);
        let (w, h) = src.sizes.get(page).copied().ok_or_else(|| format!("page {number} does not exist"))?;
        scale = scale.min(pdfcraft_render::effective_scale(w, h, requested));
    }
    Ok(f64::from(scale) * 72.0)
}

/// The layers as the vector print sets them, or `None` when the document has no Print entries.
type PrintLayers = Option<Vec<Layer>>;

/// `src`'s bytes reduced to what prints under `content` (`pdfcraft_print::keep_printed`), and
/// the layers as the vector print sets them: as shown, then the Print event's auto state.
fn printed(src: &ExportSource, layers: &[Layer], content: Content) -> Result<(Arc<Vec<u8>>, PrintLayers), String> {
    let (bytes, layers) = guard(|| -> Result<(Vec<u8>, PrintLayers), String> {
        let mut cos = pdfcraft_cos::Document::open_with_password(src.bytes.clone(), src.config.password.as_deref()).map_err(|e| e.to_string())?;
        pdfcraft_print::keep_printed(&mut cos, content);
        let printing = print_layer_states(&cos, layers);
        Ok((write_incremental(&cos, &SaveOptions::default()).map_err(|e| e.to_string())?, printing))
    })??;
    Ok((Arc::new(bytes), layers))
}

/// A renderer of `bytes` with `src`'s configuration, for printing. The bytes hold only what
/// prints, so the viewer's own comment hiding plays no part. Printing is not the View event: a
/// layer the auto state turns off on screen keeps its configured state on paper, and `layers`,
/// when given, are the Print event's.
fn renderer(src: &ExportSource, bytes: Arc<Vec<u8>>, layers: Option<&[Layer]>) -> PageRenderer {
    let mut config = src.config.clone();
    config.hide_comments = false;
    config.for_print = true;
    if let Some(layers) = layers {
        config.layers = Arc::new(layers.iter().map(|l| (l.id.0 as i32, l.id.1 as i32, l.visible)).collect());
    }
    PageRenderer::new(bytes, config)
}

/// Page `page` at `dpi`, or at the largest resolution the renderer allows for a page too large.
fn render(renderer: &mut PageRenderer, src: &ExportSource, page: usize, dpi: f64, grayscale: bool) -> Result<Picture, String> {
    let number = page.saturating_add(1);
    let (w, h) = src.sizes.get(page).copied().ok_or_else(|| format!("page {number} does not exist"))?;
    let scale = pdfcraft_render::effective_scale(w, h, (dpi / 72.0) as f32);
    let r = renderer.render(RenderRequest { page, scale, tag: PRINT_TAG, ..Default::default() });
    if let Some(e) = r.error {
        return Err(format!("page {number}: {e}"));
    }
    let pixels = (r.width as usize).checked_mul(r.height as usize).and_then(|n| n.checked_mul(4));
    if r.width == 0 || r.height == 0 || pixels != Some(r.rgba.len()) {
        return Err(format!("page {number} could not be drawn for printing"));
    }
    let mut rgba = r.rgba.to_vec();
    over_white(&mut rgba, grayscale);
    Ok(Picture { width: r.width, height: r.height, rgba })
}

/// Premultiplied RGBA composed over white paper (opaque), in grey when asked (Rec. 601 luma).
pub(crate) fn over_white(rgba: &mut [u8], grayscale: bool) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let gap = 255 - u32::from(px[3]);
        let (r, g, b) = ((u32::from(px[0]) + gap).min(255), (u32::from(px[1]) + gap).min(255), (u32::from(px[2]) + gap).min(255));
        let (r, g, b) = if grayscale {
            let y = ((299 * r + 587 * g + 114 * b) / 1000).min(255);
            (y, y, y)
        } else {
            (r, g, b)
        };
        px[0] = r as u8;
        px[1] = g as u8;
        px[2] = b as u8;
        px[3] = 255;
    }
}

#[cfg(test)]
mod fork_tests;

#[cfg(test)]
mod coverage_tests {
    use super::{Arc, Content, ExportSource, Object, Raster, pictures, rasterize};

    fn page_box_and_image_px(bytes: &[u8]) -> Vec<((f64, f64), (u32, u32))> {
        let cos = pdfcraft_cos::Document::open(Arc::new(bytes.to_vec())).unwrap();
        pdfcraft_model::pages(&cos)
            .into_iter()
            .map(|p| {
                let mb = cos.resolve(p.dict.get(b"MediaBox").unwrap());
                let arr = mb.as_array().unwrap();
                let w = cos.resolve(&arr[2]).as_f64().unwrap() - cos.resolve(&arr[0]).as_f64().unwrap();
                let h = cos.resolve(&arr[3]).as_f64().unwrap() - cos.resolve(&arr[1]).as_f64().unwrap();
                let res = cos.resolve(p.dict.get(b"Resources").unwrap());
                let xobj = cos.resolve(res.as_dict().unwrap().get(b"XObject").unwrap());
                let im = cos.resolve(xobj.as_dict().unwrap().get(b"Im0").unwrap());
                let Object::Stream(s) = &*im else { panic!("expected image XObject") };
                let px_w = u32::try_from(s.dict.int(b"Width").unwrap()).unwrap();
                let px_h = u32::try_from(s.dict.int(b"Height").unwrap()).unwrap();
                ((w, h), (px_w, px_h))
            })
            .collect()
    }

    #[test]
    fn pictures_handles_empty_and_duplicate_pages() {
        let bytes = Arc::new(
            pdfcraft_testkit::Pdf::new()
                .obj("<< /Type /Catalog /Pages 2 0 R >>")
                .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] >>")
                .obj("<< /Type /Page /Parent 2 0 R >>")
                .build(),
        );
        let cos = pdfcraft_cos::Document::open(bytes.clone()).unwrap();
        let src = ExportSource { bytes, config: Default::default(), pages: 1, sizes: vec![(100.0, 100.0)] };
        let raster = Raster { dpi: 72.0, grayscale: false, colour: None };
        let empty = pictures(&src, &[], &cos, &[], &raster).unwrap();
        assert!(empty.is_empty());
        let deduped = pictures(&src, &[], &cos, &[0, 0], &raster).unwrap();
        assert_eq!(deduped.len(), 1);
    }

    #[test]
    fn rasterize_mixed_size_pages_render_and_stamp_at_shared_dpi() {
        let bytes = Arc::new(
            pdfcraft_testkit::Pdf::new()
                .obj("<< /Type /Catalog /Pages 2 0 R >>")
                .obj("<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>")
                .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] >>")
                .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 14400 20] >>")
                .build(),
        );
        let src = ExportSource { bytes, config: Default::default(), pages: 2, sizes: vec![(200.0, 300.0), (14_400.0, 20.0)] };
        let raster = Raster { dpi: 300.0, grayscale: false, colour: None };
        let expected_scale = pdfcraft_render::effective_scale(14_400.0, 20.0, (300.0 / 72.0) as f32);
        let expected_dpi = f64::from(expected_scale) * 72.0;
        assert!(expected_dpi < 72.0, "the poster page must clamp below 300 dpi: {expected_dpi}");
        let px_pt = 72.0 / expected_dpi;

        let expected_normal_px = (pdfcraft_render::device_pixels(200.0, expected_scale), pdfcraft_render::device_pixels(300.0, expected_scale));
        let expected_poster_px = (pdfcraft_render::device_pixels(14_400.0, expected_scale), pdfcraft_render::device_pixels(20.0, expected_scale));

        for (order, expected) in [
            ([0usize, 1], [((200.0, 300.0), expected_normal_px), ((14_400.0, 20.0), expected_poster_px)]),
            ([1, 0], [((14_400.0, 20.0), expected_poster_px), ((200.0, 300.0), expected_normal_px)]),
        ] {
            let out = rasterize(&src, &[], &order, &raster, Content::Document).unwrap();
            let got = page_box_and_image_px(&out);
            assert_eq!(got.len(), 2);
            for (idx, (((w, h), px), ((src_w, src_h), exp_px))) in got.into_iter().zip(expected).enumerate() {
                assert_eq!(px, exp_px, "order {order:?} page {idx} pixel dimensions");
                let stamped_w = f64::from(px.0) * px_pt;
                let stamped_h = f64::from(px.1) * px_pt;
                assert!((w - stamped_w).abs() < 1e-2 && (h - stamped_h).abs() < 1e-2, "stamped box ({w}, {h}) vs ({stamped_w}, {stamped_h})");
                assert!((w - src_w).abs() <= px_pt && (h - src_h).abs() <= px_pt, "source ({src_w}, {src_h}) vs ({w}, {h})");
            }
        }
    }

    #[test]
    fn rasterize_single_page_empty_and_out_of_range_pages() {
        let bytes = Arc::new(
            pdfcraft_testkit::Pdf::new()
                .obj("<< /Type /Catalog /Pages 2 0 R >>")
                .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 300] >>")
                .obj("<< /Type /Page /Parent 2 0 R >>")
                .build(),
        );
        let src = ExportSource { bytes, config: Default::default(), pages: 1, sizes: vec![(200.0, 300.0)] };
        let raster = Raster { dpi: 144.0, grayscale: false, colour: None };
        let out = rasterize(&src, &[], &[0], &raster, Content::Document).unwrap();
        let got = page_box_and_image_px(&out);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, (400, 600));
        assert!((got[0].0.0 - 200.0).abs() < 1e-2 && (got[0].0.1 - 300.0).abs() < 1e-2);

        assert!(rasterize(&src, &[], &[], &raster, Content::Document).is_err());
        let err = rasterize(&src, &[], &[5], &raster, Content::Document).unwrap_err();
        assert_eq!(err, "page 6 does not exist");
    }
}
