//! `doc_info` lists the objects of a file that could not be read: each reads as null, so the file
//! opens, but what it held is lost and nothing was repaired.

use pdfcraft_automation::{Automation, Content};
use serde_json::{Value, json};

/// A one-page PDF whose document information dictionary (object 4) is `info`.
fn with_info(info: &str) -> Vec<u8> {
    let bodies = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>",
        info,
    ];
    pdfcraft_testkit::Pdf::new().objs(bodies).trailer_entry("/Info 4 0 R").build()
}

fn info_of(a: &mut Automation, path: &str) -> Value {
    let doc = match a.call("doc_open", &json!({ "path": path })).unwrap().remove(0) {
        Content::Json(v) => v["doc"].as_u64().unwrap(),
        other => panic!("expected JSON: {other:?}"),
    };
    match a.call("doc_info", &json!({ "doc": doc })).unwrap().remove(0) {
        Content::Json(v) => v,
        other => panic!("expected JSON: {other:?}"),
    }
}

/// An unparseable `/Info` is listed with its number and why, the rest of the file reads, and
/// nothing is reported as repaired.
#[test]
fn doc_info_lists_an_object_that_could_not_be_read() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-unreadable-objects-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("broken.pdf"), with_info("<< /Title (Report) /Author ) >>")).unwrap();
    std::fs::write(dir.join("sound.pdf"), with_info("<< /Title (Report) >>")).unwrap();
    let mut a = Automation::new().with_root(&dir).unwrap();

    let info = info_of(&mut a, "broken.pdf");
    let lines = info["unreadable_objects"].as_array().unwrap();
    assert_eq!(lines.len(), 1, "{info}");
    let line = lines[0].as_str().unwrap();
    assert!(line.starts_with("object 4 0 could not be read: syntax error"), "{line}");
    assert_eq!(info["repairs"], json!([]), "nothing was repaired");
    assert_eq!(info["pages"].as_array().unwrap().len(), 1, "the rest of the file reads");

    let info = info_of(&mut a, "sound.pdf");
    assert_eq!(info["unreadable_objects"], json!([]), "{info}");
    assert_eq!(info["title"], "Report");
    let _ = std::fs::remove_dir_all(dir);
}

/// An object nothing refers to is listed too: `doc_info` reads the whole file for the list, not
/// only what opening read.
#[test]
fn doc_info_lists_an_unreferenced_object_that_could_not_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut file = with_info("<< /Title (Report) >>");
    // Object 5, a stream with neither /Length nor endstream, before the cross-reference table.
    let xref = file.windows(6).position(|w| w == b"\nxref\n").unwrap() + 1;
    let tail = file.split_off(xref);
    file.extend_from_slice(b"5 0 obj\n<< >>\nstream\nunterminated\n");
    let offset = xref;
    let shift = file.len() - xref;
    let tail = String::from_utf8(tail).unwrap();
    let startxref = tail.rsplit_once("startxref\n").unwrap().1.lines().next().unwrap().parse::<usize>().unwrap();
    let tail = tail
        .replace("xref\n0 5\n", "xref\n0 6\n")
        .replace("trailer\n", &format!("{offset:010} 00000 n \ntrailer\n"))
        .replace("/Size 5", "/Size 6")
        .replace(&format!("startxref\n{startxref}\n"), &format!("startxref\n{}\n", startxref + shift));
    file.extend_from_slice(tail.as_bytes());
    std::fs::write(dir.path().join("unreferenced.pdf"), file).unwrap();
    let mut a = Automation::new().with_root(dir.path()).unwrap();

    let info = info_of(&mut a, "unreferenced.pdf");
    let lines = info["unreadable_objects"].as_array().unwrap();
    assert_eq!(lines.len(), 1, "{info}");
    assert!(lines[0].as_str().unwrap().starts_with("object 5 0 could not be read"), "{info}");
}
