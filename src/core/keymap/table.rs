//! The binding table itself: every shortcut, grouped by help section, in
//! the order the help modal and the which-key panel list them.

use super::{Binding, Mod, Mode, Section, Trigger};

const NORMAL: &[Mode] = &[Mode::Normal];
const ANY: &[Mode] = &[Mode::Any];
const CAPTURE: &[Mode] = &[Mode::Capture];

/// Every binding the app documents. Grouped by section for readability; the
/// order within a section is the order it renders.
pub(crate) const BINDINGS: &[Binding] = &[
    // ── Navigation ────────────────────────────────────────────────────────
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("j / k"),
        desc: "Move down / up",
        section: Section::Unlisted,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("h / l"),
        desc: "Switch pane left / right",
        section: Section::Unlisted,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("< / >"),
        desc: "Move focused pane edge",
        section: Section::Navigation,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'g',
            key: "g",
        },
        desc: "Jump to first",
        section: Section::Unlisted,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'g',
            key: "x",
        },
        desc: "Open the link in notes",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'g',
            key: "t",
        },
        desc: "Go to the task's tag",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("G"),
        desc: "Jump to last",
        section: Section::Unlisted,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key(";{x}{x}"),
        desc: "Leap: 2-char jump",
        section: Section::Navigation,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("/"),
        desc: "Search",
        section: Section::Navigation,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("Tab"),
        desc: "Focus next pane",
        section: Section::Navigation,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("Enter"),
        desc: "Select / open",
        section: Section::Unlisted,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("Esc"),
        // In the Trash sidebar Esc returns to the view Trash was entered from.
        desc: "Cancel / back",
        section: Section::Navigation,
    },
    // ── Sidebar ───────────────────────────────────────────────────────────
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("1"),
        desc: "Lists view",
        section: Section::Sidebar,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("2"),
        desc: "Tags view",
        section: Section::Sidebar,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("3"),
        desc: "Review view",
        section: Section::Sidebar,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("4"),
        desc: "Forecast view",
        section: Section::Sidebar,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("5"),
        desc: "Collections view",
        section: Section::Sidebar,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("6"),
        desc: "Logbook view",
        section: Section::Sidebar,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("7"),
        desc: "Trash view",
        section: Section::Sidebar,
    },
    // ── GTD views ─────────────────────────────────────────────────────────
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("t"),
        desc: "Go to Today",
        section: Section::GtdViews,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("i"),
        desc: "Go to Inbox",
        section: Section::GtdViews,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("u"),
        desc: "Upcoming (Trash: restore)",
        section: Section::GtdViews,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("s"),
        desc: "Go to Someday",
        section: Section::GtdViews,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("w"),
        desc: "Go to Waiting For",
        section: Section::GtdViews,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("d"),
        desc: "Go to Delegated",
        section: Section::GtdViews,
    },
    // ── Plans (Today slot) ─────────────────────────────────────────────────
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("Enter"),
        desc: "Choose plan (Today row)",
        section: Section::Plans,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("p"),
        desc: "Add task to plan (Today: m t)",
        section: Section::Plans,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("P"),
        desc: "Go to the Today slot",
        section: Section::Plans,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'g',
            key: "p",
        },
        desc: "Swap Today ⇄ last plan",
        section: Section::Plans,
    },
    Binding {
        modes: &[Mode::PlanPicker],
        trigger: Trigger::Key("j / k"),
        desc: "Move",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::PlanPicker],
        trigger: Trigger::Key("Enter"),
        desc: "Choose (Create… opens form)",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::PlanPicker],
        trigger: Trigger::Key("Esc"),
        desc: "Close, write nothing",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::TagJump],
        trigger: Trigger::Key("j / k"),
        desc: "Move",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::TagJump],
        trigger: Trigger::Key("Enter"),
        desc: "Open the tag's view",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::TagJump],
        trigger: Trigger::Key("Esc"),
        desc: "Close, stay put",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::PlanCreate],
        trigger: Trigger::Key("Tab / S-Tab"),
        desc: "Next / previous field",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::PlanCreate],
        trigger: Trigger::Key("Space"),
        desc: "Toggle include due",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::PlanCreate],
        trigger: Trigger::Key("← / →"),
        desc: "Cycle glyph",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::PlanCreate],
        trigger: Trigger::Key("Enter"),
        desc: "Save plan (becomes active)",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::PlanCreate],
        trigger: Trigger::Key("Esc"),
        desc: "Discard",
        section: Section::Unlisted,
    },
    // ── History ───────────────────────────────────────────────────────────
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("["),
        desc: "Back (view history)",
        section: Section::History,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("]"),
        desc: "Forward (view history)",
        section: Section::History,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("S"),
        desc: "Show/hide left-Inbox",
        section: Section::History,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("X"),
        desc: "Empty left-Inbox / Trash",
        section: Section::History,
    },
    // ── Review mode ───────────────────────────────────────────────────────
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("R"),
        desc: "Mark project reviewed",
        section: Section::Unlisted,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("e"),
        desc: "Edit project / area (sidebar)",
        section: Section::Unlisted,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("e"),
        desc: "Edit tag: name, colour, parent (Tags view)",
        section: Section::Unlisted,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("Bksp"),
        desc: "Delete tag (Tags view; confirm, undoable)",
        section: Section::Unlisted,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("Space"),
        desc: "Complete / reopen project (sidebar, Logbook)",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::CompleteProject],
        trigger: Trigger::Key("c / t"),
        desc: "Complete all tasks / trash remaining",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::ProjectForm],
        trigger: Trigger::Key("Space"),
        desc: "Toggle flag (Flag field)",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::ProjectForm],
        trigger: Trigger::Key("Space"),
        desc: "Toggle Someday (Someday field; clears start)",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::ProjectForm],
        trigger: Trigger::Key("j / k"),
        desc: "Choose area (Area field)",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::TagForm],
        trigger: Trigger::Key("← / →"),
        desc: "Choose colour: none or a swatch (Colour field)",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::TagForm],
        trigger: Trigger::Key("j / k"),
        desc: "Choose parent (Parent field)",
        section: Section::Unlisted,
    },
    // ── Collections ───────────────────────────────────────────────────────
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("+"),
        desc: "New collection",
        section: Section::Collections,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("e"),
        desc: "Edit collection (sidebar)",
        section: Section::Unlisted,
    },
    // ── Tasks ─────────────────────────────────────────────────────────────
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("n"),
        desc: "Capture task (one line)",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("N"),
        desc: "New task (full form)",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Mod {
            modifier: Mod::Ctrl,
            key: "n",
        },
        desc: "Quick add (multi-line)",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("e"),
        desc: "Edit selection",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("x"),
        desc: "Mark / unmark (bulk edit)",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("V"),
        desc: "Mark a range (V ends)",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("Space"),
        desc: "Complete / reopen",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("f"),
        desc: "Toggle flag",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("M"),
        desc: "Move into area/project",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("J / K"),
        desc: "Reorder item up/down",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("L / H"),
        desc: "Nest under above / detach",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        // On an attachment row of the info pane.
        trigger: Trigger::Key("D"),
        desc: "Download the attachment",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("Bksp"),
        desc: "Trash / delete selection",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("Enter"),
        desc: "Info pane: open the attachment / Attach file… row · sidebar project: open its info",
        section: Section::Unlisted,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("Bksp"),
        desc: "Info pane: delete the attachment (confirm, not undoable)",
        section: Section::Unlisted,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("R"),
        desc: "Repeat… (Review: reviewed)",
        section: Section::Tasks,
    },
    Binding {
        modes: &[Mode::RepeatForm],
        trigger: Trigger::Key("Tab / S-Tab"),
        desc: "Next / previous field",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::RepeatForm],
        trigger: Trigger::Key("← / →"),
        desc: "Change the field's choice (mode, unit, weekday, ends…)",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::RepeatForm],
        trigger: Trigger::Key("Enter"),
        desc: "Save the repeat (nothing sent if unchanged; not undoable)",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::RepeatForm],
        trigger: Trigger::Mod {
            modifier: Mod::Ctrl,
            key: "x",
        },
        desc: "Stop repeating (asks first; keeps the instances)",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::RepeatForm],
        trigger: Trigger::Key("Esc"),
        desc: "Cancel",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::AttachPrompt],
        trigger: Trigger::Key("↑ / ↓"),
        desc: "Select in the folder list (also Ctrl+P / Ctrl+N)",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::AttachPrompt],
        trigger: Trigger::Key("Tab / Shift+Tab"),
        desc: "Complete to the selection; again to cycle the matches",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::AttachPrompt],
        trigger: Trigger::Key("→"),
        desc: "Open the selected folder",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::AttachPrompt],
        trigger: Trigger::Key("←"),
        desc: "Up one folder (also Bksp on an empty name)",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::AttachPrompt],
        trigger: Trigger::Key("Enter"),
        desc: "Upload the file (100 MiB max, not undoable), or save here; a folder opens",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::AttachPrompt],
        trigger: Trigger::Mod {
            modifier: Mod::Ctrl,
            key: "u",
        },
        desc: "Clear the path",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::AttachPrompt],
        trigger: Trigger::Key("Esc"),
        desc: "Cancel",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::AttachmentViewer],
        trigger: Trigger::Key("j / k"),
        desc: "Scroll down / up a line (also ↓ / ↑, mouse wheel)",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::AttachmentViewer],
        trigger: Trigger::Key("PgDn / PgUp"),
        desc: "Scroll a page (also Space)",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::AttachmentViewer],
        trigger: Trigger::Mod {
            modifier: Mod::Ctrl,
            key: "d",
        },
        desc: "Scroll half a page down",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::AttachmentViewer],
        trigger: Trigger::Mod {
            modifier: Mod::Ctrl,
            key: "u",
        },
        desc: "Scroll half a page up",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::AttachmentViewer],
        trigger: Trigger::Key("g / G"),
        desc: "Top / bottom (also Home / End)",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::AttachmentViewer],
        trigger: Trigger::Key("Esc / q"),
        desc: "Close the viewer",
        section: Section::Unlisted,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("u"),
        desc: "Restore (Trash view)",
        section: Section::Unlisted,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("X"),
        desc: "Empty Trash (Trash view)",
        section: Section::Unlisted,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Mod {
            modifier: Mod::Ctrl,
            key: "z",
        },
        desc: "Undo",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Mod {
            modifier: Mod::Ctrl,
            key: "y",
        },
        desc: "Redo",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Mod {
            modifier: Mod::Ctrl,
            key: "l",
        },
        desc: "Completed → Logbook",
        section: Section::Tasks,
    },
    Binding {
        modes: NORMAL,
        // Kept short: the help column truncates past ~30 characters.
        trigger: Trigger::Key("dates"),
        desc: "\"next tuesday\", \"in 3 days\"",
        section: Section::Tasks,
    },
    // ── Mark GTD (the `m` chord) ──────────────────────────────────────────
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'm',
            key: "t",
        },
        desc: "Mark today",
        section: Section::MarkGtd,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'm',
            key: "i",
        },
        desc: "Move to inbox",
        section: Section::MarkGtd,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'm',
            key: "s",
        },
        desc: "Mark someday/maybe",
        section: Section::MarkGtd,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'm',
            key: "w",
        },
        desc: "Mark waiting for",
        section: Section::MarkGtd,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'm',
            key: "d",
        },
        desc: "Mark delegated",
        section: Section::MarkGtd,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("*"),
        desc: "Mark today (direct)",
        section: Section::MarkGtd,
    },
    // ── Create (the `C` chord) ────────────────────────────────────────────
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'C',
            key: "A",
        },
        desc: "New Area",
        section: Section::Create,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'C',
            key: "P",
        },
        desc: "New Project",
        section: Section::Create,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'C',
            key: "H",
        },
        desc: "New Header above selection",
        section: Section::Create,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'C',
            key: "T",
        },
        desc: "New Tag (under selection)",
        section: Section::Create,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'C',
            key: "C",
        },
        desc: "Convert task ↔ project",
        section: Section::Create,
    },
    // ── Fold (the `z` chord) ──────────────────────────────────────────────
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'z',
            key: "a",
        },
        desc: "Toggle fold on Area",
        section: Section::Fold,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'z',
            key: "A",
        },
        desc: "Fold every Area / open them all",
        section: Section::Fold,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'z',
            key: "S",
        },
        desc: "Fold every subtask group / open them all",
        section: Section::Fold,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'z',
            key: "f",
        },
        desc: "Focus Area / clear focus",
        section: Section::Fold,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Chord {
            prefix: 'z',
            key: "r",
        },
        desc: "Show / hide repeats (Forecast)",
        section: Section::Fold,
    },
    // ── Filtering ─────────────────────────────────────────────────────────
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("a"),
        desc: "Actionable tasks",
        section: Section::Filtering,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("r"),
        desc: "Remaining tasks",
        section: Section::Filtering,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("o"),
        desc: "Other people",
        section: Section::Filtering,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("c"),
        desc: "Completed tasks",
        section: Section::Filtering,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("A"),
        desc: "Show all",
        section: Section::Filtering,
    },
    // ── Toggle filters ────────────────────────────────────────────────────
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("F"),
        desc: "Toggle flagged",
        section: Section::ToggleFilters,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("O"),
        desc: "Toggle overdue",
        section: Section::ToggleFilters,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("v"),
        desc: "Toggle status grouping",
        section: Section::ToggleFilters,
    },
    // ── Date picker ───────────────────────────────────────────────────────
    Binding {
        modes: &[Mode::DatePicker],
        trigger: Trigger::Key("h j k l"),
        desc: "Navigate days",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::DatePicker],
        trigger: Trigger::Key("H / L"),
        desc: "Prev / next month",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::DatePicker],
        trigger: Trigger::Key("Enter"),
        desc: "Select date",
        section: Section::Unlisted,
    },
    // ── Follow-up editor (task form) ──────────────────────────────────────
    Binding {
        modes: &[Mode::CreateTask],
        trigger: Trigger::Key("Enter"),
        desc: "Follow-up: open editor",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::FollowUpEditor],
        trigger: Trigger::Key("Tab / S-Tab"),
        desc: "Next / previous field",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::FollowUpEditor],
        trigger: Trigger::Key("Space"),
        desc: "Toggle switch",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::FollowUpEditor],
        trigger: Trigger::Key("← / →"),
        desc: "Cycle list",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::FollowUpEditor],
        trigger: Trigger::Key("Enter"),
        desc: "Confirm follow-up",
        section: Section::Unlisted,
    },
    Binding {
        modes: &[Mode::FollowUpEditor],
        trigger: Trigger::Key("Esc"),
        desc: "Discard changes",
        section: Section::Unlisted,
    },
    // ── Capture (single-line `n`) ─────────────────────────────────────────
    Binding {
        modes: CAPTURE,
        trigger: Trigger::Key("#"),
        desc: "Tag (matches or new)",
        section: Section::Capture,
    },
    Binding {
        modes: CAPTURE,
        trigger: Trigger::Key("@"),
        desc: "Project / area / GTD box",
        section: Section::Capture,
    },
    Binding {
        modes: CAPTURE,
        trigger: Trigger::Key("@@"),
        desc: "File to Inbox",
        section: Section::Capture,
    },
    Binding {
        modes: CAPTURE,
        trigger: Trigger::Key("("),
        desc: "Note, until `)`",
        section: Section::Capture,
    },
    Binding {
        modes: CAPTURE,
        trigger: Trigger::Key("d:"),
        desc: "Mark a lone date as defer",
        section: Section::Capture,
    },
    Binding {
        modes: CAPTURE,
        trigger: Trigger::Key("Tab"),
        desc: "Accept suggestion",
        section: Section::Capture,
    },
    Binding {
        modes: CAPTURE,
        trigger: Trigger::Key("Enter"),
        desc: "Create task",
        section: Section::Unlisted,
    },
    Binding {
        modes: CAPTURE,
        trigger: Trigger::Key("Esc"),
        desc: "Close suggestions, then cancel",
        section: Section::Unlisted,
    },
    // ── Editing (forms, notes) ────────────────────────────────────────────
    Binding {
        modes: &[
            Mode::CreateTask,
            Mode::CreateEntity,
            Mode::AreaForm,
            Mode::ProjectForm,
            Mode::TagForm,
            Mode::CollectionForm,
            Mode::EditingNotes,
        ],
        trigger: Trigger::Mod {
            modifier: Mod::Ctrl,
            key: "s",
        },
        desc: "Save",
        section: Section::Editing,
    },
    Binding {
        modes: &[Mode::CreateTask, Mode::EditingNotes],
        trigger: Trigger::Mod {
            modifier: Mod::Ctrl,
            key: "e",
        },
        desc: "Emoji picker",
        section: Section::Editing,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Mod {
            modifier: Mod::Alt,
            key: "3",
        },
        desc: "Tag picker (alias for #)",
        section: Section::Editing,
    },
    // ── Other ─────────────────────────────────────────────────────────────
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("T"),
        desc: "Theme picker",
        section: Section::Other,
    },
    Binding {
        modes: ANY,
        trigger: Trigger::Mod {
            modifier: Mod::Ctrl,
            key: "k",
        },
        desc: "Keyboard hints",
        section: Section::Other,
    },
    Binding {
        modes: ANY,
        trigger: Trigger::Mod {
            modifier: Mod::Ctrl,
            key: "r",
        },
        desc: "Force redraw",
        section: Section::Other,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("q"),
        desc: "Quit",
        section: Section::Other,
    },
    Binding {
        modes: NORMAL,
        trigger: Trigger::Key("?"),
        desc: "This help",
        section: Section::Other,
    },
];
