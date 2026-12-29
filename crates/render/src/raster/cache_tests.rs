use std::sync::Arc;

use craft_pdf::interpret::{InterpreterCache, InterpreterSettings};

use super::{PRINT_TAG, PageRenderer, RenderConfig, RenderRequest, RendererBackend, RequestKind, parse};
#[cfg(not(target_arch = "wasm32"))]
use super::{RenderPool, SessionCmd};
use crate::text::TextFilter;

fn multi_page_shared_resources_pdf() -> Vec<u8> {
    let img_data = b"\xff\x00\x00\x00\xff\x00\x00\x00\xff\xff\xff\x00";
    let mut pdf = pdfcraft_testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R >>")
        .obj("<< /Type /Pages /Kids [6 0 R 7 0 R 8 0 R 9 0 R] /Count 4 >>")
        .obj("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
        .stream("/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8", img_data)
        .stream("", b"q 40 0 0 40 10 10 cm /Im0 Do Q BT /F1 12 Tf 10 70 Td (Shared cache page) Tj ET");
    for _ in 0..4 {
        pdf = pdf.obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 120 100] /Resources << /Font << /F1 3 0 R >> /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>",
        );
    }
    pdf.build()
}

fn layered_pdf() -> Vec<u8> {
    let content = b"/OC /L1 BDC 0 1 0 rg 0 0 60 60 re f BT /F1 12 Tf 5 30 Td (LayerText) Tj ET EMC BT /F1 12 Tf 5 10 Td (Always) Tj ET";
    pdfcraft_testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [3 0 R] /D << /ON [3 0 R] >> >> >>")
        .obj("<< /Type /Pages /Kids [6 0 R 7 0 R] /Count 2 >>")
        .obj("<< /Type /OCG /Name (Optional) >>")
        .obj("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
        .stream("", content)
        .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 80 80] /Resources << /Font << /F1 4 0 R >> /Properties << /L1 3 0 R >> >> /Contents 5 0 R >>")
        .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 80 80] /Resources << /Font << /F1 4 0 R >> /Properties << /L1 3 0 R >> >> /Contents 5 0 R >>")
        .build()
}

// Give each page a distinct font dictionary and an Indexed lookup stream.
// Replay page zero at capacity, then again after one more resource forces eviction.
fn distinct_resources(count: usize) -> Vec<u8> {
    let kids: String = (0..count).map(|i| format!("{} 0 R ", 4 + 2 * i)).collect();
    let mut pdf = pdfcraft_testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R >>")
        .obj(format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>"))
        .stream("", b"/P cs 0 scn 0 0 1 1 re f BT /F1 12 Tf 5 20 Td (Example) Tj ET");
    for i in 0..count {
        let table = 5 + 2 * i;
        pdf = pdf
            .obj(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 80 40] /Contents 3 0 R \
                 /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Name /F{i} >> >> \
                 /ColorSpace << /P [/Indexed /DeviceRGB 1 {table} 0 R] >> >> >>"
            ))
            .stream("", [0, 0, 0, 255, 255, 255]);
    }
    pdf.build()
}

fn counted_fonts() -> (InterpreterSettings, Arc<std::sync::atomic::AtomicUsize>) {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let base = InterpreterSettings::default().font_resolver;
    let counted = calls.clone();
    let settings = InterpreterSettings {
        font_resolver: Arc::new(move |query| {
            counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            base(query)
        }),
        ..InterpreterSettings::default()
    };
    (settings, calls)
}

#[test]
fn font_and_colour_caches_reuse_hits_at_capacity_then_release_old_resources() {
    const LIMIT: usize = 128;
    let bytes = Arc::new(distinct_resources(LIMIT + 1));
    let pdf = parse(&bytes, None).expect("parses");
    let cache = InterpreterCache::new();
    let (settings, calls) = counted_fonts();
    let read = |page| {
        let text = crate::text::extract_page_cached(&pdf, &cache, page, &settings).expect("page text");
        assert_eq!(text, crate::text::extract_page(&pdf, page, &InterpreterSettings::default()).expect("fresh text"));
    };
    for page in 0..LIMIT {
        read(page);
    }
    for (page, expected) in [(0, LIMIT), (LIMIT, LIMIT + 1), (LIMIT, LIMIT + 1), (0, LIMIT + 2)] {
        read(page);
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), expected, "font on page {page}");
        assert_eq!(cache.indexed_lookup_reads(), expected, "colour on page {page}");
    }
}

#[test]
fn type3_proc_budget_tracks_live_fonts_across_font_cache_eviction() {
    use hayro::hayro_interpret::font::Glyph;
    use hayro::hayro_interpret::hayro_syntax::Pdf as HayroPdf;
    use hayro::hayro_interpret::{
        BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, Paint, PathDrawMode, SoftMask, TransformExt, interpret_page,
    };
    use kurbo::{Affine, BezPath, Rect};

    struct Type3HeldProbe<'a, 'b> {
        cache: &'b InterpreterCache<'a>,
        peak_held: usize,
    }

    impl<'a> Device<'a> for Type3HeldProbe<'a, '_> {
        fn set_soft_mask(&mut self, _: Option<SoftMask<'a>>) {}
        fn set_blend_mode(&mut self, _: BlendMode) {}
        fn draw_path(&mut self, _: &BezPath, _: Affine, _: &Paint<'a>, _: &PathDrawMode) {}
        fn push_clip_path(&mut self, _: &ClipPath) {}
        fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
        fn draw_glyph(&mut self, glyph: &Glyph<'a>, transform: Affine, glyph_transform: Affine, paint: &Paint<'a>, _: &GlyphDrawMode) {
            if let Glyph::Type3(glyph) = glyph {
                glyph.interpret(self, transform, glyph_transform, paint);
                self.peak_held = self.peak_held.max(self.cache.type3_proc_held());
            }
        }
        fn draw_image(&mut self, _: Image<'a, '_>, _: Affine) {}
        fn pop_clip_path(&mut self) {}
        fn pop_transparency_group(&mut self) {}
    }

    let mut font_entries = String::from("/FT3 4 0 R /FT3B 5 0 R ");
    let mut page1_ops = String::from("BT /FT3 12 Tf 5 20 Td (a) Tj ET q ");
    let mut page2_fonts = String::new();
    let mut page2_ops = String::new();
    for i in 0..128 {
        font_entries.push_str(&format!("/F{i} << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Name /F{i} >> "));
        page1_ops.push_str(&format!("BT /F{i} 12 Tf 5 20 Td (x) Tj ET "));
        page2_fonts.push_str(&format!("/G{i} << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Name /G{i} >> "));
        page2_ops.push_str(&format!("BT /G{i} 12 Tf 5 20 Td (y) Tj ET "));
    }
    page1_ops.push_str("BT /FT3B 12 Tf 5 20 Td (a) Tj ET Q");
    let bytes = Arc::new(
        pdfcraft_testkit::Pdf::new()
            .obj("<< /Type /Catalog /Pages 2 0 R >>")
            .obj("<< /Type /Pages /Kids [6 0 R 7 0 R 8 0 R] /Count 3 >>")
            .stream("", b"500 0 0 0 100 100 d1 0 0 100 100 re f")
            .obj(
                "<< /Type /Font /Subtype /Type3 /Name /FT3 /FontBBox [0 0 500 500] /FontMatrix [0.001 0 0 0.001 0 0] \
                 /CharProcs << /a 3 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
                 /FirstChar 97 /LastChar 97 /Widths [500] >>",
            )
            .obj(
                "<< /Type /Font /Subtype /Type3 /Name /FT3B /FontBBox [0 0 500 500] /FontMatrix [0.001 0 0 0.001 0 0] \
                 /CharProcs << /a 3 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
                 /FirstChar 97 /LastChar 97 /Widths [500] >>",
            )
            .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 80 40] /Resources << /Font << /FT3 4 0 R >> >> /Contents 9 0 R >>")
            .obj(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 80 40] /Resources << /Font << {font_entries} >> >> /Contents 10 0 R >>"))
            .obj(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 80 40] /Resources << /Font << {page2_fonts} >> >> /Contents 11 0 R >>"))
            .stream("", b"BT /FT3 12 Tf 5 20 Td (a) Tj ET")
            .stream("", page1_ops.as_bytes())
            .stream("", page2_ops.as_bytes())
            .build(),
    );
    let parsed = HayroPdf::new(bytes).expect("parses");
    let cache = InterpreterCache::new();
    let render_page = |idx: usize| {
        let page = &parsed.pages()[idx];
        let initial = page.initial_transform(true).to_kurbo();
        let mut ctx = Context::new(initial, Rect::new(0.0, 0.0, 80.0, 40.0), &cache, page.xref(), InterpreterSettings::default());
        let mut probe = Type3HeldProbe { cache: &cache, peak_held: 0 };
        interpret_page(page, &mut ctx, &mut probe);
        probe.peak_held
    };
    let _ = render_page(0);
    let held_a = cache.type3_proc_held();
    assert_eq!(cache.type3_proc_decodes(), 1);
    assert!(held_a > 0);
    let _ = render_page(0);
    assert_eq!(cache.type3_proc_decodes(), 1);
    assert_eq!(cache.type3_proc_held(), held_a);
    // Page 1 saves /FT3 via q after Tf, evicts /FT3 with 128 Type 1 fonts, caches /FT3B
    // whilst /FT3 remains live in the saved state, then drops /FT3 when ctx drops.
    let peak = render_page(1);
    assert_eq!(cache.type3_proc_decodes(), 2);
    assert_eq!(peak, 2 * held_a);
    assert_eq!(cache.type3_proc_held(), held_a);
    // Page 2 evicts /FT3B and drops the last live Type 3 font.
    let _ = render_page(2);
    assert_eq!(cache.type3_proc_held(), 0);
    let _ = render_page(0);
    assert_eq!(cache.type3_proc_decodes(), 3);
    assert_eq!(cache.type3_proc_held(), held_a);
}

#[test]
fn raster_cache_rotates_without_changing_pixels() {
    let bytes = Arc::new(multi_page_shared_resources_pdf());
    let pdf = parse(&bytes, None).expect("parses");
    let (settings, calls) = counted_fonts();
    let config = RenderConfig::default();
    let caches = super::PageCaches::default();
    let render = |page| {
        let request = RenderRequest { page, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false };
        super::render_page_with_caches(&pdf, &caches, &settings, &config, request).expect("pixels").2
    };
    let first = render(0);
    for i in 1..64 {
        assert_eq!(&*render(i % 4), &*first);
    }
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert_eq!(&*render(0), &*first);
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
}

#[test]
fn cached_text_extraction_resolves_shared_font_once_across_pages() {
    let bytes = Arc::new(multi_page_shared_resources_pdf());
    let pdf = parse(&bytes, None).expect("parses");
    let cache = InterpreterCache::new();
    let (settings, calls) = counted_fonts();
    for page in 0..4 {
        let text = crate::text::extract_page_cached(&pdf, &cache, page, &settings).expect("page text");
        assert_eq!(text, crate::text::extract_page(&pdf, page, &InterpreterSettings::default()).expect("fresh text"));
    }
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1, "shared font must resolve once across all 4 pages");
}

#[test]
fn page_renderer_session_matches_inline_across_pixels_and_text() {
    let bytes = Arc::new(multi_page_shared_resources_pdf());
    let mut session = PageRenderer::new(bytes.clone(), RenderConfig::default());
    let mut inline = PageRenderer::new_inline(bytes, RenderConfig::default());
    assert_eq!(session.page_count(), 4);
    assert_eq!(inline.page_count(), 4);

    for page in 0..4 {
        let px_req = RenderRequest { page, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false };
        let tx_req = RenderRequest { page, kind: RequestKind::Text, tile: None, scale: 1.0, tag: 0, preview: false };
        let s_px = session.render(px_req);
        let i_px = inline.render(px_req);
        assert!(s_px.error.is_none() && i_px.error.is_none());
        assert_eq!((s_px.width, s_px.height, &*s_px.rgba), (i_px.width, i_px.height, &*i_px.rgba));

        let s_tx = session.render(tx_req);
        let i_tx = inline.render(tx_req);
        assert!(s_tx.error.is_none() && i_tx.error.is_none());
        assert_eq!(s_tx.text, i_tx.text);

        assert_eq!(session.filtered_text(page, TextFilter::default()), inline.filtered_text(page, TextFilter::default()));
        assert_eq!(session.text_with_hidden(page), inline.text_with_hidden(page));
    }

    assert_eq!(session.stats(), inline.stats());
    assert_eq!(session.stats().parser_builds, 1);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn render_pool_text_extraction_matches_fresh_renderer() {
    let bytes = Arc::new(multi_page_shared_resources_pdf());
    let mut reference = PageRenderer::new_inline(bytes.clone(), RenderConfig::default());
    let expected: Vec<_> = (0..4)
        .map(|page| {
            reference
                .render(RenderRequest { page, kind: RequestKind::Text, tile: None, scale: 1.0, tag: 0, preview: false })
                .text
                .expect("reference text")
        })
        .collect();

    let pool = RenderPool::new(bytes, 2, RenderConfig::default());
    pool.set_queue((0..4).map(|page| RenderRequest { page, kind: RequestKind::Text, tile: None, scale: 1.0, tag: 0, preview: false }).collect());
    let mut got = vec![None; 4];
    for _ in 0..4 {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let out = loop {
            let alive = pool.has_live_worker();
            if let Some(page) = pool.try_recv() {
                break page;
            }
            assert!(alive, "all render workers exited");
            assert!(std::time::Instant::now() < deadline, "timed out waiting for pool text result");
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        assert!(out.error.is_none(), "{:?}", out.error);
        got[out.request.page] = out.text;
    }
    for (page, (actual, expected)) in got.into_iter().zip(expected).enumerate() {
        assert_eq!(actual.as_deref(), Some(&*expected), "page {page}");
    }
}

#[test]
fn print_preview_and_screen_caches_stay_isolated_for_pixels_and_text() {
    let bytes = Arc::new(layered_pdf());
    let config = RenderConfig { layers: Arc::new(vec![(3, 0, true)]), print_layers: Some(Arc::new(vec![(3, 0, false)])), ..RenderConfig::default() };
    let mut session = PageRenderer::new(bytes.clone(), config.clone());
    let mut fresh = PageRenderer::new_inline(bytes, config);

    let px_req = |page, tag| RenderRequest { page, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag, preview: false };
    let tx_req = |page, tag| RenderRequest { page, kind: RequestKind::Text, tile: None, scale: 1.0, tag, preview: false };

    for &(page, tag) in &[(0, 0), (0, PRINT_TAG), (1, 0), (1, PRINT_TAG), (0, 0), (1, PRINT_TAG)] {
        let s_px = session.render(px_req(page, tag));
        let f_px = fresh.render(px_req(page, tag));
        assert!(s_px.error.is_none() && f_px.error.is_none());
        assert_eq!(&*s_px.rgba, &*f_px.rgba, "pixel mismatch on page {page} tag {tag}");

        let s_tx = session.render(tx_req(page, tag));
        let f_tx = fresh.render(tx_req(page, tag));
        assert!(s_tx.error.is_none() && f_tx.error.is_none());
        assert_eq!(s_tx.text, f_tx.text, "text mismatch on page {page} tag {tag}");
        let plain = s_tx.text.expect("text").plain_text();
        if tag == PRINT_TAG {
            assert!(!plain.contains("LayerText") && plain.contains("Always"), "print preview leaked screen layer: {plain:?}");
        } else {
            assert!(plain.contains("LayerText") && plain.contains("Always"), "screen render lost layer after print preview: {plain:?}");
        }
    }
}

#[test]
fn session_panic_recovery_drops_caches_and_rebuilds_cleanly() {
    let bytes = Arc::new(multi_page_shared_resources_pdf());
    let mut renderer = PageRenderer::new(bytes.clone(), RenderConfig::default());
    let mut fresh = PageRenderer::new_inline(bytes, RenderConfig::default());
    let px_req = RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false };
    let tx_req = RenderRequest { page: 1, kind: RequestKind::Text, tile: None, scale: 1.0, tag: 0, preview: false };

    let before_px = renderer.render(px_req);
    assert!(before_px.error.is_none());

    #[cfg(not(target_arch = "wasm32"))]
    if matches!(renderer.backend, RendererBackend::Session(_)) {
        renderer.call_session(|reply| SessionCmd::InjectPanic { fail_reparse: false, reply }).expect("acked");
    }

    let after_px = renderer.render(px_req);
    let fresh_px = fresh.render(px_req);
    assert_eq!(&*after_px.rgba, &*fresh_px.rgba);
    assert_eq!(renderer.render(tx_req).text, fresh.render(tx_req).text);
    #[cfg(not(target_arch = "wasm32"))]
    assert_eq!(renderer.stats().parser_builds, 2);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn session_failed_reparse_transitions_to_unparsed() {
    let bytes = Arc::new(multi_page_shared_resources_pdf());
    let mut renderer = PageRenderer::new(bytes, RenderConfig::default());
    assert_eq!(renderer.page_count(), 4);
    renderer.call_session(|reply| SessionCmd::InjectPanic { fail_reparse: true, reply }).expect("acked");
    assert_eq!(renderer.page_count(), 0);
    assert!(matches!(renderer.backend, RendererBackend::Unparsed));
    assert_eq!(renderer.stats().parser_builds, 2);
    assert!(renderer.filtered_text(0, TextFilter::default()).is_err());
    assert!(renderer.text_with_hidden(0).is_err());
    assert!(renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, ..Default::default() }).error.is_some());
}

#[test]
fn inline_reparse_handles_success_and_failure() {
    let bytes = Arc::new(multi_page_shared_resources_pdf());
    let mut renderer = PageRenderer::new_inline(bytes, RenderConfig::default());
    assert_eq!(renderer.page_count(), 4);
    renderer.reparse_inline();
    assert_eq!(renderer.page_count(), 4);
    assert_eq!(renderer.stats().parser_builds, 2);
    assert!(renderer.filtered_text(0, TextFilter::default()).is_ok());
    assert!(renderer.text_with_hidden(0).is_ok());
    assert!(renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false }).error.is_none());

    if let RendererBackend::Inline(inline) = &mut renderer.backend {
        inline.bytes = Arc::new(b"not a pdf".to_vec());
    }
    renderer.reparse_inline();
    assert_eq!(renderer.page_count(), 0);
    assert!(matches!(renderer.backend, RendererBackend::Unparsed));
    assert_eq!(renderer.stats().parser_builds, 3);
    assert!(renderer.filtered_text(0, TextFilter::default()).is_err());
    assert!(renderer.text_with_hidden(0).is_err());
    assert!(renderer.render(RenderRequest { page: 0, kind: RequestKind::Text, ..Default::default() }).error.is_some());
}

#[test]
fn inline_text_and_render_panic_recovery_reparse_cleanly() {
    let bytes = Arc::new(multi_page_shared_resources_pdf());
    let mut renderer = PageRenderer::new_inline(bytes, RenderConfig::default());
    let panicking_settings = InterpreterSettings { font_resolver: Arc::new(|_| panic!("injected font panic")), ..InterpreterSettings::default() };
    if let RendererBackend::Inline(inline) = &mut renderer.backend {
        inline.settings = panicking_settings;
    }

    assert!(renderer.filtered_text(0, TextFilter::default()).is_err());
    assert_eq!(renderer.stats().parser_builds, 2);
    assert!(renderer.text_with_hidden(0).is_err());
    assert_eq!(renderer.stats().parser_builds, 3);
    assert!(renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() }).error.is_some());
    assert_eq!(renderer.stats().parser_builds, 4);
}

#[test]
fn unparsable_document_fails_gracefully_across_all_methods() {
    let mut renderer = PageRenderer::new(Arc::new(b"not a pdf".to_vec()), RenderConfig::default());
    assert_eq!(renderer.page_count(), 0);
    assert!(matches!(renderer.backend, RendererBackend::Unparsed));
    assert!(renderer.filtered_text(0, TextFilter::default()).is_err());
    assert!(renderer.text_with_hidden(0).is_err());
    assert!(renderer.render(RenderRequest { page: 0, kind: RequestKind::Text, ..Default::default() }).error.is_some());

    let inline = PageRenderer::new_inline(Arc::new(b"not a pdf".to_vec()), RenderConfig::default());
    assert_eq!(inline.page_count(), 0);
    assert!(matches!(inline.backend, RendererBackend::Unparsed));
}

fn annotation_and_appearance_pdf() -> Vec<u8> {
    pdfcraft_testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
        .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 50] /Annots [4 0 R 5 0 R] >>")
        .obj("<< /Type /Annot /Subtype /Widget /FT /Btn /Ff 65536 /T (a) /Rect [0 0 40 40] /F 2 /AP << /N 6 0 R >> >>")
        .obj("<< /Type /Annot /Subtype /Widget /FT /Btn /Ff 65536 /T (b) /Rect [50 0 90 40] /F 4 /AP << /N 7 0 R >> >>")
        .stream("/Type /XObject /Subtype /Form /BBox [0 0 40 40]", b"1 0 0 rg 0 0 40 40 re f")
        .stream("/Type /XObject /Subtype /Form /BBox [0 0 40 40]", b"0 0 1 rg 0 0 40 40 re f")
        .stream("/Type /XObject /Subtype /Form /BBox [0 0 40 40]", b"0 1 0 rg 0 0 40 40 re f")
        .build()
}

#[test]
fn print_preview_live_overrides_isolate_each_condition_independently() {
    let bytes = Arc::new(annotation_and_appearance_pdf());
    let pdf = parse(&bytes, None).expect("parses");
    let px = |out: &super::RenderedPage, x: u32, y: u32| out.rgba[((y * out.width + x) * 4) as usize..][..3].to_vec();
    let print_req = RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: PRINT_TAG, preview: false };
    let screen_req = RenderRequest { tag: 0, ..print_req };

    // Annotation overrides only (appearance overrides empty): PRINT_TAG must ignore them.
    let ann_cfg = RenderConfig { annotations: Arc::new(vec![(4, 0, true)]), ..RenderConfig::default() };
    let mut ann_r = PageRenderer::new(bytes.clone(), ann_cfg);
    assert_eq!(px(&ann_r.render(screen_req), 20, 25), [255, 0, 0]);
    assert_eq!(px(&ann_r.render(print_req), 20, 25), [255, 255, 255]);

    // Appearance overrides only (annotation overrides empty): PRINT_TAG must ignore them.
    let app_cfg = RenderConfig { appearances: Arc::new(vec![(5, 0, 8, 0)]), ..RenderConfig::default() };
    let mut app_r = PageRenderer::new(bytes, app_cfg);
    assert_eq!(px(&app_r.render(screen_req), 70, 25), [0, 255, 0]);
    assert_eq!(px(&app_r.render(print_req), 70, 25), [0, 0, 255]);

    // Neither override (nor system_fonts nor print_layers): print caches stay unallocated.
    let plain_cfg = RenderConfig::default();
    let caches = super::PageCaches::default();
    let out = super::render_page_with_caches(&pdf, &caches, &plain_cfg.settings(), &plain_cfg, print_req);
    assert!(out.is_ok());
    assert!(caches.print.get().is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn native_session_drop_closes_channel_and_joins_worker_before_returning() {
    let bytes = Arc::new(multi_page_shared_resources_pdf());
    let mut renderer = PageRenderer::new(bytes, RenderConfig::default());
    let exited = match &renderer.backend {
        RendererBackend::Session(session) => session.exited.clone(),
        _ => panic!("expected native session backend"),
    };
    assert!(!exited.load(std::sync::atomic::Ordering::Acquire));
    assert!(renderer.render(RenderRequest { page: 0, kind: RequestKind::Text, ..Default::default() }).error.is_none());
    drop(renderer);
    assert!(exited.load(std::sync::atomic::Ordering::Acquire), "NativeSession::drop must join worker before returning");
}

#[test]
fn page_renderer_accumulates_render_stats_across_pages() {
    let bytes = Arc::new(multi_page_shared_resources_pdf());
    let tile = Some(super::Tile { x: 0, y: 0, w: 16, h: 16 });
    let mut r = PageRenderer::new(bytes, RenderConfig::default());
    assert!(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false }).error.is_none());
    assert!(r.render(RenderRequest { page: 1, kind: RequestKind::Pixels, tile, scale: 1.0, tag: 0, preview: false }).error.is_none());
    assert!(r.render(RenderRequest { page: 2, kind: RequestKind::Text, tile: None, scale: 1.0, tag: 0, preview: false }).error.is_none());
    let s = r.stats();
    assert_eq!(s.render_requests, 3);
    assert_eq!(s.tile_requests, 1);
    assert_eq!(s.page_interpretations, 2);
    assert_eq!(s.rasterizations, 2);
    assert_eq!(s.text_interpretations, 1);
    assert_eq!(s.parser_builds, 1);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn handle_session_cmd_recovers_from_panics_and_emits_rebuild_reply() {
    let bytes = Arc::new(multi_page_shared_resources_pdf());
    let pdf = parse(&bytes, None).expect("parses");
    let caches = super::PageCaches::default();
    let config = RenderConfig::default();
    let panicking = InterpreterSettings { font_resolver: Arc::new(|_| panic!("injected font panic")), ..InterpreterSettings::default() };

    let (ft_tx, ft_rx) = std::sync::mpsc::sync_channel(1);
    let pending = super::handle_session_cmd(
        &pdf,
        &caches,
        &panicking,
        &config,
        SessionCmd::FilteredText { page: 0, filter: TextFilter::default(), reply: ft_tx },
    )
    .expect("panic must request rebuild");
    (pending.send)(super::Rebuild::Rebuilt(Some(4)));
    let (ft_res, ft_rebuild) = ft_rx.recv().expect("reply delivered");
    assert!(ft_res.expect_err("panic reported").contains("text extraction failed"));
    assert!(matches!(ft_rebuild, super::Rebuild::Rebuilt(Some(4))));

    let (th_tx, th_rx) = std::sync::mpsc::sync_channel(1);
    let pending = super::handle_session_cmd(&pdf, &caches, &panicking, &config, SessionCmd::TextWithHidden { page: 0, reply: th_tx })
        .expect("panic must request rebuild");
    (pending.send)(super::Rebuild::Rebuilt(Some(4)));
    let (th_res, th_rebuild) = th_rx.recv().expect("reply delivered");
    assert!(th_res.expect_err("panic reported").contains("text extraction crashed on page 1"));
    assert!(matches!(th_rebuild, super::Rebuild::Rebuilt(Some(4))));
}

#[test]
fn disconnected_session_and_non_matching_helpers_fail_gracefully() {
    let mut unparsed = PageRenderer::new_inline(Arc::new(b"not a pdf".to_vec()), RenderConfig::default());
    #[cfg(not(target_arch = "wasm32"))]
    assert!(unparsed.call_session(|reply| SessionCmd::InjectPanic { fail_reparse: false, reply }).is_none());
    unparsed.reparse_inline();
    assert!(matches!(unparsed.backend, RendererBackend::Unparsed));

    let mut inline = PageRenderer::new_inline(Arc::new(multi_page_shared_resources_pdf()), RenderConfig::default());
    assert!(inline.text_with_hidden(99).expect_err("missing page").contains("page 100 does not exist"));

    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut disconnected = PageRenderer::new(Arc::new(multi_page_shared_resources_pdf()), RenderConfig::default());
        if let RendererBackend::Session(session) = &mut disconnected.backend {
            drop(session.tx.take());
        }
        assert!(disconnected.filtered_text(0, TextFilter::default()).is_err());
        assert!(disconnected.text_with_hidden(0).is_err());
        assert!(disconnected.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() }).error.is_some());
    }
}

#[test]
fn print_preview_ignores_caller_system_font_resolver() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let bytes = Arc::new(multi_page_shared_resources_pdf());
    let pdf = parse(&bytes, None).expect("parses");
    let caches = super::PageCaches::default();
    let config = RenderConfig { system_fonts: true, ..RenderConfig::default() };
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let base = InterpreterSettings::default().font_resolver;
    let settings = InterpreterSettings {
        font_resolver: Arc::new(move |query| {
            count.fetch_add(1, Ordering::Relaxed);
            base(query)
        }),
        ..InterpreterSettings::default()
    };

    let print = super::render_page_with_caches(
        &pdf,
        &caches,
        &settings,
        &config,
        RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: PRINT_TAG, preview: false },
    );
    assert!(print.is_ok());
    assert_eq!(calls.load(Ordering::Relaxed), 0, "print preview must use its own font resolver");

    let screen = super::render_page_with_caches(
        &pdf,
        &caches,
        &settings,
        &config,
        RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false },
    );
    assert!(screen.is_ok());
    assert!(calls.load(Ordering::Relaxed) > 0, "screen render uses caller font resolver");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn session_spawn_or_handshake_failure_falls_back_to_inline() {
    let bytes = Arc::new(multi_page_shared_resources_pdf());
    let req = RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false };
    let expected = PageRenderer::new_inline(bytes.clone(), RenderConfig::default()).render(req);
    assert!(expected.error.is_none(), "{:?}", expected.error);

    let mut spawn_err = PageRenderer::new_with_spawn(bytes.clone(), RenderConfig::default(), |_| Err(std::io::Error::other("spawn failed")));
    assert_eq!(spawn_err.page_count(), 4);
    assert_eq!(spawn_err.render(req).rgba, expected.rgba);

    let mut handshake_err = PageRenderer::new_with_spawn(bytes, RenderConfig::default(), |_| Ok(std::thread::spawn(|| ())));
    assert_eq!(handshake_err.page_count(), 4);
    assert_eq!(handshake_err.render(req).rgba, expected.rgba);
}
