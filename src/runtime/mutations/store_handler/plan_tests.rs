//! Plan writes through the store handler (`cli-plans` D8): one undo entry
//! per write holding whole-plan snapshots; undo/redo re-dirty the plans so
//! sync pushes them; tasks are never written.

use super::handler_tests::harness;
use super::*;
use crate::core::plans;

fn plan(id: &str, sort: i64, active: bool) -> Plan {
    Plan {
        id: id.to_string(),
        name: id.to_string(),
        sort_order: sort,
        is_active: active,
        ..Plan::default()
    }
}

fn store_plans(h: &StoreHandler) -> Vec<Plan> {
    let mut plans = h.store.try_lock().unwrap().load_workspace().unwrap().plans;
    plans.sort_by(|a, b| a.id.cmp(&b.id));
    plans
}

fn dirty_plan_ids(h: &StoreHandler) -> Vec<String> {
    let mut ids: Vec<String> = h
        .store
        .try_lock()
        .unwrap()
        .get_needing_sync::<Plan>()
        .unwrap()
        .into_iter()
        .map(|w| w.entity.id)
        .collect();
    ids.sort();
    ids
}

/// Seed two synced plans (`a` active) in the store and the app.
fn seed(h: &StoreHandler, app: &mut App) {
    let seeded = vec![plan("a", 0, true), plan("b", 1, false)];
    h.store
        .try_lock()
        .unwrap()
        .merge_plans_snapshot(seeded.clone())
        .unwrap();
    app.set_plans(seeded, true);
}

fn write(label: &str, changes: ChangeSet, feedback: &str) -> app::PlanWrite {
    app::PlanWrite {
        label: label.to_string(),
        changes,
        feedback: Some(feedback.to_string()),
        record_undo: true,
        select: None,
    }
}

#[tokio::test]
async fn selecting_a_plan_is_one_undo_entry_over_both_plans() {
    let (h, mut app, _tmp, _rx) = harness();
    seed(&h, &mut app);

    let changes = plans::select(&app.data.plans, Some("b"));
    app.apply_outcome(
        h.handle_write_plans(
            &app.mutation_context(),
            write("Select plan", changes, "Showing b"),
        )
        .await,
    );

    let active = |ps: &[Plan]| plans::active_plan(ps).map(|p| p.id.clone());
    assert_eq!(active(&store_plans(&h)), Some("b".into()));
    assert_eq!(active(&app.data.plans), Some("b".into()));
    assert_eq!(dirty_plan_ids(&h), vec!["a", "b"]);
    assert_eq!(app.undo.feedback.as_deref(), Some("Showing b"));

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;

    assert_eq!(active(&store_plans(&h)), Some("a".into()));
    assert_eq!(active(&app.data.plans), Some("a".into()));
    // Both restored plans are pushed again, so the slot moves back everywhere.
    assert_eq!(dirty_plan_ids(&h), vec!["a", "b"]);

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Redo)
        .await;
    assert_eq!(active(&store_plans(&h)), Some("b".into()));
}

#[tokio::test]
async fn undoing_an_add_restores_the_members_and_never_writes_the_task() {
    let (h, mut app, _tmp, _rx) = harness();
    seed(&h, &mut app);
    let before_task = super::handler_tests::store_task(&h);

    let added = plans::add_task(&app.data.plans[0], "t1").unwrap();
    let changes = ChangeSet {
        updated_plans: vec![added],
        ..ChangeSet::default()
    };
    app.apply_outcome(
        h.handle_write_plans(
            &app.mutation_context(),
            write("Add to plan", changes, "Added task to a"),
        )
        .await,
    );
    assert_eq!(store_plans(&h)[0].task_ids, vec!["t1"]);

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;

    assert!(store_plans(&h)[0].task_ids.is_empty());
    assert!(app.data.plans.iter().all(|p| p.task_ids.is_empty()));
    let after_task = super::handler_tests::store_task(&h);
    assert_eq!(
        format!("{before_task:?}"),
        format!("{after_task:?}"),
        "the task row is untouched"
    );
    let store = h.store.try_lock().unwrap();
    assert!(store.get_needing_sync::<Task>().unwrap().is_empty());
}

#[tokio::test]
async fn undoing_a_create_removes_the_plan_and_gives_the_slot_back() {
    let (h, mut app, _tmp, _rx) = harness();
    seed(&h, &mut app);

    let changes = plans::create(
        &app.data.plans,
        "c".into(),
        "Weekend",
        "coffee",
        true,
        "now",
    );
    app.apply_outcome(
        h.handle_write_plans(
            &app.mutation_context(),
            write("Create plan", changes, "Created Weekend"),
        )
        .await,
    );
    assert_eq!(
        plans::active_plan(&store_plans(&h)).map(|p| p.name.clone()),
        Some("Weekend".into())
    );

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;

    let ids: Vec<String> = store_plans(&h).into_iter().map(|p| p.id).collect();
    assert_eq!(
        ids,
        vec!["a", "b"],
        "a never-pushed create is simply dropped"
    );
    assert_eq!(
        plans::active_plan(&store_plans(&h)).map(|p| p.id.clone()),
        Some("a".into())
    );
}

#[tokio::test]
async fn an_empty_write_only_reports() {
    let (h, mut app, _tmp, _rx) = harness();
    seed(&h, &mut app);
    app.apply_outcome(
        h.handle_write_plans(
            &app.mutation_context(),
            write("Add to plan", ChangeSet::default(), "t1 is already in a"),
        )
        .await,
    );
    assert_eq!(app.undo.feedback.as_deref(), Some("t1 is already in a"));
    assert!(dirty_plan_ids(&h).is_empty());
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert_eq!(app.undo.feedback.as_deref(), Some("Nothing to undo"));
}

// -- Capture into a plan (D9) ----------------------------------------------

/// The harness app, showing plan `a` (members: none) in the Today slot, with
/// project Roof holding task `r1` as a member project.
fn in_plan_view(h: &StoreHandler, app: &mut App) {
    let mut a = plan("a", 0, true);
    a.project_ids = vec!["roof".into()];
    h.store
        .try_lock()
        .unwrap()
        .merge_plans_snapshot(vec![a.clone()])
        .unwrap();
    app.data.projects = vec![Project {
        id: "roof".into(),
        name: "Roof".into(),
        ..Project::default()
    }];
    app.data.tasks.push(Task {
        id: "r1".into(),
        title: "r1".into(),
        project_id: Some("roof".into()),
        order: Some("0|m".into()),
        ..Task::default()
    });
    app.set_plans(vec![a], true);
    app.sidebar.view = app::SidebarView::Lists;
    app.rebuild_sidebar();
    app.sidebar.index = app
        .sidebar
        .items
        .iter()
        .position(|i| matches!(i, app::SidebarItem::Plan(_)))
        .unwrap();
}

fn capture_form(app: &mut App, title: &str) -> app::TaskFormState {
    app.open_create_task_modal();
    let mut form = app.modals.task_form.take().unwrap();
    form.title = title.to_string();
    form
}

#[tokio::test]
async fn a_capture_in_the_plan_view_is_an_inbox_member_and_one_undo_step() {
    let (h, mut app, _tmp, _rx) = harness();
    in_plan_view(&h, &mut app);
    app.selected_column = 0;

    let form = capture_form(&mut app, "Buy milk");
    app.apply_outcome(
        h.handle_create_task(
            &app.mutation_context(),
            crate::runtime::mutations::task_from_form(&app, &form),
        )
        .await,
    );

    let milk = app
        .data
        .tasks
        .iter()
        .find(|t| t.title == "Buy milk")
        .cloned()
        .unwrap();
    assert!(milk.is_in_inbox && milk.project_id.is_none() && milk.area_id.is_none());
    assert_eq!(store_plans(&h)[0].task_ids, vec![milk.id.clone()]);
    assert_eq!(app.data.plans[0].task_ids, vec![milk.id.clone()]);

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert!(store_plans(&h)[0].task_ids.is_empty());
    assert!(!app.data.tasks.iter().any(|t| t.id == milk.id));
}

#[tokio::test]
async fn a_capture_inside_a_member_project_group_files_into_the_project() {
    let (h, mut app, _tmp, _rx) = harness();
    in_plan_view(&h, &mut app);
    app.selected_column = 1;
    let row = app
        .get_grouped_tasks()
        .iter()
        .position(|d| matches!(d, app::DisplayItem::Task(t) if t.id == "r1"))
        .unwrap();
    app.task_list.state.select(Some(row));

    let form = capture_form(&mut app, "Fix gutter");
    app.apply_outcome(
        h.handle_create_task(
            &app.mutation_context(),
            crate::runtime::mutations::task_from_form(&app, &form),
        )
        .await,
    );

    let gutter = app
        .data
        .tasks
        .iter()
        .find(|t| t.title == "Fix gutter")
        .cloned()
        .unwrap();
    assert_eq!(gutter.project_id.as_deref(), Some("roof"));
    assert!(gutter.is_anytime && !gutter.is_in_inbox);
    assert_eq!(store_plans(&h)[0].task_ids, vec![gutter.id]);
}

#[tokio::test]
async fn quick_add_in_the_plan_view_joins_the_plan_in_the_same_undo_entry() {
    let (h, mut app, _tmp, _rx) = harness();
    in_plan_view(&h, &mut app);
    let state = app::QuickAddState {
        lines: vec!["one".into(), "two".into()],
        cursor_line: 0,
        cursor_col: 0,
        location: app.get_current_create_location(),
        active_field: app::QuickAddField::Text,
        show_location_picker: false,
        location_search: String::new(),
        location_filtered: vec![],
        location_selected: 0,
    };
    app.apply_outcome(
        h.handle_quick_add(
            &app.mutation_context(),
            crate::runtime::mutations::QuickAddRequest::place(&app, state),
        )
        .await,
    );
    assert_eq!(store_plans(&h)[0].task_ids.len(), 2);
    assert_eq!(dirty_plan_ids(&h), vec!["a"]);

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert!(store_plans(&h)[0].task_ids.is_empty());
}

#[tokio::test]
async fn quick_add_keeps_the_tasks_when_the_plan_write_fails() {
    let (h, mut app, tmp, mut rx) = harness();
    in_plan_view(&h, &mut app);
    let plans_file = tmp.path().join("plans.json");
    std::fs::remove_file(&plans_file).unwrap();
    std::fs::create_dir(&plans_file).unwrap();
    let mut state = quick_add_lines(&["one", "two"]);
    state.location = app.get_current_create_location();

    app.apply_outcome(
        h.handle_quick_add(
            &app.mutation_context(),
            crate::runtime::mutations::QuickAddRequest::place(&app, state),
        )
        .await,
    );

    let tasks_only = crate::core::workspace::WorkspaceKinds {
        plans: false,
        ..crate::core::workspace::WorkspaceKinds::ALL
    };
    let stored = h
        .store
        .lock()
        .await
        .load_workspace_kinds(tasks_only)
        .unwrap()
        .tasks;
    let titles: Vec<String> = stored.into_iter().map(|t| t.title).collect();
    assert!(titles.contains(&"one".into()) && titles.contains(&"two".into()));
    assert!(
        app.data.tasks.iter().any(|t| t.title == "two"),
        "cache agrees"
    );
    assert!(
        app.data.plans[0].task_ids.is_empty(),
        "plan cache untouched"
    );
    let vk = app.current_view_key();
    let entry = app.undo.history.peek_undo(&vk).expect("undo entry");
    assert_eq!(entry.ops.len(), 2, "two creates, no plan op");
    assert!(matches!(
        rx.try_recv(),
        Ok(sync::SyncCommand::EntityChanged)
    ));
    let msg = app.undo.feedback.as_deref().unwrap_or_default();
    assert!(
        msg.starts_with("Added 2 tasks, but couldn't add them to this plan"),
        "{msg}"
    );
}

#[tokio::test]
async fn a_capture_outside_a_plan_view_leaves_plans_alone() {
    let (h, mut app, _tmp, _rx) = harness();
    in_plan_view(&h, &mut app);
    app.sidebar.index = 0; // Inbox
    let form = capture_form(&mut app, "Elsewhere");
    app.apply_outcome(
        h.handle_create_task(
            &app.mutation_context(),
            crate::runtime::mutations::task_from_form(&app, &form),
        )
        .await,
    );
    assert!(store_plans(&h)[0].task_ids.is_empty());
}

fn quick_add_lines(lines: &[&str]) -> app::QuickAddState {
    app::QuickAddState {
        lines: lines.iter().map(|l| (*l).to_string()).collect(),
        cursor_line: 0,
        cursor_col: 0,
        location: None,
        active_field: app::QuickAddField::Text,
        show_location_picker: false,
        location_search: String::new(),
        location_filtered: vec![],
        location_selected: 0,
    }
}

/// Lists view, plans seeded in store and app, `a` remembered as the last
/// plan and Today in the slot; the cursor on the Today row.
fn on_today_with_a_remembered(h: &StoreHandler, app: &mut App, stored_a: Plan) {
    let seeded = vec![stored_a, plan("b", 1, false)];
    h.store
        .try_lock()
        .unwrap()
        .merge_plans_snapshot(seeded)
        .unwrap();
    app.sidebar.view = crate::app::SidebarView::Lists;
    app.set_plans(vec![plan("a", 0, false), plan("b", 1, false)], true);
    app.sidebar.last_slot_plan = Some("a".into());
    app.goto_gtd_view(&crate::app::SidebarItem::Today);
}

async fn run_next(app: &mut App, h: &StoreHandler) {
    assert!(crate::runtime::mutations::dispatch::process_next_mutation(app, h).await);
}

/// The `g p` swap records no undo entry (web: no undo for the swap). Were
/// it recorded, Ctrl-Z on Today would replay the first swap's older plan
/// snapshot, dropping a member added since, everywhere.
#[tokio::test]
async fn swaps_record_no_undo_so_undo_never_replays_a_stale_plan() {
    let (h, mut app, _tmp, _rx) = harness();
    on_today_with_a_remembered(&h, &mut app, plan("a", 0, false));
    let active = |h: &StoreHandler| plans::active_plan(&store_plans(h)).map(|p| p.id.clone());

    app.toggle_today_slot(); // Today → a
    run_next(&mut app, &h).await;
    assert_eq!(active(&h), Some("a".into()));

    // Inbox: `p` puts t1 in a.
    app.goto_gtd_view(&crate::app::SidebarItem::Inbox);
    let i = app
        .get_grouped_tasks()
        .iter()
        .position(|d| matches!(d, crate::app::DisplayItem::Task(t) if t.id == "t1"))
        .expect("t1 in the Inbox");
    app.task_list.state.select(Some(i));
    app.add_selected_task_to_slot();
    run_next(&mut app, &h).await;
    assert_eq!(store_plans(&h)[0].task_ids, vec!["t1"]);

    app.toggle_today_slot(); // a → Today, onto the Today row
    run_next(&mut app, &h).await;
    assert_eq!(active(&h), None);
    assert_eq!(app.current_view_key(), "list:today");
    assert!(
        app.undo.history.peek_undo("list:today").is_none(),
        "no swap is on Today's undo stack"
    );

    // Ctrl-Z undoes the add (the last undoable act), never a swap.
    let undo = crate::undo::Direction::Undo;
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, undo).await;
    assert!(store_plans(&h)[0].task_ids.is_empty());
    // (The add's whole-plan replay also restores `a`'s `isActive` from
    // before the add: the replay invariant, out of this change's scope.)
    let redo = crate::undo::Direction::Redo;
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, redo).await;
    assert_eq!(
        store_plans(&h)[0].task_ids,
        vec!["t1"],
        "the member is back"
    );
}

/// The swap flips only `isActive` on the STORE's plans: a member a pull
/// merged after App last loaded must survive (App's copy lacks it).
#[tokio::test]
async fn the_swap_keeps_a_member_only_the_store_has() {
    let (h, mut app, _tmp, _rx) = harness();
    let mut stored_a = plan("a", 0, false);
    stored_a.task_ids = vec!["t1".into()];
    on_today_with_a_remembered(&h, &mut app, stored_a);

    app.toggle_today_slot();
    run_next(&mut app, &h).await;

    let a = &store_plans(&h)[0];
    assert!(a.is_active);
    assert_eq!(a.task_ids, vec!["t1"], "the store's member survives");
    let shown = app.data.plans.iter().find(|p| p.id == "a").unwrap();
    assert_eq!(shown.task_ids, vec!["t1"], "App adopts the stored plan");
}
