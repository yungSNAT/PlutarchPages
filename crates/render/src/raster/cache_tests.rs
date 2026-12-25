use std::sync::Arc;

use craft_pdf::interpret::{InterpreterCache, InterpreterSettings};

use super::{PRINT_TAG, PageRenderer, RenderConfig, RenderPool, RenderRequest, RendererBackend, RequestKind, SessionCmd, parse};
use crate::text::TextFilter;

fn multi_page_shared_resources_pdf() -> Vec<u8> {
    let img_data = b"\xff\x00\x00\x00\xff\x00\x00\x00\xff\xff\xff\x00";
    let mut pdf = pdfcraft_testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R >>")
        .obj("<< /Type /Pages /Kids [6 0 R 7 0 R 8 0 R 9 0 R] /Count 4 >>")
        .obj("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
        .stream("<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 >>", img_data)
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

#[test]
fn cached_text_extraction_resolves_shared_font_once_across_pages() {
    let bytes = Arc::new(multi_page_shared_resources_pdf());
    let pdf = parse(&bytes, None).expect("parses");
    let cache = InterpreterCache::new();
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
            if let Some(page) = pool.try_recv() {
                break page;
            }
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
