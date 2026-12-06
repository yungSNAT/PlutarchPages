//! Every owner survives the trip through its part reference, and the sample has no parts.

use super::{Owner, PageParts};

#[test]
fn every_owner_comes_back_from_its_part_reference() {
    let paged = [
        Owner::Comment { index: 3 },
        Owner::Link { index: 4 },
        Owner::TextLink { index: 5 },
        Owner::Paragraph { block: 6 },
        Owner::Picture { index: 7 },
        Owner::Objects { index: 8 },
        Owner::Frame { block: 9, side: 2 },
        Owner::Added { index: 10 },
        Owner::SignTab { field: 11 },
        Owner::Badge { index: 12 },
    ];
    for owner in paged {
        let part = owner.part_ref(2).expect("fits in 32 bits");
        assert_eq!(Owner::from_part(part), Some((owner, Some(2))), "{owner:?}");
    }
    for owner in [Owner::Field { field: 1, widget: 2 }, Owner::PrepareField { field: 3, widget: 4 }] {
        let part = owner.part_ref(9).expect("fits in 32 bits");
        assert_eq!(Owner::from_part(part), Some((owner, None)), "{owner:?}");
    }
}

#[test]
fn a_part_of_another_component_names_no_owner() {
    let part = craft::behavior::PartKey::new("not_a_page_part").at(1 << 32);
    assert_eq!(Owner::from_part(part), None);
}

#[test]
fn the_sample_has_no_parts() {
    assert!(PageParts::sample().parts.is_empty());
}
