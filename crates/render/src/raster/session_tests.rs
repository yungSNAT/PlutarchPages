use std::sync::Arc;

use craft_pdf::interpret::InterpreterSettings;

#[cfg(not(target_arch = "wasm32"))]
use super::SessionCmd;
use super::cache_tests::multi_page_shared_resources_pdf;
use super::{PRINT_TAG, PageRenderer, RenderConfig, RenderRequest, RendererBackend, RequestKind, parse};
#[cfg(not(target_arch = "wasm32"))]
use crate::text::TextFilter;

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
