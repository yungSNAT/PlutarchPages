use super::*;

fn page() -> PageInfo {
    PageInfo { width: 300.0, height: 400.0, label: String::new(), crop: [0.0, 0.0, 300.0, 400.0], rotation: 0 }
}

fn dialog(draft: FieldTableDraft) -> FieldTableDialog {
    FieldTableDialog { draft, info: page(), form: Vec::new(), held: HeldAnswer::new() }
}

#[test]
fn the_empty_draft_is_a_one_point_table_named_table1() {
    let d = FieldTableDraft::default();
    assert_eq!((d.doc, d.page, d.base.as_str(), d.generation), (DocId(0), 0, "Table1", 0));
    assert_eq!(d.table, FieldTable::new([0.0, 0.0, 1.0, 1.0], "Table1"));
    assert!(d.laid.is_none());
}

#[test]
fn distribute_evenly_gives_every_column_the_same_share() {
    let mut d = FieldTableDraft::new(DocId(1), 0, [40.0, 40.0, 240.0, 200.0], &[], 0);
    d.table.columns.push(d.table.columns[0].clone());
    d.table.columns[0].width = 2.5;
    d.table.columns[1].width = 0.25;
    d.distribute_evenly();
    assert!(d.table.columns.iter().all(|c| c.width == 1.0));
}

#[test]
fn confirm_files_a_table_that_lays_out_and_answers_once_accepted() {
    let ctx = Context::default();
    let mut d = dialog(FieldTableDraft::new(DocId(1), 0, [40.0, 40.0, 240.0, 200.0], &[], 0));
    assert_eq!(d.held_state(), None);
    assert_eq!(d.confirm(&ctx), None);
    assert_eq!(d.held_state(), Some(HeldOk::Waiting), "a table that lays out is filed");
    assert_eq!(d.confirm(&ctx), None, "a second confirm while waiting answers nothing");
    d.held.answer(Ok(()));
    assert_eq!(d.held_state(), Some(HeldOk::Accepted));
    assert_eq!(d.confirm(&ctx), Some(()));
}

#[test]
fn confirm_files_nothing_for_a_table_that_cannot_be_laid_out() {
    let mut d = dialog(FieldTableDraft::default());
    assert!(d.draft.laid(&page(), &[]).edit.is_err(), "four rows in one point are too short");
    assert_eq!(d.confirm(&Context::default()), None);
    assert_eq!(d.held_state(), None, "nothing was filed");
}
