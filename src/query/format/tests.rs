use super::*;
use serde_json::json;

fn area(id: &str, name: &str) -> Area {
    serde_json::from_value(json!({"id": id, "name": name})).unwrap()
}
fn project(id: &str, name: &str) -> Project {
    serde_json::from_value(json!({"id": id, "name": name})).unwrap()
}

// ── parse_fields ─────────────────────────────────────────────────────

#[test]
fn parse_fields_uses_defaults_when_none() {
    let out = parse_fields(None, &["a", "b"]);
    assert_eq!(out, vec!["a".to_string(), "b".to_string()]);
}

#[test]
fn parse_fields_splits_and_trims() {
    let out = parse_fields(Some(" id , title ,notes"), &["x"]);
    assert_eq!(
        out,
        vec!["id".to_string(), "title".to_string(), "notes".to_string()]
    );
}

#[test]
fn parse_fields_single_field_no_commas() {
    let out = parse_fields(Some("title"), &["x"]);
    assert_eq!(out, vec!["title".to_string()]);
}

// ── resolve_project_name / resolve_area_name ─────────────────────────

#[test]
fn resolve_project_name_finds_match() {
    let projects = vec![project("p1", "Renovation"), project("p2", "Tax")];
    assert_eq!(resolve_project_name(Some("p2"), &projects), "Tax");
}

#[test]
fn resolve_project_name_returns_empty_when_missing() {
    let projects = vec![project("p1", "Renovation")];
    assert_eq!(resolve_project_name(Some("p99"), &projects), "");
    assert_eq!(resolve_project_name(None, &projects), "");
}

#[test]
fn resolve_area_name_finds_match() {
    let areas = vec![area("a1", "Work")];
    assert_eq!(resolve_area_name(Some("a1"), &areas), "Work");
    assert_eq!(resolve_area_name(None, &areas), "");
}

// ── untrusted text ───────────────────────────────────────────────────

/// Control characters of every kind around plain words: a clipboard write, a
/// window title, a screen clear, a colour, C1 CSI, DEL, CR and a bidi
/// override, then text that must survive.
const HOSTILE: &str = "A\u{1b}]52;c;cHduZWQ=\u{7}\u{1b}]0;title\u{7}\u{1b}[2JB\r\nC\u{9b}31mD\u{7f}\u{202E}gpj\u{2066}\tE \u{1F468}\u{200D}\u{1F469} \u{0645}\u{06CC}\u{200C}\u{062E}\u{0648}";

fn hostile_data() -> QueryData {
    let tag: Tag =
        serde_json::from_value(json!({"id": HOSTILE, "name": HOSTILE, "customColor": HOSTILE}))
            .unwrap();
    let area: Area =
        serde_json::from_value(json!({"id": HOSTILE, "name": HOSTILE, "order": HOSTILE})).unwrap();
    let project: Project = serde_json::from_value(json!({
        "id": HOSTILE, "name": HOSTILE, "areaId": HOSTILE, "order": HOSTILE, "description": HOSTILE,
    }))
    .unwrap();
    let task = Task {
        id: HOSTILE.to_string(),
        title: HOSTILE.to_string(),
        notes: Some(HOSTILE.to_string()),
        project_id: Some(HOSTILE.to_string()),
        area_id: Some(HOSTILE.to_string()),
        due_date: Some(HOSTILE.to_string()),
        // Sorts after today, so the plain line shows it.
        start_date: Some(format!("9999{HOSTILE}")),
        created_at: Some(HOSTILE.to_string()),
        tags: vec![tag.clone()],
        ..Task::default()
    };
    QueryData {
        tasks: vec![task.clone(), task],
        projects: vec![project.clone(), project],
        areas: vec![area.clone(), area],
        tags: vec![tag.clone(), tag],
    }
}

/// Every list command's output in `format`, with every column.
fn every_output(format: &OutputFormat, compact: bool, fields: Option<&str>) -> Vec<String> {
    let data = hostile_data();
    let args = OutputArgs {
        format: format.clone(),
        fields: fields.map(str::to_string),
        compact,
        count: false,
    };
    vec![
        render_tasks(&data.tasks, &args, &data),
        render_projects(&data.projects, &args, &data),
        render_areas(&data.areas, &args, &data),
        render_tags(&data.tags, &args, &data),
        render_tag_counts(&data.tags, &args, &data),
    ]
}

const ALL_COLUMNS: &str = "id,title,name,project,area,areaId,order,description,dueDate,startDate,\
                           createdAt,tags,notes,customColor,tasks";

/// Characters a terminal acts on, line breaks aside.
fn has_terminal_controls(text: &str) -> bool {
    text.chars().any(|c| {
        (c.is_control() && c != '\n')
            || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}')
    })
}

#[test]
fn plain_output_never_passes_control_characters() {
    for out in every_output(&OutputFormat::Plain, false, None) {
        assert!(!has_terminal_controls(&out), "{out:?}");
        assert_eq!(out.lines().count(), 2, "one line per row: {out:?}");
        assert!(out.contains("\u{1F468}\u{200D}\u{1F469}"), "{out:?}");
        assert!(out.contains("\u{06CC}\u{200C}\u{062E}"), "{out:?}");
    }
}

#[test]
fn a_plain_task_line_keeps_its_own_glyphs_around_an_unfinished_escape() {
    let task = Task {
        title: "Buy\u{1b}]0;x".to_string(),
        due_date: Some("someday\u{9b}".to_string()),
        ..Task::default()
    };
    let line = plain_task(&task);
    assert!(line.ends_with("Buy \u{F11E} someday\u{FFFD}"), "{line:?}");
}

#[test]
fn table_output_only_carries_its_own_styling() {
    for fields in [None, Some(ALL_COLUMNS)] {
        for out in every_output(&OutputFormat::Table, false, fields) {
            let text = [ZEBRA_BG, RESET, BOLD, DIM]
                .iter()
                .fold(out, |text, code| text.replace(code, ""));
            assert!(!has_terminal_controls(&text), "{text:?}");
            assert!(text.contains("\u{1F468}\u{200D}\u{1F469}"), "{text:?}");
        }
    }
}

#[test]
fn json_output_escapes_control_characters_and_loses_nothing() {
    for fields in [None, Some("id,title,name,notes")] {
        for out in every_output(&OutputFormat::Json, false, fields) {
            assert!(!has_terminal_controls(&out), "{out:?}");
            let rows: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0]["id"], HOSTILE);
        }
        for out in every_output(&OutputFormat::Json, true, fields) {
            assert!(!has_terminal_controls(&out), "{out:?}");
            for line in out.lines() {
                let row: serde_json::Value = serde_json::from_str(line).unwrap();
                assert_eq!(row["id"], HOSTILE);
            }
        }
    }
}

// ── wrap_text ────────────────────────────────────────────────────────

#[test]
fn wrap_text_short_input_returns_single_line() {
    let lines = wrap_text("hello", 20);
    assert_eq!(lines, vec!["hello".to_string()]);
}

#[test]
fn wrap_text_zero_width_returns_input() {
    let lines = wrap_text("anything", 0);
    assert_eq!(lines, vec!["anything".to_string()]);
}

#[test]
fn wrap_text_breaks_at_word_boundaries() {
    let lines = wrap_text("the quick brown fox", 10);
    // "the quick" (9), "brown fox" (9)
    assert_eq!(
        lines,
        vec!["the quick".to_string(), "brown fox".to_string()]
    );
}

#[test]
fn wrap_text_force_breaks_long_words() {
    let lines = wrap_text("supercalifragilisticexpialidocious", 10);
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0], "supercalif");
}

#[test]
fn wrap_text_empty_input_yields_empty_line() {
    let lines = wrap_text("", 10);
    assert_eq!(lines, vec![String::new()]);
}

#[test]
fn wrap_text_breaks_multibyte_words_between_characters() {
    // Two columns each, three bytes.
    assert_eq!(
        wrap_text("\u{8CB7}\u{3044}\u{7269}", 5),
        ["\u{8CB7}\u{3044}", "\u{7269}"]
    );
    let text =
        "\u{8CB7}\u{3044}\u{7269} e\u{301}e\u{301} \u{1F468}\u{200D}\u{1F469}\u{1F600} caf\u{e9}s";
    for width in 0..=4 {
        let lines = wrap_text(text, width);
        assert_eq!(lines.concat().replace(' ', ""), text.replace(' ', ""));
    }
}

#[test]
fn wrap_text_also_breaks_a_long_word_after_a_short_one() {
    assert_eq!(wrap_text("a bcdefgh", 4), ["a", "bcde", "fgh"]);
}

// ── compute_col_widths ───────────────────────────────────────────────

#[test]
fn col_widths_use_data_max_plus_margin() {
    let specs = vec![ColSpec::new("name", 4, 0)];
    let rows = vec![
        vec!["short".to_string()],
        vec!["a much longer cell".to_string()],
    ];
    let widths = compute_col_widths(&specs, &rows, 80);
    // longest "a much longer cell" = 18 chars + 2 margin = 20
    assert!(widths[0] >= 20);
}

#[test]
fn col_widths_respect_min_width_floor() {
    let specs = vec![ColSpec::new("x", 30, 0)];
    let rows = vec![vec!["a".to_string()]];
    let widths = compute_col_widths(&specs, &rows, 80);
    assert_eq!(widths[0], 30);
}

#[test]
fn col_widths_distribute_extra_to_weighted() {
    let specs = vec![ColSpec::new("fixed", 10, 0), ColSpec::new("flex", 10, 1)];
    let rows = vec![vec!["a".into(), "b".into()]];
    let widths = compute_col_widths(&specs, &rows, 100);
    assert_eq!(widths[0], 10); // fixed stays
    assert!(widths[1] > 10); // flex absorbs extra
}

#[test]
fn col_widths_proportional_distribution() {
    let specs = vec![ColSpec::new("a", 5, 1), ColSpec::new("b", 5, 3)];
    let rows = vec![vec!["x".into(), "x".into()]];
    let widths = compute_col_widths(&specs, &rows, 100);
    // b should get ~3x the extra space a gets
    let extra_a = widths[0] - 5;
    let extra_b = widths[1] - 5;
    assert!(extra_b >= extra_a * 2);
}

// ── format_date ──────────────────────────────────────────────────────

#[test]
fn format_date_invalid_input_returns_input() {
    assert_eq!(format_date("not a date"), "not a date");
}

#[test]
fn format_date_handles_rfc3339_input() {
    // Two or more years away: the year alone (`dates-condensed`).
    use chrono::Datelike;
    let future_year = chrono::Local::now().year() + 5;
    let input = format!("{future_year}-06-15T12:00:00Z");
    assert_eq!(format_date(&input), future_year.to_string());
}

#[test]
fn a_very_long_cell_is_cut_in_a_table_with_a_mark() {
    let specs = || vec![ColSpec::new("title", 20, 4), ColSpec::new("notes", 20, 4)];
    for long in [
        "a".repeat(70_000),
        "\u{8cb7}".repeat(70_000),
        "e\u{301}\u{1f468}\u{200d}\u{1f469}".repeat(20_000),
        format!("a{}", "\u{301}".repeat(70_000)),
    ] {
        let rows = vec![vec!["short".to_string(), long.clone()]];
        let table = render_table(&specs(), &rows);
        let cell = table.lines().nth(2).unwrap();
        assert!(cell.contains("short"));
        let is_wide = long.width() > MAX_COLUMN;
        assert_eq!(cell.contains('\u{2026}'), is_wide);
        assert!(cell.trim_end().width() <= 100 + MAX_COLUMN);
    }
    // One that just fits is whole.
    let fits = format!("{}z", "b".repeat(MAX_COLUMN - 1));
    let table = render_table(&specs(), &[vec!["short".into(), fits.clone()]]);
    assert!(table.contains(&fits));
    // The end of a cut is between characters.
    let cut = cut_cell(&"\u{8cb7}".repeat(MAX_COLUMN));
    assert!(cut.width() <= MAX_COLUMN);
    assert!(
        cut.trim_end_matches('\u{2026}')
            .chars()
            .all(|c| c == '\u{8cb7}')
    );
}
