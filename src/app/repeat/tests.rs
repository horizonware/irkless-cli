//! Repeat editor: pure form logic and key paths through `handle_key`.

use chrono::NaiveDate;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::form::{Existing, Outcome, RepeatFormState};
use crate::app::{App, DisplayItem, InputMode, PendingMutation};
use crate::core::recurrence::{Anchor, End, Frequency, Mode, MonthlyPattern};
use crate::models::{RecurrenceRule, Task};

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

/// Tuesday.
fn today() -> NaiveDate {
    d(2026, 10, 13)
}

fn rule(rrule: &str) -> RecurrenceRule {
    RecurrenceRule {
        repeat_mode: crate::models::RepeatMode::Schedule,
        rrule_string: rrule.into(),
        timezone: Some("Europe/London".into()),
        ..RecurrenceRule::default()
    }
}

fn blank() -> RepeatFormState {
    RepeatFormState::new(
        "t1".into(),
        "t1".into(),
        "Water plants".into(),
        None,
        "UTC".into(),
        today(),
    )
}

fn editing(rrule: &str) -> RepeatFormState {
    RepeatFormState::new(
        "tpl".into(),
        "i1".into(),
        "Water plants".into(),
        Some(&rule(rrule)),
        "UTC".into(),
        today(),
    )
}

fn type_text(form: &mut RepeatFormState, text: &str) {
    for c in text.chars() {
        form.type_char(c, today());
    }
}

// -- form ---------------------------------------------------------------

#[test]
fn a_new_untouched_form_refuses_to_save_and_names_why() {
    assert!(matches!(blank().outcome(today()), Outcome::Invalid(_)));
}

#[test]
fn typing_words_live_fills_the_fields_and_the_preview() {
    let mut form = blank();
    type_text(&mut form, "every 2 weeks on mon and thu");
    assert_eq!(form.cfg.frequency, Frequency::Weekly);
    assert_eq!(form.cfg.interval, 2);
    assert_eq!(form.cfg.weekdays, vec![1, 4]);
    assert_eq!(form.every_buf, "2");
    assert_eq!(
        form.summary_line(today()).as_deref(),
        Some("Every 2 weeks on Mon, Thu")
    );
    assert!(form.preview_line(today()).unwrap().starts_with("Next: "));
    assert!(matches!(form.outcome(today()), Outcome::Save(c) if c.weekdays == vec![1, 4]));
}

#[test]
fn unparsed_words_show_a_hint_and_save_nothing() {
    let mut form = blank();
    type_text(&mut form, "whenever I feel like it");
    assert!(form.hint.is_some());
    assert!(form.summary_line(today()).is_none());
    assert!(matches!(form.outcome(today()), Outcome::Invalid(_)));
}

#[test]
fn words_keep_the_show_on_and_early_fields() {
    let mut form = blank();
    form.cfg.anchor = Anchor::Start;
    form.cfg.offset_days = 2;
    type_text(&mut form, "daily");
    assert_eq!(form.cfg.anchor, Anchor::Start);
    assert_eq!(form.cfg.offset_days, 2);
}

#[test]
fn an_unchanged_parsed_rule_sends_nothing() {
    let mut form = editing("FREQ=WEEKLY;BYDAY=MO,TH");
    assert_eq!(form.outcome(today()), Outcome::Unchanged);
    // Touch then restore: still equal to the stored rule.
    form.cfg.offset_days = 1;
    form.touched = true;
    assert!(matches!(form.outcome(today()), Outcome::Save(_)));
    form.cfg.offset_days = 0;
    assert_eq!(form.outcome(today()), Outcome::Unchanged);
}

#[test]
fn editing_reuses_the_templates_timezone_and_a_new_rule_the_fallback() {
    assert_eq!(editing("FREQ=DAILY").timezone, "Europe/London");
    assert_eq!(blank().timezone, "UTC");
}

#[test]
fn a_custom_rule_is_shown_raw_and_only_a_replacement_is_sent() {
    let mut form = editing("FREQ=HOURLY;INTERVAL=5");
    assert_eq!(
        form.existing,
        Existing::Custom("FREQ=HOURLY;INTERVAL=5".into())
    );
    assert!(form.repeats(), "stop is offered");
    assert_eq!(form.outcome(today()), Outcome::Unchanged, "never re-sent");
    type_text(&mut form, "weekly");
    assert!(matches!(form.outcome(today()), Outcome::Save(c) if c.frequency == Frequency::Weekly));
}

#[test]
fn structured_edits_build_the_config() {
    let mut form = editing("FREQ=WEEKLY;BYDAY=MO,TH");
    // Weekdays field: toggle Thursday off (cursor on Mo, move to Th).
    form.field = crate::app::repeat::RepeatField::Weekdays;
    for _ in 0..3 {
        form.nudge(1, today());
    }
    form.type_char(' ', today());
    assert_eq!(form.cfg.weekdays, vec![1]);
    // Ends after 3 times.
    form.field = crate::app::repeat::RepeatField::Ends;
    form.nudge(1, today());
    form.backspace(today());
    form.type_char('3', today());
    assert_eq!(form.cfg.end, End::AfterCount(3));
    assert!(matches!(form.outcome(today()), Outcome::Save(c)
        if c.weekdays == vec![1] && c.end == End::AfterCount(3)));
}

#[test]
fn switching_to_after_completion_keeps_the_number_in_days() {
    let mut form = blank();
    type_text(&mut form, "daily");
    form.field = crate::app::repeat::RepeatField::Mode;
    form.nudge(1, today());
    assert_eq!(form.cfg.mode, Mode::AfterCompletion { interval_days: 1 });
    form.field = crate::app::repeat::RepeatField::Every;
    form.backspace(today());
    form.type_char('3', today());
    assert_eq!(form.cfg.mode, Mode::AfterCompletion { interval_days: 3 });
}

#[test]
fn switching_to_monthly_seeds_the_day_and_weekly_the_weekday() {
    let mut form = blank();
    form.type_char('x', today()); // free text focus; unparsed, irrelevant
    form.text.clear();
    form.hint = None;
    form.field = crate::app::repeat::RepeatField::Every;
    form.nudge(1, today()); // daily -> weekly
    assert_eq!(form.cfg.weekdays, vec![2], "today is Tuesday");
    form.nudge(1, today()); // -> monthly
    assert_eq!(form.cfg.monthly, MonthlyPattern::DayOfMonth(13));
}

#[test]
fn a_bad_number_or_end_date_is_an_error_not_a_send() {
    let mut form = blank();
    type_text(&mut form, "daily");
    form.field = crate::app::repeat::RepeatField::Every;
    form.backspace(today());
    assert!(
        matches!(form.outcome(today()), Outcome::Invalid(_)),
        "0 interval"
    );
    form.type_char('2', today());
    form.field = crate::app::repeat::RepeatField::Ends;
    form.nudge(-1, today()); // never -> on date
    for _ in 0..12 {
        form.backspace(today());
    }
    type_text(&mut form, "blah");
    assert!(matches!(form.outcome(today()), Outcome::Invalid(_)));
}

#[test]
fn every_and_count_take_at_most_three_digits() {
    let mut form = blank();
    type_text(&mut form, "daily");
    form.field = crate::app::repeat::RepeatField::Every;
    form.backspace(today());
    for c in "1500".chars() {
        form.type_char(c, today());
    }
    assert_eq!(form.every_buf, "150");
    assert_eq!(form.cfg.interval, 150);
    form.field = crate::app::repeat::RepeatField::Ends;
    form.nudge(1, today()); // never -> after N times
    form.backspace(today());
    for c in "5000".chars() {
        form.type_char(c, today());
    }
    assert_eq!(form.cfg.end, End::AfterCount(500));
    assert!(matches!(form.outcome(today()), Outcome::Save(_)));
}

// -- key paths -----------------------------------------------------------

fn key(code: KeyCode) -> KeyEvent {
    let mods = match code {
        KeyCode::Char(c) if c.is_ascii_uppercase() => KeyModifiers::SHIFT,
        _ => KeyModifiers::NONE,
    };
    KeyEvent::new(code, mods)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn task(id: &str) -> Task {
    Task {
        id: id.to_string(),
        title: id.to_string(),
        order: Some("0|a".to_string()),
        is_in_inbox: true,
        ..Task::default()
    }
}

fn template() -> Task {
    serde_json::from_value(serde_json::json!({
        "id": "tpl", "title": "Water plants", "isTemplate": true,
        "recurrence": {"repeatMode": "schedule", "rruleString": "FREQ=WEEKLY;BYDAY=MO,TH",
                       "timezone": "Europe/London"}
    }))
    .unwrap()
}

fn app_with(tasks: Vec<Task>) -> App {
    let mut app = App::new(vec![], vec![], tasks, vec![], None);
    app.selected_column = 1;
    focus(&mut app, "t1");
    app
}

fn focus(app: &mut App, id: &str) {
    if let Some(idx) = app
        .get_grouped_tasks()
        .iter()
        .position(|i| matches!(i, DisplayItem::Task(t) if t.id == id))
    {
        app.task_list.state.select(Some(idx));
    }
}

fn type_keys(app: &mut App, text: &str) {
    for c in text.chars() {
        app.handle_key(key(KeyCode::Char(c)));
    }
}

#[test]
fn a_template_row_never_shows_in_a_task_list() {
    // The server's template keeps ordinary list flags; only its instances
    // are tasks the user sees (web parity).
    let mut tpl = template();
    tpl.is_in_inbox = true;
    let app = App::new(vec![], vec![], vec![task("t1"), tpl], vec![], None);
    let ids: Vec<String> = app
        .get_grouped_tasks()
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Task(t) => Some(t.id.clone()),
            _ => None,
        })
        .collect();
    assert!(ids.contains(&"t1".to_string()));
    assert!(!ids.contains(&"tpl".to_string()));
}

#[test]
fn shift_r_in_the_review_view_keeps_marking_the_project_reviewed() {
    let mut app = app_with(vec![task("t1")]);
    app.sidebar.view = crate::app::SidebarView::Review;
    app.handle_key(key(KeyCode::Char('R')));
    assert!(!matches!(app.input_mode, InputMode::RepeatForm));
}

#[test]
fn shift_r_on_a_task_row_opens_the_editor() {
    let mut app = app_with(vec![task("t1")]);
    app.handle_key(key(KeyCode::Char('R')));
    assert!(matches!(app.input_mode, InputMode::RepeatForm));
    assert_eq!(app.repeat.form.as_ref().unwrap().target_id, "t1");
}

#[test]
fn r_is_refused_on_a_subtask_without_opening_anything() {
    let mut kid = task("t1");
    kid.parent_id = Some("p".into());
    kid.is_in_inbox = false;
    let mut app = app_with(vec![task("p"), kid]);
    focus(&mut app, "t1");
    app.handle_key(key(KeyCode::Char('R')));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert_eq!(app.undo.feedback.as_deref(), Some("Subtasks can't repeat"));
}

#[test]
fn enter_with_words_queues_a_set_recurrence_and_blocks_completion_meanwhile() {
    let mut app = app_with(vec![task("t1")]);
    app.handle_key(key(KeyCode::Char('R')));
    type_keys(&mut app, "every 2 weeks on mon and thu");
    app.handle_key(key(KeyCode::Enter));

    assert!(matches!(app.input_mode, InputMode::Normal));
    let Some(PendingMutation::SetRecurrence(write)) = app.take_next_mutation() else {
        panic!("a SetRecurrence");
    };
    assert_eq!(write.target_id, "t1");
    assert_eq!(write.config.weekdays, vec![1, 4]);
    assert_eq!(write.config.interval, 2);

    // In flight: Space does not queue a completion.
    assert!(app.repeat_busy("t1"));
    app.handle_key(key(KeyCode::Char(' ')));
    assert!(app.take_next_mutation().is_none());
    assert_eq!(app.undo.feedback.as_deref(), Some(super::BUSY_TEXT));

    app.repeat.finish(&["t1"]);
    app.handle_key(key(KeyCode::Char(' ')));
    assert!(matches!(
        app.take_next_mutation(),
        Some(PendingMutation::ToggleCompletion(id)) if id == "t1"
    ));
}

#[test]
fn enter_on_an_untouched_form_or_unparsed_words_queues_nothing() {
    let mut app = app_with(vec![task("t1")]);
    app.handle_key(key(KeyCode::Char('R')));
    app.handle_key(key(KeyCode::Enter));
    assert!(
        matches!(app.input_mode, InputMode::RepeatForm),
        "stays open"
    );
    type_keys(&mut app, "whenever");
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.input_mode, InputMode::RepeatForm));
    assert!(app.take_next_mutation().is_none());
    app.handle_key(key(KeyCode::Esc));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(app.take_next_mutation().is_none());
}

#[test]
fn r_on_an_instance_edits_the_templates_rule() {
    let mut instance = task("t1");
    instance.template_id = Some("tpl".into());
    let mut app = app_with(vec![template(), instance]);
    focus(&mut app, "t1");
    app.handle_key(key(KeyCode::Char('R')));

    let form = app.repeat.form.as_ref().expect("editor open");
    assert_eq!(form.target_id, "tpl");
    assert_eq!(form.focus_id, "t1");
    assert_eq!(form.timezone, "Europe/London");
    assert!(form.repeats());

    // Unchanged Enter closes without a send.
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(app.take_next_mutation().is_none());
    assert_eq!(app.undo.feedback.as_deref(), Some("Repeat unchanged"));
}

#[test]
fn r_on_an_instance_with_an_uncached_template_asks_for_a_fetch() {
    let mut instance = task("t1");
    instance.template_id = Some("tpl".into());
    let mut app = app_with(vec![instance]);
    app.handle_key(key(KeyCode::Char('R')));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(matches!(
        app.take_next_mutation(),
        Some(PendingMutation::FetchTemplateOf(id)) if id == "t1"
    ));
}

#[test]
fn stop_repeating_needs_a_confirm_and_only_when_it_repeats() {
    let mut app = app_with(vec![task("t1")]);
    app.handle_key(key(KeyCode::Char('R')));
    app.handle_key(ctrl('x'));
    assert!(
        !app.repeat.form.as_ref().unwrap().confirm_stop,
        "nothing to stop"
    );
    app.handle_key(key(KeyCode::Esc));

    let mut instance = task("t1");
    instance.template_id = Some("tpl".into());
    let mut app = app_with(vec![template(), instance]);
    focus(&mut app, "t1");
    app.handle_key(key(KeyCode::Char('R')));
    app.handle_key(ctrl('x'));
    assert!(app.repeat.form.as_ref().unwrap().confirm_stop);
    // Any other key backs out.
    app.handle_key(key(KeyCode::Char('n')));
    assert!(!app.repeat.form.as_ref().unwrap().confirm_stop);
    assert!(app.take_next_mutation().is_none());
    // Confirm.
    app.handle_key(ctrl('x'));
    app.handle_key(key(KeyCode::Char('y')));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(matches!(
        app.take_next_mutation(),
        Some(PendingMutation::StopRecurrence(t, f)) if t == "tpl" && f == "t1"
    ));
    assert!(app.repeat_busy("t1") && app.repeat_busy("tpl"));
}

#[test]
fn the_dangling_c_chord_does_not_swallow_r_in_normal_mode() {
    // `C` armed, then `R` (not a chord key): the guard clears the chord and
    // `R` still opens the editor.
    let mut app = app_with(vec![task("t1")]);
    app.handle_key(key(KeyCode::Char('C')));
    app.handle_key(key(KeyCode::Char('R')));
    assert!(!app.chord.c);
    assert!(matches!(app.input_mode, InputMode::RepeatForm));
}

#[test]
fn cache_helpers_replace_the_template_and_detach_instances_on_stop() {
    let mut instance = task("t1");
    instance.template_id = Some("tpl".into());
    let mut app = app_with(vec![instance]);
    app.cache_template(template());
    assert!(app.data.tasks.iter().any(|t| t.id == "tpl"));
    assert_eq!(
        app.repeat_summary_of(
            &app.data
                .tasks
                .iter()
                .find(|t| t.id == "t1")
                .unwrap()
                .clone()
        )
        .as_deref(),
        Some("Every week on Mon, Thu")
    );
    app.cache_series_stopped("tpl");
    assert!(!app.data.tasks.iter().any(|t| t.id == "tpl"));
    assert!(app.data.tasks.iter().all(|t| t.template_id.is_none()));
}

// -- task form Repeat row ---------------------------------------------------

fn open_edit_form(app: &mut App) {
    app.handle_key(key(KeyCode::Char('e')));
    assert!(matches!(app.input_mode, InputMode::CreateTask));
}

fn tab_to_repeat(app: &mut App) {
    use crate::app::TaskFormField;
    for _ in 0..12 {
        if app.modals.task_form.as_ref().unwrap().active_field == TaskFormField::Repeat {
            return;
        }
        app.handle_key(key(KeyCode::Tab));
    }
    panic!("the Repeat row is reachable by Tab");
}

#[test]
fn the_edit_form_has_a_repeat_row_that_opens_the_editor_and_returns_to_the_form() {
    let mut app = app_with(vec![task("t1")]);
    open_edit_form(&mut app);
    tab_to_repeat(&mut app);
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.input_mode, InputMode::RepeatForm));
    assert!(app.repeat.form.as_ref().unwrap().return_to_form);

    // Esc goes back to the form, which is still there.
    app.handle_key(key(KeyCode::Esc));
    assert!(matches!(app.input_mode, InputMode::CreateTask));
    assert!(app.modals.task_form.is_some());

    // Words + Enter queue the write and return to the form too.
    app.handle_key(key(KeyCode::Enter));
    type_keys(&mut app, "weekly on fri");
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.input_mode, InputMode::CreateTask));
    assert!(matches!(
        app.take_next_mutation(),
        Some(PendingMutation::SetRecurrence(w)) if w.config.weekdays == vec![5]
    ));
    // Tab from Repeat wraps to the title.
    app.handle_key(key(KeyCode::Tab));
    assert_eq!(
        app.modals.task_form.as_ref().unwrap().active_field,
        crate::app::TaskFormField::Title
    );
}

#[test]
fn the_new_task_form_and_subtask_forms_have_no_repeat_row() {
    let mut app = app_with(vec![task("t1")]);
    app.handle_key(key(KeyCode::Char('N')));
    assert!(matches!(app.input_mode, InputMode::CreateTask));
    assert!(!app.modals.task_form.as_ref().unwrap().repeat_row.offered);

    let mut kid = task("t1");
    kid.parent_id = Some("p".into());
    kid.is_in_inbox = false;
    let mut app = app_with(vec![task("p"), kid]);
    focus(&mut app, "t1");
    open_edit_form(&mut app);
    assert!(!app.modals.task_form.as_ref().unwrap().repeat_row.offered);
}
