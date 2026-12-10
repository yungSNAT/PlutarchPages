//! The Print dialog's rows: what each edited row does to the draft, and which rows a draft shows.

use super::*;

/// Every key the rows below edit, as the dialog reports them after a pass.
fn edited(keys: &[&str]) -> Vec<String> {
    keys.iter().map(|k| (*k).to_owned()).collect()
}

fn keys(sections: &[PrintSection]) -> Vec<String> {
    sections.iter().flat_map(|s| s.params.iter().map(|p| p.key.clone())).collect()
}

fn tray() -> spool::PrinterOption {
    spool::PrinterOption {
        key: "InputSlot".to_owned(),
        label: "Paper tray".to_owned(),
        group: "Paper Handling".to_owned(),
        choices: vec![("Auto".to_owned(), "Automatic".to_owned()), ("Tray2".to_owned(), "Tray 2".to_owned())],
        default: "Auto".to_owned(),
    }
}

#[test]
fn each_edited_row_reaches_the_draft() {
    let mut d = PrintDraft::default();
    let mut f = fields_from_draft(&d);
    for (key, value) in [
        ("subset", "odd"),
        ("handling", "booklet"),
        ("size", "custom"),
        ("per_sheet", "6"),
        ("order", "cut_stack"),
        ("booklet_subset", "front"),
        ("binding", "right"),
        ("orientation", "landscape"),
        ("content", "form_fields_only"),
        ("dpi", "600"),
    ] {
        f.set(key, value);
    }
    for (key, value) in [("custom_scale", 250.0), ("cols", 3.4), ("rows", 0.2), ("creep", 1.0e9), ("poster_scale", 150.0), ("overlap", 12.0)] {
        f.set(key, value);
    }
    for key in ["reverse", "border", "auto_rotate", "cut_marks", "label_flip", "as_image"] {
        f.set(key, true);
    }
    let all: Vec<String> = f.iter().map(|(k, _)| k.to_owned()).collect();
    draft_from_fields(&mut d, &f, &all);

    assert_eq!(d.subset, Subset::Odd);
    assert_eq!(d.handling, Handling::Booklet);
    assert_eq!(d.custom_scale, 250.0);
    assert_eq!(print::names::size_mode(d.size), "custom");
    assert!(matches!(d.size, print::SizeMode::Custom(s) if s == 250.0), "the scale is applied before the mode reads it");
    assert!(!d.custom_grid);
    assert_eq!(d.per_sheet, 6);
    assert_eq!((d.cols, d.rows), (3, 1), "columns round, rows never go under one");
    assert_eq!(d.order, PageOrder::CutStack);
    assert_eq!(d.booklet_subset, BookletSubset::FrontOnly);
    assert_eq!(d.binding, Binding::Right);
    assert_eq!(d.creep, print::MAX_CREEP, "creep is held to its limit");
    assert_eq!((d.poster_scale, d.overlap), (150.0, 12.0));
    assert_eq!(d.orientation, Orientation::Landscape);
    assert_eq!(d.content, Content::FormFieldsOnly);
    assert_eq!(d.dpi, 600.0);
    assert!(d.reverse && d.border && d.auto_rotate && d.cut_marks && d.label_flip && d.as_image);
    // The fields read back as the draft now stands.
    let back = fields_from_draft(&d);
    assert_eq!(back.text("handling"), Some("booklet"));
    assert_eq!(back.text("per_sheet"), Some("6"));
}

#[test]
fn a_custom_grid_and_its_limits() {
    let mut d = PrintDraft::default();
    let f = DialogFields::from_pairs([("per_sheet", "custom")]);
    draft_from_fields(&mut d, &f, &edited(&["per_sheet"]));
    assert!(d.custom_grid);
    assert_eq!(fields_from_draft(&d).text("per_sheet"), Some(CUSTOM_GRID));

    let f = DialogFields::from_pairs([("per_sheet", "many")]);
    draft_from_fields(&mut d, &f, &edited(&["per_sheet"]));
    assert!(d.custom_grid, "a count that doesn't parse leaves the grid alone");

    let mut f = DialogFields::new();
    f.set("cols", 1.0e6);
    f.set("rows", f64::NAN);
    draft_from_fields(&mut d, &f, &edited(&["cols", "rows"]));
    assert_eq!(d.cols, print::MAX_GRID);
    assert_eq!(d.rows, PrintDraft::default().rows, "a number that isn't finite is ignored");
}

#[test]
fn rows_nobody_edited_and_unknown_values_leave_the_draft_alone() {
    let before = PrintDraft { reverse: true, dpi: 300.0, ..PrintDraft::default() };
    let mut d = before.clone();
    let mut f = fields_from_draft(&d);
    f.set("reverse", false);
    draft_from_fields(&mut d, &f, &[]);
    assert_eq!(d, before, "an edit not reported is not applied");

    let f = DialogFields::from_pairs([("subset", "most"), ("dpi", "123"), ("order", "spiral"), ("content", "none")]);
    draft_from_fields(&mut d, &f, &edited(&["subset", "dpi", "order", "content"]));
    assert_eq!(d, before, "a value no row offers changes nothing");
}

#[test]
fn choosing_the_area_goes_back_to_size() {
    let mut d = PrintDraft { handling: Handling::Poster, ..PrintDraft::default() };
    let f = DialogFields::from_pairs([("which", "area")]);
    draft_from_fields(&mut d, &f, &edited(&["which"]));
    assert_eq!((d.which, d.handling), (Which::Area, Handling::Size));

    // Already on the area: picking it again keeps the tab.
    d.handling = Handling::Poster;
    draft_from_fields(&mut d, &f, &edited(&["which"]));
    assert_eq!(d.handling, Handling::Poster);
}

#[test]
fn driver_choices_keep_only_what_differs_from_the_default() {
    let mut d = PrintDraft { driver_options: Some(("Office".to_owned(), vec![tray()])), ..PrintDraft::default() };
    let key = "driver.InputSlot";
    let pick = |d: &mut PrintDraft, value: Option<&str>| {
        let mut f = DialogFields::new();
        if let Some(v) = value {
            f.set(key, v);
        }
        draft_from_fields(d, &f, &edited(&[key]));
    };
    pick(&mut d, Some("Tray2"));
    assert_eq!(d.driver_choices.get("InputSlot").map(String::as_str), Some("Tray2"));
    assert_eq!(fields_from_draft(&d).text(key), Some("Tray2"));
    pick(&mut d, None);
    assert_eq!(d.driver_choices.get("InputSlot").map(String::as_str), Some("Tray2"), "no value says nothing");
    pick(&mut d, Some("Auto"));
    assert!(d.driver_choices.is_empty(), "the printer's default needs no choice");
    assert_eq!(fields_from_draft(&d).text(key), Some("Auto"));

    // An option nobody touched stays as it was.
    d.driver_choices.insert("InputSlot".to_owned(), "Tray2".to_owned());
    draft_from_fields(&mut d, &DialogFields::from_pairs([(key, "Auto")]), &[]);
    assert_eq!(d.driver_choices.len(), 1);
}

#[test]
fn handling_ids_name_their_tabs() {
    assert_eq!(handling_from_id("label"), Some(Handling::Label));
    assert_eq!(handling_from_id("poster"), Some(Handling::Poster));
    assert_eq!(handling_from_id("stack"), None);
}

#[test]
fn each_preference_unit_has_its_row_unit() {
    assert!(matches!(unit_kind(Unit::Inches), UnitKind::Inches));
    assert!(matches!(unit_kind(Unit::Millimetres), UnitKind::Millimetres));
    assert!(matches!(unit_kind(Unit::Centimetres), UnitKind::Centimetres));
    assert!(matches!(unit_kind(Unit::Points), UnitKind::Points));
}

#[test]
fn the_paper_section_says_what_the_draft_knows() {
    let plain = keys(&build(&PrintDraft::default(), &[], Unit::Millimetres, false, false));
    for absent in ["note.pdf_page", "note.error", "note.no_printers", "driver.InputSlot"] {
        assert!(!plain.iter().any(|k| k == absent), "{absent} without cause: {plain:?}");
    }

    let d = PrintDraft { driver_error: Some("access denied".to_owned()), ..PrintDraft::default() };
    let shown = keys(&build(&d, &[(612.0, 792.0)], Unit::Centimetres, false, true));
    for present in ["note.pdf_page", "note.error", "note.no_printers"] {
        assert!(shown.iter().any(|k| k == present), "{present} missing: {shown:?}");
    }
}

#[test]
fn printer_properties_list_the_drivers_groups() {
    let mut ungrouped = tray();
    ungrouped.key = "Resolution".to_owned();
    ungrouped.group = String::new();
    let d = PrintDraft { show_driver_options: true, driver_options: Some(("Office".to_owned(), vec![tray(), ungrouped])), ..PrintDraft::default() };
    let sections = build(&d, &[], Unit::Points, false, false);
    let driver = sections.iter().find(|s| s.params.iter().any(|p| p.key == "driver.InputSlot")).expect("the driver's section");
    let ks: Vec<&str> = driver.params.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(ks.iter().filter(|k| k.starts_with("driver.")).count(), 2, "{ks:?}");
    assert_eq!(driver.params.len(), 3, "one heading for the named group only: {ks:?}");

    let none = PrintDraft { show_driver_options: true, driver_options: Some(("Office".to_owned(), Vec::new())), ..PrintDraft::default() };
    assert!(keys(&build(&none, &[], Unit::Points, false, false)).iter().any(|k| k == "note.driver_none"));
}
