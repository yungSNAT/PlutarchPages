//! The waiting picks' debug form lists their tickets only (the continuations are closures).

use super::Picks;

#[test]
fn debug_lists_the_waiting_tickets() {
    assert_eq!(format!("{:?}", Picks::default()), "Picks { waiting: [] }");
}
