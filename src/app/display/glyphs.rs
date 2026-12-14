//! Single source of truth for the Nerd Font glyphs used across the TUI.
//!
//! Before this module existed, the same glyph escapes (`\u{F01F0}` for
//! Inbox, `\u{F04CE}` for Today, etc.) were duplicated in at least four
//! places: the sidebar renderer, the leap-overlay label builder, the
//! Tasks-pane title resolver, and the Info-pane GTD-badge helper. A typo
//! or theme tweak meant editing every site.
//!
//! Centralising them here keeps the icon vocabulary consistent and makes
//! it cheap to re-pick a glyph (or swap a font family) in one place.
//!
//! ## Conventions
//!
//! - Constants are `&'static str` because nerd-font codepoints live in the
//!   Unicode Private Use Area and don't have meaningful `char` semantics
//!   beyond display. Keeping them as strings means callers can `format!`
//!   or concatenate without reaching for `to_string()`.
//! - `gtd_box_*` helpers take core GTD-box identifiers, not app sidebar
//!   variants. App-specific rows (Area, Project, Tag, Divider, …) are filtered
//!   at the app boundary.
//! - "Long label" includes spaces and reads naturally in the sidebar
//!   ("Someday / Maybe"), while the Info-pane GTD-badge column uses its
//!   own short labels (eg. "Someday") to fit a compact badge column.

use crate::core::gtd::GtdBox;

// ── GTD-box glyphs (Material Design Icons / Nerd Fonts) ─────────────────

pub(in crate::app) const GLYPH_INBOX: &str = "\u{F01F0}"; // mail inbox
pub(in crate::app) const GLYPH_TODAY: &str = "\u{F04CE}"; // star
pub(in crate::app) const GLYPH_SCHEDULED: &str = "\u{F00ED}"; // calendar
pub(in crate::app) const GLYPH_ANYTIME: &str = "\u{F01D9}"; // dots-horizontal
pub(in crate::app) const GLYPH_SOMEDAY_MAYBE: &str = "\u{F0B4E}"; // telescope
pub(in crate::app) const GLYPH_WAITING_FOR: &str = "\u{F03E4}"; // pause
pub(in crate::app) const GLYPH_DELEGATED: &str = "\u{F0004}"; // account

/// Arrival marker (`update-today-arrivals` D4/D5, the web's Sunrise): the
/// arrived-row badge and Today's Arrived section header.
pub(in crate::app) const GLYPH_ARRIVED: &str = "\u{F059C}"; // nf-md-weather_sunset_up

// ── Numeric-circle count badges (used in sidebar + forecast timeline) ──

/// Numeric-circle Nerd Font glyph for a count, capped at "9+" for any
/// count of 10 or more. Matches the glyph family used in the forecast
/// timeline so sidebar counts and timeline counts look identical.
///
/// Returns the empty string for `n == 0` so callers can unconditionally
/// concatenate without producing a `0`-circle for empty buckets.
pub(in crate::app) const fn count_glyph(n: usize) -> &'static str {
    match n {
        0 => "",
        1 => "\u{F0CA0}", // nf-md-numeric_1_circle
        2 => "\u{F0CA2}",
        3 => "\u{F0CA4}",
        4 => "\u{F0CA6}",
        5 => "\u{F0CA8}",
        6 => "\u{F0CAA}",
        7 => "\u{F0CAC}",
        8 => "\u{F0CAE}",
        9 => "\u{F0CB0}",
        _ => "\u{F0CB2}", // nf-md-numeric_9_plus_circle
    }
}

// ── Sidebar-item lookups ────────────────────────────────────────────────

/// Long, sidebar-style label for a GTD-box variant, e.g. "Someday / Maybe".
pub(in crate::app) const fn gtd_box_long_label(gtd_box: GtdBox) -> &'static str {
    match gtd_box {
        GtdBox::Inbox => "Inbox",
        GtdBox::Today => "Today",
        GtdBox::Scheduled => "Upcoming",
        GtdBox::Anytime => "Anytime",
        GtdBox::SomedayMaybe => "Someday / Maybe",
        GtdBox::WaitingFor => "Waiting For",
        GtdBox::Delegated => "Delegated",
    }
}

/// Short label for inline badges, e.g. the away marker `· Someday`.
pub(in crate::app) const fn gtd_box_short_label(gtd_box: GtdBox) -> &'static str {
    match gtd_box {
        GtdBox::Inbox => "Inbox",
        GtdBox::Today => "Today",
        GtdBox::Scheduled => "Upcoming",
        GtdBox::Anytime => "Anytime",
        GtdBox::SomedayMaybe => "Someday",
        GtdBox::WaitingFor => "Waiting",
        GtdBox::Delegated => "Delegated",
    }
}

/// Glyph for a GTD-box variant.
pub(in crate::app) const fn gtd_box_glyph(gtd_box: GtdBox) -> &'static str {
    match gtd_box {
        GtdBox::Inbox => GLYPH_INBOX,
        GtdBox::Today => GLYPH_TODAY,
        GtdBox::Scheduled => GLYPH_SCHEDULED,
        GtdBox::Anytime => GLYPH_ANYTIME,
        GtdBox::SomedayMaybe => GLYPH_SOMEDAY_MAYBE,
        GtdBox::WaitingFor => GLYPH_WAITING_FOR,
        GtdBox::Delegated => GLYPH_DELEGATED,
    }
}

/// `"{glyph} {long_label}"` for a GTD-box variant — the canonical
/// "Today", "Someday / Maybe", etc. labels prefixed with their icon.
/// Used by the sidebar list, the Tasks-pane title, and the leap overlay.
pub(in crate::app) fn gtd_box_label_with_glyph(gtd_box: GtdBox) -> String {
    let glyph = gtd_box_glyph(gtd_box);
    let label = gtd_box_long_label(gtd_box);
    format!("{glyph} {label}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_glyph_covers_full_range() {
        assert_eq!(count_glyph(0), "");
        assert_eq!(count_glyph(1), "\u{F0CA0}");
        assert_eq!(count_glyph(9), "\u{F0CB0}");
        assert_eq!(count_glyph(10), "\u{F0CB2}");
        assert_eq!(count_glyph(9_999), "\u{F0CB2}");
    }

    #[test]
    fn count_glyphs_unique_for_1_through_10() {
        let glyphs: Vec<&str> = (1..=10).map(count_glyph).collect();
        let unique: std::collections::HashSet<_> = glyphs.iter().collect();
        assert_eq!(unique.len(), glyphs.len());
    }

    #[test]
    fn every_gtd_variant_resolves_glyph_label_and_combined() {
        let variants = [
            GtdBox::Inbox,
            GtdBox::Today,
            GtdBox::Scheduled,
            GtdBox::Anytime,
            GtdBox::SomedayMaybe,
            GtdBox::WaitingFor,
            GtdBox::Delegated,
        ];
        for v in &variants {
            assert!(!gtd_box_glyph(*v).is_empty(), "{v:?} missing glyph");
            assert!(!gtd_box_long_label(*v).is_empty(), "{v:?} missing label");
            let combined = gtd_box_label_with_glyph(*v);
            assert!(
                combined.contains(' '),
                "{v:?} should be 'glyph LABEL', got {combined:?}"
            );
        }
    }

    #[test]
    fn known_label_matches_expected_text() {
        // Spot-check that long labels haven't drifted.
        assert_eq!(gtd_box_long_label(GtdBox::SomedayMaybe), "Someday / Maybe");
        assert_eq!(gtd_box_long_label(GtdBox::WaitingFor), "Waiting For");
        assert_eq!(gtd_box_long_label(GtdBox::Today), "Today");
    }
}
