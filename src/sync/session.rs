//! The session ended under a running app: the user signed out, or signed in
//! to another account, in another window. Nothing syncs until they act, so
//! the status line says so for as long as it lasts.

use log::{debug, warn};
use tokio::sync::mpsc;

use super::{SyncEvent, SyncService};
use crate::api::{HttpStatusError, session::SessionEnded};
use crate::core::account::SessionLoss;
use crate::file_lock::Linked;
use crate::store::OtherOwner;

/// The one place that says which errors mean the session is over.
pub(super) fn session_loss(err: &anyhow::Error) -> Option<SessionLoss> {
    if let Some(ended) = err.downcast_ref::<SessionEnded>() {
        return Some(match ended {
            SessionEnded::SignedOut | SessionEnded::Refused => SessionLoss::SignedOut,
            SessionEnded::OtherAccount => SessionLoss::OtherAccount,
        });
    }
    if err.downcast_ref::<OtherOwner>().is_some() {
        return Some(SessionLoss::OtherAccount);
    }
    if err.downcast_ref().is_some_and(Linked::is_sign_in) {
        return Some(SessionLoss::LockLinked);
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

    /// Whether the store may be read, pushed and merged into: it still holds
    /// the data of the account it was opened for. The client makes the same
    /// check of the sign-in before each request.
    pub(super) async fn store_is_ours(&self) -> bool {
        let checked = self.store().await.guard().check();
        checked.map_or_else(
            |e| {
                warn!("[sync] Nothing is synced: {e:#}");
                self.note_session_error(&e);
                false
            },
            |()| true,
        )
    }

    /// Whose data this is must be known, and where the last sync got to.
    pub(super) async fn may_sync(&mut self) -> bool {
        if !self.store_is_ours().await {
            return false;
        }
        if self.state_unknown
            && let Err(e) = self.load_state().await
        {
            warn!("[sync] Nothing is synced: {e:#}");
            return false;
        }
        true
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
        #[cfg(unix)]
        {
            let tmp = tempfile::TempDir::new().unwrap();
            let lock = tmp.path().join("auth.qa.lock");
            std::os::unix::fs::symlink("elsewhere", &lock).unwrap();
            let err = anyhow::Error::new(Linked::check(&lock).unwrap_err());
            let err = err.context("Sync status check");
            assert_eq!(session_loss(&err), Some(SessionLoss::LockLinked));
            // Another lock says nothing about the sign-in.
            let data = tmp.path().join("data.qa.lock");
            std::os::unix::fs::symlink("elsewhere", &data).unwrap();
            let err = anyhow::Error::new(Linked::check(&data).unwrap_err());
            assert_eq!(session_loss(&err), None);
        }
        assert_eq!(session_loss(&anyhow::anyhow!("connection lost")), None);
    }
}
