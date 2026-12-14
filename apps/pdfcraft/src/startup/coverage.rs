//! `--combine`, from File Explorer's "Combine files in PdfCraft".

#[test]
fn combine_sends_the_files_to_the_combine_tab() {
    let parsed = super::Arguments::parse(["--combine", "a.pdf", "b.pdf"].map(String::from));
    assert!(parsed.combine);
    assert_eq!(parsed.files, ["a.pdf", "b.pdf"]);
}
