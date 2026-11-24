use super::*;
use std::collections::HashSet;

#[test]
fn registry_has_themes() {
    assert!(!ALL_THEMES.is_empty(), "ALL_THEMES must not be empty");
}

#[test]
fn every_theme_has_non_empty_id_name_and_known_variant() {
    for theme in ALL_THEMES {
        assert!(!theme.id.is_empty(), "theme id is empty");
        assert!(!theme.name.is_empty(), "theme {} has empty name", theme.id);
        assert!(
            theme.variant == "dark" || theme.variant == "light",
            "theme {} has unknown variant '{}'",
            theme.id,
            theme.variant
        );
    }
}

#[test]
fn theme_ids_are_unique() {
    let ids: HashSet<&str> = ALL_THEMES.iter().map(|t| t.id).collect();
    assert_eq!(
        ids.len(),
        ALL_THEMES.len(),
        "duplicate theme id in ALL_THEMES"
    );
}

#[test]
fn get_theme_returns_default_for_unknown_id() {
    let unknown = get_theme("does-not-exist");
    // get_theme falls back to ALL_THEMES[0], not DEFAULT_THEME_ID — keep
    // the assertion in lockstep with that behaviour.
    assert_eq!(unknown.id, ALL_THEMES[0].id);
}

#[test]
fn default_theme_id_is_registered() {
    let default = get_theme(DEFAULT_THEME_ID);
    assert_eq!(default.id, DEFAULT_THEME_ID);
}
