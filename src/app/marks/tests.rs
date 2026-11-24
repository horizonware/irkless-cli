use super::MarkUi;

#[test]
fn clear_empties_marks_and_range() {
    let mut marks = MarkUi::default();
    marks.ids.push("a".to_string());
    marks.range = Some(super::RangeMark {
        anchor: "a".to_string(),
        base: vec![],
    });
    marks.clear();
    assert!(marks.is_empty() && !marks.range_active());
}
