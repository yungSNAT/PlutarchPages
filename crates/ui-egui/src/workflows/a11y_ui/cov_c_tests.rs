//! The checker panel's summary line, results tree and finding links, from reports built by hand.

use super::*;

fn result(rule: Rule, status: Status, pages: &[usize]) -> pdfcraft_engine::a11y::RuleResult {
    let findings = pages
        .iter()
        .map(|p| pdfcraft_engine::a11y::Finding {
            page: Some(*p),
            object: None,
            bbox: None,
            message: "Figure without alternate text".to_owned(),
            pattern: "",
            values: Vec::new(),
        })
        .collect();
    pdfcraft_engine::a11y::RuleResult { rule, status, findings }
}

fn report(results: Vec<pdfcraft_engine::a11y::RuleResult>) -> Report {
    Report { results }
}

/// Two rules of the same category.
fn pair() -> (Rule, Rule) {
    let first = Rule::ALL[0];
    let second = Rule::ALL.into_iter().skip(1).find(|r| r.category() == first.category()).expect("a category with two rules");
    (first, second)
}

#[test]
fn the_summary_names_the_worst_that_was_found() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let (a, b) = pair();
    assert_eq!(summary(&report(Vec::new())), "No issues found");
    assert_eq!(summary(&report(vec![result(a, Status::Failed, &[])])), "1 issue");
    assert_eq!(summary(&report(vec![result(a, Status::Failed, &[]), result(b, Status::Failed, &[])])), "2 issues");
    assert_eq!(summary(&report(vec![result(a, Status::Manual, &[])])), "Needs manual check: 1");
    assert_eq!(summary(&report(vec![result(a, Status::Skipped, &[]), result(b, Status::Skipped, &[])])), "Skipped: 2");
}

#[test]
fn a_collapsed_category_counts_its_issues_and_hides_its_rules() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let (a, b) = pair();
    let failed = report(vec![result(a, Status::Failed, &[0]), result(b, Status::Failed, &[1])]);
    let collapsed = BTreeSet::from([a.category()]);
    let lines = result_lines(&failed, &collapsed, &BTreeSet::new()).0;
    let at = Category::ALL.iter().position(|c| *c == a.category()).unwrap();
    let row = &lines[at];
    assert_eq!(row.group, Some(false));
    match &row.kind {
        LineKind::Category { label, issues } => {
            assert_eq!(*issues, 2);
            assert!(label.ends_with("(2 issues)"), "{label}");
        }
        _ => panic!("a category row"),
    }
    assert!(lines.iter().all(|l| !matches!(l.kind, LineKind::Rule { .. })), "no rule rows under a closed category");

    // Open, with one rule expanded: its rows and its finding follow the category.
    let lines = result_lines(&failed, &BTreeSet::new(), &BTreeSet::from([a])).0;
    assert!(lines.iter().any(|l| matches!(l.kind, LineKind::Rule { rule, .. } if rule == b)));
    assert!(lines.iter().any(|l| matches!(l.kind, LineKind::Finding { rule, index: 0 } if rule == a)));
    assert!(!lines.iter().any(|l| matches!(l.kind, LineKind::Finding { rule, .. } if rule == b)), "a closed rule hides its findings");
}

#[test]
fn a_finding_goes_to_its_page_or_nowhere() {
    let (a, _) = pair();
    let r = report(vec![result(a, Status::Failed, &[3])]);
    assert!(matches!(finding_action(&r, a, 0), Some(PanelAction::GoTo(3, None))));
    assert!(finding_action(&r, a, 1).is_none(), "no such finding");
    let mut pageless = r.clone();
    pageless.results[0].findings[0].page = None;
    assert!(finding_action(&pageless, a, 0).is_none(), "a finding with neither tag nor page");
}
