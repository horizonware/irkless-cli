//! The keybinding registry: one pure-data table describing every keyboard
//! shortcut the TUI offers.
//!
//! Before this module existed, bindings lived only in `match key.code` arms and
//! were re-described, by hand, in the help modal's hardcoded column lists. The
//! two drifted (the `z a` fold chord was never documented; `Ctrl+R`, `Ctrl+L`
//! and `Alt+3` were missing). Everything that *displays* a binding — the help
//! modal and the which-key hint panel — now renders from this table instead.
//!
//! Deliberately free of Ratatui, `App`, and I/O: it is data plus lookups, so it
//! unit-tests on its own and any future client can consume it.

mod table;

pub(crate) use table::BINDINGS;

/// The input mode a binding is live in.
///
/// Mirrors `app::InputMode`, collapsed where several variants share one key
/// handler (`CreateArea`/`CreateProject`/`CreateHeader` → [`Mode::CreateEntity`])
/// and extended with the sub-pickers that intercept keys inside a mode
/// ([`Mode::DatePicker`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    /// Live in every mode (the global handlers that run before mode dispatch).
    Any,
    Normal,
    EditingNotes,
    Search,
    CreateTask,
    /// Single-line task capture (`n`).
    Capture,
    MoveTask,
    EmojiPicker,
    QuickAdd,
    InlineTagPicker,
    Reorder,
    CreateEntity,
    /// The area edit form.
    AreaForm,
    /// The project edit form.
    ProjectForm,
    /// The tag create / edit form.
    TagForm,
    CollectionForm,
    Leap,
    ConfirmDelete,
    /// The parent completion choice (complete all / move out / trash open).
    CompleteParent,
    /// The project completion choice (complete all / trash remaining).
    CompleteProject,
    /// The defer prompt of a move into the Upcoming status group.
    DeferPrompt,
    /// The path prompt of *Attach file…*.
    AttachPrompt,
    /// The Repeat editor.
    RepeatForm,
    /// The read-only text viewer of an attachment.
    AttachmentViewer,
    /// The Today-slot picker.
    PlanPicker,
    /// The create-plan popover.
    PlanCreate,
    /// The `g t` picker of the focused task's tags.
    TagJump,
    /// The calendar sub-picker inside the create/edit-task form.
    DatePicker,
    /// The Follow-up editor sub-modal inside the create/edit-task form.
    FollowUpEditor,
}

/// The modifier keys the app actually binds against.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mod {
    Ctrl,
    Alt,
}

impl Mod {
    /// Display prefix, e.g. `Ctrl` in `Ctrl+N`.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Ctrl => "Ctrl",
            Self::Alt => "Alt",
        }
    }
}

/// How a binding is invoked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Trigger {
    /// A single key, or a display-only group of related keys (`"j / k"`).
    Key(&'static str),
    /// A vim-style two-key chord: `prefix` then `key`.
    Chord { prefix: char, key: &'static str },
    /// A modifier held with a key.
    Mod { modifier: Mod, key: &'static str },
}

impl Trigger {
    /// The string shown to the user: `"m t"`, `"Ctrl+N"`, `"j / k"`.
    pub(crate) fn label(self) -> String {
        match self {
            Self::Key(k) => k.to_string(),
            Self::Chord { prefix, key } => format!("{prefix} {key}"),
            Self::Mod { modifier, key } => {
                format!("{}+{}", modifier.label(), key.to_uppercase())
            }
        }
    }
}

/// A display grouping. Sections give the help modal its column headings and
/// separators; they carry no behaviour.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Section {
    Navigation,
    Sidebar,
    GtdViews,
    Plans,
    History,
    Collections,
    Tasks,
    Capture,
    MarkGtd,
    Create,
    Fold,
    Filtering,
    ToggleFilters,
    Editing,
    Other,
    /// Registered but left out of the help modal: keys local to a modal (the
    /// modal prints its own hints), plain motions (`j / k`, `h / l`, `g g`),
    /// and the per-view meanings of a key whose listed row already names them.
    /// The which-key panel and the mode lookups still see these.
    Unlisted,
}

impl Section {
    /// Heading text. Used bare as a column title, or wrapped in rules as an
    /// in-column separator.
    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::Navigation => "Navigation",
            Self::Sidebar => "Sidebar",
            Self::GtdViews => "GTD Views",
            Self::Plans => "Plans (Today slot)",
            Self::History => "History",
            Self::Collections => "Collections",
            Self::Tasks => "Tasks",
            Self::Capture => "Capture line (n)",
            Self::MarkGtd => "Mark GTD (m+…)",
            Self::Create => "Create (C+…)",
            Self::Fold => "Fold (z+…)",
            Self::Filtering => "Filtering",
            Self::ToggleFilters => "Toggle Filters",
            Self::Editing => "Editing",
            Self::Other => "Other",
            Self::Unlisted => "Unlisted",
        }
    }
}

/// The help modal's three columns, in render order. The first section of each
/// column supplies that column's title. [`Section::Unlisted`] is in none.
pub(crate) const HELP_COLUMNS: [&[Section]; 3] = [
    &[
        Section::Navigation,
        Section::Sidebar,
        Section::GtdViews,
        Section::Collections,
        Section::History,
        Section::Fold,
    ],
    &[Section::Tasks, Section::Capture, Section::MarkGtd],
    &[
        Section::Filtering,
        Section::ToggleFilters,
        Section::Create,
        Section::Editing,
        Section::Plans,
        Section::Other,
    ],
];

/// One keyboard shortcut.
pub(crate) struct Binding {
    /// Every mode the binding is live in. `[Mode::Any]` means all of them.
    pub modes: &'static [Mode],
    pub trigger: Trigger,
    pub desc: &'static str,
    pub section: Section,
}

impl Binding {
    /// Is this binding available in `mode`?
    pub(crate) fn applies_to(&self, mode: Mode) -> bool {
        self.modes.contains(&Mode::Any) || self.modes.contains(&mode)
    }

    /// The user-facing key string.
    pub(crate) fn label(&self) -> String {
        self.trigger.label()
    }
}

/// Every second key available after `prefix` has been pressed, in table order.
///
/// The caller is responsible for only asking once the prefix is actually armed:
/// arming is guarded (`m` needs a focused task selection), and this table
/// describes what the chord offers, not whether it is currently reachable.
pub(crate) fn chord_bindings(prefix: char) -> impl Iterator<Item = &'static Binding> {
    BINDINGS
        .iter()
        .filter(move |b| matches!(b.trigger, Trigger::Chord { prefix: p, .. } if p == prefix))
}

/// Whether `key` completes a chord armed with `prefix`: the single source
/// the dispatcher uses to disarm a stale prefix, so the second-key lists
/// can't drift from the table the which-key panel shows.
pub(crate) fn is_chord_second_key(prefix: char, key: char) -> bool {
    chord_bindings(prefix).any(|b| {
        matches!(b.trigger, Trigger::Chord { key: k, .. } if k.chars().eq(std::iter::once(key)))
    })
}

/// Every binding using `modifier` that is live in `mode`.
pub(crate) fn modifier_bindings(
    modifier: Mod,
    mode: Mode,
) -> impl Iterator<Item = &'static Binding> {
    BINDINGS.iter().filter(move |b| {
        matches!(b.trigger, Trigger::Mod { modifier: m, .. } if m == modifier) && b.applies_to(mode)
    })
}

/// Every binding in `section`, in table order.
pub(crate) fn section_bindings(section: Section) -> impl Iterator<Item = &'static Binding> {
    BINDINGS.iter().filter(move |b| b.section == section)
}

#[cfg(test)]
mod tests;
