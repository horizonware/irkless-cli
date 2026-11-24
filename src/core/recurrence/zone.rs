//! The user's IANA timezone, for a NEW rule. The CLI has no tz database, so
//! it reads what the OS says: the `/etc/localtime` symlink target
//! (`…/zoneinfo/Europe/London`, same on macOS and Linux), else `TZ`, else
//! `UTC`. Editing keeps the template's own `rule.timezone`. Pure: the caller
//! passes the link target and env value in.

/// The zone named by a `/etc/localtime` symlink target (text after
/// `zoneinfo/`), if it looks like an IANA name.
pub(crate) fn zone_from_link(target: &str) -> Option<String> {
    let (_, zone) = target.rsplit_once("zoneinfo/")?;
    valid_zone(zone)
}

/// A `TZ` value: a leading `:` is allowed (`:Europe/London`); POSIX
/// strings like `GMT0BST` have no `/` and are rejected except `UTC`/`GMT`.
fn zone_from_env(tz: &str) -> Option<String> {
    let tz = tz.trim().trim_start_matches(':');
    valid_zone(tz)
}

fn valid_zone(zone: &str) -> Option<String> {
    let zone = zone.trim().trim_matches('/');
    let ok_chars = !zone.is_empty()
        && zone
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+'));
    let looks_iana = zone.contains('/') || matches!(zone, "UTC" | "GMT");
    (ok_chars && looks_iana).then(|| zone.to_string())
}

/// Link target first, then `TZ`, then `UTC`.
pub(crate) fn resolve_timezone(link_target: Option<&str>, tz_env: Option<&str>) -> String {
    link_target
        .and_then(zone_from_link)
        .or_else(|| tz_env.and_then(zone_from_env))
        .unwrap_or_else(|| "UTC".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_targets_on_macos_and_linux() {
        assert_eq!(
            zone_from_link("/var/db/timezone/zoneinfo/Europe/London").as_deref(),
            Some("Europe/London")
        );
        assert_eq!(
            zone_from_link("/usr/share/zoneinfo/America/Argentina/Buenos_Aires").as_deref(),
            Some("America/Argentina/Buenos_Aires")
        );
        assert_eq!(
            zone_from_link("../usr/share/zoneinfo/UTC").as_deref(),
            Some("UTC")
        );
        assert_eq!(zone_from_link("/etc/localtime"), None);
        assert_eq!(zone_from_link("/usr/share/zoneinfo/"), None);
    }

    #[test]
    fn resolution_order_link_then_tz_then_utc() {
        let link = "/usr/share/zoneinfo/Asia/Tokyo";
        assert_eq!(
            resolve_timezone(Some(link), Some("Europe/Paris")),
            "Asia/Tokyo"
        );
        assert_eq!(
            resolve_timezone(None, Some(":Europe/Paris")),
            "Europe/Paris"
        );
        assert_eq!(resolve_timezone(Some("/etc/localtime"), Some("UTC")), "UTC");
        assert_eq!(resolve_timezone(None, Some("GMT0BST")), "UTC");
        assert_eq!(resolve_timezone(None, Some("")), "UTC");
        assert_eq!(resolve_timezone(None, None), "UTC");
    }
}
