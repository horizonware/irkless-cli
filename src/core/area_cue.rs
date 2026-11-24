//! Area cue colour resolution (web parity: `resolveAreaCue`).
//!
//! An area may carry a `#RRGGBB` cue colour; a project has none of its own
//! and takes its area's. The CLI shows the cue on the task-pane header rule
//! of an area, a project and a reviewed project — never on a collection or
//! a GTD list. The cue is set on the web only; the CLI stores it and never
//! sends it back.

use crate::models::{Area, Project};

/// The cue of the area `area_id`, if it has a well-formed one.
pub(crate) fn area_cue<'a>(area_id: &str, areas: &'a [Area]) -> Option<&'a str> {
    areas
        .iter()
        .find(|a| a.id == area_id)
        .and_then(|a| a.cue_color.as_deref())
        .filter(|hex| is_cue_hex(hex))
}

/// The cue of project `project_id`'s area; `None` for a project without one.
pub(crate) fn project_cue<'a>(
    project_id: &str,
    projects: &[Project],
    areas: &'a [Area],
) -> Option<&'a str> {
    let area_id = projects
        .iter()
        .find(|p| p.id == project_id)?
        .area_id
        .as_deref()?;
    area_cue(area_id, areas)
}

/// `#RRGGBB` exactly; anything else is treated as no cue.
fn is_cue_hex(hex: &str) -> bool {
    hex.len() == 7 && hex.starts_with('#') && hex[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(id: &str, cue: Option<&str>) -> Area {
        Area {
            id: id.to_string(),
            name: id.to_string(),
            cue_color: cue.map(str::to_string),
            ..Default::default()
        }
    }

    fn project(id: &str, area_id: Option<&str>) -> Project {
        Project {
            id: id.to_string(),
            name: id.to_string(),
            area_id: area_id.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn area_takes_its_own_cue() {
        let areas = [area("a1", Some("#0F766E")), area("a2", None)];
        assert_eq!(area_cue("a1", &areas), Some("#0F766E"));
        assert_eq!(area_cue("a2", &areas), None);
        assert_eq!(area_cue("missing", &areas), None);
    }

    #[test]
    fn project_takes_its_areas_cue() {
        let areas = [area("a1", Some("#9C6644")), area("a2", None)];
        let projects = [
            project("p1", Some("a1")),
            project("p2", Some("a2")),
            project("p3", None),
            project("p4", Some("gone")),
        ];
        assert_eq!(project_cue("p1", &projects, &areas), Some("#9C6644"));
        assert_eq!(project_cue("p2", &projects, &areas), None);
        assert_eq!(project_cue("p3", &projects, &areas), None);
        assert_eq!(project_cue("p4", &projects, &areas), None);
        assert_eq!(project_cue("missing", &projects, &areas), None);
    }

    #[test]
    fn malformed_cue_is_no_cue() {
        for bad in [
            "", "#", "0F766E", "#0F766", "#0F766E0", "#GGGGGG", "#1é234", "red",
        ] {
            let areas = [area("a1", Some(bad))];
            assert_eq!(area_cue("a1", &areas), None, "{bad:?}");
        }
        let areas = [area("a1", Some("#abcdef"))];
        assert_eq!(area_cue("a1", &areas), Some("#abcdef"));
    }
}
