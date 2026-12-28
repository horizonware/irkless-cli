//! Building `App` (from a profile's workspace, or bare in tests) and
//! persisting what it owns locally: the workspace selection and config.

use ratatui::widgets::ListState;
use std::collections::HashSet;
use std::path::PathBuf;

use super::{
    App, AttachUi, ChordState, ClickChord, ColumnLayout, DisplayPrefs, FilterUi, FocusUi,
    ForecastUi, ImagePreviewUi, InboxWatchUi, InfoPaneUi, InputMode, LoopFlags, MarkUi, Modals,
    MoveModalUi, PaneRects, PendingMutations, PlaceGuard, ProfileUiState, ReorderUi, RepeatUi,
    SavedUi, SearchUi, SidebarUi, SidebarView, SyncStatus, SyncUi, TaskListUi, ThemePickerUi,
    UndoUi, WhichKeyUi, WorkspaceCache, nav::view_history,
};
use crate::config;
use crate::core::workspace::WorkspaceData;
use crate::file_lock::FileLock;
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

        let saved_ui = SavedUi::loaded(persisted_ui.clone());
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
            saved_ui,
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
            place_guard: PlaceGuard::default(),
            focus: FocusUi {
                area_id: focus_area,
                lifted: false,
            },
            undo: UndoUi {
                history: crate::undo::UndoHistory::new(app_config.undo_max_steps),
                cooldown_until: None,
                elsewhere: super::WaitElsewhere::default(),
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
    pub(crate) fn save_workspace(&mut self) {
        self.saved_ui.workspace_due = true;
        self.save_ui();
    }

    fn workspace_state(&self) -> config::WorkspaceState {
        let mut collapsed_areas: Vec<String> =
            self.sidebar.collapsed_areas.iter().cloned().collect();
        collapsed_areas.sort();
        config::WorkspaceState {
            collapsed_areas,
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
        }
    }

    /// Write what is due of the view state and the preferences. Never waits
    /// for another process that uses the files: the event loop calls this
    /// again until it is done.
    pub(crate) fn save_ui(&mut self) {
        if !self.saved_ui.is_due() {
            return;
        }
        let Some(dir) = self.data_dir.clone() else {
            self.saved_ui.done();
            return;
        };
        let held = match FileLock::of_data(&dir).hold_now() {
            Ok(Some(held)) => Ok(held),
            Ok(None) => return,
            Err(e) => Err(e),
        };
        let saved = held.and_then(|_held| {
            if !self.sync.store_is_ours() {
                return Ok(());
            }
            if self.saved_ui.workspace_due {
                let state = self.workspace_state();
                config::save_workspace(&dir, &self.saved_ui.workspace, &state)?;
                self.saved_ui.workspace = state;
            }
            if self.saved_ui.theme_due {
                let theme = self.current_theme.id.to_string();
                config::update_config(&dir, |cfg| cfg.theme_id = theme)?;
            }
            Ok(())
        });
        self.saved_ui.done();
        if let Err(e) = saved {
            log::warn!("Failed to save the view settings: {e:#}");
            self.tell(format!("View settings weren't saved: {e:#}"));
        }
    }

    /// Return areas sorted by their order field (`LexoRank`).
    pub(crate) fn sorted_areas(&self) -> Vec<Area> {
        let mut sorted: Vec<Area> = self.data.areas.clone();
        sorted.sort_by(crate::core::rank::compare_by_rank);
        sorted
    }

    /// Persist the active theme without rewriting unrelated config fields.
    pub(crate) fn save_config(&mut self) {
        self.saved_ui.theme_due = true;
        self.save_ui();
    }
}
