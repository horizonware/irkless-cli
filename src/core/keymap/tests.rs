use super::*;

#[test]
fn trigger_labels_render_for_display() {
    assert_eq!(Trigger::Key("j / k").label(), "j / k");
    assert_eq!(
        Trigger::Chord {
            prefix: 'm',
            key: "t"
        }
        .label(),
        "m t"
    );
    assert_eq!(
        Trigger::Mod {
            modifier: Mod::Ctrl,
            key: "n"
        }
        .label(),
        "Ctrl+N"
    );
    assert_eq!(
        Trigger::Mod {
            modifier: Mod::Alt,
            key: "3"
        }
        .label(),
        "Alt+3"
    );
}

#[test]
fn every_chord_prefix_is_one_the_app_actually_arms() {
    for b in BINDINGS {
        if let Trigger::Chord { prefix, .. } = b.trigger {
            assert!(
                matches!(prefix, 'g' | 'm' | 'z' | 'C'),
                "unknown chord prefix {prefix:?} — ChordState has no flag for it"
            );
        }
    }
}

#[test]
fn chord_lookup_returns_each_prefix_second_keys() {
    let keys = |p: char| {
        chord_bindings(p)
            .map(Binding::label)
            .collect::<Vec<_>>()
            .join(",")
    };
    assert_eq!(keys('g'), "g g,g x,g t,g p");
    assert_eq!(keys('m'), "m t,m i,m s,m w,m d");
    assert_eq!(keys('C'), "C A,C P,C H,C T,C C");
    assert_eq!(keys('z'), "z a,z A,z S,z f,z r");
}

/// `m u` looks like a mark combo but isn't: `u` clears the chord and
/// switches view. Advertising it would be a lie.
#[test]
fn the_mark_chord_does_not_advertise_u() {
    assert!(!chord_bindings('m').any(|b| b.label() == "m u"));
}

#[test]
fn modifier_lookup_is_mode_dependent() {
    let ctrl = |mode| {
        modifier_bindings(Mod::Ctrl, mode)
            .map(Binding::label)
            .collect::<Vec<_>>()
    };
    let normal = ctrl(Mode::Normal);
    assert!(normal.contains(&"Ctrl+N".to_string()));
    assert!(normal.contains(&"Ctrl+Z".to_string()));
    assert!(normal.contains(&"Ctrl+L".to_string()));
    // Saving is a form binding — it must not be offered in Normal mode.
    assert!(!normal.contains(&"Ctrl+S".to_string()));

    let notes = ctrl(Mode::EditingNotes);
    assert!(notes.contains(&"Ctrl+S".to_string()));
    assert!(notes.contains(&"Ctrl+E".to_string()));
    assert!(!notes.contains(&"Ctrl+Z".to_string()));

    // `Mode::Any` bindings show up everywhere.
    for mode in [Mode::Normal, Mode::EditingNotes, Mode::Search] {
        assert!(ctrl(mode).contains(&"Ctrl+R".to_string()));
    }
}

#[test]
fn alt_bindings_are_separate_from_ctrl() {
    let alt: Vec<_> = modifier_bindings(Mod::Alt, Mode::Normal)
        .map(Binding::label)
        .collect();
    assert_eq!(alt, vec!["Alt+3".to_string()]);
}

#[test]
fn every_listed_binding_belongs_to_exactly_one_help_column() {
    for b in BINDINGS {
        let columns = HELP_COLUMNS
            .iter()
            .filter(|col| col.contains(&b.section))
            .count();
        let want = usize::from(b.section != Section::Unlisted);
        assert_eq!(
            columns,
            want,
            "{:?} ({}) is in {columns} help columns, want {want}",
            b.section,
            b.label()
        );
    }
}

/// Chords and modifier combos are unambiguous: one mode, one action. (Plain
/// keys are deliberately context-dependent — `e` edits the selected task in
/// the task pane and the selected collection in the sidebar — so they are
/// out of scope here.)
#[test]
fn no_chord_or_modifier_is_bound_twice_in_one_mode() {
    for (i, a) in BINDINGS.iter().enumerate() {
        if matches!(a.trigger, Trigger::Key(_)) {
            continue;
        }
        for b in &BINDINGS[i + 1..] {
            if a.trigger == b.trigger {
                let overlap = a.modes.iter().any(|m| b.applies_to(*m));
                assert!(
                    !overlap,
                    "{} is bound twice in the same mode ({} / {})",
                    a.label(),
                    a.desc,
                    b.desc
                );
            }
        }
    }
}

#[test]
fn bindings_the_help_modal_used_to_omit_are_present() {
    let all: Vec<_> = BINDINGS.iter().map(Binding::label).collect();
    for missing in ["z a", "Ctrl+R", "Ctrl+L", "Alt+3", "Ctrl+E"] {
        assert!(
            all.contains(&missing.to_string()),
            "{missing} missing from the registry"
        );
    }
}

fn listed() -> impl Iterator<Item = &'static Binding> {
    BINDINGS.iter().filter(|b| b.section != Section::Unlisted)
}

/// The help modal lists each key once per mode. A key that means different
/// things per view gets one row naming the variants, not a row per view.
#[test]
fn the_help_lists_no_key_twice_in_one_mode() {
    let rows: Vec<_> = listed().collect();
    for (i, a) in rows.iter().enumerate() {
        for b in &rows[i + 1..] {
            let overlap = a.modes.iter().any(|m| b.applies_to(*m));
            assert!(
                !(a.trigger == b.trigger && overlap),
                "{} is listed twice ({} / {})",
                a.label(),
                a.desc,
                b.desc
            );
        }
    }
}

/// Plain keys local to a modal belong in that modal's own hint line, not in
/// the global help. Modifier combos may still be listed (`Ctrl+S` saves every
/// form).
#[test]
fn listed_plain_keys_work_from_the_main_screen_or_the_capture_line() {
    for b in listed() {
        if matches!(b.trigger, Trigger::Mod { .. }) {
            continue;
        }
        assert!(
            b.applies_to(Mode::Normal) || b.applies_to(Mode::Capture),
            "{} ({}) is modal-only; mark it Section::Unlisted",
            b.label(),
            b.desc
        );
    }
}

#[test]
fn plain_motions_are_not_listed() {
    for motion in ["j / k", "h / l", "g g", "G"] {
        assert!(!listed().any(|b| b.label() == motion), "{motion} is listed");
    }
}
