//! The crate's integration tests, linked into one test binary.

use pdfcraft_cos::{Document, SaveOptions, write_incremental};
use std::sync::Arc;

mod algorithms;
mod ber;
mod chain;
mod cms;
mod crypto;
mod encrypted_signing;
mod field_locks;
mod pdf;
mod revision_classification;
mod signed_structure;
mod store_keys;

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn open(b: &[u8]) -> Document {
    Document::open(Arc::new(b.to_vec())).unwrap()
}

fn write_pdf(objs: &[&str]) -> Vec<u8> {
    pdfcraft_testkit::Pdf::new().objs(objs).build()
}

fn edit_after(signed: &[u8], f: impl FnOnce(&mut Document)) -> Vec<u8> {
    let mut doc = open(signed);
    f(&mut doc);
    write_incremental(&doc, &SaveOptions { object_streams: false, ..SaveOptions::default() }).unwrap()
}
