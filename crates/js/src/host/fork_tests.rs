//! The fork's tests of the script host's budgets and field values.

use super::*;
use crate::fork_test_support::bare_host;

#[test]
fn a_console_line_past_the_byte_budget_is_dropped_and_counted() {
    let mut h = Host { kept: xfa::MAX_PAYLOAD, ..bare_host() };
    h.print("overflow".into());
    assert!(h.console.is_empty());
    assert_eq!(h.dropped, 1);
}

#[test]
fn matching_script_output_does_not_suppress_a_host_notice() {
    for script_first in [true, false] {
        let mut h = bare_host();
        if script_first {
            h.print("same".into());
        }
        h.notice("same");
        h.notice("same");
        if !script_first {
            h.print("same".into());
        }
        assert_eq!(h.console, ["same", "same"]);
        assert_eq!(h.kept, 4);
    }
}

#[test]
fn notices_leave_all_script_console_slots_available() {
    let mut h = bare_host();
    h.notice("ignored option");
    h.notice("ignored option");
    for _ in 0..xfa::MAX_CONSOLE {
        h.print("x".into());
    }
    assert_eq!(h.console.len(), xfa::MAX_CONSOLE + 1);
    assert_eq!(h.kept, xfa::MAX_CONSOLE);
    h.print("overflow".into());
    assert_eq!(h.console.len(), xfa::MAX_CONSOLE + 1);
    assert_eq!(h.dropped, 1);
}

#[test]
fn host_notice_bypasses_console_and_byte_budgets_and_deduplicates() {
    let mut h = Host { kept: xfa::MAX_PAYLOAD, console: vec!["line".into(); xfa::MAX_CONSOLE], ..bare_host() };
    h.notice("ignored option");
    h.notice("ignored option");
    assert_eq!(h.console.len(), xfa::MAX_CONSOLE + 1);
    assert_eq!(h.console.last().map(String::as_str), Some("ignored option"));
    assert_eq!(h.kept, xfa::MAX_PAYLOAD);
    assert_eq!(h.dropped, 0);
}

#[test]
fn a_long_focus_name_is_clipped_before_it_is_kept() {
    let mut h = bare_host();
    assert!(h.request(Request::Focus("f".repeat(5000))));
    let Some(Request::Focus(name)) = h.requests.first() else { panic!("no focus request: {:?}", h.requests) };
    assert!(name.ends_with('…') && name.len() < 5000, "{} bytes", name.len());
}

#[test]
fn no_colour_is_transparent_and_a_multi_select_list_reads_as_an_array() {
    let mut ctx = Context::default();
    let trans = colour(None, &mut ctx);
    assert_eq!(text(&trans, &mut ctx).ok().as_deref(), Some("T"));
    let list = FieldState::new("multi", FieldType::ListBox, vec!["a".into(), "b".into()]);
    let val = value_of(&list, &mut ctx);
    assert!(val.as_object().is_some_and(|o| o.is_array()));
    assert_eq!(text(&val, &mut ctx).ok().as_deref(), Some("a,b"));
}

#[test]
fn field_index_preserves_first_match_and_idless_token_lookup() {
    let fields = vec![
        FieldState { object_id: Some(10), instance_id: 2, ..FieldState::new("dup", FieldType::Text, vec!["first".into()]) },
        FieldState { object_id: Some(10), instance_id: 2, ..FieldState::new("dup", FieldType::Text, vec!["dup_same_key".into()]) },
        FieldState { object_id: Some(10), instance_id: 3, ..FieldState::new("dup", FieldType::Text, vec!["second_id".into()]) },
        FieldState { object_id: None, instance_id: 7, ..FieldState::new("dup", FieldType::Text, vec!["idless".into()]) },
        FieldState { object_id: None, instance_id: 9, ..FieldState::new("dup", FieldType::Text, vec!["idless_second".into()]) },
    ];
    let idx = FieldIndex::build(&fields);
    assert_eq!(idx.by_name.get("dup"), Some(&0));
    assert_eq!(idx.by_object_id.get(&10), Some(&0));
    assert_eq!(idx.by_id.get(&(10, 2)), Some(&0));
    assert_eq!(idx.by_id.get(&(10, 3)), Some(&2));
    assert_eq!(idx.idless_by_name.get("dup"), Some(&3));

    let field_keys: std::collections::HashSet<_> = fields.iter().map(|f| field_cache_key(&f.name, f.object_id, f.instance_id)).collect();
    let mut ctx = Context::default();
    ctx.insert_data(RefCell::new(Host { fields: Arc::new(fields), field_index: idx, field_keys, ..bare_host() }));
    let _ = crate::document::field_object_by_id(&mut ctx, "dup", None);
    let _ = crate::document::field_object_by_id(&mut ctx, "dup", Some(10));
    let _ = crate::document::field_object_by_id(&mut ctx, "missing", Some(999));
    let _ = crate::document::field_object_by_id(&mut ctx, "missing", None);
    let h = host(&ctx).unwrap().borrow();
    assert!(h.objects.contains_key(&("dup".into(), None, 7)));
    assert!(h.objects.contains_key(&(String::new(), Some(10), 2)));
    assert!(!h.objects.contains_key(&("missing".into(), None, 0)));
    assert!(!h.objects.contains_key(&(String::new(), Some(999), 0)));
    drop(h);

    let many: Vec<FieldState> =
        (0..1_000u64).map(|i| FieldState { object_id: Some(i + 1), ..FieldState::new(format!("f{i}"), FieldType::Text, vec!["0".into()]) }).collect();
    let out = crate::run(
        "var s = 0; for (var i = 0; i < 1000; i++) { var f = getField('f' + i); f.value = i; s += f.value; } s",
        &crate::Event::doc("Console"),
        &DocInfo::default(),
        &many,
        &[],
        crate::Limits::default(),
    );
    assert_eq!(out.error, None);
    assert_eq!(out.result.as_deref(), Some("499500"));
    assert_eq!(out.changed.len(), 1_000);
}
