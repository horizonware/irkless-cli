//! Output formatting for CLI queries.
//!
//! Plain format mirrors the TUI task line:
//!   [flag] [checkbox] [`defer_date`] [title] [tags] [`due_date`]

use super::{OutputArgs, OutputFormat, QueryData};
use crate::models::{Area, Project, Tag, Task};

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

pub(crate) fn output_tasks(tasks: &[Task], args: &OutputArgs, data: &QueryData) {
    if args.count {
        println!("{}", tasks.len());
        return;
    }
    match args.format {
        OutputFormat::Plain => plain_tasks(tasks, data),
        OutputFormat::Json => json_output(tasks, args.fields.as_deref(), args.compact),
        OutputFormat::Table => table_tasks(tasks, args.fields.as_deref(), data),
    }
}

pub(crate) fn output_projects(projects: &[Project], args: &OutputArgs, data: &QueryData) {
    if args.count {
        println!("{}", projects.len());
        return;
    }
    match args.format {
        OutputFormat::Plain => {
            for p in projects {
                println!("{}", p.name);
            }
        }
        OutputFormat::Json => json_output(projects, args.fields.as_deref(), args.compact),
        OutputFormat::Table => table_projects(projects, args.fields.as_deref(), data),
    }
}

pub(crate) fn output_areas(areas: &[Area], args: &OutputArgs, data: &QueryData) {
    if args.count {
        println!("{}", areas.len());
        return;
    }
    match args.format {
        OutputFormat::Plain => {
            for a in areas {
                println!("{}", a.name);
            }
        }
        OutputFormat::Json => json_output(areas, args.fields.as_deref(), args.compact),
        OutputFormat::Table => table_areas(areas, args.fields.as_deref(), data),
    }
}

pub(crate) fn output_tags(tags: &[Tag], args: &OutputArgs, data: &QueryData) {
    if args.count {
        println!("{}", tags.len());
        return;
    }
    match args.format {
        OutputFormat::Plain => {
            for t in tags {
                println!("{}", t.name);
            }
        }
        OutputFormat::Json => json_output(tags, args.fields.as_deref(), args.compact),
        OutputFormat::Table => table_tags(tags, args.fields.as_deref(), data),
    }
}

/// Tags with a per-tag task count (`tags --counts`). Plain output gains a
/// leading count column; JSON gains a `taskCount` field; table reuses the
/// existing tag table (which already carries a `tasks` column).
pub(crate) fn output_tag_counts(tags: &[Tag], args: &OutputArgs, data: &QueryData) {
    let count_for = |tag: &Tag| -> usize {
        data.tasks
            .iter()
            .filter(|t| t.tags.iter().any(|tt| tt.id == tag.id))
            .count()
    };

    if args.count {
        println!("{}", tags.len());
        return;
    }
    match args.format {
        OutputFormat::Plain => {
            for t in tags {
                println!("{:>4}  {}", count_for(t), t.name);
            }
        }
        OutputFormat::Json => {
            let rows: Vec<serde_json::Value> = tags
                .iter()
                .map(|t| {
                    serde_json::json!({
                        "id": t.id,
                        "name": t.name,
                        "taskCount": count_for(t),
                    })
                })
                .collect();
            json_output(&rows, args.fields.as_deref(), args.compact);
        }
        OutputFormat::Table => table_tags(tags, args.fields.as_deref(), data),
    }
}

// ---------------------------------------------------------------------------
// Plain task output — mirrors TUI rendering (rendering.rs:1592-1732)
// ---------------------------------------------------------------------------

/// Checkbox glyph (state-dependent). An arrived task reads as Today whatever
/// its flag (`update-today-arrivals` D1, as MCP's status does).
fn checkbox_glyph(
    t: &Task,
    today: chrono::NaiveDate,
    since: Option<chrono::NaiveDate>,
) -> &'static str {
    if t.is_completed {
        "\u{F0134}" // completed
    } else if crate::core::gtd::arrived(t, today, since) {
        "\u{F09A4}" // today star (arrival)
    } else if t.is_waiting_for {
        "\u{F1ADF}" // waiting
    } else if t.is_delegated {
        "\u{F2BE}" // delegated
    } else if t.is_in_today {
        "\u{F09A4}" // today star
    } else if t.is_in_someday_maybe {
        "\u{F1978}" // someday
    } else {
        "\u{F0130}" // open circle
    }
}

fn plain_tasks(tasks: &[Task], data: &QueryData) {
    let today = chrono::Local::now().date_naive();
    for t in tasks {
        let mut parts = Vec::new();

        if t.is_flagged && !t.is_completed {
            parts.push("\u{F0240} ".to_string()); // star icon
        } else {
            parts.push("  ".to_string());
        }

        let checkbox = checkbox_glyph(t, today, data.arrivals_since);
        parts.push(format!("{checkbox} "));

        // Defer date (shown only if startDate is in the future)
        if !t.is_completed
            && let Some(start_date) = &t.start_date
        {
            let date_part = start_date.split('T').next().unwrap_or(start_date);
            let today = chrono::Local::now().format("%Y-%m-%d").to_string();
            if date_part > today.as_str() {
                let formatted = format_date(start_date);
                parts.push(format!("\u{F017} {formatted} "));
            }
        }

        parts.push(t.title.clone());

        if !t.tags.is_empty() {
            parts.push(" ".to_string());
            let tag_strs: Vec<String> = t
                .tags
                .iter()
                .map(|tag| {
                    let abbrev: String =
                        tag.name.chars().take(2).collect::<String>().to_uppercase();
                    format!("\u{F02B}{abbrev}")
                })
                .collect();
            parts.push(tag_strs.join(" "));
        }

        if !t.is_completed
            && let Some(due_date) = &t.due_date
        {
            let formatted = format_date(due_date);
            parts.push(format!(" \u{F11E} {formatted}"));
        }

        println!("{}", parts.join(""));
    }
}

// ---------------------------------------------------------------------------
// JSON output
// ---------------------------------------------------------------------------

fn json_output<T: serde::Serialize>(items: &[T], fields: Option<&str>, compact: bool) {
    if let Some(field_list) = fields {
        let field_names: Vec<&str> = field_list.split(',').map(str::trim).collect();
        let filtered: Vec<serde_json::Value> = items
            .iter()
            .map(|item| {
                let full = serde_json::to_value(item).unwrap_or_default();
                if let serde_json::Value::Object(map) = full {
                    let filtered_map: serde_json::Map<String, serde_json::Value> = map
                        .into_iter()
                        .filter(|(k, _)| field_names.contains(&k.as_str()))
                        .collect();
                    serde_json::Value::Object(filtered_map)
                } else {
                    full
                }
            })
            .collect();

        if compact {
            for item in &filtered {
                println!("{}", serde_json::to_string(item).unwrap_or_default());
            }
        } else {
            println!(
                "{}",
                serde_json::to_string_pretty(&filtered).unwrap_or_default()
            );
        }
    } else if compact {
        for item in items {
            println!("{}", serde_json::to_string(item).unwrap_or_default());
        }
    } else {
        println!(
            "{}",
            serde_json::to_string_pretty(items).unwrap_or_default()
        );
    }
}

// ---------------------------------------------------------------------------
// Table output — terminal-width-aware, multi-line cells, zebra striping
// ---------------------------------------------------------------------------

/// ANSI escape for subtle zebra background (236 = #303030, a very dark grey)
const ZEBRA_BG: &str = "\x1b[48;5;238m";
const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";

fn term_width() -> usize {
    ratatui::crossterm::terminal::size()
        .map(|(w, _)| w as usize)
        .unwrap_or(120)
}

/// Column spec with a min width, weight (for proportional distribution), and label.
struct ColSpec {
    label: String,
    min_width: usize,
    weight: u8, // proportional weight for extra space
}

impl ColSpec {
    fn new(label: &str, min_width: usize, weight: u8) -> Self {
        Self {
            label: label.to_string(),
            min_width,
            weight,
        }
    }
}

/// Build column widths using actual data to size columns intelligently.
/// 1. For each column, find the max content width across all rows (+ 2 char margin).
/// 2. Clamp to at least `min_width`.
/// 3. For weighted columns, distribute any remaining terminal space proportionally.
fn compute_col_widths(specs: &[ColSpec], rows: &[Vec<String>], term_w: usize) -> Vec<usize> {
    let gap = 2;
    let total_gaps = if specs.is_empty() {
        0
    } else {
        (specs.len() - 1) * gap
    };

    // Phase 1: size each column to its actual data (max content width + 2, floored by min_width)
    let mut widths: Vec<usize> = specs
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let header_w = s.label.len();
            let data_max = rows
                .iter()
                .filter_map(|row| row.get(i))
                .map(std::string::String::len)
                .max()
                .unwrap_or(0);
            let natural = header_w.max(data_max) + 2;
            // For zero-weight (fixed) columns, cap at natural. For weighted, use natural as floor.
            natural.max(s.min_width)
        })
        .collect();

    // Phase 2: distribute remaining terminal space to weighted columns
    let used: usize = widths.iter().sum::<usize>() + total_gaps;
    if used < term_w {
        let extra = term_w - used;
        let total_weight: usize = specs.iter().map(|s| s.weight as usize).sum();
        if total_weight > 0 {
            for (i, s) in specs.iter().enumerate() {
                if s.weight > 0 {
                    widths[i] += (extra * s.weight as usize) / total_weight;
                }
            }
        }
    }

    widths
}

/// Wrap a string into lines of at most `width` characters, breaking at word boundaries.
/// `pub(crate)`: also used by the Collections summary quote box in `app::rendering::tasks`.
pub(crate) fn wrap_text(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![text.to_string()];
    }
    if text.len() <= width {
        return vec![text.to_string()];
    }

    let mut lines = Vec::new();
    let mut current = String::new();

    for word in text.split_whitespace() {
        if current.is_empty() {
            if word.len() > width {
                // Force-break long words
                let mut remaining = word;
                while remaining.len() > width {
                    lines.push(remaining[..width].to_string());
                    remaining = &remaining[width..];
                }
                current = remaining.to_string();
            } else {
                current = word.to_string();
            }
        } else if current.len() + 1 + word.len() <= width {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(current);
            current = word.to_string();
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Render a table with header, separator, and zebra-striped multi-line rows.
fn render_table(specs: &[ColSpec], rows: Vec<Vec<String>>) {
    let tw = term_width();
    let widths = compute_col_widths(specs, &rows, tw);
    let gap = "  ";

    let header: Vec<String> = specs
        .iter()
        .zip(&widths)
        .map(|(s, &w)| format!("{BOLD}{:<width$}{RESET}", s.label.to_uppercase(), width = w))
        .collect();
    println!("{}", header.join(gap));

    let sep: Vec<String> = widths
        .iter()
        .map(|&w| format!("{DIM}{}{RESET}", "─".repeat(w)))
        .collect();
    println!("{}", sep.join(gap));

    // Data rows with zebra striping and multi-line support
    for (row_idx, row) in rows.iter().enumerate() {
        let is_zebra = row_idx % 2 == 1;

        let wrapped: Vec<Vec<String>> = row
            .iter()
            .zip(&widths)
            .map(|(cell, &w)| wrap_text(cell, w))
            .collect();

        let max_lines = wrapped.iter().map(std::vec::Vec::len).max().unwrap_or(1);

        for line_idx in 0..max_lines {
            let cells: Vec<String> = wrapped
                .iter()
                .zip(&widths)
                .map(|(cell_lines, &w)| {
                    let text = cell_lines
                        .get(line_idx)
                        .map_or("", std::string::String::as_str);
                    format!("{text:<w$}")
                })
                .collect();
            let raw_line = cells.join(gap);

            if is_zebra {
                // Pad to full terminal width so stripe extends to the edge
                println!("{ZEBRA_BG}{raw_line:<tw$}{RESET}");
            } else {
                println!("{raw_line}");
            }
        }
    }
}

/// Get col specs for task table based on requested fields.
fn task_col_specs(cols: &[String]) -> Vec<ColSpec> {
    cols.iter()
        .map(|c| match c.as_str() {
            "id" => ColSpec::new("id", 8, 0),
            "title" => ColSpec::new("title", 20, 4),
            "project" => ColSpec::new("project", 12, 2),
            "area" => ColSpec::new("area", 10, 1),
            "flagged" | "isFlagged" => ColSpec::new("flagged", 3, 0),
            "dueDate" => ColSpec::new("due date", 8, 0),
            "startDate" => ColSpec::new("defer", 8, 0),
            "isCompleted" => ColSpec::new("done", 4, 0),
            "completion" => ColSpec::new("completion", 6, 0),
            "tags" => ColSpec::new("tags", 10, 1),
            "notes" => ColSpec::new("notes", 15, 3),
            "createdAt" => ColSpec::new("created", 8, 0),
            other => ColSpec::new(other, 8, 1),
        })
        .collect()
}

fn table_tasks(tasks: &[Task], fields: Option<&str>, data: &QueryData) {
    let default_cols = vec!["title", "project", "area", "flagged", "dueDate"];
    let cols = parse_fields(fields, &default_cols);
    let specs = task_col_specs(&cols);

    let rows: Vec<Vec<String>> = tasks
        .iter()
        .map(|t| {
            cols.iter()
                .map(|col| match col.as_str() {
                    "id" => t.id.clone(),
                    "title" => t.title.clone(),
                    "project" => resolve_project_name(t.project_id.as_deref(), &data.projects),
                    "area" => resolve_area_name(t.area_id.as_deref(), &data.areas),
                    "flagged" | "isFlagged" => {
                        if t.is_flagged {
                            "★".to_string()
                        } else {
                            String::new()
                        }
                    }
                    "dueDate" => t
                        .due_date
                        .as_ref()
                        .map(|d| format_date(d))
                        .unwrap_or_default(),
                    "startDate" => t
                        .start_date
                        .as_ref()
                        .map(|d| format_date(d))
                        .unwrap_or_default(),
                    "isCompleted" => {
                        if t.is_completed {
                            "✓".to_string()
                        } else {
                            String::new()
                        }
                    }
                    "completion" => t
                        .completion
                        .map(|c| format!("{:.0}%", c * 100.0))
                        .unwrap_or_default(),
                    "tags" => t
                        .tags
                        .iter()
                        .map(|tag| tag.name.clone())
                        .collect::<Vec<_>>()
                        .join(", "),
                    "notes" => t.notes.as_deref().unwrap_or("").to_string(),
                    "createdAt" => t
                        .created_at
                        .as_ref()
                        .map(|d| format_date(d))
                        .unwrap_or_default(),
                    _ => String::new(),
                })
                .collect()
        })
        .collect();

    render_table(&specs, rows);
}

fn table_projects(projects: &[Project], fields: Option<&str>, data: &QueryData) {
    let default_cols = vec!["name", "area", "order"];
    let cols = parse_fields(fields, &default_cols);

    let specs: Vec<ColSpec> = cols
        .iter()
        .map(|c| match c.as_str() {
            "id" => ColSpec::new("id", 8, 0),
            "name" => ColSpec::new("name", 20, 4),
            "area" | "areaId" => ColSpec::new("area", 12, 2),
            "order" => ColSpec::new("order", 10, 0),
            "description" => ColSpec::new("description", 15, 3),
            other => ColSpec::new(other, 8, 1),
        })
        .collect();

    let rows: Vec<Vec<String>> = projects
        .iter()
        .map(|p| {
            cols.iter()
                .map(|col| match col.as_str() {
                    "id" => p.id.clone(),
                    "name" => p.name.clone(),
                    "area" | "areaId" => resolve_area_name(p.area_id.as_deref(), &data.areas),
                    "order" => p.order.clone().unwrap_or_default(),
                    "description" => p.description.as_deref().unwrap_or("").to_string(),
                    _ => String::new(),
                })
                .collect()
        })
        .collect();

    render_table(&specs, rows);
}

fn table_areas(areas: &[Area], fields: Option<&str>, data: &QueryData) {
    let default_cols = vec!["name", "projects"];
    let cols = parse_fields(fields, &default_cols);

    let specs: Vec<ColSpec> = cols
        .iter()
        .map(|c| match c.as_str() {
            "id" => ColSpec::new("id", 8, 0),
            "name" => ColSpec::new("name", 20, 4),
            "projects" => ColSpec::new("projects", 8, 0),
            "order" => ColSpec::new("order", 10, 0),
            other => ColSpec::new(other, 8, 1),
        })
        .collect();

    let rows: Vec<Vec<String>> = areas
        .iter()
        .map(|a| {
            cols.iter()
                .map(|col| match col.as_str() {
                    "id" => a.id.clone(),
                    "name" => a.name.clone(),
                    "projects" => {
                        let count = data
                            .projects
                            .iter()
                            .filter(|p| p.area_id.as_deref() == Some(&a.id))
                            .count();
                        count.to_string()
                    }
                    "order" => a.order.clone().unwrap_or_default(),
                    _ => String::new(),
                })
                .collect()
        })
        .collect();

    render_table(&specs, rows);
}

fn table_tags(tags: &[Tag], fields: Option<&str>, data: &QueryData) {
    let default_cols = vec!["name", "tasks"];
    let cols = parse_fields(fields, &default_cols);

    let specs: Vec<ColSpec> = cols
        .iter()
        .map(|c| match c.as_str() {
            "id" => ColSpec::new("id", 8, 0),
            "name" => ColSpec::new("name", 20, 4),
            "tasks" => ColSpec::new("tasks", 8, 0),
            "customColor" => ColSpec::new("color", 8, 0),
            other => ColSpec::new(other, 8, 1),
        })
        .collect();

    let rows: Vec<Vec<String>> = tags
        .iter()
        .map(|tag| {
            cols.iter()
                .map(|col| match col.as_str() {
                    "id" => tag.id.clone(),
                    "name" => tag.name.clone(),
                    "tasks" => {
                        let count = data
                            .tasks
                            .iter()
                            .filter(|t| t.tags.iter().any(|tt| tt.id == tag.id))
                            .count();
                        count.to_string()
                    }
                    "customColor" => tag.custom_color.clone().unwrap_or_default(),
                    _ => String::new(),
                })
                .collect()
        })
        .collect();

    render_table(&specs, rows);
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn parse_fields(fields: Option<&str>, defaults: &[&str]) -> Vec<String> {
    if let Some(f) = fields {
        f.split(',').map(|s| s.trim().to_string()).collect()
    } else {
        defaults.iter().map(|s| (*s).to_string()).collect()
    }
}

fn resolve_project_name(project_id: Option<&str>, projects: &[Project]) -> String {
    project_id
        .and_then(|id| projects.iter().find(|p| p.id == id))
        .map(|p| p.name.clone())
        .unwrap_or_default()
}

fn resolve_area_name(area_id: Option<&str>, areas: &[Area]) -> String {
    area_id
        .and_then(|id| areas.iter().find(|a| a.id == id))
        .map(|a| a.name.clone())
        .unwrap_or_default()
}

/// Format a date string for display — the same as `App::format_due_date`.
fn format_date(date_str: &str) -> String {
    crate::core::date_condense::compact_task_date(
        date_str,
        crate::core::date_condense::local_today(),
    )
}

#[cfg(test)]
mod tests {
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
    fn checkbox_reads_today_for_an_arrived_task() {
        let day = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
        let t: Task = serde_json::from_value(json!({
            "id": "t", "title": "t", "isWaitingFor": true, "startDate": "2026-07-03",
        }))
        .unwrap();
        let today = day("2026-07-06");
        assert_eq!(
            checkbox_glyph(&t, today, Some(day("2026-07-01"))),
            "\u{F09A4}"
        );
        assert_eq!(checkbox_glyph(&t, today, None), "\u{F1ADF}", "not arrived");
    }
}
