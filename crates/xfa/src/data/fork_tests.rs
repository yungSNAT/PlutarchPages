// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the data model, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use std::sync::Arc;

use super::*;
use crate::fixtures::{scripted_template, shell};

fn item(k: usize) -> DataPath {
    som_to_path(&format!("form[0].page1[0].table[0].row[{k}].item[0]"))
}

fn items(d: &DataNode) -> Vec<Option<&str>> {
    (0..3).map(|k| d.text_at(&item(k))).collect()
}

/// A move takes a row to its new place and shifts the ones between, in the written packet and
/// in the in-memory model alike; a move in place or past the rows changes nothing.
#[test]
fn a_moved_row_lands_at_its_new_place_and_the_rows_between_shift() {
    let fill = ["a", "b", "c"].iter().enumerate().map(|(k, t)| DataOp::Value { path: item(k), text: t.to_string() });
    let mv = |from, to| DataOp::Move { parent: som_to_path("form[0].page1[0].table[0]"), name: "row".into(), from, to };
    for (moves, want) in [
        (vec![mv(0, 2)], ["b", "c", "a"]),
        (vec![mv(2, 0)], ["c", "a", "b"]),
        (vec![mv(1, 2), mv(0, 1)], ["c", "a", "b"]),
        (vec![mv(1, 1), mv(0, 3), mv(5, 0)], ["a", "b", "c"]),
    ] {
        let ops: Vec<DataOp> = fill.clone().chain(moves.iter().cloned()).collect();
        let want = want.map(Some).to_vec();
        let mut doc = Document::open(Arc::new(shell(&scripted_template()))).unwrap();
        crate::render_into(&mut doc).unwrap();
        write_data_ops(&mut doc, &ops, None).unwrap();
        assert_eq!(items(&crate::data_of(&doc).unwrap()), want, "{moves:?}");
        let mut model = DataNode::default();
        model.children.push(DataNode { name: "form".into(), ..Default::default() });
        for op in &ops {
            model.apply(op);
        }
        assert_eq!(items(&model), want, "{moves:?} in memory");
    }
    // The moved packet is the one the rows' values in their new order write: the moved row
    // keeps its indentation and the rows around it keep theirs.
    let packet = |ops: Vec<DataOp>| {
        let mut doc = Document::open(Arc::new(shell(&scripted_template()))).unwrap();
        crate::render_into(&mut doc).unwrap();
        write_data_ops(&mut doc, &ops, None).unwrap();
        crate::read_packets(&doc).unwrap().unwrap().xdp
    };
    let in_order = ["b", "c", "a"].iter().enumerate().map(|(k, t)| DataOp::Value { path: item(k), text: t.to_string() });
    assert_eq!(packet(fill.clone().chain([mv(0, 2)]).collect()), packet(in_order.collect()));
}

/// A move in a datasets packet with no data element, or with no datasets packet at all, writes
/// nothing: there is no row to move.
#[test]
fn a_move_without_data_writes_nothing() {
    let mv = DataOp::Move { parent: som_to_path("form1[0]"), name: "row".into(), from: 0, to: 1 };
    let empty = r#"<xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"></xfa:datasets></xdp:xdp>"#;
    for xdp in [crate::fixtures::template(2).replace("</xdp:xdp>", empty), crate::fixtures::template(2)] {
        let mut doc = Document::open(Arc::new(shell(&xdp))).unwrap();
        let r = write_data_ops(&mut doc, std::slice::from_ref(&mv), None).unwrap();
        assert!(!r.written, "{r:?}");
    }
}
