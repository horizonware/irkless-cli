//! What is open in this window, while another window or a pull changes the
//! data under it: it stays for the item it was opened for.

use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use serde_json::json;
use tempfile::TempDir;

use super::StoreHandler;
use super::dispatch::process_next_mutation;
use super::store_handler::handler_tests::harness;
use crate::app::{App, InfoItem, InputMode, PendingMutation, PlaceGuard, SidebarItem};
use crate::core::commands::TrashEntity;
use crate::core::gtd::{GtdStatus, apply_status};
use crate::models::{Area, Collection, Plan, Project, Tag, Task, TaskType};
use crate::runtime::event_loop::reconcile_server_data_update;
use crate::store::{Store, StoredEntity};

fn inbox(id: &str, order: &str, notes: &str) -> Task {
    Task {
        id: id.into(),
        title: id.to_uppercase(),
        order: Some(format!("0|{order}")),
        notes: Some(notes.into()),
        is_in_inbox: true,
        ..Task::default()
    }
}

struct Window {
    handler: StoreHandler,
    app: App,
    _dir: TempDir,
}

impl Window {
    /// The Inbox with ALPHA, BETA and GAMMA, the cursor on ALPHA.
    async fn open() -> Self {
        let (handler, _, dir, _) = harness();
        let app = App::new(vec![], vec![], vec![], vec![], Some(dir.path().into()));
        let mut window = Self {
            handler,
            app,
            _dir: dir,
        };
        window
            .elsewhere(|store| {
                store.remove_entity::<Task>("t1").unwrap();
                let rows = [("alpha", "b"), ("beta", "c"), ("gamma", "d")];
                let rows = rows.map(|(id, order)| inbox(id, order, &format!("notes of {id}")));
                store.merge_snapshot(rows.to_vec()).unwrap();
            })
            .await;
        window.reload().await;
        window.app.goto_gtd_view(&SidebarItem::Inbox);
        window.app.inbox_watch.show = false;
        window.app.selected_column = 1;
        window.app.task_list.state.select(Some(0));
        window.app.update_info_items();
        window.app.place_guard = PlaceGuard::default();
        window
    }

    async fn elsewhere(&mut self, change: impl FnOnce(&Store)) {
        change(&*self.handler.store.lock().await);
    }

    async fn reload(&mut self) {
        let _ = reconcile_server_data_update(&mut self.app, Some(&self.handler.store)).await;
        assert!(!self.app.reorder.server_reload_pending);
    }

    async fn moved_away(&mut self, id: &str) {
        self.elsewhere(|store| {
            let change = |task: &mut Task| apply_status(task, GtdStatus::Someday);
            store.update_entity::<Task>(id, change).unwrap().unwrap();
        })
        .await;
        self.reload().await;
    }

    async fn deleted<T: StoredEntity>(&mut self, id: &str) {
        self.elsewhere(|store| assert!(store.remove_entity::<T>(id).unwrap()))
            .await;
    }

    async fn add<T: StoredEntity>(&mut self, row: serde_json::Value) {
        let row: T = serde_json::from_value(row).unwrap();
        self.elsewhere(|store| assert!(store.add_entity(row).unwrap()))
            .await;
        self.reload().await;
    }

    fn press(&mut self, code: KeyCode) {
        self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn write(&mut self, text: &str) {
        text.chars().for_each(|c| self.press(KeyCode::Char(c)));
    }

    async fn save(&mut self) {
        let key = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
        self.app.handle_key(key);
        self.run().await;
    }

    async fn run(&mut self) {
        while process_next_mutation(&mut self.app, &self.handler).await {}
    }

    fn open_notes(&mut self) {
        self.app.selected_column = 2;
        self.app.update_info_items();
        assert_eq!(self.app.info.items[0], InfoItem::Notes);
        self.app.info.state.select(Some(0));
        self.press(KeyCode::Enter);
        assert!(matches!(self.app.input_mode, InputMode::EditingNotes));
        self.press(KeyCode::Char('i'));
    }

    async fn stored(&mut self, id: &str) -> Option<Task> {
        let store = self.handler.store.lock().await;
        let tasks = store.load_workspace().unwrap().tasks;
        tasks.into_iter().find(|t| t.id == id)
    }

    async fn notes(&mut self, id: &str) -> Option<String> {
        self.stored(id).await?.notes
    }

    fn said(&self) -> &str {
        self.app.undo.feedback.as_deref().unwrap_or_default()
    }
}

#[tokio::test]
async fn notes_are_saved_to_the_task_they_were_opened_for() {
    let mut window = Window::open().await;
    window.open_notes();
    window.write("my ");
    window.moved_away("alpha").await;
    window.save().await;

    let saved = window.notes("alpha").await.unwrap();
    assert_eq!(saved, "my notes of alpha");
    assert_eq!(window.notes("beta").await.unwrap(), "notes of beta");
    // A pull that puts a task above it.
    let mut window = Window::open().await;
    window.open_notes();
    window.write("my ");
    window
        .elsewhere(|store| assert!(store.add_entity(inbox("new", "a", "of new")).unwrap()))
        .await;
    window.reload().await;
    window.save().await;
    assert_eq!(window.notes("new").await.unwrap(), "of new");
    assert_eq!(window.notes("alpha").await.unwrap(), "my notes of alpha");
}

#[tokio::test]
async fn a_key_after_a_reload_acts_on_the_selected_task_or_on_none() {
    let mut window = Window::open().await;
    window.app.task_list.state.select(Some(1));
    window.moved_away("alpha").await;
    window.press(KeyCode::Char('f'));
    window.run().await;
    assert!(window.stored("beta").await.unwrap().is_flagged);

    window.moved_away("beta").await;
    window.press(KeyCode::Char('f'));
    window.run().await;
    assert!(!window.stored("gamma").await.unwrap().is_flagged);
    window.app.place_guard.expire();
    window.press(KeyCode::Char('f'));
    window.run().await;
    assert!(window.stored("gamma").await.unwrap().is_flagged);
}

#[tokio::test]
async fn notes_of_a_task_that_was_deleted_come_back_with_their_text() {
    for seen in [false, true] {
        let mut window = Window::open().await;
        window.open_notes();
        window.write("my ");
        window.deleted::<Task>("alpha").await;
        if seen {
            window.reload().await;
        }
        window.app.loop_flags.should_quit = true;
        window.save().await;

        assert!(matches!(window.app.input_mode, InputMode::EditingNotes));
        assert_eq!(window.app.info.notes_text(), "my notes of alpha");
        assert!(!window.app.loop_flags.should_quit, "the text would be lost");
        assert!(window.said().contains("deleted elsewhere"));
        assert!(window.stored("alpha").await.is_none());
        assert_eq!(window.notes("beta").await.unwrap(), "notes of beta");

        // Once more: still not lost. Esc drops it.
        window.save().await;
        assert_eq!(window.app.info.notes_text(), "my notes of alpha");
        window.press(KeyCode::Esc);
        window.press(KeyCode::Esc);
        assert!(matches!(window.app.input_mode, InputMode::Normal));
        window.app.show_form_given_back();
        assert!(matches!(window.app.input_mode, InputMode::Normal));
    }
}

#[tokio::test]
async fn a_form_does_not_come_back_over_another_one() {
    let mut window = Window::open().await;
    window.open_notes();
    window.write("my ");
    window.deleted::<Task>("alpha").await;
    let key = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
    window.app.handle_key(key);
    window.press(KeyCode::Char('/'));
    window.run().await;
    assert!(matches!(window.app.input_mode, InputMode::Search));
    window.press(KeyCode::Esc);
    window.app.show_form_given_back();
    assert_eq!(window.app.info.notes_text(), "my notes of alpha");
}

#[tokio::test]
async fn every_form_of_something_deleted_comes_back_with_its_text() {
    let mut window = Window::open().await;
    window.add::<Project>(json!({"id": "p", "name": "p"})).await;
    window.add::<Area>(json!({"id": "a", "name": "a"})).await;
    window.add::<Tag>(json!({"id": "t", "name": "t"})).await;
    let rules = json!({"rules": [{"field": "flagged", "operator": "equals", "value": true}]});
    window
        .add::<Collection>(json!({
            "id": "c", "name": "c", "matchLogic": "all", "filterRules": rules
        }))
        .await;

    window.press(KeyCode::Char('e'));
    window.write("X");
    window.deleted::<Task>("alpha").await;
    window.save().await;
    assert!(matches!(window.app.input_mode, InputMode::CreateTask));
    let title = &window.app.modals.task_form.as_ref().unwrap().title;
    assert!(title.contains('X'), "{title}");
    window.app.input_mode = InputMode::Normal;

    window.app.open_project_form("p");
    window.write("X");
    window.deleted::<Project>("p").await;
    window.save().await;
    assert!(matches!(window.app.input_mode, InputMode::ProjectForm));
    let form = window.app.modals.project_form.as_ref().unwrap();
    assert!(form.name.text.contains('X'));
    window.app.input_mode = InputMode::Normal;

    window.app.open_area_form("a");
    window.write("X");
    window.deleted::<Area>("a").await;
    window.save().await;
    assert!(matches!(window.app.input_mode, InputMode::AreaForm));
    let form = window.app.modals.area_form.as_ref().unwrap();
    assert!(form.name.text.contains('X'));
    window.app.input_mode = InputMode::Normal;

    window.app.open_tag_form("t");
    window.write("X");
    window.deleted::<Tag>("t").await;
    window.save().await;
    assert!(matches!(window.app.input_mode, InputMode::TagForm));
    let form = window.app.modals.tag_form.as_ref().unwrap();
    assert!(form.name.text.contains('X'));
    window.app.input_mode = InputMode::Normal;

    window.app.open_collection_edit_form("c");
    window.write("X");
    window.deleted::<Collection>("c").await;
    window.save().await;
    assert!(matches!(window.app.input_mode, InputMode::CollectionForm));
    let form = window.app.modals.collection_form.as_ref().unwrap();
    assert!(form.name.contains('X'));
    assert!(window.app.modals.sent_forms.is_empty(), "none left behind");
}

#[tokio::test]
async fn a_change_to_something_gone_says_that_nothing_was_done() {
    let mut window = Window::open().await;
    window.press(KeyCode::Char('f'));
    window.deleted::<Task>("alpha").await;
    window.reload().await;
    window.run().await;
    assert!(window.said().contains("Nothing done"), "{}", window.said());
}

/// Completed, logged and trashed rows and headers are items like any other.
#[tokio::test]
async fn nothing_that_is_there_is_taken_for_gone() {
    let mut window = Window::open().await;
    let row = |id: &str, change: fn(&mut Task)| {
        let mut task = inbox(id, "k", "");
        change(&mut task);
        task
    };
    let rows = vec![
        row("logged", |t| (t.is_completed, t.is_logged) = (true, true)),
        row("trashed", |t| t.is_trashed = true),
        row("header", |t| t.task_type = Some(TaskType::Header)),
        row("series", |t| t.is_template = true),
    ];
    window
        .elsewhere(|store| store.merge_delta(rows).unwrap())
        .await;
    let done = json!({"id": "done", "name": "done", "isCompleted": true, "isLogged": true});
    window.add::<Project>(done).await;
    let gone = json!({"id": "gone", "name": "gone", "isTrashed": true});
    window.add::<Project>(gone).await;
    for mutation in [
        PendingMutation::UncompleteLogbook("logged".into()),
        PendingMutation::ToggleFlag("series".into()),
        PendingMutation::DeleteHeader("header".into()),
        PendingMutation::PermanentDelete(TrashEntity::Task("trashed".into())),
        PendingMutation::ReopenProject("done".into()),
        PendingMutation::PermanentDelete(TrashEntity::Project("gone".into())),
    ] {
        let target = mutation.target().unwrap();
        assert!(window.app.is_known(target), "{target:?}");
        window.app.undo.feedback = None;
        window.app.enqueue_mutation(mutation);
        window.run().await;
        assert!(!window.said().contains("Nothing done"), "{}", window.said());
    }
}

#[tokio::test]
async fn notes_that_replace_ones_changed_elsewhere_can_be_undone_to_those() {
    for seen in [false, true] {
        let mut window = Window::open().await;
        window.open_notes();
        window.write("my ");
        window
            .elsewhere(|store| {
                let change = |task: &mut Task| task.notes = Some("theirs".into());
                store.update_entity::<Task>("alpha", change).unwrap();
            })
            .await;
        if seen {
            window.reload().await;
        }
        window.save().await;
        assert_eq!(window.notes("alpha").await.unwrap(), "my notes of alpha");
        assert!(window.said().contains("Ctrl+Z"), "{}", window.said());
        let undo = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
        window.app.handle_key(undo);
        window.run().await;
        assert_eq!(window.notes("alpha").await.unwrap(), "theirs");
    }
    // Nobody else changed them: nothing to tell.
    let mut window = Window::open().await;
    window.open_notes();
    window.write("my ");
    window.save().await;
    assert!(!window.said().contains("Ctrl+Z"), "{}", window.said());
}

#[tokio::test]
async fn a_form_of_a_task_in_the_trash_by_now_is_saved_there_and_says_so() {
    let mut window = Window::open().await;
    window.open_notes();
    window.write("my ");
    window
        .elsewhere(|store| {
            let change = |task: &mut Task| task.is_trashed = true;
            store.update_entity::<Task>("alpha", change).unwrap();
        })
        .await;
    window.reload().await;
    window.save().await;
    let saved = window.stored("alpha").await.unwrap();
    assert!(saved.is_trashed);
    assert_eq!(saved.notes.as_deref(), Some("my notes of alpha"));
    assert!(window.said().contains("Trash"), "{}", window.said());
}

#[tokio::test]
async fn the_move_picker_moves_the_task_it_was_opened_for() {
    let mut window = Window::open().await;
    window.add::<Area>(json!({"id": "a", "name": "Work"})).await;
    window.press(KeyCode::Char('M'));
    window.moved_away("alpha").await;
    window.write("work");
    window.press(KeyCode::Enter);
    window.run().await;
    let area = |task: Option<Task>| task.unwrap().area_id;
    assert_eq!(area(window.stored("alpha").await).as_deref(), Some("a"));
    assert!(area(window.stored("beta").await).is_none());
}

#[tokio::test]
async fn leap_goes_to_the_task_the_label_was_shown_on() {
    let mut window = Window::open().await;
    window
        .elsewhere(|store| {
            let rows = [("delta one", "e"), ("delta two", "f"), ("last", "g")];
            let rows = rows.map(|(id, order)| inbox(id, order, ""));
            store.merge_delta(rows.to_vec()).unwrap();
        })
        .await;
    window.reload().await;
    window.app.rects.tasks = ratatui::layout::Rect::new(0, 0, 80, 20);
    window.write(";lt");
    let leap = window.app.modals.leap.as_ref().unwrap();
    let labels: Vec<char> = leap.matches.iter().filter_map(|m| m.label).collect();
    window.moved_away("alpha").await;
    window.press(KeyCode::Char(labels[1]));
    let task = window.app.selected_task_row().unwrap();
    assert_eq!(task.id, "delta two");
}

#[tokio::test]
async fn marks_whose_tasks_all_left_act_on_no_other_task() {
    for key in ['f', '#', '*', ' '] {
        let mut window = Window::open().await;
        window.press(KeyCode::Char('x'));
        window.moved_away("alpha").await;
        window.press(KeyCode::Char(key));
        assert!(matches!(window.app.input_mode, InputMode::Normal), "{key}");
        assert!(!window.app.has_pending_mutations(), "{key}");
        assert!(window.said().contains("marked"), "{key}: {}", window.said());
    }
}

#[tokio::test]
async fn a_header_goes_above_the_task_it_was_opened_on_or_nowhere() {
    let mut window = Window::open().await;
    window.app.task_list.state.select(Some(1));
    window.write("CH");
    assert!(matches!(window.app.input_mode, InputMode::CreateHeader));
    window.write("Next");
    window.moved_away("alpha").await;
    window.press(KeyCode::Enter);
    window.run().await;
    let order = |title: &str| {
        let mut tasks = window.app.data.tasks.iter();
        tasks.find(|t| t.title == title).unwrap().order.clone()
    };
    assert!(order("ALPHA") < order("Next") && order("Next") < order("BETA"));

    window.app.place_guard.expire();
    window.app.task_list.state.select(Some(0));
    window.write("CH");
    window.write("Later");
    window.moved_away("beta").await;
    window.press(KeyCode::Enter);
    assert!(!window.app.has_pending_mutations());
    let form = window.app.modals.create_entity.as_ref().unwrap();
    assert_eq!(form.name, "Later");
    assert!(window.said().contains("left this list"));
}

fn plan(id: &str, sort: i64, active: bool) -> serde_json::Value {
    json!({"id": id, "name": id, "sortOrder": sort, "isActive": active})
}

async fn enable_plans(window: &mut Window) {
    window
        .elsewhere(|store| {
            let mut state = store.load_sync_state().unwrap();
            state.plans_enabled = true;
            store.save_sync_state(&state).unwrap();
        })
        .await;
}

#[tokio::test]
async fn the_plan_picker_keeps_its_rows() {
    let mut window = Window::open().await;
    enable_plans(&mut window).await;
    window.add::<Plan>(plan("b", 2, false)).await;
    window.add::<Plan>(plan("c", 3, false)).await;
    assert!(window.app.open_plan_picker());
    window.press(KeyCode::Down);
    // "b" is selected; a plan above it arrives.
    window.add::<Plan>(plan("a", 1, false)).await;
    window.press(KeyCode::Enter);
    window.run().await;
    assert_eq!(window.app.slot_plan().unwrap().id, "b");
}

#[tokio::test]
async fn a_new_task_joins_the_plan_that_showed_when_it_was_begun() {
    let mut window = Window::open().await;
    enable_plans(&mut window).await;
    window.add::<Plan>(plan("a", 1, true)).await;
    window.add::<Plan>(plan("b", 2, false)).await;
    window.app.goto_gtd_view(&SidebarItem::Today);
    assert_eq!(window.app.current_plan().unwrap().id, "a");
    window.press(KeyCode::Char('n'));
    window.write("Fresh");
    window
        .elsewhere(|store| {
            for (id, active) in [("a", false), ("b", true)] {
                let change = |plan: &mut Plan| plan.is_active = active;
                store.update_entity::<Plan>(id, change).unwrap();
            }
        })
        .await;
    window.reload().await;
    assert_eq!(window.app.current_plan().unwrap().id, "b");
    window.press(KeyCode::Enter);
    window.run().await;
    let members = |id: &str| {
        let plan = window.app.data.plans.iter().find(|p| p.id == id).unwrap();
        plan.task_ids.len()
    };
    assert_eq!((members("a"), members("b")), (1, 0));
}

#[tokio::test]
async fn the_attachment_under_the_cursor_stays_when_notes_appear_above_it() {
    let mut window = Window::open().await;
    let files = |notes: Option<&str>| {
        let mut task = inbox("alpha", "b", "");
        task.notes = notes.map(Into::into);
        task.attachments = ["one", "two"]
            .map(|id| {
                serde_json::from_value(json!({"id": id, "originalName": id, "fileName": id}))
                    .unwrap()
            })
            .to_vec();
        task
    };
    let first = files(None);
    window
        .elsewhere(|store| {
            let change = |task: &mut Task| task.clone_from(&first);
            store.update_entity::<Task>("alpha", change).unwrap();
        })
        .await;
    window.reload().await;
    window.app.selected_column = 2;
    window.app.update_info_items();
    window.app.info.state.select(Some(1));
    assert_eq!(window.app.info.items[1], InfoItem::Attachment(1));

    let noted = files(Some("now with notes"));
    window
        .elsewhere(|store| {
            let change = |task: &mut Task| task.clone_from(&noted);
            store.update_entity::<Task>("alpha", change).unwrap();
        })
        .await;
    window.reload().await;
    let at = window.app.info.state.selected().unwrap();
    assert_eq!(window.app.info.items[at], InfoItem::Attachment(1));
}

#[tokio::test]
async fn emptying_the_trash_asks_again_when_more_was_moved_there() {
    let mut window = Window::open().await;
    let trash = |id: &'static str| {
        move |store: &Store| {
            let change = |task: &mut Task| {
                task.is_trashed = true;
                task.trashed_at = Some(chrono::Utc::now().to_rfc3339());
            };
            store.update_entity::<Task>(id, change).unwrap();
        }
    };
    window.elsewhere(trash("alpha")).await;
    window.reload().await;
    window.press(KeyCode::Char('7'));
    window.press(KeyCode::Char('X'));
    assert!(matches!(window.app.input_mode, InputMode::ConfirmDelete));
    window.elsewhere(trash("beta")).await;
    window.reload().await;
    window.press(KeyCode::Char('d'));
    assert!(!window.app.has_pending_mutations());
    assert!(matches!(window.app.input_mode, InputMode::ConfirmDelete));
    assert!(
        window.said().contains("More was moved"),
        "{}",
        window.said()
    );
    window.press(KeyCode::Char('d'));
    assert!(window.app.has_pending_mutations());
}

#[tokio::test]
async fn a_chord_or_prompt_for_a_task_stays_with_it_when_the_list_moves() {
    let mut window = Window::open().await;
    window.app.task_list.state.select(Some(1));
    window.press(KeyCode::Char('m'));
    window.moved_away("alpha").await;
    window.press(KeyCode::Char('w'));
    window.run().await;
    assert!(window.stored("beta").await.unwrap().is_waiting_for);
    assert!(!window.stored("gamma").await.unwrap().is_waiting_for);
}

fn click(window: &mut Window, column: u16, row: u16) {
    window.app.rects.sidebar = Rect::new(0, 0, 30, 20);
    window.app.rects.tasks = Rect::new(30, 0, 60, 20);
    window.app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    });
}

#[tokio::test]
async fn a_click_on_a_circle_waits_when_another_task_took_its_place() {
    let mut window = Window::open().await;
    window.moved_away("alpha").await;
    click(&mut window, 32, 1);
    assert!(!window.app.has_pending_mutations());
    assert!(window.said().contains("Pause"), "{}", window.said());
    window.app.place_guard.expire();
    click(&mut window, 32, 1);
    window.run().await;
    assert!(window.stored("beta").await.unwrap().is_completed);

    // Gone to another list and back: this is the list they see.
    let mut window = Window::open().await;
    window.app.task_list.state.select(Some(2));
    window.moved_away("alpha").await;
    window.app.selected_column = 0;
    window.write("jk");
    click(&mut window, 32, 1);
    window.run().await;
    assert!(window.stored("beta").await.unwrap().is_completed);

    // The user's own change: nothing to wait for.
    let mut window = Window::open().await;
    window.write("ms");
    window.run().await;
    window.reload().await;
    click(&mut window, 32, 1);
    window.run().await;
    assert!(window.stored("beta").await.unwrap().is_completed);
}

#[tokio::test]
async fn mark_reviewed_waits_when_another_project_took_the_place() {
    let mut window = Window::open().await;
    for id in ["p", "q"] {
        let project = json!({"id": id, "name": id, "reviewInterval": 7});
        window.add::<Project>(project).await;
    }
    window.app.rects.review_button = Rect::new(100, 0, 10, 2);
    window.press(KeyCode::Char('3'));
    window.app.selected_column = 0;
    let shown = SidebarItem::ReviewProject("p".into());
    let mut items = window.app.sidebar.items.iter();
    window.app.sidebar.index = items.position(|item| *item == shown).unwrap();
    window.deleted::<Project>("p").await;
    window.reload().await;
    click(&mut window, 102, 0);
    assert!(!window.app.has_pending_mutations());
    window.app.place_guard.expire();
    click(&mut window, 102, 0);
    assert!(window.app.has_pending_mutations());
}

#[tokio::test]
async fn undo_and_redo_leave_the_cursor_on_its_task_and_hold_no_key_back() {
    let mut window = Window::open().await;
    window.write("ms");
    window.run().await;
    window.press(KeyCode::Char('j'));
    for key in ['z', 'y'] {
        let key = KeyEvent::new(KeyCode::Char(key), KeyModifiers::CONTROL);
        window.app.handle_key(key);
        window.run().await;
        assert_eq!(window.app.focused_task_id().as_deref(), Some("gamma"));
    }
    // A redo that takes the selected task away: the user's own doing.
    let mut window = Window::open().await;
    window.write("ms");
    window.run().await;
    for key in ['z', 'y'] {
        window.app.task_list.state.select(Some(0));
        let key = KeyEvent::new(KeyCode::Char(key), KeyModifiers::CONTROL);
        window.app.handle_key(key);
        window.run().await;
    }
    window.press(KeyCode::Char('f'));
    window.run().await;
    assert!(!window.stored("alpha").await.unwrap().is_flagged);
    assert!(window.app.data.tasks.iter().any(|t| t.is_flagged));
}

#[tokio::test]
async fn an_undo_does_not_end_the_wait_for_what_went_by_itself() {
    let mut window = Window::open().await;
    window.app.task_list.state.select(Some(1));
    window.write("f");
    window.run().await;
    window.moved_away("beta").await;
    let undo = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
    window.app.handle_key(undo);
    window.run().await;
    window.press(KeyCode::Char('f'));
    assert!(!window.app.has_pending_mutations());
}

#[tokio::test]
async fn a_change_that_had_to_wait_leaves_the_cursor_where_it_has_gone() {
    for keys in ["msj", "xms"] {
        let mut window = Window::open().await;
        window.write(keys);
        assert_eq!(window.app.focused_task_id().as_deref(), Some("beta"));
        window.run().await;
        assert_eq!(window.app.focused_task_id().as_deref(), Some("beta"));
        window.press(KeyCode::Char('f'));
        window.run().await;
    }
    // Still on it: the next task moves up.
    let mut window = Window::open().await;
    window.write("ms");
    window.run().await;
    assert_eq!(window.app.focused_task_id().as_deref(), Some("beta"));
}
