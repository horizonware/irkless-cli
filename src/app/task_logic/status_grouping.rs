//! GTD status grouping of a list (`cli-gtd-status-grouping`; web
//! `add-web-gtd-status-grouping`, guide `gtd-status-grouping-guide.md`).
//!
//! The project, area, review and collection builders produce their flat
//! rank-ordered rows as usual; while grouping is on ([`App::status_grouping_active`])
//! [`App::group_by_status`] re-arranges those rows — it never adds or drops a
//! task — into Active, then Upcoming, then Someday/Maybe:
//!
//! - each group **filters** the flat sequence, so it stays rank-ordered;
//! - Upcoming and Someday get a header row, Active none, an empty group
//!   nothing at all; header rows (`type: header`) are left out;
//! - project / area section headers survive in Active only (area and
//!   collection lists), and only above sections that still have rows there;
//!   a tag list is **flat** while grouped — no section headers at all, each
//!   row names its area › project instead (web `flatTagGrouping`);
//! - a subtask renders under its parent in the group its own classification
//!   selects; where that differs from the parent's group, the parent appears
//!   there as a faded context row — **inert** while grouped (the cursor,
//!   reorder and drops skip it), carrying only that group's children. The
//!   real parent stays interactive in its own group.

use super::super::{App, DisplayItem, SidebarItem};
use crate::core::rank::compare_by_rank;
use crate::core::status_groups::{STATUS_GROUPS, StatusGroupId, classify, render_order};
use crate::models::Task;

impl DisplayItem {
    /// Can the cursor rest on this row? Headers, spacers, hints and repeat
    /// ghosts never; in a status-grouped list (`grouped`) neither can a
    /// faded context parent — one interactive row per task per list.
    pub(crate) fn is_selectable(&self, grouped: bool) -> bool {
        match self {
            Self::Task(t) => !(grouped && t.is_context_parent),
            Self::TrashedProject(_) | Self::LoggedProject(_) | Self::SomedayProject(_) => true,
            Self::AreaHeader(_)
            | Self::ProjectHeader(_)
            | Self::DateHeader(_)
            | Self::Hint(_)
            | Self::StatusGroupHeader(_)
            | Self::Ghost(_)
            | Self::Spacer => false,
        }
    }
}

/// One top-level row of a flat list and the children rendered beneath it.
struct Block {
    root: Task,
    children: Vec<Task>,
}

/// A flat list reduced to what grouping needs: section headers (area /
/// project) and row blocks, in display order.
enum Entry {
    Section(DisplayItem),
    Rows(Box<Block>),
}

impl App {
    /// Views that offer status grouping: a project, an area, a review
    /// project, a selected collection and a selected tag.
    pub(crate) fn is_status_grouping_view(&self) -> bool {
        matches!(
            self.get_current_sidebar_item(),
            Some(
                SidebarItem::Project(_)
                    | SidebarItem::Area(_)
                    | SidebarItem::ReviewProject(_)
                    | SidebarItem::Collection(_)
                    | SidebarItem::Tag(_)
            )
        )
    }

    /// A grouped tag list is flat: no area / project headers in any group,
    /// every row carries its context inline.
    pub(crate) fn is_flat_grouped_view(&self) -> bool {
        self.status_grouping_active()
            && matches!(self.get_current_sidebar_item(), Some(SidebarItem::Tag(_)))
    }

    /// Grouped views where rows never change group by a move (the list is
    /// not reorderable): a collection and a tag.
    pub(crate) fn is_display_only_group_view(&self) -> bool {
        matches!(
            self.get_current_sidebar_item(),
            Some(SidebarItem::Collection(_) | SidebarItem::Tag(_))
        )
    }

    /// Grouping is on and the current view offers it.
    pub(crate) fn status_grouping_active(&self) -> bool {
        self.filters.status_grouped && self.is_status_grouping_view()
    }

    /// Local today as `YYYY-MM-DD`, the classification clock.
    pub(crate) fn grouping_today() -> String {
        chrono::Local::now().format("%Y-%m-%d").to_string()
    }

    /// The status group a row belongs to: its own attributes, or — for a
    /// subtask without its own placement — its parent's.
    pub(crate) fn status_group_of(&self, t: &Task, today: &str) -> StatusGroupId {
        let parent = t
            .parent_id
            .as_deref()
            .and_then(|pid| self.data.tasks.iter().find(|p| p.id == pid));
        classify(STATUS_GROUPS, t, parent, today)
    }

    fn flat_entries(&self, flat: Vec<DisplayItem>) -> Vec<Entry> {
        let keep_sections = !self.is_flat_grouped_view();
        let mut entries: Vec<Entry> = Vec::new();
        for item in flat {
            match item {
                DisplayItem::AreaHeader(_) | DisplayItem::ProjectHeader(_) => {
                    if keep_sections {
                        entries.push(Entry::Section(item));
                    }
                }
                DisplayItem::Task(t) if t.is_header() => {} // omitted while grouped
                DisplayItem::Task(t) => {
                    if let Some(Entry::Rows(block)) = entries.last_mut()
                        && t.parent_id.as_deref() == Some(block.root.id.as_str())
                        && self.renders_as_child(&t)
                    {
                        block.children.push(*t);
                        continue;
                    }
                    entries.push(Entry::Rows(Box::new(Block {
                        root: *t,
                        children: Vec::new(),
                    })));
                }
                _ => {}
            }
        }
        if !keep_sections {
            // No sections to keep the builder's area / project order for:
            // the one Active list is rank-ordered (web partitions the
            // rank-sorted list). Blocks move whole, children stay put.
            entries.sort_by(|a, b| match (a, b) {
                (Entry::Rows(a), Entry::Rows(b)) => compare_by_rank(&a.root, &b.root),
                _ => std::cmp::Ordering::Equal,
            });
        }
        entries
    }

    /// Re-arrange a flat list's rows into status groups. Area / project
    /// section headers are kept above their Active rows and dropped from the
    /// other groups, whose rows name their project instead (renderer).
    pub(super) fn group_by_status(&self, flat: Vec<DisplayItem>) -> Vec<DisplayItem> {
        let today = Self::grouping_today();
        let entries = self.flat_entries(flat);
        let mut out: Vec<DisplayItem> = Vec::new();
        for group in render_order(STATUS_GROUPS) {
            let mut rows: Vec<DisplayItem> = Vec::new();
            let mut pending_section: Option<&DisplayItem> = None;
            for entry in &entries {
                let block = match entry {
                    Entry::Section(header) => {
                        pending_section = Some(header);
                        continue;
                    }
                    Entry::Rows(block) => block,
                };
                let root_group = self.status_group_of(&block.root, &today);
                let kids: Vec<&Task> = block
                    .children
                    .iter()
                    .filter(|c| self.status_group_of(c, &today) == group.id)
                    .collect();
                let head = if root_group == group.id {
                    block.root.clone()
                } else if kids.is_empty() {
                    continue;
                } else {
                    // The parent frames its children here without being here.
                    let mut clone = block.root.clone();
                    clone.is_context_parent = true;
                    clone.subtasks = kids.iter().map(|c| c.id.clone()).collect();
                    clone
                };
                // Section headers are kept in Active only, above a section
                // that still has rows there.
                if group.list.is_none()
                    && let Some(header) = pending_section.take()
                {
                    if !rows.is_empty() {
                        rows.push(DisplayItem::Spacer);
                    }
                    rows.push(header.clone());
                }
                rows.push(DisplayItem::Task(Box::new(head)));
                rows.extend(
                    kids.into_iter()
                        .map(|c| DisplayItem::Task(Box::new(c.clone()))),
                );
            }
            if rows.is_empty() {
                continue; // an empty group renders nothing
            }
            if group.list.is_some() {
                if !out.is_empty() {
                    out.push(DisplayItem::Spacer);
                }
                out.push(DisplayItem::StatusGroupHeader(group.id));
            }
            out.extend(rows);
        }
        out
    }

    /// The id of the task row under the cursor (never a context row).
    pub(crate) fn focused_task_id(&self) -> Option<String> {
        let i = self.task_list.state.selected()?;
        match self.get_grouped_tasks().get(i) {
            Some(DisplayItem::Task(t)) if !t.is_context_parent => Some(t.id.clone()),
            _ => None,
        }
    }

    /// Put the cursor on `id`'s interactive row — the cursor follows a task
    /// across a regroup — or on the first selectable row when it is gone.
    pub(crate) fn select_task_row(&mut self, id: Option<&str>) {
        let items = self.get_grouped_tasks();
        let grouped = self.status_grouping_active();
        let pos = id
            .and_then(|id| {
                items.iter().position(|i| {
                    i.is_selectable(grouped) && matches!(i, DisplayItem::Task(t) if t.id == id)
                })
            })
            .or_else(|| items.iter().position(|i| i.is_selectable(grouped)));
        self.task_list.state.select(pos.or(Some(0)));
        self.update_info_items();
    }

    /// `group_by_status` when grouping is on and the list has task rows (a
    /// hint-only list — "No matching tasks" — stays as it is).
    pub(super) fn maybe_group_by_status(&self, flat: Vec<DisplayItem>) -> Vec<DisplayItem> {
        let has_rows = flat.iter().any(|i| matches!(i, DisplayItem::Task(_)));
        if self.status_grouping_active() && has_rows {
            self.group_by_status(flat)
        } else {
            flat
        }
    }

    /// The status group section a display row sits in: the nearest group
    /// header above it, else Active.
    pub(crate) fn status_section_at(items: &[DisplayItem], idx: usize) -> StatusGroupId {
        items[..idx.min(items.len())]
            .iter()
            .rev()
            .find_map(|item| match item {
                DisplayItem::StatusGroupHeader(id) => Some(*id),
                _ => None,
            })
            .unwrap_or(StatusGroupId::ACTIVE)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use crate::app::{App, DisplayItem, SidebarItem, TaskFilter};
    use crate::core::status_groups::StatusGroupId;

    const FUTURE: &str = "2099-01-01T00:00:00Z";

    /// A compact view of a list: `# upcoming` for group headers, `§ name` for
    /// project headers, `~id` for context rows, `id` for rows.
    fn shape(items: &[DisplayItem]) -> Vec<String> {
        items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::StatusGroupHeader(id) => Some(format!("# {}", id.0)),
                DisplayItem::ProjectHeader(p) => Some(format!("§ {p}")),
                DisplayItem::Task(t) if t.is_context_parent => Some(format!("~{}", t.id)),
                DisplayItem::Task(t) => Some(t.id.clone()),
                _ => None,
            })
            .collect()
    }

    fn project_app() -> App {
        let row = |id: &str, order: &str, extra: serde_json::Value| {
            let mut v = serde_json::json!({"projectId": "p1", "order": order, "isAnytime": true});
            for (k, val) in extra.as_object().unwrap() {
                v[k] = val.clone();
            }
            test_task(id, v)
        };
        let mut app = App::new(
            vec![],
            vec![test_project("p1", "Roof", None)],
            vec![
                row(
                    "someday",
                    "0|b",
                    serde_json::json!({"isAnytime": false, "isInSomedayMaybe": true}),
                ),
                row("active1", "0|c", serde_json::json!({})),
                row(
                    "header",
                    "0|d",
                    serde_json::json!({"type": "header", "isAnytime": false}),
                ),
                row("later", "0|e", serde_json::json!({"startDate": FUTURE})),
                row("parent", "0|f", serde_json::json!({})),
                row(
                    "kid-active",
                    "0|fa",
                    serde_json::json!({"parentId": "parent", "isAnytime": false}),
                ),
                row(
                    "kid-later",
                    "0|fb",
                    serde_json::json!({"parentId": "parent", "isAnytime": false, "startDate": FUTURE}),
                ),
                row("active2", "0|g", serde_json::json!({})),
            ],
            vec![],
            None,
        );
        app.sidebar.items = vec![SidebarItem::Project("p1".into())];
        app.sidebar.index = 0;
        app.filters.status = TaskFilter::All;
        app
    }

    /// Spec "Toggling grouping on", "Active group has no header", "List
    /// containing header rows is grouped", "Subtask falls in a different
    /// group from its parent".
    #[test]
    fn a_grouped_project_lists_active_then_upcoming_then_someday() {
        let mut app = project_app();
        let flat = shape(&app.get_grouped_tasks());
        assert_eq!(
            flat,
            [
                "someday",
                "active1",
                "header",
                "later",
                "parent",
                "kid-active",
                "kid-later",
                "active2"
            ],
            "Someday rows are listed in the flat project view too"
        );
        app.filters.status_grouped = true;
        assert_eq!(
            shape(&app.get_grouped_tasks()),
            [
                "active1",
                "parent",
                "kid-active",
                "active2",
                "# upcoming",
                "later",
                "~parent",
                "kid-later",
                "# someday",
                "someday"
            ]
        );
    }

    #[test]
    fn the_context_parent_is_inert_while_grouped_and_the_real_one_is_not() {
        let mut app = project_app();
        app.filters.status_grouped = true;
        let items = app.get_grouped_tasks();
        let selectable = |id: &str, ctx: bool| {
            items.iter().any(|i| {
                matches!(i, DisplayItem::Task(t) if t.id == id && t.is_context_parent == ctx)
                    && i.is_selectable(true)
            })
        };
        assert!(selectable("parent", false), "real parent interactive");
        assert!(!selectable("parent", true), "context clone inert");
        let interactive: Vec<&str> = items
            .iter()
            .filter(|i| i.is_selectable(true))
            .filter_map(|i| match i {
                DisplayItem::Task(t) => Some(t.id.as_str()),
                _ => None,
            })
            .collect();
        let mut unique = interactive.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(
            unique.len(),
            interactive.len(),
            "one interactive row per task"
        );
    }

    /// Spec "Cursor skips group headers" / "Context parent is inert".
    #[test]
    fn the_cursor_walks_the_rendered_order_skipping_headers_and_context_rows() {
        let mut app = project_app();
        app.filters.status_grouped = true;
        app.selected_column = 1;
        let items = app.get_grouped_tasks();
        let at = |id: &str| {
            items
                .iter()
                .position(
                    |i| matches!(i, DisplayItem::Task(t) if t.id == id && !t.is_context_parent),
                )
                .unwrap()
        };
        app.task_list.state.select(Some(at("active2")));
        app.move_selection(1);
        assert_eq!(
            app.task_list.state.selected(),
            Some(at("later")),
            "past the header"
        );
        app.move_selection(1);
        assert_eq!(
            app.task_list.state.selected(),
            Some(at("kid-later")),
            "past the clone"
        );
    }

    /// Spec "Filtered list is grouped": the same rows on and off, in every
    /// grouping view and under every filter.
    #[test]
    fn grouping_never_adds_or_drops_a_row() {
        let area = test_area("a1", "Home");
        let mut app = project_app();
        app.data.areas = vec![area];
        app.data.projects[0].area_id = Some("a1".to_string());
        let collection: crate::models::Collection = serde_json::from_value(serde_json::json!({
            "id": "c1", "name": "Roof", "sortOrder": 0, "matchLogic": "all",
            "filterRules": {"rules": [{"field": "project", "operator": "equals", "value": "p1"}]}
        }))
        .unwrap();
        app.data.collections = vec![collection];
        let views = [
            SidebarItem::Project("p1".into()),
            SidebarItem::Area("a1".into()),
            SidebarItem::ReviewProject("p1".into()),
            SidebarItem::Collection("c1".into()),
        ];
        let filters = [
            TaskFilter::All,
            TaskFilter::Available,
            TaskFilter::Remaining,
            TaskFilter::OtherPeople,
            TaskFilter::Completed,
        ];
        let ids = |app: &App| {
            let mut ids: Vec<String> = app
                .get_grouped_tasks()
                .iter()
                .filter_map(|i| match i {
                    DisplayItem::Task(t) if !t.is_context_parent && !t.is_header() => {
                        Some(t.id.clone())
                    }
                    _ => None,
                })
                .collect();
            ids.sort();
            ids
        };
        for view in &views {
            app.sidebar.items = vec![view.clone()];
            app.sidebar.index = 0;
            for filter in &filters {
                app.filters.status = filter.clone();
                app.filters.status_grouped = false;
                let off = ids(&app);
                app.filters.status_grouped = true;
                assert_eq!(ids(&app), off, "{view:?} {filter:?}");
            }
        }
    }

    /// Spec "Group is a subsequence of the flat list" / "Upcoming is not
    /// sorted by date", over pseudo-random rank-interleaved projects.
    #[test]
    fn each_group_is_a_subsequence_of_the_flat_list() {
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..100 {
            let tasks: Vec<crate::models::Task> = (0..14)
                .map(|i| {
                    let kind = next() % 3;
                    let day = 1 + next() % 27;
                    let extra = match kind {
                        0 => serde_json::json!({"isInSomedayMaybe": true}),
                        1 => serde_json::json!({"isAnytime": true, "startDate": format!("2099-{:02}-{day:02}T00:00:00Z", 1 + i % 12)}),
                        _ => serde_json::json!({"isAnytime": true}),
                    };
                    let mut v = serde_json::json!({"projectId": "p1", "order": format!("0|{:02}", 10 + i)});
                    for (k, val) in extra.as_object().unwrap() {
                        v[k] = val.clone();
                    }
                    test_task(&format!("r{round}-{i:02}"), v)
                })
                .collect();
            let mut app = App::new(
                vec![],
                vec![test_project("p1", "P", None)],
                tasks,
                vec![],
                None,
            );
            app.sidebar.items = vec![SidebarItem::Project("p1".into())];
            app.sidebar.index = 0;
            app.filters.status = TaskFilter::All;
            let flat = shape(&app.get_grouped_tasks());
            app.filters.status_grouped = true;
            let grouped = shape(&app.get_grouped_tasks());
            for section in grouped.split(|row| row.starts_with('#')) {
                let positions: Vec<usize> = section
                    .iter()
                    .map(|id| flat.iter().position(|f| f == id).expect("same rows"))
                    .collect();
                assert!(
                    positions.windows(2).all(|w| w[0] < w[1]),
                    "round {round}: {grouped:?}"
                );
            }
        }
    }

    /// Spec "Available filter hides Someday tasks".
    #[test]
    fn the_available_filter_hides_someday_rows() {
        let mut app = project_app();
        app.filters.status = TaskFilter::Available;
        let rows = shape(&app.get_grouped_tasks());
        assert!(!rows.contains(&"someday".to_string()));
        assert!(!rows.contains(&"later".to_string()), "deferred hidden too");
    }

    /// Spec "Project has tasks in more than one group" / "Project has no
    /// active tasks" / "Empty group renders nothing".
    #[test]
    fn an_area_keeps_project_headers_in_active_only() {
        let row = |id: &str, project: &str, extra: serde_json::Value| {
            let mut v = serde_json::json!({"projectId": project, "order": format!("0|{id}"), "isAnytime": true});
            for (k, val) in extra.as_object().unwrap() {
                v[k] = val.clone();
            }
            test_task(id, v)
        };
        let mut app = App::new(
            vec![test_area("a1", "Home")],
            vec![
                test_project("p1", "Roof", Some("a1")),
                test_project("p2", "Shed", Some("a1")),
            ],
            vec![
                row("b", "p1", serde_json::json!({})),
                row("c", "p1", serde_json::json!({"startDate": FUTURE})),
                row("d", "p2", serde_json::json!({"startDate": FUTURE})),
            ],
            vec![],
            None,
        );
        app.sidebar.items = vec![SidebarItem::Area("a1".into())];
        app.sidebar.index = 0;
        app.filters.status = TaskFilter::All;
        app.filters.status_grouped = true;
        assert_eq!(
            shape(&app.get_grouped_tasks()),
            ["§ Roof", "b", "# upcoming", "c", "d"],
            "no Shed header; no Someday group"
        );
    }

    #[test]
    fn grouping_is_offered_in_the_five_views_only() {
        let mut app = project_app();
        app.filters.status_grouped = true;
        for (item, offered) in [
            (SidebarItem::Project("p1".into()), true),
            (SidebarItem::ReviewProject("p1".into()), true),
            (SidebarItem::Tag("tg".into()), true),
            (SidebarItem::Anytime, false),
            (SidebarItem::Today, false),
        ] {
            app.sidebar.items = vec![item.clone()];
            app.sidebar.index = 0;
            assert_eq!(app.status_grouping_active(), offered, "{item:?}");
        }
        assert_eq!(
            App::status_section_at(&[DisplayItem::StatusGroupHeader(StatusGroupId::SOMEDAY)], 1),
            StatusGroupId::SOMEDAY
        );
    }

    /// A tag view: `x` (Roof, area Home) and `y` (area Home only) active,
    /// `z` (Roof) deferred.
    fn tag_app() -> App {
        let tagged = |id: &str, extra: serde_json::Value| {
            let mut v = serde_json::json!({
                "order": format!("0|{id}"), "isAnytime": true,
                "tags": [{"id": "tg", "name": "errands"}],
            });
            for (k, val) in extra.as_object().unwrap() {
                v[k] = val.clone();
            }
            test_task(id, v)
        };
        let mut app = App::new(
            vec![test_area("a1", "Home")],
            vec![test_project("p1", "Roof", Some("a1"))],
            vec![
                tagged("x", serde_json::json!({"projectId": "p1", "areaId": "a1"})),
                tagged("y", serde_json::json!({"areaId": "a1"})),
                tagged(
                    "z",
                    serde_json::json!({"projectId": "p1", "areaId": "a1", "startDate": FUTURE}),
                ),
            ],
            vec![],
            None,
        );
        app.sidebar.items = vec![SidebarItem::Tag("tg".into())];
        app.sidebar.index = 0;
        app.filters.status = TaskFilter::All;
        app
    }

    fn has_section(items: &[DisplayItem]) -> bool {
        items.iter().any(|i| {
            matches!(
                i,
                DisplayItem::AreaHeader(_) | DisplayItem::ProjectHeader(_)
            )
        })
    }

    /// Spec "Grouped tag view has no project headings" / "Ungrouped tag view
    /// keeps its headings" / "Toggling grouping on" (no row added or lost).
    #[test]
    fn a_grouped_tag_view_is_flat_and_ungrouped_keeps_its_headings() {
        let mut app = tag_app();
        let flat = app.get_grouped_tasks();
        assert!(has_section(&flat), "ungrouped: area / project headers");

        app.filters.status_grouped = true;
        let grouped = app.get_grouped_tasks();
        assert!(!has_section(&grouped), "{:?}", shape(&grouped));
        assert_eq!(shape(&grouped), ["x", "y", "# upcoming", "z"]);
        assert!(app.is_flat_grouped_view() && app.is_display_only_group_view());

        let ids = |items: &[DisplayItem]| {
            let mut v: Vec<String> = items
                .iter()
                .filter_map(|i| match i {
                    DisplayItem::Task(t) => Some(t.id.clone()),
                    _ => None,
                })
                .collect();
            v.sort();
            v
        };
        assert_eq!(ids(&flat), ids(&grouped));
    }

    /// Spec "Grouping is display-only in a tag view": the list is never
    /// reorderable, so no drag (and no group drop) can start.
    #[test]
    fn a_grouped_tag_view_is_display_only() {
        let mut app = tag_app();
        app.filters.status_grouped = true;
        assert!(!app.is_reorderable_view());
        app.selected_column = 1;
        app.task_list.state.select(Some(0));
        let before = shape(&app.get_grouped_tasks());
        app.handle_key(ratatui::crossterm::event::KeyEvent::new(
            ratatui::crossterm::event::KeyCode::Char('J'),
            ratatui::crossterm::event::KeyModifiers::SHIFT,
        ));
        assert!(app.reorder.drag.is_none());
        assert_eq!(shape(&app.get_grouped_tasks()), before);
        assert!(app.take_next_mutation().is_none(), "nothing written");
    }
}
