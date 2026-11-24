use super::*;
use crate::app::PendingMutation;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::CONTROL)
}

fn app_with_open_form() -> App {
    let mut app = App::new(vec![], vec![], vec![], vec![], None);
    app.open_create_task_modal();
    app
}

fn form_mut(app: &mut App) -> &mut TaskFormState {
    app.modals.task_form.as_mut().expect("task form opened")
}

fn iso_in(days: i64) -> String {
    (Local::now().date_naive() + Duration::days(days))
        .format("%Y-%m-%d")
        .to_string()
}

#[test]
fn the_completion_option_joins_the_tab_cycle_only_when_offered() {
    let mut app = app_with_open_form();
    form_mut(&mut app).follow_up = None;
    form_mut(&mut app).active_field = TaskFormField::Today;
    app.handle_create_task_key(key(KeyCode::Tab));
    assert!(
        form_mut(&mut app).active_field == TaskFormField::Title,
        "new task: skipped"
    );
    app.handle_create_task_key(KeyCode::BackTab.into());
    assert!(form_mut(&mut app).active_field == TaskFormField::Today);

    form_mut(&mut app).completion_independent = Some(false);
    app.handle_create_task_key(key(KeyCode::Tab));
    assert!(form_mut(&mut app).active_field == TaskFormField::Independent);
    app.handle_create_task_key(key(KeyCode::Char(' ')));
    assert_eq!(form_mut(&mut app).completion_independent, Some(true));
    app.handle_create_task_key(key(KeyCode::Enter));
    assert_eq!(form_mut(&mut app).completion_independent, Some(false));
    app.handle_create_task_key(key(KeyCode::Tab));
    assert!(form_mut(&mut app).active_field == TaskFormField::Title);
}

#[test]
fn saving_converts_natural_language_dates_to_real_dates() {
    let mut app = app_with_open_form();
    {
        let form = form_mut(&mut app);
        form.title = "Book the MOT".to_string();
        form.defer_until = "tomorrow".to_string();
        form.due_by = "in 3 days".to_string();
    }

    app.handle_create_task_key(ctrl(KeyCode::Char('s')));

    assert!(app.modals.task_form.is_none(), "form commits and closes");
    let Some(PendingMutation::CreateTask(form)) = app.take_next_mutation() else {
        panic!("a create-task mutation should be queued");
    };
    assert_eq!(form.defer_until, iso_in(1));
    assert_eq!(form.due_by, iso_in(3));
    assert_eq!(form.defer_cursor, form.defer_until.len());
    assert_eq!(form.due_cursor, form.due_by.len());
}

#[test]
fn iso_and_blank_dates_survive_the_save_untouched() {
    let mut app = app_with_open_form();
    {
        let form = form_mut(&mut app);
        form.defer_until = "2026-08-04".to_string();
        form.due_by = "   ".to_string();
    }

    app.handle_create_task_key(ctrl(KeyCode::Char('s')));

    let Some(PendingMutation::CreateTask(form)) = app.take_next_mutation() else {
        panic!("a create-task mutation should be queued");
    };
    assert_eq!(form.defer_until, "2026-08-04");
    assert_eq!(form.due_by, "", "whitespace-only means no date");
    assert_eq!(form.due_cursor, 0);
}

#[test]
fn an_unreadable_date_blocks_the_save_and_keeps_the_text() {
    let mut app = app_with_open_form();
    {
        let form = form_mut(&mut app);
        form.defer_until = "nxt tuesdya".to_string();
        form.due_by = "tomorrow".to_string();
    }

    app.handle_create_task_key(ctrl(KeyCode::Char('s')));

    let form = app
        .modals
        .task_form
        .as_ref()
        .expect("form stays open so the text can be fixed");
    assert_eq!(form.defer_until, "nxt tuesdya");
    assert_eq!(
        form.due_by, "tomorrow",
        "a refused save leaves the readable field as typed too"
    );
    assert!(
        app.take_next_mutation().is_none(),
        "nothing is committed while a date is unreadable"
    );
    let feedback = app.undo.feedback.expect("the status line names the field");
    assert!(feedback.contains("Defer Until"), "got: {feedback}");
    assert!(feedback.contains("nxt tuesdya"), "got: {feedback}");
    assert!(
        feedback.chars().count() <= 40,
        "the status bar is narrow; keep it short: {feedback}"
    );
}

#[test]
fn editing_an_existing_task_resolves_its_dates_too() {
    let mut app = app_with_open_form();
    {
        let form = form_mut(&mut app);
        form.editing_task_id = Some("t1".to_string());
        // Not "next week": since 5a3bf71 that is the next Monday, so a +7
        // expectation only held on Mondays.
        form.due_by = "tomorrow".to_string();
    }

    app.handle_create_task_key(ctrl(KeyCode::Char('s')));

    let Some(PendingMutation::EditTask(form)) = app.take_next_mutation() else {
        panic!("an edit-task mutation should be queued");
    };
    assert_eq!(form.due_by, iso_in(1));
}

#[test]
fn the_calendar_opens_on_the_date_the_field_currently_reads_as() {
    let mut app = app_with_open_form();
    {
        let form = form_mut(&mut app);
        form.active_field = TaskFormField::DueBy;
        form.due_by = "tomorrow".to_string();
    }

    app.handle_create_task_key(key(KeyCode::Enter));

    let form = app.modals.task_form.as_ref().expect("form remains open");
    assert!(form.show_calendar);
    assert_eq!(
        form.calendar_date,
        Local::now().date_naive() + Duration::days(1)
    );
}
