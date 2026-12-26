//! The fork's tests of the script runner.

use super::*;

#[test]
fn releasing_fields_in_a_realm_without_a_host_does_nothing() {
    let mut ctx = Context::default();
    release_fields(&ctx);
    assert!(host(&ctx).is_err());

    let fields = vec![
        FieldState { object_id: Some(1), ..FieldState::new("a", crate::FieldType::Text, vec!["1".into()]) },
        FieldState { object_id: None, ..FieldState::new("b", crate::FieldType::Text, vec!["2".into()]) },
    ];
    let field_index = crate::host::FieldIndex::build(&fields);
    ctx.insert_data(RefCell::new(Host { fields: Arc::new(fields), field_index, ..crate::fork_test_support::bare_host() }));
    release_fields(&ctx);
    let h = host(&ctx).unwrap().borrow();
    assert!(h.fields.is_empty());
    assert!(h.field_index.by_name.is_empty());
    assert!(h.field_index.by_id.is_empty());
    assert!(h.field_index.by_object_id.is_empty());
    assert!(h.field_index.idless_by_name.is_empty());
}

#[test]
fn eval_of_a_string_past_the_compile_limit_is_refused() {
    let out = crate::xfa::run_xfa(
        "eval('x'.repeat(300000));",
        &crate::xfa::XfaEvent::default(),
        &crate::xfa::XfaDoc::default(),
        &crate::xfa::XfaNode::default(),
        Limits::default(),
    );
    assert!(out.error.as_deref().is_some_and(|e| e.contains("too long to compile")), "{:?}", out.error);
}
