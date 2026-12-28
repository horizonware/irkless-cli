//! Output formatting for CLI queries.
//!
//! Plain format mirrors the TUI task line:
//!   [flag] [checkbox] [`defer_date`] [title] [tags] [`due_date`]

use super::{OutputArgs, OutputFormat, QueryData};
use crate::core::sanitize::{escape_json, sanitize_line};
use crate::core::text_wrap::fit_prefix;
use crate::models::{Area, Project, Tag, Task};
use unicode_width::UnicodeWidthStr;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

pub(crate) fn output_tasks(tasks: &[Task], args: &OutputArgs, data: &QueryData) {
    print!("{}", render_tasks(tasks, args, data));
}

pub(crate) fn output_projects(projects: &[Project], args: &OutputArgs, data: &QueryData) {
    print!("{}", render_projects(projects, args, data));
}

pub(crate) fn output_areas(areas: &[Area], args: &OutputArgs, data: &QueryData) {
    print!("{}", render_areas(areas, args, data));
}

pub(crate) fn output_tags(tags: &[Tag], args: &OutputArgs, data: &QueryData) {
    print!("{}", render_tags(tags, args, data));
}

/// Tags with a per-tag task count (`tags --counts`). Plain output gains a
/// leading count column; JSON gains a `taskCount` field; table reuses the
/// existing tag table (which already carries a `tasks` column).
pub(crate) fn output_tag_counts(tags: &[Tag], args: &OutputArgs, data: &QueryData) {
    print!("{}", render_tag_counts(tags, args, data));
}

// ---------------------------------------------------------------------------
// The text each entry point prints. Names, titles and notes can come from
// anywhere (an import, an email, a shared file), so plain and table output
// pass every field through `sanitize_line` and JSON through `escape_json`.
// ---------------------------------------------------------------------------

fn render_tasks(tasks: &[Task], args: &OutputArgs, data: &QueryData) -> String {
    if args.count {
        return format!("{}\n", tasks.len());
    }
    match args.format {
        OutputFormat::Plain => lines(tasks.iter().map(plain_task)),
        OutputFormat::Json => json_output(tasks, args.fields.as_deref(), args.compact),
        OutputFormat::Table => table_tasks(tasks, args.fields.as_deref(), data),
    }
}

fn render_projects(projects: &[Project], args: &OutputArgs, data: &QueryData) -> String {
    if args.count {
        return format!("{}\n", projects.len());
    }
    match args.format {
        OutputFormat::Plain => lines(projects.iter().map(|p| sanitize_line(&p.name))),
        OutputFormat::Json => json_output(projects, args.fields.as_deref(), args.compact),
        OutputFormat::Table => table_projects(projects, args.fields.as_deref(), data),
    }
}

fn render_areas(areas: &[Area], args: &OutputArgs, data: &QueryData) -> String {
    if args.count {
        return format!("{}\n", areas.len());
    }
    match args.format {
        OutputFormat::Plain => lines(areas.iter().map(|a| sanitize_line(&a.name))),
        OutputFormat::Json => json_output(areas, args.fields.as_deref(), args.compact),
        OutputFormat::Table => table_areas(areas, args.fields.as_deref(), data),
    }
}

fn render_tags(tags: &[Tag], args: &OutputArgs, data: &QueryData) -> String {
    if args.count {
        return format!("{}\n", tags.len());
    }
    match args.format {
        OutputFormat::Plain => lines(tags.iter().map(|t| sanitize_line(&t.name))),
        OutputFormat::Json => json_output(tags, args.fields.as_deref(), args.compact),
        OutputFormat::Table => table_tags(tags, args.fields.as_deref(), data),
    }
}

fn render_tag_counts(tags: &[Tag], args: &OutputArgs, data: &QueryData) -> String {
    let count_for = |tag: &Tag| -> usize {
        data.tasks
            .iter()
            .filter(|t| t.tags.iter().any(|tt| tt.id == tag.id))
            .count()
    };

    if args.count {
        return format!("{}\n", tags.len());
    }
    match args.format {
        OutputFormat::Plain => lines(
            tags.iter()
                .map(|t| format!("{:>4}  {}", count_for(t), sanitize_line(&t.name))),
        ),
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
            json_output(&rows, args.fields.as_deref(), args.compact)
        }
        OutputFormat::Table => table_tags(tags, args.fields.as_deref(), data),
    }
}

/// Each row on its own line.
fn lines(rows: impl Iterator<Item = String>) -> String {
    rows.map(|row| row + "\n").collect()
}

// ---------------------------------------------------------------------------
// Plain task output — mirrors TUI rendering (rendering.rs:1592-1732)
// ---------------------------------------------------------------------------

fn plain_task(t: &Task) -> String {
    let mut parts = Vec::new();

    if t.is_flagged && !t.is_completed {
        parts.push("\u{F0240} ".to_string()); // star icon
    } else {
        parts.push("  ".to_string());
    }

    // Checkbox glyph (state-dependent)
    let checkbox = if t.is_completed {
        "\u{F0134}" // completed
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
    };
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

    parts.push(sanitize_line(&t.title));

    if !t.tags.is_empty() {
        parts.push(" ".to_string());
        let tag_strs: Vec<String> = t
            .tags
            .iter()
            .map(|tag| {
                let abbrev: String = sanitize_line(&tag.name)
                    .chars()
                    .take(2)
                    .collect::<String>()
                    .to_uppercase();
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

    parts.join("")
}

// ---------------------------------------------------------------------------
// JSON output
// ---------------------------------------------------------------------------

fn json_output<T: serde::Serialize>(items: &[T], fields: Option<&str>, compact: bool) -> String {
    let Some(field_list) = fields else {
        return json_text(items, compact);
    };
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
    json_text(&filtered, compact)
}

/// One pretty array, or one object per line when `compact`.
fn json_text<T: serde::Serialize>(items: &[T], compact: bool) -> String {
    if compact {
        lines(
            items
                .iter()
                .map(|item| escape_json(&serde_json::to_string(item).unwrap_or_default())),
        )
    } else {
        escape_json(&serde_json::to_string_pretty(items).unwrap_or_default()) + "\n"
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

/// The widest a table column gets. Formatting can't pad to more than 65,535
/// characters; a notes field can be longer than that.
const MAX_COLUMN: usize = 1_000;

/// `cell`, or as much of its start as fits [`MAX_COLUMN`] and a mark. Only
/// tables are cut.
fn cut_cell(cell: &str) -> String {
    if cell.width() <= MAX_COLUMN {
        return cell.to_string();
    }
    format!("{}\u{2026}", &cell[..fit_prefix(cell, MAX_COLUMN - 1)])
}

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
            natural.max(s.min_width).min(MAX_COLUMN)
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

/// Wrap a string into lines of at most `width` columns, breaking at word
/// boundaries and, inside a word longer than a line, between characters.
/// `pub(crate)`: also used by the Collections summary quote box in `app::rendering::tasks`.
pub(crate) fn wrap_text(text: &str, width: usize) -> Vec<String> {
    if width == 0 || text.width() <= width {
        return vec![text.to_string()];
    }

    let mut lines = Vec::new();
    let mut current = String::new();

    for word in text.split_whitespace() {
        if !current.is_empty() {
            if current.width() + 1 + word.width() <= width {
                current.push(' ');
                current.push_str(word);
                continue;
            }
            lines.push(std::mem::take(&mut current));
        }
        // Force-break a word longer than the line.
        let mut rest = word;
        loop {
            let (line, left) = rest.split_at(fit_prefix(rest, width));
            if left.is_empty() {
                current = line.to_string();
                break;
            }
            lines.push(line.to_string());
            rest = left;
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
fn render_table(specs: &[ColSpec], rows: &[Vec<String>]) -> String {
    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| cut_cell(&sanitize_line(cell)))
                .collect()
        })
        .collect();
    let mut out: Vec<String> = Vec::new();
    let tw = term_width();
    // NO_COLOR: no zebra stripe (bold and dim aren't colour, so they stay).
    let stripe = !crate::theme::no_color::no_color_from_env();
    let widths = compute_col_widths(specs, &rows, tw);
    let gap = "  ";

    let header: Vec<String> = specs
        .iter()
        .zip(&widths)
        .map(|(s, &w)| format!("{BOLD}{:<width$}{RESET}", s.label.to_uppercase(), width = w))
        .collect();
    out.push(header.join(gap));

    let sep: Vec<String> = widths
        .iter()
        .map(|&w| format!("{DIM}{}{RESET}", "─".repeat(w)))
        .collect();
    out.push(sep.join(gap));

    // Data rows with zebra striping and multi-line support
    for (row_idx, row) in rows.iter().enumerate() {
        let is_zebra = stripe && row_idx % 2 == 1;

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
                out.push(format!("{ZEBRA_BG}{raw_line:<tw$}{RESET}"));
            } else {
                out.push(raw_line);
            }
        }
    }
    lines(out.into_iter())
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

fn table_tasks(tasks: &[Task], fields: Option<&str>, data: &QueryData) -> String {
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

    render_table(&specs, &rows)
}

fn table_projects(projects: &[Project], fields: Option<&str>, data: &QueryData) -> String {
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

    render_table(&specs, &rows)
}

fn table_areas(areas: &[Area], fields: Option<&str>, data: &QueryData) -> String {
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

    render_table(&specs, &rows)
}

fn table_tags(tags: &[Tag], fields: Option<&str>, data: &QueryData) -> String {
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

    render_table(&specs, &rows)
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
    // An unreadable date comes back as it was stored.
    sanitize_line(&crate::core::date_condense::compact_task_date(
        date_str,
        crate::core::date_condense::local_today(),
    ))
}

#[cfg(test)]
mod tests;
