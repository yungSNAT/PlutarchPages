//! The fork's tests of the instance manager.

use super::*;
use crate::Limits;
use crate::fork_test_support::{field, form1, row};
use crate::xfa::{XfaDoc, XfaEvent, XfaNode, run_xfa};

/// form1 > row (1 to 3 instances, one now) > sub (1 to 3 instances, two now)
fn repeatable_form() -> XfaNode {
    let sub = |r: usize, i: usize| row("sub", format!("form1[0].row[{r}].sub[{i}]"), i, (1, 3), vec![]);
    form1(vec![row("row", "form1[0].row[0]".into(), 0, (1, 3), vec![sub(0, 0), sub(0, 1)])])
}

fn eval(script: &str) -> Option<String> {
    let event = XfaEvent { activity: "click".into(), target: "form1[0]".into(), ..Default::default() };
    let out = run_xfa(script, &event, &XfaDoc::default(), &repeatable_form(), Limits::default());
    assert_eq!(out.error, None, "{script}: {:?}", out.error);
    out.result
}

#[test]
fn list_items_outside_the_list_are_null() {
    assert_eq!(eval("var l = this.resolveNodes('row[*]'); [l.item(-1) === null, l.item(99) === null].join('|')").as_deref(), Some("true|true"));
}

#[test]
fn instance_counts_stay_within_min_and_max_and_a_negative_count_is_ignored() {
    assert_eq!(
        eval(
            "var n = []; _row.insertInstance(); n.push(_row.count); _row.count = 3; n.push(_row.count); \
             _row.setInstances(-1); n.push(_row.count); _row.setInstances(1); n.push(_row.count); \
             _row.setInstances(10); n.push(_row.count); n.join('|')"
        )
        .as_deref(),
        Some("2|3|3|1|3")
    );
}

#[test]
fn removing_renumbers_and_new_instances_start_at_their_minimum() {
    // The added rows hold one `sub`, their minimum; the original holds two, so removing
    // instance 0 removes the original.
    assert_eq!(
        eval(
            "_row.setInstances(3); \
             var first = this.resolveNodes('row[*]').item(0).resolveNodes('sub[*]').length; \
             _row.removeInstance(0); \
             var l = this.resolveNodes('row[*]'); \
             [first, _row.count, l.item(0).somExpression, l.item(1).somExpression, l.item(0).resolveNodes('sub[*]').length].join('|')"
        )
        .as_deref(),
        Some("2|2|form1[0].row[0]|form1[0].row[1]|1")
    );
}

#[test]
fn child_soms_skip_unnamed_and_hash_names() {
    assert_eq!(child_som("form1[0]".into(), "#subform", 0), "form1[0]");
    assert_eq!(child_som("form1[0]".into(), "", 0), "form1[0]");
    assert_eq!(child_som(String::new(), "row", 2), "row[2]");
    assert_eq!(child_som("form1[0]".into(), "row", 2), "form1[0].row[2]");
}

#[test]
fn renumbering_and_cloning_stop_at_the_depth_limit() {
    let mut h = XHost::new(Arc::new(repeatable_form()), false, "form1[0]", &XfaDoc::default());
    let before: Vec<String> = h.nodes.iter().map(|n| n.som.to_string()).collect();
    if let Some(n) = h.nodes.get_mut(1) {
        n.som = "stale".into();
    }
    // Past the limit, and for a node that does not exist, nothing is renamed.
    renumber(&mut h, 1, MAX_DEPTH + 1);
    renumber(&mut h, 9999, 0);
    assert_eq!(h.nodes.get(1).map(|n| n.som.to_string()).as_deref(), Some("stale"));
    renumber(&mut h, 1, 0);
    assert_eq!(h.nodes.get(1).map(|n| n.som.to_string()), before.get(1).cloned());

    assert!(clone_subtree(&mut h, 0, None, MAX_DEPTH + 1).is_none());
    // At the limit the node is cloned without its children.
    let shallow = clone_subtree(&mut h, 1, Some(0), MAX_DEPTH);
    assert!(shallow.and_then(|i| h.nodes.get(i)).is_some_and(|n| n.children.is_empty()));
}

/// `moveInstance(from, to)` takes a row to its new place and renumbers the rows and what they
/// hold; the document hears of the move once, and a move in place, out of range or without
/// exactly 2 numbers does nothing, as in FormCalc: a third argument, null, '' or a boolean is no
/// place.
#[test]
fn move_instance_reorders_and_renumbers_the_rows() {
    // Row 0 holds two `sub`s, the added rows one each.
    assert_eq!(
        eval(
            "_row.setInstances(3); _row.moveInstance(0, 2); var l = this.resolveNodes('row[*]'); \
             [l.item(0).resolveNodes('sub[*]').length, l.item(2).resolveNodes('sub[*]').length, l.item(2).somExpression, \
              l.item(2).resolveNodes('sub[*]').item(1).somExpression, _row.count, l.item(2).index].join('|')"
        )
        .as_deref(),
        Some("1|2|form1[0].row[2]|form1[0].row[2].sub[1]|3|2")
    );
    let event = XfaEvent { activity: "click".into(), target: "form1[0]".into(), ..Default::default() };
    let script = "_row.setInstances(3); _row.moveInstance(2, 0); _row.moveInstance(1, 1); _row.moveInstance(0, 3); _row.moveInstance(-1, 0);                   _row.moveInstance(2); _row.moveInstance('x', 1); \
                  _row.moveInstance(0, 2, 9); _row.moveInstance(null, 1); _row.moveInstance('', 1); _row.moveInstance(true, 2); _row.moveInstance(1, false)";
    let out = run_xfa(script, &event, &XfaDoc::default(), &repeatable_form(), Limits::default());
    assert_eq!(out.error, None);
    let moves: Vec<&XfaEffect> = out.effects.iter().filter(|e| matches!(e, XfaEffect::MoveInstance { .. })).collect();
    assert_eq!(moves, [&XfaEffect::MoveInstance { som: "form1[0].row[2]".into(), to: 0 }]);
}

/// A move the run has no room left to record is not made: the rows stay as they were.
#[test]
fn a_move_without_room_for_its_effect_changes_nothing() {
    let mut h = XHost::new(Arc::new(repeatable_form()), false, "form1[0]", &XfaDoc::default());
    let parent = h.nodes.iter().find(|n| &*n.name == "row").and_then(|n| n.parent).unwrap();
    assert!(h.add_instance(parent, "row").is_some());
    let before = instances(&h, parent, "row");
    assert_eq!(before.len(), 2);
    // Fill the run's byte budget.
    for step in [1 << 20, 1 << 10, 1] {
        while h.room(step) {}
    }
    h.move_instance(parent, "row", 0, 1);
    assert_eq!(instances(&h, parent, "row"), before);
    assert!(!h.effects.iter().any(|e| matches!(e, XfaEffect::MoveInstance { .. })));
}

/// Subforms that share a name but do not repeat are not instances to reorder, as they are not
/// ones to add to.
#[test]
fn a_subform_that_does_not_repeat_does_not_move() {
    let single = |i: usize| XfaNode { repeatable: false, ..row("s", format!("form1[0].s[{i}]"), i, (1, 1), vec![]) };
    let mut h = XHost::new(Arc::new(form1(vec![single(0), single(1)])), false, "form1[0]", &XfaDoc::default());
    let parent = h.nodes.iter().find(|n| &*n.name == "s").and_then(|n| n.parent).unwrap();
    let before = instances(&h, parent, "s");
    assert_eq!(before.len(), 2);
    h.move_instance(parent, "s", 0, 1);
    assert_eq!(instances(&h, parent, "s"), before);
    assert!(h.effects.is_empty());
}

/// Each move charges the run's byte budget for the rows it renumbers, so a script that moves
/// rows in a loop runs out of budget and stops moving them; the loop limit then ends the script.
#[test]
fn a_move_loop_runs_out_of_budget() {
    // Each row holds a subform with a 64 KiB SOM, so a move across 3 rows charges about 192 KiB
    // and the 32 MiB budget runs out after about 170 moves, long before 10,000 effects.
    let long = "f".repeat(64 << 10);
    let at =
        |r: usize| row("row", format!("form1[0].row[{r}]"), r, (1, 3), vec![row(&long, format!("form1[0].row[{r}].{long}[0]"), 0, (1, 1), vec![])]);
    let event = XfaEvent { activity: "click".into(), target: "form1[0]".into(), ..Default::default() };
    let script = "for (;;) _row.moveInstance(0, 2)";
    let out = run_xfa(script, &event, &XfaDoc::default(), &form1(vec![at(0), at(1), at(2)]), Limits { loop_iterations: 5_000, recursion: 64 });
    assert!(out.error.is_some(), "the loop limit stops it");
    let moves = out.effects.iter().filter(|e| matches!(e, XfaEffect::MoveInstance { .. })).count();
    assert!((1..1_000).contains(&moves), "{moves} moves");
    assert!(out.notes.iter().any(|n| n.contains("MiB of text")), "{:?}", out.notes);
}

/// A move is charged for the SOMs it rewrites, not for a copy: the moved row's (its effect's),
/// then every node's under the rows that change place, nested instances past the first included.
#[test]
fn a_move_charges_the_soms_it_renumbers() {
    let sub = |r: usize, i: usize| row("sub", format!("form1[0].row[{r}].sub[{i}]"), i, (1, 3), vec![]);
    let at = |r: usize| row("row", format!("form1[0].row[{r}]"), r, (1, 3), vec![sub(r, 0), sub(r, 1), sub(r, 2)]);
    let form = Arc::new(form1(vec![at(0), at(1), at(2)]));
    // 15 bytes for the effect's SOM, then, for each of the 2 rows, 15 for its own and 22 for
    // each of its 3 subs'. Row 2 does not change place.
    let charge = 15 + 2 * (15 + 3 * 22);
    for (left, moves) in [(charge - 1, false), (charge, true)] {
        let mut h = XHost::new(form.clone(), false, "form1[0]", &XfaDoc::default());
        let parent = h.nodes.iter().find(|n| &*n.name == "row").and_then(|n| n.parent).unwrap();
        let before = instances(&h, parent, "row");
        assert!(h.room(crate::xfa::model::MAX_PAYLOAD - left));
        h.move_instance(parent, "row", 0, 1);
        assert_eq!(instances(&h, parent, "row") != before, moves, "{left} bytes left");
        // A made move spent every byte left; a refused one spent none.
        assert!(if moves { !h.room(1) } else { h.room(left) }, "{left} bytes left");
    }
}

/// Rows holding many nested instances cost a move for each of them, so a loop of moves runs
/// out of budget before the loop limit.
#[test]
fn a_move_loop_over_nested_instances_runs_out_of_budget() {
    // Each row holds 64 instances of a subform with a 1 KiB name, so a move across the 2 rows
    // charges about 128 KiB and the 32 MiB budget runs out after about 250 moves.
    let long = "s".repeat(1 << 10);
    let at = |r: usize| {
        let nested = (0..64).map(|i| row(&long, format!("form1[0].row[{r}].{long}[{i}]"), i, (1, 64), vec![])).collect();
        row("row", format!("form1[0].row[{r}]"), r, (1, 2), nested)
    };
    let event = XfaEvent { activity: "click".into(), target: "form1[0]".into(), ..Default::default() };
    let out = run_xfa(
        "for (;;) _row.moveInstance(0, 1)",
        &event,
        &XfaDoc::default(),
        &form1(vec![at(0), at(1)]),
        Limits { loop_iterations: 5_000, recursion: 64 },
    );
    assert!(out.error.is_some(), "the loop limit stops it");
    let moves = out.effects.iter().filter(|e| matches!(e, XfaEffect::MoveInstance { .. })).count();
    assert!((1..1_000).contains(&moves), "{moves} moves");
    assert!(out.notes.iter().any(|n| n.contains("MiB of text")), "{:?}", out.notes);
}

/// A reference kept across `removeInstance` writes nothing: its SOM now names the row that moved
/// up into the removed row's place, so a presence, access or value written through it, or through
/// one of its children, would land on that row.
#[test]
fn writes_through_a_removed_row_change_nothing() {
    let at = |r: usize| row("row", format!("form1[0].row[{r}]"), r, (1, 3), vec![field("f", &format!("form1[0].row[{r}].f[0]"), "", false)]);
    let event = XfaEvent { activity: "click".into(), target: "form1[0]".into(), ..Default::default() };
    let script = "var l = this.resolveNodes('row[*]'); var gone = l.item(1); var f = gone.f; _row.removeInstance(1); \
                  gone.presence = 'hidden'; gone.access = 'readOnly'; f.presence = 'hidden'; f.rawValue = 'x'; \
                  l.item(0).presence = 'invisible'";
    let out = run_xfa(script, &event, &XfaDoc::default(), &form1(vec![at(0), at(1), at(2)]), Limits::default());
    assert_eq!(out.error, None);
    assert_eq!(
        out.effects,
        [
            XfaEffect::RemoveInstance { som: "form1[0].row[1]".into() },
            XfaEffect::SetPresence { som: "form1[0].row[0]".into(), presence: "invisible".into() },
        ]
    );
}
