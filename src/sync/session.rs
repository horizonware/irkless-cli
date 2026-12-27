//! The session ended under a running app: the user signed out, or signed in
//! to another account, in another window. Nothing syncs until they act, so
//! the status line says so for as long as it lasts.

use log::{debug, warn};
use tokio::sync::mpsc;

use super::{SyncEvent, SyncService};
use crate::api::{HttpStatusError, session::SessionEnded};
use crate::core::account::SessionLoss;

/// The one place that says which errors mean the session is over.
pub(super) fn session_loss(err: &anyhow::Error) -> Option<SessionLoss> {
    if let Some(ended) = err.downcast_ref::<SessionEnded>() {
        return Some(match ended {
            SessionEnded::SignedOut | SessionEnded::Refused => SessionLoss::SignedOut,
            SessionEnded::OtherAccount => SessionLoss::OtherAccount,
        });
    }
    err.downcast_ref::<HttpStatusError>()
        .filter(|e| e.status == reqwest::StatusCode::UNAUTHORIZED)
        .map(|_| SessionLoss::SignedOut)
}

/// Whether the session is lost, and what the TUI was last told.
#[derive(Debug, Default)]
pub(super) struct SessionWatch {
    lost: Option<SessionLoss>,
    told: Option<SessionLoss>,
}

impl SyncService {
    fn session(&self) -> std::sync::MutexGuard<'_, SessionWatch> {
        self.session.lock().unwrap_or_else(|e| {
            warn!("[sync] session lock poisoned: {e}");
            e.into_inner()
        })
    }

    /// Look at an error any sync request ended with.
    pub(super) fn note_session_error(&self, err: &anyhow::Error) {
        if let Some(loss) = session_loss(err) {
            self.session().lost = Some(loss);
        }
    }

    /// The server answered a signed-in request.
    pub(super) fn note_session_works(&self) {
        self.session().lost = None;
    }

    /// Tell the TUI when that changed; what the channel has no room for is
    /// told after the next request.
    pub(super) fn report_session(&self, event_tx: &mpsc::Sender<SyncEvent>) {
        let mut session = self.session();
        if session.lost == session.told {
            return;
        }
        match event_tx.try_send(SyncEvent::Session(session.lost)) {
            Ok(()) => session.told = session.lost,
            Err(e) => debug!("[sync] Session not delivered: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_end_of_a_session_is_seen_through_its_context() {
        for (ended, loss) in [
            (SessionEnded::SignedOut, SessionLoss::SignedOut),
            (SessionEnded::Refused, SessionLoss::SignedOut),
            (SessionEnded::OtherAccount, SessionLoss::OtherAccount),
        ] {
            let err = anyhow::Error::new(ended).context("Sync status check");
            assert_eq!(session_loss(&err), Some(loss));
        }
        assert_eq!(session_loss(&anyhow::anyhow!("connection lost")), None);
    }
}
