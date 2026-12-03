//! The fork's checks on font layout before shaping page text.

use super::*;
use skrifa::raw::{FontData, FontRead, tables::layout::ChainedSequenceContext};

#[test]
fn chained_mark_rules_use_only_the_first_input_glyph() {
    // OpenType GPOS chained sequence context, format 1. One covered glyph has no
    // rule set, and the other has a two-glyph rule pointing to lookup 7.
    let mut words = [
        1u16, 28, 2, 0, 10, // format, coverage at byte 28, rule set offsets
        1, 4, // one rule, at byte 4 within this set
        0, 2, 11, 0, 1, 0, 7, // no backtrack or lookahead, two input glyphs, one lookup
        1, 2, 8, 9, // coverage format 1, glyphs 8 and 9
    ];
    let check = |words: &[u16], start_work| {
        let bytes = words.iter().flat_map(|word| word.to_be_bytes()).collect::<Vec<_>>();
        let table = ChainedSequenceContext::read(FontData::new(&bytes));
        let (mut todo, mut seen, mut work) = (Vec::new(), std::collections::BTreeSet::new(), start_work);
        let accepted = check_chain_context(table, &mut todo, &mut seen, &mut work);
        (accepted, todo)
    };
    assert_eq!(check(&words, 0), (true, vec![7]));
    assert_eq!(check(&words, (1 << 16) - 4), (true, vec![7]));
    assert_eq!(check(&words, (1 << 16) - 3), (false, Vec::new()));

    words[12] = 1; // the same lookup now targets the second input glyph
    assert_eq!(check(&words, 0), (false, Vec::new()));
}

/// An sfnt holding only a GSUB of `lookups` lookups, each with one `SingleSubst` subtable.
fn gsub_only(lookups: u16) -> Vec<u8> {
    with_table(&[0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], b"GSUB", aliased_single_gsub(lookups, 1, 1))
}

/// With no page words and text that joins nothing, nothing is shaped, so only the bounds decide.
fn passes(program: &[u8], text: &str) -> bool {
    drawn_like_page(program, program, &[], text)
}

#[test]
fn a_page_font_with_more_than_4096_gsub_lookups_is_refused() {
    let text = "a".repeat(8);
    assert!(passes(&gsub_only(4096), &text), "4096 lookups can be sized");
    assert!(!passes(&gsub_only(4097), &text), "4097 lookups can't");
}

#[test]
fn a_layout_too_large_for_the_text_it_would_shape_is_refused() {
    // 4096 lookups times 32768 bytes is the bound, 1 << 27; one byte more passes it.
    let program = gsub_only(4096);
    assert!(passes(&program, &"a".repeat(32_768)), "at the bound");
    assert!(!passes(&program, &"a".repeat(32_769)), "past the bound");
}
