//! Building `App` (from a profile's workspace, or bare in tests) and
//! persisting what it owns locally: the workspace selection and config.

use ratatui::widgets::ListState;
use std::collections::HashSet;
use std::path::PathBuf;

use super::{
    App, AttachUi, ChordState, ClickChord, ColumnLayout, DisplayPrefs, FilterUi, FocusUi,
    ForecastUi, ImagePreviewUi, InboxWatchUi, InfoPaneUi, InputMode, LoopFlags, MarkUi, Modals,
    MoveModalUi, PaneRects, PendingMutations, ProfileUiState, ReorderUi, RepeatUi, SearchUi,
    SidebarUi, SidebarView, SyncStatus, SyncUi, TaskListUi, ThemePickerUi, UndoUi, WhichKeyUi,
    WorkspaceCache, nav::view_history,
};
use crate::config;
use crate::core::workspace::WorkspaceData;
use crate::models::Area;
#[cfg(test)]
use crate::models::{Project, Tag, Task};
use crate::query::trash_bands::TrashBand;

impl App {
    /// Say something on the status line that must not get lost when the line
    /// is too small for it: it goes to the log too.
    pub(crate) fn tell(&mut self, words: String) {
        log::warn!("Told: {}", crate::core::sanitize::sanitize_line(&words));
        self.sync.logged_words = Some(words.clone());
        self.undo.feedback = Some(words);
    }

    #[cfg(test)]
    pub(crate) fn new(
        areas: Vec<Area>,
        projects: Vec<Project>,
        tasks: Vec<Task>,
        tags: Vec<Tag>,
        data_dir: Option<PathBuf>,
    ) -> Self {
        Self::new_with_profile(
            WorkspaceData {
                areas,
                projects,
                tasks,
                tags,
                plans: Vec::new(),
            },
            data_dir,
            ProfileUiState::default_online(),
            SyncStatus::Connecting,
        )
    }

    pub(crate) fn new_with_profile(
        workspace_data: WorkspaceData,
        data_dir: Option<PathBuf>,
        profile: ProfileUiState,
        sync_status: SyncStatus,
    ) -> Self {
        let WorkspaceData {
            areas,
            projects,
            tasks,
            tags,
            plans,
        } = workspace_data;

        // Load persisted config and workspace state
        let (app_config, persisted_ui) = if let Some(ref dir) = data_dir {
            (config::load_config(dir), config::load_workspace(dir))
        } else {
            (
                config::AppConfig::default(),
                config::WorkspaceState::default(),
            )
        };

        let theme = crate::theme::get_theme(&app_config.theme_id);
        let theme_index = crate::theme::ALL_THEMES
            .iter()
            .position(|t| t.id == theme.id)
            .unwrap_or(0);

        // Trash partition: live rows feed every view; trashed rows only the
        // Trash view. Expired rows are concealed here (and swept by the store).
        let trash_retention_days = app_config.trash_retention_days;
        let now = chrono::Utc::now();
        let (projects, trashed_projects) =
            crate::query::trash::partition_projects(projects, now, trash_retention_days);
        let (tasks, trashed_tasks) =
            crate::query::trash::partition_tasks(tasks, now, trash_retention_days);

        let collapsed_areas: HashSet<String> = persisted_ui.collapsed_areas.into_iter().collect();
        // A focus on an area that no longer exists is dropped at load.
        let focus_area = persisted_ui
            .focus_area_id
            .filter(|id| areas.iter().any(|a| a.id == *id));
        let sidebar_items = Self::build_lists_sidebar(
            &areas,
            &projects,
            false,
            &collapsed_areas,
            None,
            focus_area.as_deref(),
        );

        let task_filter = persisted_ui.task_filter;
        let sidebar_view = persisted_ui.sidebar_view;
        let logbook_filter = persisted_ui.logbook_filter;
        let selected_column = persisted_ui.selected_column.min(2);
        let mut column_layout = ColumnLayout {
            sidebar_pct: persisted_ui.sidebar_pct,
            info_pct: persisted_ui.info_pct,
        };
        column_layout.sanitize();

        let mut task_state = ListState::default();
        if !tasks.is_empty() {
            task_state.select(Some(0));
        }

        let mut app = Self {
            loop_flags: LoopFlags::default(),
            data_dir,
            profile,
            sync: SyncUi {
                status: sync_status,
                unsynced: 0,
                refused: 0,
                push_words: None,
                logged_words: None,
                session_loss: None,
                store_guard: None,
                last_owner_look: None,
                trash_retention_days,
                rank_gate: crate::core::rank::epoch::RankGate::new(),
                account: crate::core::account::AccountStanding::Full,
                auto_logbook: crate::app::auto_logbook::AutoLogbookUi::from_config(&app_config),
            },
            selected_column: selected_column as usize,
            column_layout,
            data: WorkspaceCache {
                areas,
                projects,
                tasks,
                trashed_projects,
                trashed_tasks,
                collections: Vec::new(),
                tags,
                plans,
                plans_enabled: false,
            },
            sidebar: SidebarUi {
                view: sidebar_view,
                items: sidebar_items,
                index: 0,
                collapsed_areas,
                before_trash: persisted_ui.view_before_trash,
                last_slot_plan: persisted_ui.last_slot_plan_id,
                history: view_history::ViewHistory::default(),
            },
            task_list: TaskListUi {
                state: task_state,
                collapsed_subtask_parents: HashSet::new(),
                open_logbook_manifests: HashSet::new(),
            },
            input_mode: InputMode::Normal,

            filters: FilterUi {
                status: task_filter,
                flagged: false,
                overdue: false,
                input: String::new(),
                logbook: logbook_filter,
                show_logged_in_project: false,
                status_grouped: persisted_ui.gtd_status_grouped,
            },
            pending_mutations: PendingMutations::default(),
            show_help: false,
            current_theme: theme,
            display: DisplayPrefs {
                due_date: app_config.due_date_display,
            },
            theme_picker: ThemePickerUi {
                index: theme_index,
                ..ThemePickerUi::default()
            },
            info: InfoPaneUi::default(),
            image_preview: ImagePreviewUi::default(),
            attach: AttachUi {
                last_dir: persisted_ui.attach_last_dir,
                downloads: super::attachments::save::downloads_dir(),
                ..AttachUi::default()
            },
            repeat: RepeatUi::default(),
            search: SearchUi::default(),
            modals: Modals::default(),
            rects: PaneRects::default(),
            chord: ChordState::default(),
            which_key: WhichKeyUi::default(),
            move_modal: MoveModalUi::default(),
            click: ClickChord::default(),
            reorder: ReorderUi::default(),
            inbox_watch: InboxWatchUi::new(),
            forecast: ForecastUi {
                show_repeats: persisted_ui.forecast_show_repeats,
                ..ForecastUi::default()
            },
            marks: MarkUi::default(),
            focus: FocusUi {
                area_id: focus_area,
                lifted: false,
            },
            undo: UndoUi {
                history: crate::undo::UndoHistory::new(app_config.undo_max_steps),
                cooldown_until: None,
                feedback: None,
            },
        };

        // Rebuild sidebar when restored view isn't Lists (constructor always builds Lists items)
        if app.sidebar.view != SidebarView::Lists {
            app.rebuild_sidebar();
        }
        if app.sidebar.view == SidebarView::Trash {
            app.select_trash_band(TrashBand::All);
        }

        // Seed the Inbox-departure baseline from the tasks we opened with, so a
        // task filed by the very first mutation is still caught.
        app.seed_inbox_watch();

        app
    }

    /// Persist workspace state (collapsed areas, filters, view) to disk.
    pub(crate) fn save_workspace(&self) {
        if let Some(ref dir) = self.data_dir
            && self.sync.store_is_ours()
        {
            let state = config::WorkspaceState {
                collapsed_areas: self.sidebar.collapsed_areas.iter().cloned().collect(),
                task_filter: self.filters.status.clone(),
                sidebar_view: self.sidebar.view.clone(),
                selected_column: self.selected_column as u8,
                logbook_filter: self.filters.logbook.clone(),
                sidebar_pct: self.column_layout.sidebar_pct,
                info_pct: self.column_layout.info_pct,
                view_before_trash: self.sidebar.before_trash.clone(),
                gtd_status_grouped: self.filters.status_grouped,
                focus_area_id: self.focus.area_id.clone(),
                attach_last_dir: self.attach.last_dir.clone(),
                forecast_show_repeats: self.forecast.show_repeats,
                last_slot_plan_id: self.sidebar.last_slot_plan.clone(),
            };
            config::save_workspace(dir, &state);
        }
    }

    /// Return areas sorted by their order field (`LexoRank`).
    pub(crate) fn sorted_areas(&self) -> Vec<Area> {
        let mut sorted: Vec<Area> = self.data.areas.clone();
        sorted.sort_by(crate::core::rank::compare_by_rank);
        sorted
    }

    /// Persist the active theme without rewriting unrelated config fields.
    pub(crate) fn save_config(&self) {
        if let Some(ref dir) = self.data_dir
            && self.sync.store_is_ours()
        {
            let mut cfg = config::load_config(dir);
            cfg.theme_id = self.current_theme.id.to_string();
            config::save_config(dir, &cfg);
        }
    }
}
