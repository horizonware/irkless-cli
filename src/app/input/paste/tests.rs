//! Bracketed paste through `App::handle_paste`, checked against the keyed
//! path where one exists (Quick Add lists, the attach picker).

use edtui::{EditorMode, EditorState, Index2, Lines};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};
use tempfile::TempDir;

use super::{normalise_paste, one_line};
use crate::app::forms::emoji_picker::EmojiPickerState;
use crate::app::forms::follow_up::FollowUpField;
use crate::app::repeat::form::RepeatField;
use crate::app::{
    App, AreaFormField, CollectionFormFocus, ConfirmDeleteState, CreateEntityField,
    CreateEntityState, DeferPromptState, DeleteTarget, InlineTagPickerState, InputMode,
    PendingMutation, PickerStage, ProjectFormField, QuickAddField, TagFormField, TaskFormField,
};
use crate::core::quick_add::parse_lines;
use crate::models::{Area, Project, Tag, Task};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        app.handle_key(key(KeyCode::Char(c)));
    }
}

/// An area, a project in it, a tag and one Inbox task, the task selected.
fn fixture() -> App {
    let area = Area {
        id: "a1".to_string(),
        name: "Home".to_string(),
        ..Area::default()
    };
    let project = Project {
        id: "p1".to_string(),
        name: "Garden".to_string(),
        area_id: Some("a1".to_string()),
        ..Project::default()
    };
    let tag = Tag {
        id: "g1".to_string(),
        name: "errand".to_string(),
        ..Tag::default()
    };
    let task = Task {
        id: "t1".to_string(),
        title: "task".to_string(),
        is_in_inbox: true,
        ..Task::default()
    };
    let mut app = App::new(vec![area], vec![project], vec![task], vec![tag], None);
    app.task_list.state.select(Some(0));
    app.selected_column = 1;
    app
}

fn tasks_json(app: &App) -> String {
    serde_json::to_string(&app.data.tasks).unwrap()
}

fn mode(app: &App) -> std::mem::Discriminant<InputMode> {
    std::mem::discriminant(&app.input_mode)
}

fn qa_lines(app: &App) -> Vec<String> {
    app.modals.quick_add.as_ref().unwrap().lines.clone()
}

/// Submit the open Quick Add (`Enter` on a fresh empty line) and parse what
/// it would create, as `(title, parent index)`.
fn submit_quick_add(app: &mut App) -> Vec<(String, Option<usize>)> {
    app.handle_key(key(KeyCode::End));
    app.handle_key(key(KeyCode::Enter));
    app.handle_key(key(KeyCode::Enter));
    match app.take_next_mutation() {
        Some(PendingMutation::QuickAdd(state)) => parse_lines(&state.lines)
            .into_iter()
            .map(|p| (p.title, p.parent))
            .collect(),
        _ => panic!("Quick Add was not submitted"),
    }
}

// -- normalisation --------------------------------------------------------

#[test]
fn line_endings_unify_and_control_chars_are_stripped() {
    assert_eq!(normalise_paste("a\r\nb\rc\nd"), "a\nb\nc\nd");
    assert_eq!(normalise_paste("\u{1b}[31mred\u{1b}[0m"), "[31mred[0m");
    assert_eq!(normalise_paste("tab\there\u{7}\u{0}\u{9b}"), "tab\there");
}

#[test]
fn single_line_inputs_join_the_non_blank_lines_with_a_space() {
    assert_eq!(one_line("a\nb\n\n c \n"), "a b  c ");
    assert_eq!(one_line("x\ty"), "x y");
    assert_eq!(one_line("   "), "   ", "a one-line paste is kept as is");
}

// -- Quick Add: the paste parses as the same list typed ---------------------

#[test]
fn a_pasted_list_parses_like_the_same_list_typed() {
    // Space-indented, typed key by key (Enter between lines).
    let mut typed = fixture();
    typed.handle_key(ctrl('n'));
    for (i, line) in ["Groceries", "  milk", "  eggs", "Call Sam"]
        .iter()
        .enumerate()
    {
        if i > 0 {
            typed.handle_key(key(KeyCode::Enter));
        }
        type_text(&mut typed, line);
    }
    let spaces = submit_quick_add(&mut typed);
    assert_eq!(spaces[1], ("milk".to_string(), Some(0)));
    assert_eq!(spaces[3], ("Call Sam".to_string(), None));

    // Tab-indented, typed: Tab at column 0 indents.
    let mut typed = fixture();
    typed.handle_key(ctrl('n'));
    for (i, (indent, title)) in [
        (false, "Groceries"),
        (true, "milk"),
        (true, "eggs"),
        (false, "Call Sam"),
    ]
    .iter()
    .enumerate()
    {
        if i > 0 {
            typed.handle_key(key(KeyCode::Enter));
        }
        if *indent {
            typed.handle_key(key(KeyCode::Tab));
        }
        type_text(&mut typed, title);
    }
    let tabs = submit_quick_add(&mut typed);
    assert_eq!(tabs, spaces);
    let keyed_lines = ["Groceries", "  milk", "  eggs", "Call Sam"];

    for pasted in [
        "Groceries\n  milk\n  eggs\nCall Sam",
        "Groceries\n\tmilk\n\teggs\nCall Sam",
        "Groceries\r\tmilk\r\teggs\rCall Sam",
        "Groceries\r\n  milk\r\n  eggs\r\nCall Sam",
    ] {
        let mut app = fixture();
        app.handle_key(ctrl('n'));
        app.handle_paste(pasted);
        assert_eq!(
            qa_lines(&app),
            keyed_lines,
            "{pasted:?}: tabs map to the keyed indent"
        );
        assert!(
            !app.has_pending_mutations(),
            "{pasted:?}: a paste never submits"
        );
        assert_eq!(submit_quick_add(&mut app), spaces, "{pasted:?}");
    }
}

#[test]
fn blank_pasted_lines_are_dropped_so_none_can_submit() {
    let mut app = fixture();
    app.handle_key(ctrl('n'));
    app.handle_paste("one\n\n  \ntwo\n\t\tdeep\tinside");
    assert!(matches!(app.input_mode, InputMode::QuickAdd));
    assert!(!app.has_pending_mutations());
    assert_eq!(qa_lines(&app), ["one", "two", "    deep inside"]);
}

#[test]
fn a_blank_line_in_the_paste_is_no_submit_trap() {
    // Up onto where the blank line was, then Enter: nothing submits and no
    // task is lost.
    for payload in ["Buy milk\n\nCall Bob", "\n\nBuy milk\nCall Bob"] {
        let mut app = fixture();
        app.handle_paste(payload);
        assert_eq!(qa_lines(&app), ["Buy milk", "Call Bob"], "{payload:?}");
        app.handle_key(key(KeyCode::Up));
        app.handle_key(key(KeyCode::Enter));
        assert!(matches!(app.input_mode, InputMode::QuickAdd), "{payload:?}");
        assert!(!app.has_pending_mutations(), "{payload:?}");
        let titles: Vec<String> = submit_quick_add(&mut app)
            .into_iter()
            .map(|(title, _)| title)
            .collect();
        assert_eq!(titles, ["Buy milk", "Call Bob"], "{payload:?}");
    }
}

#[test]
fn a_paste_mid_line_splits_it_around_the_text() {
    let mut app = fixture();
    app.handle_key(ctrl('n'));
    type_text(&mut app, "ac");
    app.handle_key(key(KeyCode::Left));
    app.handle_paste("b\nx\ty");
    // Past column 0 a tab is a space: `Tab` there would switch fields.
    assert_eq!(qa_lines(&app), ["ab", "x yc"]);
    let qa = app.modals.quick_add.as_ref().unwrap();
    assert_eq!((qa.cursor_line, qa.cursor_col), (1, 3));
}

#[test]
fn the_location_field_drops_a_paste_and_its_picker_filters_by_it() {
    let mut app = fixture();
    app.handle_key(ctrl('n'));
    app.modals.quick_add.as_mut().unwrap().active_field = QuickAddField::Location;
    app.handle_paste("Gar\n");
    let qa = app.modals.quick_add.as_ref().unwrap();
    assert_eq!(qa.lines, [""], "the location field takes no text");
    assert!(!qa.show_location_picker);

    app.handle_key(key(KeyCode::Enter)); // opens the picker
    app.handle_paste("gar\n");
    let qa = app.modals.quick_add.as_ref().unwrap();
    assert_eq!(qa.location_search, "gar");
    assert!(qa.show_location_picker, "Enter in the paste did not pick");
    assert_eq!(qa.location_filtered.len(), 1);
}

#[test]
fn multibyte_text_pasted_into_quick_add_edits_and_draws_safely() {
    let mut app = fixture();
    app.handle_paste("café ☕");
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    // The cursor sits on ☕, then on the space, then (Backspace) after "caf".
    for code in [KeyCode::Left, KeyCode::Left, KeyCode::Backspace] {
        app.handle_key(key(code));
        terminal.draw(|f| app.ui(f)).unwrap();
    }
    assert_eq!(qa_lines(&app), ["caf ☕"]);
    type_text(&mut app, "é");
    app.handle_key(key(KeyCode::Right));
    terminal.draw(|f| app.ui(f)).unwrap();
    app.handle_key(key(KeyCode::Backspace));
    assert_eq!(qa_lines(&app), ["café☕"]);
}

// -- Normal mode: open Quick Add, never run the text ------------------------

#[test]
fn a_normal_mode_paste_opens_quick_add_and_runs_nothing() {
    for payload in ["dd\nx\ny", "x", "D", "gg", "q", "\u{1b}[200~dd", " \tf"] {
        let mut app = fixture();
        let before = tasks_json(&app);
        app.handle_paste(payload);
        let expected = normalise_paste(payload);
        assert!(
            matches!(app.input_mode, InputMode::QuickAdd),
            "{payload:?} opens Quick Add"
        );
        let lines: Vec<String> = expected
            .split('\n')
            .map(|l| l.replace('\t', "  "))
            .collect();
        assert_eq!(qa_lines(&app), lines, "{payload:?} lands as text");
        let qa = app.modals.quick_add.as_ref().unwrap();
        assert_eq!(
            qa.cursor_line,
            lines.len() - 1,
            "{payload:?}: cursor on the last line"
        );
        assert_eq!(
            qa.cursor_col,
            lines.last().unwrap().len(),
            "{payload:?}: at its end"
        );
        assert!(
            !app.has_pending_mutations(),
            "{payload:?} queued a mutation"
        );
        assert!(!app.loop_flags.should_quit, "{payload:?} quit");
        assert_eq!(tasks_json(&app), before, "{payload:?} changed data");
        assert!(app.marks.is_empty(), "{payload:?} marked a row");
    }
}

#[test]
fn esc_after_a_normal_mode_paste_creates_nothing() {
    let mut app = fixture();
    let before = tasks_json(&app);
    app.handle_paste("dd\nx");
    app.handle_key(key(KeyCode::Esc));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(!app.has_pending_mutations());
    assert_eq!(tasks_json(&app), before);
}

#[test]
fn a_blank_normal_mode_paste_does_nothing() {
    for payload in ["", "   ", "\n\r\n", "\t", "\u{1b}"] {
        let mut app = fixture();
        app.handle_paste(payload);
        assert!(matches!(app.input_mode, InputMode::Normal), "{payload:?}");
        assert!(app.modals.quick_add.is_none(), "{payload:?}");
    }
}

#[test]
fn a_paste_in_the_trash_view_opens_nothing() {
    // `Ctrl+N` is inert in the read-mostly Trash view; so is a paste.
    let mut app = fixture();
    app.sidebar.view = crate::app::SidebarView::Trash;
    app.handle_paste("dd\nu");
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(app.modals.quick_add.is_none());
    assert!(!app.has_pending_mutations());
}

// -- layers ahead of the modes ------------------------------------------------

#[test]
fn an_armed_chord_is_disarmed_and_the_paste_dropped() {
    for (prefix, payload) in [('g', "g"), ('g', "x"), ('C', "A"), ('m', "d"), ('z', "a")] {
        let mut app = fixture();
        app.handle_key(key(KeyCode::Char(prefix)));
        assert!(app.chord.armed_prefix().is_some(), "{prefix} arms a chord");
        app.handle_paste(payload);
        assert_eq!(
            app.chord.armed_prefix(),
            None,
            "{prefix}{payload}: disarmed"
        );
        assert!(
            matches!(app.input_mode, InputMode::Normal),
            "{prefix}{payload}"
        );
        assert!(app.marks.is_empty() && !app.has_pending_mutations());
        assert_eq!(app.task_list.state.selected(), Some(0));
        // The chord is gone for good: the next key is a fresh key.
        app.handle_key(key(KeyCode::Char('A')));
        assert!(!matches!(app.input_mode, InputMode::CreateArea));
    }
}

#[test]
fn the_theme_picker_help_and_pinned_panel_swallow_a_paste() {
    let mut app = fixture();
    app.handle_key(key(KeyCode::Char('T')));
    assert!(app.theme_picker.visible);
    let (index, theme) = (app.theme_picker.index, app.current_theme.id);
    app.handle_paste("jjj\n");
    assert!(app.theme_picker.visible);
    assert_eq!(
        (app.theme_picker.index, app.current_theme.id),
        (index, theme)
    );

    let mut app = fixture();
    app.show_help = true;
    app.handle_paste("dd");
    assert!(!app.show_help, "a paste closes help as a key does");
    assert!(matches!(app.input_mode, InputMode::Normal));

    let mut app = fixture();
    app.handle_key(ctrl('k'));
    assert!(app.which_key.sticky);
    app.handle_paste("dd");
    assert!(!app.which_key.sticky);
    assert!(matches!(app.input_mode, InputMode::Normal));
}

// -- modes where chars are commands -----------------------------------------

#[test]
fn command_only_modes_drop_a_paste() {
    // Confirm-delete: `Enter` (or a `\r` in the paste) would delete.
    let mut app = fixture();
    app.modals.confirm_delete = Some(ConfirmDeleteState {
        target: DeleteTarget::Tag("g1".to_string()),
        selected: 0,
    });
    app.input_mode = InputMode::ConfirmDelete;
    app.handle_paste("y\r\n");
    assert!(matches!(app.input_mode, InputMode::ConfirmDelete));
    assert_eq!(app.modals.confirm_delete.as_ref().unwrap().selected, 0);
    assert!(!app.has_pending_mutations());

    let mut app = fixture();
    app.enter_leap_mode();
    app.handle_paste("ta");
    assert!(matches!(app.input_mode, InputMode::Leap));
    assert!(app.modals.leap.as_ref().unwrap().typed.is_empty());

    let mut app = fixture();
    app.modals.emoji_return_mode = Some(InputMode::Normal);
    app.modals.emoji_picker = Some(EmojiPickerState::new());
    app.input_mode = InputMode::EmojiPicker;
    app.handle_paste("smile\n");
    assert!(matches!(app.input_mode, InputMode::EmojiPicker));
    assert!(app.modals.emoji_picker.is_some());

    for m in [
        InputMode::Reorder,
        InputMode::CompleteParent,
        InputMode::CompleteProject,
        InputMode::PlanPicker,
        InputMode::TagJump,
    ] {
        let mut app = fixture();
        let before = tasks_json(&app);
        let expected = std::mem::discriminant(&m);
        app.input_mode = m;
        app.handle_paste("1\n2\nj\n");
        assert_eq!(mode(&app), expected);
        assert!(!app.has_pending_mutations());
        assert_eq!(tasks_json(&app), before);
    }
}

#[test]
fn task_form_toggles_pickers_and_calendar_drop_a_paste() {
    for field in [
        TaskFormField::Location,
        TaskFormField::Flagged,
        TaskFormField::Today,
    ] {
        let mut app = fixture();
        app.open_create_task_modal();
        app.modals.task_form.as_mut().unwrap().active_field = field;
        let toggles = |app: &App| {
            let form = app.modals.task_form.as_ref().unwrap();
            (form.is_flagged, form.is_today, form.show_location_picker)
        };
        let before = toggles(&app);
        app.handle_paste("j k\n");
        let form = app.modals.task_form.as_ref().unwrap();
        assert_eq!(form.active_field, field, "j/k in the paste did not move");
        assert_eq!(
            toggles(&app),
            before,
            "Space / Enter in the paste toggled nothing"
        );
        assert!(form.title.is_empty());
    }
    let mut app = fixture();
    app.open_create_task_modal();
    app.modals.task_form.as_mut().unwrap().show_calendar = true;
    app.handle_paste("2027-01-01\n");
    let form = app.modals.task_form.as_ref().unwrap();
    assert!(form.show_calendar && form.defer_until.is_empty() && form.due_by.is_empty());
}

// -- text inputs: the text lands at the cursor, nothing submits ---------------

/// Open an input, paste, read back the buffer the paste should land in.
struct Case {
    name: &'static str,
    open: fn(&mut App),
    read: fn(&App) -> String,
    expected: &'static str,
}

const PASTE: &str = "foo\nbar\tbaz\n";

fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "capture",
            open: |app| app.open_capture(),
            read: |app| app.modals.capture.as_ref().unwrap().line.clone(),
            expected: "foo bar baz",
        },
        Case {
            name: "search",
            open: |app| {
                app.input_mode = InputMode::Search;
                app.search.query = "<>".to_string();
                app.search.cursor = 1;
            },
            read: |app| app.search.query.clone(),
            expected: "<foo bar baz>",
        },
        Case {
            name: "task form title",
            open: |app| {
                app.open_create_task_modal();
                let form = app.modals.task_form.as_mut().unwrap();
                form.title = "<>".to_string();
                form.title_cursor = 1;
            },
            read: |app| app.modals.task_form.as_ref().unwrap().title.clone(),
            expected: "<foo bar baz>",
        },
        Case {
            name: "task form tags",
            open: |app| {
                app.open_create_task_modal();
                app.modals.task_form.as_mut().unwrap().active_field = TaskFormField::Tags;
            },
            read: |app| app.modals.task_form.as_ref().unwrap().tag_input.clone(),
            expected: "foo bar baz",
        },
        Case {
            name: "task form defer",
            open: |app| {
                app.open_create_task_modal();
                app.modals.task_form.as_mut().unwrap().active_field = TaskFormField::DeferUntil;
            },
            read: |app| app.modals.task_form.as_ref().unwrap().defer_until.clone(),
            expected: "foo bar baz",
        },
        Case {
            name: "task form notes",
            open: |app| {
                app.open_create_task_modal();
                app.modals.task_form.as_mut().unwrap().active_field = TaskFormField::Notes;
            },
            read: |app| editor_text(&app.modals.task_form.as_ref().unwrap().notes_state),
            expected: "foo\nbar\tbaz\n",
        },
        Case {
            name: "notes editor",
            open: |app| app.input_mode = InputMode::EditingNotes,
            read: |app| editor_text(&app.info.notes_state),
            expected: "foo\nbar\tbaz\n",
        },
        Case {
            name: "move picker",
            open: |app| app.open_move_modal(),
            read: |app| app.move_modal.search.clone(),
            expected: "foo bar baz",
        },
        Case {
            name: "create area",
            open: |app| {
                app.input_mode = InputMode::CreateArea;
                app.modals.create_entity = Some(CreateEntityState {
                    anchor: None,
                    name: String::new(),
                    name_cursor: 0,
                    active_field: CreateEntityField::Name,
                    options: vec![("__top__".to_string(), "Top".to_string())],
                    selected_option: 0,
                });
            },
            read: |app| app.modals.create_entity.as_ref().unwrap().name.clone(),
            expected: "foo bar baz",
        },
        Case {
            name: "area form name",
            open: |app| app.open_area_form("a1"),
            read: |app| app.modals.area_form.as_ref().unwrap().name.text.clone(),
            expected: "Homefoo bar baz",
        },
        Case {
            name: "project form name",
            open: |app| app.open_project_form("p1"),
            read: |app| app.modals.project_form.as_ref().unwrap().name.text.clone(),
            expected: "Gardenfoo bar baz",
        },
        Case {
            name: "tag form name",
            open: |app| app.open_tag_form("g1"),
            read: |app| app.modals.tag_form.as_ref().unwrap().name.text.clone(),
            expected: "errandfoo bar baz",
        },
        Case {
            name: "collection form name",
            open: |app| app.open_collection_create_form(),
            read: |app| app.modals.collection_form.as_ref().unwrap().name.clone(),
            expected: "foo bar baz",
        },
        Case {
            name: "defer prompt",
            open: |app| {
                app.modals.defer_prompt = Some(DeferPromptState {
                    task_id: "t1".to_string(),
                    input: String::new(),
                    error: Some("Enter a date".to_string()),
                });
                app.input_mode = InputMode::DeferPrompt;
            },
            read: |app| app.modals.defer_prompt.as_ref().unwrap().input.clone(),
            expected: "foo bar baz",
        },
        Case {
            name: "plan create",
            open: |app| {
                app.modals.plan_create = Some(crate::app::plans::PlanCreateState::default());
                app.input_mode = InputMode::PlanCreate;
            },
            read: |app| app.modals.plan_create.as_ref().unwrap().name.clone(),
            expected: "foo bar baz",
        },
        Case {
            name: "repeat text",
            open: |app| app.open_repeat_editor_for("t1", false),
            read: |app| app.repeat.form.as_ref().unwrap().text.clone(),
            expected: "foo bar baz",
        },
        Case {
            name: "inline tag picker",
            open: |app| {
                app.modals.inline_tag_picker = Some(InlineTagPickerState {
                    task_id: "t1".to_string(),
                    search: String::new(),
                    filtered_tags: app.data.tags.clone(),
                    selected_index: 0,
                    current_tags: Vec::new(),
                    opened_tags: Vec::new(),
                    bulk: None,
                });
                app.input_mode = InputMode::InlineTagPicker;
            },
            read: |app| {
                app.modals
                    .inline_tag_picker
                    .as_ref()
                    .unwrap()
                    .search
                    .clone()
            },
            expected: "foo bar baz",
        },
        Case {
            name: "task form location picker",
            open: |app| {
                app.open_create_task_modal();
                let form = app.modals.task_form.as_mut().unwrap();
                form.active_field = TaskFormField::Location;
                form.show_location_picker = true;
            },
            read: |app| {
                app.modals
                    .task_form
                    .as_ref()
                    .unwrap()
                    .location_search
                    .clone()
            },
            expected: "foo bar baz",
        },
        Case {
            name: "follow-up title",
            open: |app| {
                app.open_create_task_modal();
                let form = app.modals.task_form.as_mut().unwrap();
                let state = form.follow_up.as_mut().unwrap();
                state.open_editor();
                let editor = state.editor.as_mut().unwrap();
                editor.field = FollowUpField::Title;
                editor.cursor = editor.title.len();
            },
            read: |app| follow_up_editor(app).title.clone(),
            expected: "{title}foo bar baz",
        },
        Case {
            name: "area form notes",
            open: |app| {
                app.open_area_form("a1");
                app.modals.area_form.as_mut().unwrap().field = AreaFormField::Notes;
            },
            read: |app| editor_text(&app.modals.area_form.as_ref().unwrap().notes_state),
            expected: "foo\nbar\tbaz\n",
        },
        Case {
            name: "project form notes",
            open: |app| {
                app.open_project_form("p1");
                app.modals.project_form.as_mut().unwrap().field = ProjectFormField::Notes;
            },
            read: |app| editor_text(&app.modals.project_form.as_ref().unwrap().notes_state),
            expected: "foo\nbar\tbaz\n",
        },
        Case {
            name: "project form start",
            open: |app| {
                app.open_project_form("p1");
                app.modals.project_form.as_mut().unwrap().field = ProjectFormField::Start;
            },
            read: |app| app.modals.project_form.as_ref().unwrap().start.text.clone(),
            expected: "foo bar baz",
        },
        Case {
            name: "tag form hex",
            open: |app| {
                app.open_tag_form("g1");
                app.modals.tag_form.as_mut().unwrap().field = TagFormField::Hex;
            },
            read: |app| app.modals.tag_form.as_ref().unwrap().hex.text.clone(),
            expected: "foo bar baz",
        },
    ]
}

fn follow_up_editor(app: &App) -> &crate::app::forms::follow_up::FollowUpEditor {
    let form = app.modals.task_form.as_ref().unwrap();
    form.follow_up.as_ref().unwrap().editor.as_ref().unwrap()
}

fn editor_text(state: &EditorState) -> String {
    state.lines.flatten(&Some('\n')).iter().collect()
}

#[test]
fn every_text_input_takes_the_paste_without_submitting_or_leaving() {
    for case in cases() {
        let mut app = fixture();
        (case.open)(&mut app);
        let before = mode(&app);
        let data = tasks_json(&app);
        app.handle_paste(PASTE);
        assert_eq!(mode(&app), before, "{}: input mode changed", case.name);
        assert!(
            !app.has_pending_mutations(),
            "{}: queued a mutation",
            case.name
        );
        assert_eq!(tasks_json(&app), data, "{}: data changed", case.name);
        assert_eq!((case.read)(&app), case.expected, "{}", case.name);
    }
}

#[test]
fn the_post_edit_refresh_runs_on_the_pasted_text() {
    let mut app = fixture();
    app.open_move_modal();
    app.handle_paste("gard");
    assert_eq!(app.move_modal.filtered.len(), 1, "the move filter followed");

    let mut app = fixture();
    app.open_create_task_modal();
    app.modals.task_form.as_mut().unwrap().active_field = TaskFormField::Tags;
    app.handle_paste("err");
    let form = app.modals.task_form.as_ref().unwrap();
    assert_eq!(form.filtered_tags.len(), 1, "the tag filter followed");

    let mut app = fixture();
    app.modals.defer_prompt = Some(DeferPromptState {
        task_id: "t1".to_string(),
        input: String::new(),
        error: Some("Enter a date".to_string()),
    });
    app.input_mode = InputMode::DeferPrompt;
    app.handle_paste("tue");
    assert_eq!(app.modals.defer_prompt.as_ref().unwrap().error, None);

    let mut app = fixture();
    app.open_capture();
    app.handle_paste("Buy milk @Gard");
    let capture = app.modals.capture.as_ref().unwrap();
    assert!(
        capture.picker.is_some(),
        "the @ picker opened on the pasted token"
    );
}

#[test]
fn a_notes_editor_in_insert_mode_takes_the_paste_at_the_cursor() {
    let mut app = fixture();
    app.input_mode = InputMode::EditingNotes;
    let mut state = EditorState::new(Lines::from("ab"));
    state.mode = EditorMode::Insert;
    state.cursor = Index2::new(0, 1);
    app.info.notes_state = state;
    app.handle_paste("X\nY");
    assert_eq!(editor_text(&app.info.notes_state), "aX\nYb");
    assert!(matches!(app.input_mode, InputMode::EditingNotes));
    assert_eq!(app.info.notes_state.mode, EditorMode::Insert);
}

#[test]
fn the_repeat_editor_drops_a_paste_on_choice_fields_and_the_stop_confirm() {
    let mut app = fixture();
    app.open_repeat_editor_for("t1", false);
    app.repeat.form.as_mut().unwrap().confirm_stop = true;
    app.handle_paste("y\n");
    let form = app.repeat.form.as_ref().unwrap();
    assert!(form.confirm_stop, "the confirm is still up");
    assert!(form.text.is_empty());
    assert!(!app.has_pending_mutations());
}

// -- the attach picker ---------------------------------------------------------

/// The picker open on the task, prefilled with `dir` (as the last folder).
fn prompting(dir: &TempDir) -> App {
    let mut app = fixture();
    app.selected_column = 2;
    app.update_info_items();
    app.info.state.select(Some(0));
    app.attach.last_dir = Some(crate::app::attachments::browser::display_dir(
        dir.path(),
        dirs::home_dir().as_deref(),
    ));
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.input_mode, InputMode::AttachPrompt));
    assert!(app.attach.prompt.as_ref().unwrap().pristine);
    app
}

fn prompt_input(app: &App) -> String {
    app.attach.prompt.as_ref().unwrap().input.clone()
}

fn uploaded(app: &mut App) -> Option<std::path::PathBuf> {
    match app.take_next_mutation() {
        Some(PendingMutation::UploadAttachment(_, path)) => Some(path),
        _ => None,
    }
}

#[test]
fn a_pasted_path_replaces_the_prefill_as_typing_it_does() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("my taxi.pdf");
    std::fs::write(&file, b"pdf").unwrap();
    let quoted = format!("\"{}\"", file.display());
    let escaped = file.display().to_string().replace(' ', "\\ ");

    for path in [quoted, escaped] {
        let mut typed = prompting(&dir);
        type_text(&mut typed, &path);
        let mut pasted = prompting(&dir);
        pasted.handle_paste(&path);
        assert_eq!(prompt_input(&pasted), path, "the prefill is replaced");
        assert_eq!(
            prompt_input(&pasted),
            prompt_input(&typed),
            "same as typing"
        );
        assert!(
            !pasted.has_pending_mutations(),
            "pasting alone uploads nothing"
        );

        pasted.handle_key(key(KeyCode::Enter));
        assert_eq!(uploaded(&mut pasted), Some(file.clone()), "{path}");
    }
}

#[test]
fn a_pasted_name_appends_to_the_prefill_as_typing_it_does() {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("taxi.pdf"), b"pdf").unwrap();
    let mut typed = prompting(&dir);
    type_text(&mut typed, "taxi.pdf");
    let mut pasted = prompting(&dir);
    let prefill = prompt_input(&pasted);
    pasted.handle_paste("taxi.pdf\n");
    assert_eq!(prompt_input(&pasted), format!("{prefill}taxi.pdf"));
    assert_eq!(prompt_input(&pasted), prompt_input(&typed));
    assert!(matches!(pasted.input_mode, InputMode::AttachPrompt));
    assert!(!pasted.attach.prompt.as_ref().unwrap().pristine);

    // Once edited, a path appends like a typed `/` would.
    pasted.handle_paste("/x");
    assert_eq!(prompt_input(&pasted), format!("{prefill}taxi.pdf/x"));
}

// -- filtered buffers and sub-states where chars are commands -----------------

#[test]
fn filtered_buffers_take_only_what_typing_would() {
    // Follow-up "due in": digits only.
    let mut app = fixture();
    app.open_create_task_modal();
    let state = app
        .modals
        .task_form
        .as_mut()
        .unwrap()
        .follow_up
        .as_mut()
        .unwrap();
    state.open_editor();
    let editor = state.editor.as_mut().unwrap();
    editor.field = FollowUpField::DueIn;
    editor.due.clear();
    editor.cursor = 0;
    app.handle_paste("3 days\n1");
    assert_eq!(follow_up_editor(&app).due, "31");
    assert!(matches!(app.input_mode, InputMode::CreateTask));

    // Collection picker stages: digits, and `-` in dates.
    let digits = "20270102503";
    let date = "2027-01-02503";
    let stages: [(PickerStage, &str); 4] = [
        (
            PickerStage::ValueNumber {
                text: String::new(),
            },
            digits,
        ),
        (
            PickerStage::ValueRelative {
                amount: String::new(),
                unit_index: 0,
            },
            digits,
        ),
        (
            PickerStage::ValueDate {
                text: String::new(),
            },
            date,
        ),
        (
            PickerStage::ValueDateRange {
                from: String::new(),
                to: String::new(),
                editing_to: true,
            },
            date,
        ),
    ];
    for (stage, expected) in stages {
        let mut app = fixture();
        app.open_collection_create_form();
        let form = app.modals.collection_form.as_mut().unwrap();
        form.add_rule();
        form.picker.as_mut().unwrap().stage = stage;
        app.handle_paste("2027-01-02 or 50%? 3\n");
        let picker = app
            .modals
            .collection_form
            .as_ref()
            .unwrap()
            .picker
            .as_ref()
            .unwrap();
        let got = match &picker.stage {
            PickerStage::ValueNumber { text } | PickerStage::ValueDate { text } => text.clone(),
            PickerStage::ValueRelative { amount, .. } => amount.clone(),
            PickerStage::ValueDateRange { from, to, .. } => {
                assert!(from.is_empty(), "the range edits the side being edited");
                to.clone()
            }
            other => panic!("stage changed to {other:?}"),
        };
        assert_eq!(got, expected);
    }

    // Repeat "every": digits, capped like typing.
    let mut app = fixture();
    app.open_repeat_editor_for("t1", false);
    let form = app.repeat.form.as_mut().unwrap();
    form.field = RepeatField::Every;
    form.every_buf = "0".to_string();
    app.handle_paste("2x5");
    assert_eq!(app.repeat.form.as_ref().unwrap().every_buf, "25");
}

#[test]
fn sub_states_where_chars_are_commands_drop_a_paste() {
    // Collection form, focus on a rule: `d` would remove it.
    let mut app = fixture();
    app.open_collection_create_form();
    let form = app.modals.collection_form.as_mut().unwrap();
    form.add_rule();
    form.picker = None;
    form.focus = CollectionFormFocus::Rule(0);
    app.handle_paste("d\nd");
    let form = app.modals.collection_form.as_ref().unwrap();
    assert_eq!(form.rules.len(), 1);
    assert_eq!(form.focus, CollectionFormFocus::Rule(0));
    assert!(form.name.is_empty());

    // Collection picker, list stage: `j` / Space would move and toggle.
    let mut app = fixture();
    app.open_collection_create_form();
    app.modals.collection_form.as_mut().unwrap().add_rule();
    app.handle_paste("j j\n");
    let picker = app
        .modals
        .collection_form
        .as_ref()
        .unwrap()
        .picker
        .as_ref()
        .unwrap();
    assert!(
        matches!(picker.stage, PickerStage::Field { .. }),
        "Enter did not advance"
    );

    // Project form toggles and area list.
    for field in [
        ProjectFormField::Flagged,
        ProjectFormField::Someday,
        ProjectFormField::Area,
    ] {
        let mut app = fixture();
        app.open_project_form("p1");
        app.modals.project_form.as_mut().unwrap().field = field;
        let snap = |app: &App| {
            let f = app.modals.project_form.as_ref().unwrap();
            format!("{:?}{:?}{:?}{}", f.flagged, f.someday, f.field, f.name.text)
        };
        let before = snap(&app);
        app.handle_paste(" j k\n");
        assert_eq!(snap(&app), before, "{field:?}");
        assert!(matches!(app.input_mode, InputMode::ProjectForm));
    }

    // Tag form swatch and parent: h/l and j/k step them.
    for field in [TagFormField::Swatch, TagFormField::Parent] {
        let mut app = fixture();
        app.open_tag_form("g1");
        app.modals.tag_form.as_mut().unwrap().field = field;
        let snap = |app: &App| {
            let f = app.modals.tag_form.as_ref().unwrap();
            (f.hex.text.clone(), f.parent_index, f.name.text.clone())
        };
        let before = snap(&app);
        app.handle_paste("lljj\n");
        assert_eq!(snap(&app), before, "{field:?}");
    }

    // Create-area position list: j/k move it, Enter would save.
    let mut app = fixture();
    app.input_mode = InputMode::CreateArea;
    app.modals.create_entity = Some(CreateEntityState {
        anchor: None,
        name: "Work".to_string(),
        name_cursor: 4,
        active_field: CreateEntityField::Position,
        options: vec![
            ("__top__".to_string(), "Top".to_string()),
            ("a1".to_string(), "After Home".to_string()),
        ],
        selected_option: 0,
    });
    app.handle_paste("j\n");
    let form = app.modals.create_entity.as_ref().unwrap();
    assert_eq!((form.selected_option, form.name.as_str()), (0, "Work"));
    assert!(!app.has_pending_mutations());

    // Plan create, off the name: Space toggles "include due".
    let mut app = fixture();
    let state = crate::app::plans::PlanCreateState {
        field: crate::app::plans::PlanField::IncludeDue,
        ..Default::default()
    };
    let include_due = state.include_due;
    app.modals.plan_create = Some(state);
    app.input_mode = InputMode::PlanCreate;
    app.handle_paste(" x\n");
    let state = app.modals.plan_create.as_ref().unwrap();
    assert_eq!((state.include_due, state.name.as_str()), (include_due, ""));

    // Repeat choice fields: Space / `[` `]` change them.
    for field in [
        RepeatField::Mode,
        RepeatField::Weekdays,
        RepeatField::Monthly,
    ] {
        let mut app = fixture();
        app.open_repeat_editor_for("t1", false);
        app.repeat.form.as_mut().unwrap().field = field;
        let before = format!("{:?}", app.repeat.form.as_ref().unwrap());
        app.handle_paste(" [ ] 1\n");
        assert_eq!(format!("{:?}", app.repeat.form.as_ref().unwrap()), before);
    }
}

#[test]
fn a_trailing_line_break_never_leaves_quick_add_one_enter_from_submitting() {
    let mut app = fixture();
    app.handle_paste("a\nb\n");
    assert_eq!(qa_lines(&app), ["a", "b"]);
    app.handle_key(key(KeyCode::Enter));
    assert!(
        matches!(app.input_mode, InputMode::QuickAdd),
        "one Enter adds a line"
    );
    assert!(!app.has_pending_mutations());

    app.handle_paste("c\r\n");
    assert_eq!(qa_lines(&app), ["a", "b", "c"]);
}

#[test]
fn an_empty_paste_leaves_the_attach_prefill_pristine() {
    let dir = TempDir::new().unwrap();
    let mut app = prompting(&dir);
    let prefill = prompt_input(&app);
    app.handle_paste("\n");
    assert_eq!(prompt_input(&app), prefill);
    assert!(app.attach.prompt.as_ref().unwrap().pristine);

    // Leading whitespace on a dropped path does not stop it replacing.
    app.handle_paste("  /tmp/x");
    assert_eq!(prompt_input(&app), "/tmp/x");
}
