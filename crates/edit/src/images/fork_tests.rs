use super::*;

#[test]
fn a_rectangle_with_missing_operands_leaves_the_image_clip_path_intact() {
    let mut state = ImageState::new(Matrix::IDENTITY, [0.0, 0.0, 100.0, 100.0], Vec::new());
    let valid = parse(b"10 20 30 40 re");
    for op in &valid.ops {
        state.apply(op).unwrap();
    }
    let malformed = parse(b"80 90 5 re W n");
    assert_eq!(malformed.ops.len(), 3);
    for op in &malformed.ops {
        state.apply(op).unwrap();
    }
    assert_eq!(state.placement.clip, [10.0, 20.0, 40.0, 60.0]);
    assert_eq!(state.placement.clips.len(), 1);
}

#[test]
fn scope_extracts_only_clips_and_state_from_the_image_scope() {
    let ops = parse(
        b"q 0 0 20 10 re W* n 1 1 18 8 re W n q 0.9 g 0 0 10 10 re W n Q \
          0 0 m 5 5 l S 0.5 g 30 0 0 30 5 6 cm /Im0 Do Q",
    )
    .ops;
    let target = ops.iter().position(|op| op.is("Do")).unwrap();

    let extracted = extract_scope_state(&ops, 0, target, Matrix::IDENTITY).unwrap().unwrap();

    let clip_operators: Vec<_> = extracted.clip_ops.iter().map(|op| op.op.as_slice()).collect();
    assert_eq!(clip_operators, [b"re".as_slice(), b"W*", b"n", b"re", b"W", b"n"]);
    assert_eq!(extracted.clip_ops[0].nums::<4>(), Some([0.0, 0.0, 20.0, 10.0]));
    assert_eq!(extracted.clip_ops[3].nums::<4>(), Some([1.0, 1.0, 18.0, 8.0]));
    assert_eq!(extracted.state_ops.len(), 1);
    assert!(extracted.state_ops[0].is("g"));
    assert_eq!(extracted.state_ops[0].nums::<1>(), Some([0.5]));
    assert_eq!(extracted.do_op, ops[target]);
}

#[test]
fn scope_declines_clips_it_cannot_move_safely() {
    let cases = [
        ("clip without a path", "W* n"),
        ("clip applied by painting", "0 0 20 10 re W f"),
        ("transform inside a path", "0 0 m 2 0 0 2 0 0 cm 10 10 l W n"),
        ("transformed clip", "2 0 0 2 0 0 cm 0 0 20 10 re W n"),
        ("clips made under different transforms", "0 0 20 10 re W n 2 0 0 2 0 0 cm 1 1 18 8 re W* n"),
        ("unfinished path", "0 0 20 10 re"),
        ("unbalanced graphics state", "q 0.5 g"),
        ("restore outside the image scope", "Q"),
    ];
    for (case, prefix) in cases {
        let content = format!("q {prefix} /Im0 Do Q");
        let ops = parse(content.as_bytes()).ops;
        let target = ops.iter().position(|op| op.is("Do")).unwrap();

        assert!(extract_scope_state(&ops, 0, target, Matrix::IDENTITY).unwrap().is_none(), "{case}");
    }
}

#[test]
fn scope_reports_excessive_graphics_state_nesting() {
    let mut content = "q ".repeat(4098);
    content.push_str("/Im0 Do");
    let ops = parse(content.as_bytes()).ops;

    let error = extract_scope_state(&ops, 0, ops.len() - 1, Matrix::IDENTITY).unwrap_err();

    assert!(matches!(error, EditError::Invalid(message) if message == "the image graphics state is too deeply nested"));
}
