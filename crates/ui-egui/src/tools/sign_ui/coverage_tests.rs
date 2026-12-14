//! Signing as a reader meets it: the dialogs' steps and buttons, the Signatures panel, the
//! Certificate Viewer, and what signing does when an ID, a save or a pick goes wrong.

use super::*;
use egui_kittest::{Harness, kittest::Queryable};
use std::cell::Cell;
use std::rc::Rc;

/// A fresh folder per call: tests run in parallel.
fn scratch() -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("pdfcraft-sign-cov-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("scratch folder");
    d
}

fn listed(path: &str, name: &str) -> DigitalIdEntry {
    DigitalIdEntry {
        path: path.into(),
        name: name.into(),
        issuer: "Issuer".into(),
        email: "ada@example.com".into(),
        expires: "2030.01.01".into(),
        unusable: None,
    }
}

fn cert(name: &str, org: &str) -> Certificate {
    let key = PrivateKey::generate_p256().expect("key");
    Certificate::self_signed(&Name::build(name, "", org, "", ""), &key, sign::Time::from_unix(0), 1, &[7]).expect("certificate")
}

/// A P-256 digital ID saved in `dir` with password "secret12".
fn id_file(dir: &std::path::Path) -> PathBuf {
    let key = PrivateKey::generate_p256().expect("key");
    let certificate = Certificate::self_signed(&Name::build("Grace Hopper", "", "", "", ""), &key, sign::Time::from_unix(0), 5, &[9]).expect("cert");
    let id = DigitalId { key, certificate, chain: Vec::new(), friendly_name: None };
    let path = dir.join("grace.p12");
    std::fs::write(&path, sign::pkcs12::write(&id, "secret12").expect("p12")).expect("write");
    path
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let img = craft_image_codecs::Image::from_u8(w, h, craft_image_codecs::ChannelLayout::Rgba, [20u8, 30, 40, 255].repeat((w * h) as usize))
        .expect("image");
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).expect("png")
}

/// An app showing a blank page, signing with the ID at `path` (password "secret12").
fn signing_app(path: &str) -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    let bytes = app.session.create_blank(200.0, 200.0, 1).expect("blank");
    app.open_bytes("unsigned.pdf", None, bytes.as_ref().clone()).expect("open");
    app.digital_ids = vec![listed(path, "Grace Hopper")];
    let mut draft = SignDraft::new(0, None, None, None, &app.digital_ids);
    draft.step = SignStep::SignAs;
    draft.selected = Some(0);
    draft.password = "secret12".into();
    app.sign_draft = Some(draft);
    app
}

// Saving a new ID.

#[test]
fn new_ids_are_kept_beside_the_recovery_folder() {
    assert!(id_dir().is_none_or(|d| d.ends_with("Digital IDs")));
}

#[test]
fn a_new_id_in_a_missing_folder_is_an_error() {
    let dir = scratch();
    let err = save_new_id_file(&dir.join("missing"), "Ada", b"p12").expect_err("no folder");
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_new_id_gives_up_when_every_name_is_taken() {
    let dir = scratch();
    for i in 1..=10_000u32 {
        let name = if i == 1 { "Ada.p12".to_string() } else { format!("Ada {i}.p12") };
        std::fs::write(dir.join(name), b"").expect("taken");
    }
    let err = save_new_id_file(&dir, "Ada", b"p12").expect_err("no free name");
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    let _ = std::fs::remove_dir_all(&dir);
}

fn creating(name: &str, password: &str, confirm: &str, key: &str, dir: &std::path::Path) -> Result<usize, String> {
    let mut app = PdfCraftApp::new();
    app.export_dir_override = Some(dir.to_string_lossy().into_owned());
    let mut draft = SignDraft::new(0, None, None, None, &[]);
    draft.new_id.name = name.into();
    draft.new_id.password = password.into();
    draft.new_id.confirm = confirm.into();
    draft.new_id.key = KEY_ALGORITHMS.iter().position(|k| k.1 == key).expect("algorithm");
    app.sign_draft = Some(draft);
    app.create_digital_id()
}

#[test]
fn a_new_id_needs_a_name_and_a_confirmed_long_password() {
    let dir = scratch();
    assert_eq!(creating(" ", "secret12", "secret12", "p256", &dir), Err("Enter a name.".into()));
    assert_eq!(creating("Ada", "short", "short", "p256", &dir), Err("The password must have at least 8 characters.".into()));
    assert_eq!(creating("Ada", "secret12", "secret13", "p256", &dir), Err("The passwords do not match.".into()));
    let mut app = PdfCraftApp::new();
    assert_eq!(app.create_digital_id(), Err("nothing to create".into()));
    assert_eq!(app.import_digital_id(), Err("nothing to import".into()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_new_id_can_use_rsa_keys() {
    let dir = scratch();
    assert_eq!(creating("Ada", "secret12", "secret12", "rsa2048", &dir), Ok(0));
    assert_eq!(creating("Bea", "secret12", "secret12", "rsa3072", &dir), Ok(0));
    assert!(dir.join("Ada.p12").exists() && dir.join("Bea.p12").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn importing_says_why_an_id_file_would_not_open() {
    let dir = scratch();
    let good = id_file(&dir);
    let bad = dir.join("bad.p12");
    std::fs::write(&bad, b"not a digital ID").expect("write");
    let mut app = PdfCraftApp::new();
    let mut draft = SignDraft::new(0, None, None, None, &[]);
    draft.new_id.file = good.to_string_lossy().into_owned();
    draft.new_id.file_password = "wrong-password".into();
    app.sign_draft = Some(draft);
    assert_eq!(app.import_digital_id(), Err("The password is incorrect.".into()));
    app.sign_draft.as_mut().expect("draft").new_id.file = bad.to_string_lossy().into_owned();
    let err = app.import_digital_id().expect_err("not a digital ID");
    assert_ne!(err, "The password is incorrect.");
    let _ = std::fs::remove_dir_all(&dir);
}

// Signing.

#[test]
fn os_key_store_ids_are_refused_where_there_is_no_such_store() {
    for reference in ["keychain:abc", "windows:abc"] {
        let mut app = signing_app(reference);
        let err = app.finish_signing().expect_err("not signed");
        assert!(err.starts_with(reference), "{err}");
    }
    #[cfg(not(target_os = "macos"))]
    assert!(keychain_id("keychain:x").is_err());
}

#[test]
fn a_file_that_is_not_an_id_stops_signing() {
    let dir = scratch();
    let bad = dir.join("bad.p12");
    std::fs::write(&bad, b"not a digital ID").expect("write");
    let mut app = signing_app(&bad.to_string_lossy());
    app.save_override = Some(dir.join("out.pdf").to_string_lossy().into_owned());
    let err = app.finish_signing().expect_err("not signed");
    assert_ne!(err, "The password is incorrect.");
    assert!(!dir.join("out.pdf").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_signature_the_engine_refuses_leaves_the_presign_step_pending() {
    let dir = scratch();
    let path = id_file(&dir);
    let mut app = signing_app(&path.to_string_lossy());
    app.save_override = Some(dir.join("out.pdf").to_string_lossy().into_owned());
    app.sign_draft.as_mut().expect("draft").field = Some("No such field".into());
    let (_, id) = app.active_ids().expect("active");
    app.presign = Some((id, 0));
    assert!(app.finish_signing().is_err());
    assert_eq!(app.presign, Some((id, 0)));
    assert!(!dir.join("out.pdf").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_signed_file_that_cannot_be_saved_is_not_signed() {
    let dir = scratch();
    let path = id_file(&dir);
    let mut app = signing_app(&path.to_string_lossy());
    app.save_override = Some(dir.join("missing").join("out.pdf").to_string_lossy().into_owned());
    let err = app.finish_signing().expect_err("not saved");
    assert!(err.starts_with("Could not save"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn signing_saves_where_the_picker_says() {
    let dir = scratch();
    let path = id_file(&dir);
    let out = dir.join("picked.pdf");
    let mut app = signing_app(&path.to_string_lossy());
    app.pick_override = Some(vec![out.to_string_lossy().into_owned()]);
    assert_eq!(app.finish_signing(), Ok(()));
    app.process_picked();
    assert!(out.exists(), "signed and saved where picked");

    // A pick that can't be written to says so.
    let mut app = signing_app(&path.to_string_lossy());
    app.pick_override = Some(vec![dir.join("missing").join("x.pdf").to_string_lossy().into_owned()]);
    assert_eq!(app.finish_signing(), Ok(()));
    app.process_picked();
    assert!(app.toast.as_ref().is_some_and(|(m, _)| m.starts_with("Could not save")), "{:?}", app.toast);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_chosen_signature_image_reaches_only_the_dialog_that_asked() {
    let dir = scratch();
    let image = dir.join("sig.png");
    std::fs::write(&image, png(12, 4)).expect("png");
    let junk = dir.join("junk.png");
    std::fs::write(&junk, b"not an image").expect("junk");
    let mut app = signing_app("/ids/grace.p12");
    app.dialog = Some(crate::Dialog::Sign);

    app.pick_override = Some(vec![image.to_string_lossy().into_owned()]);
    app.pick_sign_graphic_image();
    app.process_picked();
    let d = app.sign_draft.as_ref().expect("draft");
    assert!(matches!(d.graphic, SignGraphic::Image(_)) && d.image.is_some());

    // An image arriving after the draft went is dropped.
    app.pick_sign_graphic_image();
    app.sign_draft = None;
    app.process_picked();
    assert!(app.sign_draft.is_none());

    // One that isn't an image says so.
    app.sign_draft = Some(SignDraft::new(0, None, None, None, &app.digital_ids));
    app.pick_override = Some(vec![junk.to_string_lossy().into_owned()]);
    app.pick_sign_graphic_image();
    app.process_picked();
    assert!(app.toast.as_ref().is_some_and(|(m, _)| m.starts_with("Couldn't import the signature image")), "{:?}", app.toast);

    // One for a dialog that has closed meanwhile is dropped.
    app.pick_override = Some(vec![image.to_string_lossy().into_owned()]);
    app.pick_sign_graphic_image();
    app.dialog = None;
    app.process_picked();
    assert!(app.sign_draft.as_ref().is_some_and(|d| d.image.is_none()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn signing_starts_with_the_image_last_signed_with() {
    let image = SignatureImage::from_bytes(&png(12, 4)).expect("image");
    let mut app = PdfCraftApp::new();
    app.sign_graphic = SignGraphic::Image(image.clone());
    app.start_signing(0, Some([10.0, 10.0, 110.0, 50.0]), None, None);
    let d = app.sign_draft.as_ref().expect("draft");
    assert_eq!(d.image.as_ref(), Some(&image));
    assert_eq!(app.dialog, Some(crate::Dialog::Sign));
}

#[test]
fn an_abandoned_presign_step_is_taken_back_once_no_pick_is_pending() {
    let mut app = PdfCraftApp::new();
    let bytes = app.session.create_blank(200.0, 200.0, 2).expect("blank");
    app.open_bytes("form.pdf", None, bytes.as_ref().clone()).expect("open");
    assert!(app.apply_edit(pdfcraft_engine::Edit::RotatePages { pages: vec![0], degrees: 90 }));
    let (_, id) = app.active_ids().expect("active");
    let depth = app.session.get(id).expect("doc").undo_depth();
    app.presign = Some((id, depth));

    // A save picker still open for it keeps it.
    app.pick_override = Some(vec!["unused.pdf".into()]);
    assert!(app.ask_one(crate::pickers::Ask::File(rfd::AsyncFileDialog::new()), None, |_, _| {}));
    app.settle_presign();
    assert_eq!(app.presign, Some((id, depth)));
    app.process_picked();

    app.settle_presign();
    assert_eq!(app.presign, None);
    assert_eq!(app.session.get(id).expect("doc").info.pages[0].rotation, 0, "the step is undone");
}

#[test]
fn removing_ids_keeps_the_selection_and_ends_on_configure() {
    let mut app = PdfCraftApp::new();
    app.digital_ids = vec![listed("/ids/a.p12", "A"), listed("/ids/b.p12", "B")];
    let mut draft = SignDraft::new(0, None, None, None, &app.digital_ids);
    draft.selected = Some(0);
    app.sign_draft = Some(draft);
    assert!(app.remove_digital_id(1));
    assert_eq!(app.sign_draft.as_ref().expect("draft").selected, Some(0), "an earlier selection stays");
    assert!(app.remove_digital_id(0));
    assert_eq!(app.sign_draft.as_ref().expect("draft").step, SignStep::Configure);
}

#[test]
fn trusting_a_certificate_adds_it_once() {
    let mut app = PdfCraftApp::new();
    let c = cert("Ada", "");
    app.trust_certificate(c.clone());
    app.trust_certificate(c);
    assert_eq!(app.session.trusted_certificates().len(), 1);
}

#[test]
fn snapshots_open_in_presentation_when_full_screen() {
    let mut app = PdfCraftApp::new();
    let bytes = app.session.create_blank(200.0, 200.0, 1).expect("blank");
    let len = bytes.len();
    app.open_bytes("doc.pdf", None, bytes.as_ref().clone()).expect("open");
    app.full_screen = true;
    app.view_signed_version(len, 1);
    assert_eq!(app.views.len(), 2);
    app.active = Some(0);
    app.open_revision(1);
    assert!(app.views.len() >= 2);

    // Nothing at all is no document.
    app.active = Some(0);
    let before = app.views.len();
    app.view_signed_version(0, 1);
    assert_eq!(app.views.len(), before);
    assert!(app.toast.as_ref().is_some_and(|(m, _)| m.starts_with("Couldn't open the signed version")), "{:?}", app.toast);
}

// The dialogs.

fn dialog_harness(app: PdfCraftApp) -> (Harness<'static, PdfCraftApp>, Rc<Cell<bool>>) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let closed = Rc::new(Cell::new(false));
    let said = closed.clone();
    let mut ready = false;
    let mut h = Harness::builder().with_size(vec2(900.0, 900.0)).with_accessibility_check(false).build_ui_state(
        move |ui, app: &mut PdfCraftApp| {
            if !ready {
                crate::theme::install_fonts(ui.ctx());
                ready = true;
                return;
            }
            if dialog(ui, app, &Tokens::get(ui.ctx())) {
                said.set(true);
            }
        },
        app,
    );
    h.run_steps(3);
    (h, closed)
}

fn app_choosing(ids: Vec<DigitalIdEntry>, step: SignStep) -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.digital_ids = ids;
    let mut draft = SignDraft::new(0, None, None, None, &app.digital_ids);
    draft.step = step;
    app.sign_draft = Some(draft);
    app
}

#[test]
fn choosing_an_id_selects_it_and_configure_and_cancel_work() {
    let app = app_choosing(vec![listed("/ids/ada.p12", "Ada"), listed("keychain:mac", "Mac")], SignStep::Choose);
    let (mut h, closed) = dialog_harness(app);
    h.get_by_label_contains("Keychain");
    h.get_by_label("Ada").hover();
    h.run_steps(2);
    h.get_by_label("Ada").click();
    h.run_steps(2);
    assert_eq!(h.state().sign_draft.as_ref().expect("draft").selected, Some(0));
    h.get_by_label("Configure New Digital ID").click();
    h.run_steps(2);
    assert_eq!(h.state().sign_draft.as_ref().expect("draft").step, SignStep::Configure);
    h.state_mut().sign_draft.as_mut().expect("draft").step = SignStep::Choose;
    h.run_steps(2);
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(closed.get());
}

#[test]
fn configuring_picks_a_key_reports_errors_browses_and_cancels() {
    let dir = scratch();
    let file = dir.join("picked.p12");
    let mut app = app_choosing(vec![listed("/ids/ada.p12", "Ada")], SignStep::Configure);
    app.pick_override = Some(vec![file.to_string_lossy().into_owned()]);
    let (mut h, closed) = dialog_harness(app);
    h.get_by_role(egui::accesskit::Role::ComboBox).click();
    h.run_steps(2);
    h.get_by_label("256-bit ECDSA (P-256)").click();
    h.run_steps(2);
    assert_eq!(h.state().sign_draft.as_ref().expect("draft").new_id.key, 3);
    // No name yet.
    h.get_by_label("Save").click();
    h.run_steps(2);
    assert_eq!(h.state().sign_draft.as_ref().expect("draft").error.as_deref(), Some("Enter a name."));
    h.get_by_label("Use a Digital ID from a file").click();
    h.run_steps(2);
    h.get_by_label("Browse…").click();
    h.run_steps(2);
    h.state_mut().process_picked();
    assert_eq!(h.state().sign_draft.as_ref().expect("draft").new_id.file, file.to_string_lossy());
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(closed.get());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn signing_as_with_no_selection_goes_back_to_choose() {
    let mut app = app_choosing(vec![listed("/ids/ada.p12", "Ada")], SignStep::SignAs);
    app.sign_draft.as_mut().expect("draft").selected = None;
    let (h, closed) = dialog_harness(app);
    assert_eq!(h.state().sign_draft.as_ref().expect("draft").step, SignStep::Choose);
    assert!(!closed.get());
}

#[test]
fn signing_as_offers_the_image_the_certify_permissions_and_says_why_it_failed() {
    let image = SignatureImage::from_bytes(&png(12, 4)).expect("image");
    let mut app = app_choosing(vec![listed("keychain:mac", "Mac")], SignStep::SignAs);
    app.pick_override = Some(vec!["unused.png".into()]);
    {
        let d = app.sign_draft.as_mut().expect("draft");
        d.selected = Some(0);
        d.rect = Some([10.0, 10.0, 110.0, 50.0]);
        d.certify = Some(2);
        d.image = Some(image);
        d.appearance.name = false;
    }
    let (mut h, closed) = dialog_harness(app);
    h.get_by_label_contains("macOS Keychain");
    h.get_by_label("Image").click();
    h.run_steps(2);
    assert!(matches!(h.state().sign_draft.as_ref().expect("draft").graphic, SignGraphic::Image(_)));
    h.get_by_role(egui::accesskit::Role::ComboBox).click();
    h.run_steps(2);
    h.get_by_label("No changes allowed").click();
    h.run_steps(2);
    assert_eq!(h.state().sign_draft.as_ref().expect("draft").certify, Some(1));
    h.get_by_label("Choose image…").click();
    h.run_steps(2);
    // No document is open: signing says so and the dialog stays.
    h.get_by_label("Sign").click();
    h.run_steps(2);
    assert!(h.state().sign_draft.as_ref().expect("draft").error.is_some());
    assert!(!closed.get());
}

#[test]
fn enter_in_the_password_signs() {
    let mut app = app_choosing(vec![listed("/ids/ada.p12", "Ada")], SignStep::SignAs);
    app.sign_draft.as_mut().expect("draft").selected = Some(0);
    let (mut h, _) = dialog_harness(app);
    h.get_by_label("Digital ID password").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert!(h.state().sign_draft.as_ref().expect("draft").error.is_some(), "signing was tried");
}

// The Signatures panel and the Certificate Viewer.

fn info(field: &str, signed: bool, certify: Option<u8>, signer: Option<&str>, status: SignatureStatus) -> SignatureInfo {
    SignatureInfo {
        field: field.into(),
        signed,
        page: None,
        rect: None,
        visible: false,
        signer: signer.map(str::to_string),
        certificate: None,
        chain: Vec::new(),
        date: None,
        signing_time: None,
        reason: None,
        location: None,
        contact: None,
        sub_filter: None,
        doc_timestamp: false,
        certify,
        revision: 1,
        signed_len: 0,
        digest: None,
        algorithm: None,
        timestamp: false,
        timestamp_time: None,
        status,
        modification: sign::Modification::None,
        verdict_shown: false,
        details: Vec::new(),
    }
}

type PanelState = (Vec<SignatureInfo>, Vec<String>, Option<PanelAction>);

fn panel_harness(sigs: Vec<SignatureInfo>, expanded: Vec<String>) -> Harness<'static, PanelState> {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut ready = false;
    let mut h = Harness::builder().with_size(vec2(500.0, 1400.0)).with_accessibility_check(false).build_ui_state(
        move |ui, s: &mut PanelState| {
            if !ready {
                crate::theme::install_fonts(ui.ctx());
                ready = true;
                return;
            }
            if let Some(a) = panel(ui, &Tokens::get(ui.ctx()), &s.0, &mut s.1) {
                s.2 = Some(a);
            }
        },
        (sigs, expanded, None),
    );
    h.run_steps(3);
    h
}

#[test]
fn a_certification_by_a_certificate_without_an_issuer_name_says_so() {
    let t = Tokens::for_kind(theme::ThemeKind::Light);
    let mut s = info("Sig", true, Some(2), None, SignatureStatus::Valid);
    s.certificate = Some(cert("", "Org"));
    let (_, _, template, by) = banner(&[s], &t).expect("bar");
    assert_eq!(template, "Certified by {by}");
    assert!(by.contains("unknown issuer"), "{by}");
}

#[test]
fn the_panel_says_when_there_are_no_signatures_and_validates() {
    let mut h = panel_harness(Vec::new(), Vec::new());
    h.get_by_label("This document has no signatures.");
    h.get_by_label("Validate all").click();
    h.run_steps(2);
    assert!(matches!(h.state().2, Some(PanelAction::Validate)));
}

#[test]
fn the_panel_lists_every_kind_of_signature_and_offers_its_actions() {
    let mut full = info("Full", true, None, Some("Ada"), SignatureStatus::Invalid);
    full.certificate = Some(cert("Ada", "Org"));
    full.location = Some("Sydney".into());
    full.reason = Some("Approved".into());
    full.algorithm = Some("ECDSA".into());
    full.page = Some(0);
    let sigs = vec![
        info("Blank", false, None, None, SignatureStatus::Unknown),
        info("Cert", true, Some(1), None, SignatureStatus::Valid),
        info("Anon", true, None, None, SignatureStatus::Unknown),
        full,
    ];
    let expanded = vec!["Blank".into(), "Full".into(), "Anon".into()];
    let mut h = panel_harness(sigs, expanded);
    h.get_by_label("Rev. 1: Certified by an unknown signer");
    h.get_by_label("Signature is INVALID:");
    h.get_by_label("Location: Sydney");
    h.get_by_label("Field: Anon");
    h.get_by_label("Sign this field…").click();
    h.run_steps(2);
    assert!(matches!(&h.state().2, Some(PanelAction::Sign(f)) if f == "Blank"));
    h.get_by_label("Field: Full on page 1").click();
    h.run_steps(2);
    assert!(matches!(h.state().2, Some(PanelAction::GoTo(0))));
    h.get_by_label("Export certificate…").click();
    h.run_steps(2);
    assert!(matches!(h.state().2, Some(PanelAction::ExportCertificate(_))));
    // Collapsing an open one.
    h.get_by_label("Rev. 1: Signed by an unknown signer").click();
    h.run_steps(2);
    assert!(!h.state().1.contains(&"Anon".to_string()));
}

type ViewerState = (CertViewer, Vec<Certificate>, Option<&'static str>);

fn viewer_harness(v: CertViewer, trusted: Vec<Certificate>) -> Harness<'static, ViewerState> {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut ready = false;
    let mut h = Harness::builder().with_size(vec2(900.0, 900.0)).with_accessibility_check(false).build_ui_state(
        move |ui, s: &mut ViewerState| {
            if !ready {
                crate::theme::install_fonts(ui.ctx());
                ready = true;
                return;
            }
            match cert_viewer(ui, &mut s.0, &s.1, &Tokens::get(ui.ctx())).1 {
                Some(CertAction::Trust(_)) => s.2 = Some("trust"),
                Some(CertAction::Export(_)) => s.2 = Some("export"),
                None => {}
            }
        },
        (v, trusted, None),
    );
    h.run_steps(3);
    h
}

#[test]
fn the_certificate_viewer_picks_from_the_chain_trusts_and_exports() {
    let (leaf, root) = (cert("Leaf", ""), cert("Root", ""));
    let v = CertViewer { chain: vec![leaf, root.clone()], selected: 0, tab: CertTab::Trust };
    // Trusted through the root above it.
    let mut h = viewer_harness(v.clone(), vec![root]);
    h.get_by_label("This certificate is trusted through a certificate above it in the chain.");
    h.get_by_label("Root").click();
    h.run_steps(2);
    assert_eq!(h.state().0.selected, 1);

    let mut h = viewer_harness(v, Vec::new());
    h.get_by_label("This certificate is not trusted. Signatures made with it show an unknown identity.");
    h.get_by_label("Add to Trusted Certificates").click();
    h.run_steps(2);
    assert_eq!(h.state().2, Some("trust"));
    h.get_by_label("Export…").click();
    h.run_steps(2);
    assert_eq!(h.state().2, Some("export"));
}
