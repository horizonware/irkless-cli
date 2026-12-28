//! Account standing (`app/docs/guides/billing-entitlement-guide.md`): what a
//! lapsed account may still do, read from `GET /api/users/me/billing` or from
//! the body of a 402 the write gate answers.
//!
//! The CLI has no Subscribe UI: a lapsed account keeps its whole local cache,
//! refuses local edits, and points at the web app. `ReadOnly` still pulls;
//! `Locked` stops syncing altogether. Nothing is ever discarded. `Grace` (a
//! failed payment, still full) changes nothing but a warning.

use serde_json::Value;

/// The account's standing, as far as this client knows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum AccountStanding {
    #[default]
    Full,
    /// Full, but a payment failed: `ends` is `access.graceEndsAt` (RFC 3339),
    /// after which the account goes read-only. Warn; change nothing else.
    Grace { ends: String },
    /// Reads and pulls work; writes answer 402 `account_expired`.
    /// `until` is `access.readOnlyUntil` (RFC 3339) when the server sent it.
    ReadOnly { until: Option<String> },
    /// Everything but account / billing answers 402 `account_locked`.
    Locked,
}

impl AccountStanding {
    /// Local edits are accepted (and pushed).
    pub(crate) const fn allows_writes(&self) -> bool {
        matches!(self, Self::Full | Self::Grace { .. })
    }

    /// A payment failed and the grace window is running.
    pub(crate) const fn in_grace(&self) -> bool {
        matches!(self, Self::Grace { .. })
    }

    /// Pulls are worth making (a locked account's reads answer 402).
    pub(crate) const fn allows_pull(&self) -> bool {
        !matches!(self, Self::Locked)
    }

    /// From an `access` object: `standing` + `graceEndsAt` / `readOnlyUntil`.
    /// An unknown or missing standing never reads as full (the server fails
    /// closed too).
    fn from_access(access: &Value) -> Self {
        match access.get("standing").and_then(Value::as_str) {
            Some("full") => match access.get("graceEndsAt").and_then(Value::as_str) {
                Some(ends) => Self::Grace {
                    ends: ends.to_string(),
                },
                None => Self::Full,
            },
            Some("locked") => Self::Locked,
            _ => Self::ReadOnly {
                until: access
                    .get("readOnlyUntil")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            },
        }
    }

    /// From a `GET /api/users/me/billing` body: `access` when present, else
    /// `entitlement` (`none` ⇔ the write gate answers 402). `None` when the
    /// body carries neither (an older backend): standing unknown.
    pub(crate) fn from_billing(body: &Value) -> Option<Self> {
        if let Some(access) = body.get("access").filter(|a| a.is_object()) {
            return Some(Self::from_access(access));
        }
        match body.get("entitlement").and_then(Value::as_str)? {
            "none" => Some(Self::ReadOnly { until: None }),
            _ => Some(Self::Full),
        }
    }

    /// From a 402 reply. `account_locked` → locked; `account_expired` →
    /// read-only (with `access.readOnlyUntil` when sent). Any other 402 is
    /// not an account refusal (e.g. `payment_declined`): `None`.
    ///
    /// A HEAD reply has no body: a 402 on a read can only mean locked, since
    /// a read-only account may still read — pass `is_read` for that case.
    pub(crate) fn from_refusal(body: &str, is_read: bool) -> Option<Self> {
        let parsed: Option<Value> = serde_json::from_str(body).ok();
        // Error bodies are capped at 500 chars before they reach here, so a
        // long one may not parse: fall back to finding the code in the text.
        let code = parsed
            .as_ref()
            .and_then(|v| v.get("error"))
            .and_then(Value::as_str)
            .or_else(|| {
                ["account_locked", "account_expired"]
                    .into_iter()
                    .find(|code| body.contains(&format!("\"{code}\"")))
            });
        match code {
            Some("account_locked") => Some(Self::Locked),
            Some("account_expired") => Some(Self::ReadOnly {
                until: parsed
                    .as_ref()
                    .and_then(|v| v.get("access"))
                    .and_then(|a| a.get("readOnlyUntil"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
            }),
            None if is_read => Some(Self::Locked),
            _ => None,
        }
    }

    /// The status-line message for this standing; `None` when full.
    pub(crate) fn notice(&self) -> Option<String> {
        match self {
            Self::Full => None,
            Self::Grace { ends } => {
                let before = day_label(ends)
                    .map(|day| format!(" before {day}"))
                    .unwrap_or_default();
                Some(format!(
                    "Payment failed: update your payment details in the Irkless web app{before} \
                     to keep editing"
                ))
            }
            Self::ReadOnly { until } => {
                let until = until
                    .as_deref()
                    .and_then(day_label)
                    .map(|day| format!(" until {day}"))
                    .unwrap_or_default();
                Some(format!(
                    "Read-only: your subscription has lapsed. Your data is kept and still \
                     syncs down{until}; subscribe in the Irkless web app to edit again"
                ))
            }
            Self::Locked => Some(
                "Account locked: sync is paused and your local data is kept. Subscribe in \
                 the Irkless web app to unlock it"
                    .to_string(),
            ),
        }
    }

    /// The short status-bar label that replaces the sync state; `None` while
    /// writes still sync (grace shows its own cue beside it).
    pub(crate) const fn label(&self) -> Option<&'static str> {
        match self {
            Self::Full | Self::Grace { .. } => None,
            Self::ReadOnly { .. } => Some("Read-only"),
            Self::Locked => Some("Locked"),
        }
    }
}

/// Why a running app is no longer signed in to its account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionLoss {
    SignedOut,
    /// Another account signed in on this profile.
    OtherAccount,
    /// The sign-in ran out and can't be renewed: its lock file is a symlink.
    LockLinked,
}

impl SessionLoss {
    /// The status-bar label, shown until the session is back.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::SignedOut => "Signed out: run irkless login",
            Self::OtherAccount => "Signed in to another account: restart irkless",
            Self::LockLinked => "Can't renew the sign-in: remove the symlink auth.*.lock",
        }
    }
}

/// `2026-10-29T10:00:00+00:00` → `29 Oct 2026`, in the local zone.
fn day_label(rfc3339: &str) -> Option<String> {
    let at = chrono::DateTime::parse_from_rfc3339(rfc3339).ok()?;
    Some(
        at.with_timezone(&chrono::Local)
            .format("%-d %b %Y")
            .to_string(),
    )
}

#[cfg(test)]
mod tests;
