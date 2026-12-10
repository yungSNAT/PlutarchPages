//! Links: the Help menu, About dialog and home screen open this fork's GitHub page, its issues and
//! upstream PdfCraft. No ArtCraft marks are shown (the upstream brand licence, for modified versions).

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_engine::links;
use pdfcraft_ui_egui::PdfCraftApp;

use crate::support::{AppHarness, step_collecting_urls};

fn harness(setup: impl FnOnce(&mut PdfCraftApp) + 'static) -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        {
            let mut app = crate::control::new_app();
            app.set_option(&egui::Context::default(), "language", "en").unwrap();
            setup(&mut app);
            app
        }
    });
    h.run_steps(4);
    h
}

#[test]
fn home_screen_links() {
    for (label, url) in [
        ("PlutarchPages on GitHub", "https://github.com/yungSNAT/PlutarchPages"),
        ("Report a problem", "https://github.com/yungSNAT/PlutarchPages/issues"),
        ("Upstream PdfCraft", "https://github.com/storytold/pdfcraft"),
    ] {
        let mut h = harness(|_| {});
        // The card is a group named by its heading, which is a second node of the same name.
        h.get_by_role_and_label(egui::accesskit::Role::Group, "PlutarchPages is a fork of PdfCraft");
        h.get_by_label(label).click();
        let urls = step_collecting_urls(&mut h, 2);
        assert_eq!(urls, [url], "{label}");
    }
}

#[test]
fn no_artcraft_marks_or_discord_button() {
    let h = harness(|_| {});
    assert_eq!(h.query_all_by_label("ArtCraft").count(), 0, "no ArtCraft mark (alt text) on the home screen");
    assert!(h.query_by_label("Discord").is_none(), "no Discord button in the top bar");
}

#[test]
fn about_dialog_credits_upstream_and_shows_links() {
    let pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF";
    // With a document open, so the home screen's own links are not on screen.
    let mut h = harness(move |app| {
        app.open_bytes(&egui::Context::default(), "one.pdf", None, pdf.to_vec()).unwrap();
    });
    assert!(h.execute("help.about"));
    h.run_steps(3);
    assert_eq!(h.query_all_by_label("ArtCraft").count(), 0, "no mark or wordmark (alt text)");
    assert!(h.query_all_by_label_contains("A fork of PdfCraft by the ArtCraft team.").next().is_some(), "the blurb credits upstream");
    h.get_by_label("Report a problem").click();
    let urls = step_collecting_urls(&mut h, 3);
    assert_eq!(urls, [links::ISSUES]);
}

#[test]
fn help_commands_open_each_link() {
    for l in links::LINKS {
        let mut h = harness(|_| {});
        assert!(h.execute(l.command), "{}", l.command);
        assert_eq!(step_collecting_urls(&mut h, 1), [l.url]);
        assert_eq!(pdfcraft_engine::commands::command(l.command).unwrap().menu, Some("Help"));
    }
}

/// Runs frames until the node labelled `label` exists and has stopped moving, then returns it. A table row is named by
/// its first cell, so a name may be the row's and its cell's: the first (outer) node is the one returned.
///
/// The About dialog is a modal centred on its own size, and switching tabs changes that size, so
/// for a few frames afterwards the modal grows and recentres and every control in it moves. A
/// fixed number of frames is a guess at how long that takes: it was too few after the 0.5.0
/// contributors refresh (78 names instead of 5) on some machines, the click on Table landed where
/// the button had been, and the table never opened (#671).
fn settled<'a>(h: &'a mut Harness<'static, PdfCraftApp>, label: &'a str) -> egui_kittest::Node<'a> {
    let mut last = None;
    for _ in 0..60 {
        h.run_steps(1);
        let now = h.query_all_by_label(label).next().map(|n| n.rect());
        if now.is_some() && now == last {
            return h.query_all_by_label(label).next().expect("the node was just found");
        }
        last = now;
    }
    panic!("{label:?} never appeared or never stopped moving");
}

#[test]
fn about_dialog_has_contributors_and_models_tabs() {
    let mut h = harness(|app| app.set_option(&egui::Context::default(), "dialog", "about").unwrap());
    settled(&mut h, "Contributors").click();
    // The owner is always in the compiled-in credits (contributors/contributors.json), shown by username.
    settled(&mut h, "@echelon");
    settled(&mut h, "Table").click();
    settled(&mut h, "PRs");
    settled(&mut h, "Display name").click();
    settled(&mut h, "Brandon Thomas");
    settled(&mut h, "Models").click();
    h.run_steps(4);
    assert!(h.query_all_by_label("Anthropic").count() >= 1);
}
