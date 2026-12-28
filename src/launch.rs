//! TUI start-up: offline straight from the local store, online after a full
//! fetch merged into it, or on bundled mock data; then the event loop.

use anyhow::{Context, Result};
use log::{error, info, warn};
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc};

use crate::api::wire::SyncData;
use crate::api::{Client, MockData};
use crate::app::{AccountMode, App, ProfileUiState, SyncStatus};
use crate::auth_commands::{
    Asking, authenticate_client, note_signs, open_shown_store, settle_account,
};
use crate::core::account::AccountStanding;
use crate::core::workspace::WorkspaceData;
use crate::environment::Environment;
use crate::models::Collection;
use crate::profile::{ProfileMode, ResolvedProfile};
use crate::runtime::{MockHandler, StoreHandler, finish_tui, run_event_loop, setup_terminal};
use crate::store::{OtherOwner, Store};
use crate::{config, emoji, sync, welcome};

/// Boot the TUI: offline straight from the local store, otherwise
/// authenticate, do a full fetch, then hand over to the online loop.
pub(crate) async fn run_tui(
    profile: &ResolvedProfile,
    offline_override: bool,
    credential_stdin: bool,
    simulate_first_run: bool,
) -> Result<()> {
    if offline_override || profile.is_offline() {
        let store = shared(profile, open_shown_store(profile)?)?;
        return run_tui_offline(profile, &store, offline_override, simulate_first_run).await;
    }
    note_signs(profile)?;
    let client = Arc::new(authenticate_client(profile, credential_stdin).await?);
    // Before the store is opened: this may put other data in its place.
    let asking = if credential_stdin {
        Asking::Never
    } else {
        Asking::Once
    };
    let settled = settle_account(profile, &client, asking).await?;
    if let Some(notice) = &settled.notice {
        // Stays readable in the shell after the app has closed.
        eprintln!("{notice}");
    }
    let store = shared(profile, Store::new_at(profile.data_dir.clone())?)?;
    {
        let store = store.lock().await;
        store.require_owner(&settled.account_id)?;
        // Before the full fetch, which merges into these files.
        load_cache(&store)?;
    }
    let account = match fetch_and_cache_workspace(profile, &store, &client).await? {
        // The 402 gate refused the startup fetch: boot from the cache.
        Some(refused) => refused,
        None => initial_account_standing(&client).await,
    };
    let notices = [settled.notice, account.notice()];
    let ran = run_tui_online(
        profile,
        &store,
        client,
        simulate_first_run,
        (account, notices),
    )
    .await;
    // Whatever the TUI didn't get to show: set aside by the final push, or
    // while it was already closing, or it never came up.
    let store = store.lock().await;
    if store.guard().is_lost() {
        // Its unsynced changes went with its data; the sign-in said where.
        eprintln!("{OtherOwner}. This window saved nothing since.");
        return ran;
    }
    if let Some(notice) = store.take_set_aside_notice() {
        eprintln!("{notice}");
    }
    if let Some(notice) = unsynced_notice(store.unsynced()) {
        eprintln!("{notice}");
    }
    ran
}

fn shared(profile: &ResolvedProfile, mut store: Store) -> Result<Arc<Mutex<Store>>> {
    // Trash retention: server header (from a previous probe) → config → 30.
    let cfg = config::load_config(&profile.data_dir);
    store.resolve_trash_retention_days(cfg.trash_retention_days)?;
    Ok(Arc::new(Mutex::new(store)))
}

/// What to say on exit about changes that are still only here. No promise to
/// send them: some need the user first (refused, signed out, lapsed).
fn unsynced_notice(unsynced: Result<usize>) -> Option<String> {
    let what = match unsynced {
        Err(e) => {
            warn!("Can't tell what is still to be synced: {e:#}");
            return Some(
                "Couldn't check whether everything is saved: your last changes may not be. \
                 The data can't be read, or another irkless window or command is using it."
                    .to_string(),
            );
        }
        Ok(0) => return None,
        Ok(1) => "1 change isn't synced yet. It is".to_string(),
        Ok(n) => format!("{n} changes aren't synced yet. They are"),
    };
    Some(format!("{what} saved on this computer."))
}

/// The standing the billing summary reports at launch. Best-effort: an error
/// or an older backend reads as full, and the first 402 corrects it.
async fn initial_account_standing(client: &Client) -> AccountStanding {
    match client.fetch_account_standing().await {
        Ok(Some(standing)) => standing,
        Ok(None) => AccountStanding::Full,
        Err(e) => {
            warn!("Billing summary unavailable at launch; assuming full access: {e:#}");
            AccountStanding::Full
        }
    }
}

/// Offline mode: load from local JSON, no auth or API.
async fn run_tui_offline(
    profile: &ResolvedProfile,
    store: &Arc<Mutex<Store>>,
    offline_override: bool,
    simulate_first_run: bool,
) -> Result<()> {
    let env = &profile.environment;
    info!("Running in offline mode — loading data from local JSON");
    let s = store.lock().await;
    let data_dir = s.data_dir().to_path_buf();
    let (workspace, collections) = load_cache(&s)?;
    drop(s);

    if offline_override
        && !profile.is_offline()
        && (workspace.is_empty() || (workspace.tasks.is_empty() && workspace.areas.is_empty()))
    {
        eprintln!("No local data found. Run once online to fetch data first.");
        return Ok(());
    }

    info!(
        "Loaded from local JSON - Areas: {}, Projects: {}, Tasks: {}, Tags: {}",
        workspace.areas.len(),
        workspace.projects.len(),
        workspace.tasks.len(),
        workspace.tags.len()
    );

    // Create a dummy sync channel (won't be used but StoreHandler needs it)
    let (sync_cmd_tx, _sync_cmd_rx) = mpsc::channel(16);
    let handler = StoreHandler {
        store: store.clone(),
        sync_cmd_tx,
        client: None,
    };

    let (mut terminal, mut input) = setup_terminal()?;
    let _ = welcome::show_first_run(
        &mut terminal,
        &mut input,
        &data_dir,
        env,
        true,
        Some(&profile.root_dir),
        simulate_first_run,
    )
    .await;
    let mut app = App::new_with_profile(
        workspace,
        Some(data_dir),
        profile_ui_state(profile, AccountMode::Offline),
        SyncStatus::Offline,
    );
    app.set_collections(collections);
    let plans_enabled = store.lock().await.plans_enabled();
    app.set_plans_enabled(plans_enabled);
    app.sync.trash_retention_days = store.lock().await.trash_retention_days();
    app.sync.store_guard = Some(store.lock().await.guard().clone());

    let looped = run_event_loop(
        &mut app,
        &mut terminal,
        &mut input,
        &handler,
        None,
        Some(store.clone()),
    )
    .await;
    finish_tui(looped)?;
    Ok(())
}

/// Whether a tag is only on a task (`Store::store_forgotten_tags`). Looked for
/// in what was read anyway: hardly anyone has one, and reading all tasks once
/// more takes long.
fn has_forgotten_tag(ws: &WorkspaceData) -> bool {
    let stored: std::collections::HashSet<&str> = ws.tags.iter().map(|t| t.id.as_str()).collect();
    let mut tags = ws.tasks.iter().flat_map(|task| &task.tags);
    tags.any(|t| t.was_never_stored() && !stored.contains(t.id.as_str()))
}

/// The cached workspace and collections, or an error that stops start-up.
/// A corrupt file must not boot an empty TUI: every view would be blank and
/// each write (which re-loads the file) would fail silently.
fn load_cache(s: &Store) -> Result<(WorkspaceData, Vec<Collection>)> {
    let mut workspace = s.load_workspace();
    if workspace.as_ref().is_ok_and(has_forgotten_tag) {
        if let Err(e) = s.store_forgotten_tags() {
            warn!("Failed to store the tags that are only on tasks: {e:#}");
        }
        workspace = s.load_workspace();
    }
    let loaded = workspace.and_then(|ws| Ok((ws, s.load_collections()?)));
    loaded.with_context(|| {
        format!(
            "Local data in {} is unreadable, so irkless will not start. Nothing was \
             changed. Repair or restore the file named below; on an online profile, \
             moving it aside re-fetches it from the server (unpushed edits in it are lost)",
            s.data_dir().display()
        )
    })
}

/// Full fetch from the API, merged into the local store along with the
/// sync-state bookkeeping. `Some(standing)`: the 402 gate refused the fetch
/// (a locked account) — the cache is kept as it is and the TUI boots on it.
async fn fetch_and_cache_workspace(
    profile: &ResolvedProfile,
    store: &Arc<Mutex<Store>>,
    client: &Client,
) -> Result<Option<AccountStanding>> {
    let env = &profile.environment;
    let Some(_turn) = sync::wait_for_turn(&profile.data_dir, sync::START_WAIT).await else {
        // It is bringing the same data in; this window shows it as it comes.
        info!("Another window or command is syncing; starting on the local data");
        return Ok(None);
    };
    info!("Fetching data from API...");
    let sync_data = match sync::RemoteSyncApi::fetch_full_snapshot(client).await {
        Ok(sync_data) => sync_data,
        Err(e) => {
            if let Some(standing) = crate::api::account_refusal(&e, true) {
                warn!("Startup fetch refused (account {standing:?}); using the local cache");
                return Ok(Some(standing));
            }
            error!("Failed to fetch data: {e}");
            eprintln!(
                "Failed to fetch data: {}. Please check your token with 'irkless login'",
                crate::core::sanitize::sanitize_line(&e.to_string())
            );
            return Err(fetch_sync_data_error(profile, env, e));
        }
    };

    // Write fetched data to local JSON store (preserving any local modifications)
    cache_full_snapshot(&*store.lock().await, sync_data)?;
    Ok(None)
}

/// Merge a full snapshot into the store and record the sync state. Only a
/// merge that landed whole moves the cursor and marks the cache current
/// (`STORE_SHAPE`), so the first poll needs no second snapshot. After a
/// failed one the old cursor stays, so no later delta skips the changes that
/// didn't land, and the cleared marker makes the poll take a full snapshot.
/// An error: the sync state can't be read, and nothing was merged.
fn cache_full_snapshot(s: &Store, sync_data: SyncData) -> Result<()> {
    let _held = s.hold()?;
    s.load_sync_state()?;
    let server_time = sync_data.server_time.clone();
    let merged = merge_full_snapshot(s, sync_data);

    let mut sync_state = s.load_sync_state()?;
    match merged {
        Ok(()) => {
            sync_state.last_sync_time = server_time;
            sync_state.last_full_fetch = Some(chrono::Utc::now().to_rfc3339());
            sync_state.store_shape = crate::core::sync_metadata::STORE_SHAPE;
        }
        Err(e) => {
            warn!("Failed to merge the full fetch into the local store: {e:#}");
            sync_state.store_shape = 0;
        }
    }
    if let Err(e) = s.save_sync_state(&sync_state) {
        warn!("Failed to save sync state after full fetch: {e}");
    }
    Ok(())
}

/// Merge every kind (locally edited rows are kept). Each is tried even after
/// another failed; the first error is returned.
fn merge_full_snapshot(s: &Store, sync_data: SyncData) -> Result<()> {
    let workspace = s
        .merge_workspace_from_server(WorkspaceData {
            areas: sync_data.areas,
            projects: sync_data.projects,
            tasks: sync_data.tasks,
            tags: sync_data.tags,
            plans: Vec::new(),
        })
        .context("workspace");
    let collections = s
        .merge_snapshot(sync_data.collections)
        .context("collections");
    let plans = s.adopt_plans_snapshot(sync_data.plans).context("plans");
    workspace.and(collections).and(plans)
}

/// Online mode: start the background sync service, then run the event loop and
/// shut the service down again. Both use the one `client`, so they are signed
/// in to the same account, or out of it, together.
async fn run_tui_online(
    profile: &ResolvedProfile,
    store: &Arc<Mutex<Store>>,
    client: Arc<Client>,
    simulate_first_run: bool,
    (account, notices): (AccountStanding, [Option<String>; 2]),
) -> Result<()> {
    let env = &profile.environment;
    // Load from store (filters deleted, strips sync metadata)
    let s = store.lock().await;
    let data_dir = s.data_dir().to_path_buf();
    let (mut workspace, collections) = load_cache(&s)?;
    drop(s);

    normalize_workspace_for_terminal(&mut workspace);

    info!(
        "Data ready - Areas: {}, Projects: {}, Tasks: {}, Tags: {}",
        workspace.areas.len(),
        workspace.projects.len(),
        workspace.tasks.len(),
        workspace.tags.len()
    );

    // Set up sync channels
    let (sync_cmd_tx, sync_cmd_rx) = mpsc::channel::<sync::SyncCommand>(32);
    let (sync_event_tx, sync_event_rx) = mpsc::channel::<sync::SyncEvent>(32);

    // Rank epoch resync gate: the sync service holds it while it replaces the
    // local rank sets; the TUI's rank-writing actions wait / refuse meanwhile.
    let rank_gate = crate::core::rank::epoch::RankGate::new();
    let sync_service = sync::SyncService::new(store.clone(), client.clone())
        .with_rank_gate(rank_gate.clone())
        .with_account(account.clone());
    let sync_handle = tokio::spawn(async move {
        sync_service.run(sync_cmd_rx, sync_event_tx).await;
    });

    let handler = StoreHandler {
        store: store.clone(),
        sync_cmd_tx: sync_cmd_tx.clone(),
        client: Some(client.clone()),
    };

    let (mut terminal, mut input) = setup_terminal()?;
    let _ = welcome::show_first_run(
        &mut terminal,
        &mut input,
        &data_dir,
        env,
        false,
        Some(&profile.root_dir),
        simulate_first_run,
    )
    .await;
    let mut app = App::new_with_profile(
        workspace,
        Some(data_dir),
        profile_ui_state(profile, AccountMode::Online),
        SyncStatus::Synced,
    );
    app.set_collections(collections);
    let plans_enabled = store.lock().await.plans_enabled();
    app.set_plans_enabled(plans_enabled);
    app.sync.trash_retention_days = store.lock().await.trash_retention_days();
    app.sync.rank_gate = rank_gate;
    app.sync.store_guard = Some(store.lock().await.guard().clone());
    let [settled, standing] = notices;
    let set_aside = store.lock().await.take_set_aside_notice();
    if let Some(notice) = launch_notice([settled, standing, set_aside]) {
        app.tell(notice);
    }
    app.sync.account = account;

    let looped = run_event_loop(
        &mut app,
        &mut terminal,
        &mut input,
        &handler,
        Some(sync_event_rx),
        Some(store.clone()),
    )
    .await;
    end_sync(
        finish_tui(looped),
        &sync_cmd_tx,
        sync_handle,
        &client,
        |line| eprintln!("{line}"),
    )
    .await
}

/// Shut the sync service down once the TUI has `finished`, on its error path
/// too, and only then report that.
async fn end_sync(
    finished: Result<()>,
    sync_cmd_tx: &mpsc::Sender<sync::SyncCommand>,
    sync: tokio::task::JoinHandle<()>,
    client: &Client,
    say: impl FnMut(&str),
) -> Result<()> {
    let _ = sync_cmd_tx.send(sync::SyncCommand::Shutdown).await;
    let ended = async {
        let _ = sync.await;
        // A preview that quitting stopped may still be renewing the sign-in.
        client.refresh_finished().await;
    };
    wait_for_sync(ended, || client.is_refreshing(), say).await;
    finished
}

/// Wait for the sync task to end after quitting; it limits itself. The shell
/// gets a line when that takes a while. Ctrl-C ends the program: the terminal
/// is back in its normal mode and nothing catches the signal.
async fn wait_for_sync(
    sync: impl Future,
    refreshing: impl Fn() -> bool,
    mut say: impl FnMut(&str),
) {
    let mut sync = std::pin::pin!(sync);
    let mut said = Vec::new();
    let mut seen = None;
    let mut patience = std::time::Duration::from_secs(1);
    while tokio::time::timeout(patience, &mut sync).await.is_err() {
        let line = if refreshing() {
            "Finishing sign-in…"
        } else {
            "Sending your last changes…"
        };
        // Seen twice in a row: a renewal that has just ended ends the wait too.
        if seen == Some(line) && !said.contains(&line) {
            say(line);
            said.push(line);
        }
        seen = Some(line);
        patience = std::time::Duration::from_millis(250);
    }
}

/// The first status line: whose data was set aside or came back, the
/// account's standing, and the changes the start-up merge had to set aside.
fn launch_notice(parts: [Option<String>; 3]) -> Option<String> {
    let said: Vec<String> = parts.into_iter().flatten().collect();
    (!said.is_empty()).then(|| said.join(" · "))
}

/// Run TUI with mock data (no API connection needed)
pub(crate) async fn run_tui_with_mock(file: Option<String>) -> Result<()> {
    let mock_data = if let Some(path) = file {
        MockData::load_from_file(&path)?
    } else {
        MockData::load_default()?
    };

    info!(
        "Running with mock data: {} tasks, {} projects, {} areas",
        mock_data.tasks.len(),
        mock_data.projects.len(),
        mock_data.areas.len()
    );

    let mut workspace = WorkspaceData {
        areas: mock_data.areas,
        projects: mock_data.projects,
        tasks: mock_data.tasks,
        tags: mock_data.tags,
        plans: Vec::new(),
    };
    normalize_workspace_for_terminal(&mut workspace);

    let (mut terminal, mut input) = setup_terminal()?;
    let mut app = App::new_with_profile(workspace, None, ProfileUiState::mock(), SyncStatus::Mock);
    let handler = MockHandler;

    let looped = run_event_loop(&mut app, &mut terminal, &mut input, &handler, None, None).await;
    finish_tui(looped)?;

    Ok(())
}

fn fetch_sync_data_error(
    profile: &ResolvedProfile,
    env: &Environment,
    source: anyhow::Error,
) -> anyhow::Error {
    source.context(format!(
        "Failed to fetch startup sync data for online profile '{}' at {} in {env} environment",
        profile.display_name(),
        profile.root_dir.display()
    ))
}

fn profile_ui_state(profile: &ResolvedProfile, mode: AccountMode) -> ProfileUiState {
    ProfileUiState {
        slug: profile.slug().to_string(),
        name: profile.display_name().to_string(),
        mode,
        environment_label: if profile.config.mode == ProfileMode::Offline {
            None
        } else {
            Some(profile.environment.label().to_string())
        },
        username: profile.config.username.clone(),
    }
}

fn normalize_workspace_for_terminal(workspace: &mut WorkspaceData) {
    for area in &mut workspace.areas {
        area.name = emoji::normalize_emoji_widths(&area.name);
    }
    for project in &mut workspace.projects {
        project.name = emoji::normalize_emoji_widths(&project.name);
    }
    for task in &mut workspace.tasks {
        task.title = emoji::normalize_emoji_widths(&task.title);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::ProfileMode;
    use crate::{models, profile};
    use std::path::PathBuf;

    fn resolved_profile(root_dir: &str) -> ResolvedProfile {
        ResolvedProfile {
            config: profile::ProfileConfig {
                slug: "default".to_string(),
                name: "Default".to_string(),
                mode: ProfileMode::Online,
                environment: Some(Environment::Qa),
                username: None,
            },
            root_dir: PathBuf::from(root_dir),
            data_dir: profile::profile_data_dir(&PathBuf::from(root_dir), Environment::Qa),
            environment: Environment::Qa,
        }
    }

    #[test]
    fn unsaved_changes_are_not_called_saved_when_nobody_can_tell() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
        assert_eq!(unsynced_notice(store.unsynced()), None);
        std::fs::write(tmp.path().join("tasks.json"), "{").unwrap();
        let said = unsynced_notice(store.unsynced()).unwrap();
        assert!(said.starts_with("Couldn't check"), "{said}");
        let said = unsynced_notice(Err(crate::file_lock::Busy.into())).unwrap();
        assert!(said.contains("may not be"), "{said}");
    }

    #[test]
    fn fetch_sync_data_error_preserves_source_and_startup_context() {
        let profile = resolved_profile("/tmp/irkless-profile");
        let error =
            fetch_sync_data_error(&profile, &Environment::Qa, anyhow::anyhow!("upstream 401"));
        let message = format!("{error:#}");

        assert!(message.contains("Failed to fetch startup sync data"));
        assert!(message.contains("Default"));
        assert!(message.contains("/tmp/irkless-profile"));
        assert!(message.contains("qa environment"));
        assert!(message.contains("upstream 401"));
    }

    #[test]
    fn the_exit_counts_what_is_not_synced() {
        assert_eq!(unsynced_notice(Ok(0)), None);
        assert!(
            unsynced_notice(Ok(1))
                .unwrap()
                .starts_with("1 change isn't")
        );
        assert!(
            unsynced_notice(Ok(3))
                .unwrap()
                .starts_with("3 changes aren't")
        );
    }

    /// Offline too, where no pull ever looks for them.
    #[test]
    fn load_cache_stores_a_tag_that_is_only_on_a_task() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
        let left_behind = models::Tag {
            id: "typed".to_string(),
            name: "calls".to_string(),
            custom_color: Some("#6b7280".to_string()),
            text_color: Some("#ffffff".to_string()),
            ..models::Tag::default()
        };
        let task = models::Task {
            id: "t1".to_string(),
            tags: vec![left_behind],
            ..models::Task::default()
        };
        store.add_entity(task.clone()).unwrap();

        let (workspace, _) = load_cache(&store).unwrap();
        assert_eq!(workspace.tags[0].name, "calls");
        assert_eq!(workspace.tasks[0].tags[0].id, workspace.tags[0].id);

        // Not looked for again: that reads all tasks a second time.
        assert!(!has_forgotten_tag(&workspace));
        let mut copy_differs = workspace;
        copy_differs.tags[0].id = "typed".to_string();
        copy_differs.tasks = vec![task];
        assert!(!has_forgotten_tag(&copy_differs), "it is stored");
    }

    #[test]
    fn load_cache_refuses_a_corrupt_entity_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = Store::new_at(dir.path().to_path_buf()).unwrap();
        assert!(load_cache(&store).is_ok());

        let tasks = dir.path().join("tasks.json");
        std::fs::write(&tasks, "{not json").unwrap();
        let message = format!("{:#}", load_cache(&store).unwrap_err());

        assert!(message.contains("will not start"));
        assert!(message.contains(&tasks.display().to_string()));
        assert_eq!(std::fs::read_to_string(&tasks).unwrap(), "{not json");
    }

    #[test]
    fn load_cache_refuses_a_corrupt_collections_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = Store::new_at(dir.path().to_path_buf()).unwrap();
        std::fs::write(dir.path().join("collections.json"), "[1,").unwrap();
        let message = format!("{:#}", load_cache(&store).unwrap_err());
        assert!(message.contains("collections.json"));
    }

    /// The pre-2026-07-22 plain-array collections file is no longer
    /// migrated (store-api D1): start-up names it and leaves it alone.
    #[test]
    fn load_cache_refuses_a_legacy_collections_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = Store::new_at(dir.path().to_path_buf()).unwrap();
        let path = dir.path().join("collections.json");
        let legacy = r#"[{"id": "c1", "name": "Errands"}]"#;
        std::fs::write(&path, legacy).unwrap();

        let message = format!("{:#}", load_cache(&store).unwrap_err());

        assert!(message.contains("will not start"));
        assert!(message.contains(&path.display().to_string()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), legacy);
    }

    #[test]
    fn terminal_normalization_lives_at_runtime_boundary() {
        let area_name = "Area 👨‍👩‍👧‍👦".to_string();
        let project_name = "Project 👨‍👩‍👧‍👦".to_string();
        let task_title = "Task 👨‍👩‍👧‍👦".to_string();
        let mut workspace = WorkspaceData {
            areas: vec![models::Area {
                name: area_name.clone(),
                ..Default::default()
            }],
            projects: vec![models::Project {
                name: project_name.clone(),
                ..Default::default()
            }],
            tasks: vec![models::Task {
                title: task_title.clone(),
                ..Default::default()
            }],
            tags: vec![models::Tag {
                name: "Tag 👨‍👩‍👧‍👦".to_string(),
                ..Default::default()
            }],
            plans: Vec::new(),
        };

        normalize_workspace_for_terminal(&mut workspace);

        assert_eq!(
            workspace.areas[0].name,
            emoji::normalize_emoji_widths(&area_name)
        );
        assert_eq!(
            workspace.projects[0].name,
            emoji::normalize_emoji_widths(&project_name)
        );
        assert_eq!(
            workspace.tasks[0].title,
            emoji::normalize_emoji_widths(&task_title)
        );
        assert_eq!(workspace.tags[0].name, "Tag 👨‍👩‍👧‍👦");
    }

    /// The launch's full fetch brings every row in the current shape, so it
    /// marks the cache current; the first poll then needs no second snapshot.
    #[test]
    fn a_launch_snapshot_marks_the_store_shape_current() {
        use crate::core::sync_metadata::{PersistentSyncState, STORE_SHAPE};
        let tmp = tempfile::TempDir::new().unwrap();
        let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
        let old = PersistentSyncState {
            last_sync_time: Some("2026-12-01T00:00:00Z".to_string()),
            ..Default::default()
        };
        store.save_sync_state(&old).unwrap();
        let snapshot = || SyncData {
            server_time: Some("2026-12-27T00:00:00Z".to_string()),
            ..Default::default()
        };

        cache_full_snapshot(&store, snapshot()).unwrap();
        let state = store.load_sync_state().unwrap();
        assert_eq!(state.store_shape, STORE_SHAPE);
        assert_eq!(
            state.last_sync_time.as_deref(),
            Some("2026-12-27T00:00:00Z")
        );

        // A merge that failed leaves the marker for the poll's resync, and
        // the cursor where it was.
        store.save_sync_state(&old).unwrap();
        std::fs::write(tmp.path().join("tasks.json"), "{not valid json").unwrap();
        cache_full_snapshot(&store, snapshot()).unwrap();
        let state = store.load_sync_state().unwrap();
        assert_eq!(state.store_shape, 0);
        assert_eq!(state.last_sync_time, old.last_sync_time);
    }

    /// Any kind that didn't land counts, and a cache that was current is no
    /// longer.
    #[test]
    fn a_launch_merge_that_failed_in_part_does_not_advance_the_cursor() {
        use crate::core::sync_metadata::{PersistentSyncState, STORE_SHAPE};
        for file in ["collections.json", "plans.json"] {
            let tmp = tempfile::TempDir::new().unwrap();
            let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
            let old = PersistentSyncState {
                last_sync_time: Some("2026-12-01T00:00:00Z".to_string()),
                store_shape: STORE_SHAPE,
                ..Default::default()
            };
            store.save_sync_state(&old).unwrap();
            std::fs::write(tmp.path().join(file), "{not valid json").unwrap();

            cache_full_snapshot(
                &store,
                SyncData {
                    plans: Some(vec![]),
                    server_time: Some("2026-12-27T00:00:00Z".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();

            let state = store.load_sync_state().unwrap();
            assert_eq!(state.last_sync_time, old.last_sync_time, "{file}");
            assert_eq!(state.store_shape, 0, "{file}");
        }
    }

    #[test]
    fn the_launch_notice_joins_the_account_and_the_set_aside_words() {
        let some = |s: &str| Some(s.to_string());
        assert_eq!(launch_notice([None, None, None]), None);
        assert_eq!(launch_notice([None, some("a"), None]), some("a"));
        assert_eq!(launch_notice([some("a"), None, some("b")]), some("a · b"));
    }

    /// Quitting says what it waits for, once, and only if it takes a while.
    #[tokio::test]
    async fn a_long_wait_for_the_sync_is_explained_in_the_shell() {
        for (takes, lines) in [(1, vec![]), (1700, vec!["Finishing sign-in…"])] {
            let takes = std::time::Duration::from_millis(takes);
            let sync = tokio::spawn(tokio::time::sleep(takes));
            let mut said = Vec::new();
            wait_for_sync(sync, || true, |line| said.push(line.to_string())).await;
            assert_eq!(said, lines);
        }
    }

    /// A preview stopped by quitting while it renewed the sign-in: the same
    /// wait, and the same words, as for the sync. The TUI may have failed.
    #[tokio::test]
    async fn quitting_ends_the_sync_and_waits_for_the_sign_in_a_preview_renews() {
        use crate::api::test_server::{expired_client_for, serve_status_after, token_of};
        for failure in [None, Some("the terminal is gone")] {
            let reply = r#"{"access_token":"fresh","expires_in":3600}"#;
            let (base, received, answer) = serve_status_after("200 OK", reply).await;
            let (client, _tokens) = expired_client_for(base);
            let client = Arc::new(client);
            let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
            let running = client.clone();
            tokio::spawn(async move {
                let stopped = async {
                    let _ = stopped.await;
                };
                running
                    .run_until(running.refresh_token_if_due(), stopped)
                    .await
            });
            received.await.unwrap();
            drop(stop);
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                let _ = answer.send(());
            });
            let (commands, mut received) = mpsc::channel(1);
            let shut_down = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let seen = shut_down.clone();
            let sync = tokio::spawn(async move {
                let command = received.recv().await;
                let shutdown = matches!(command, Some(sync::SyncCommand::Shutdown));
                seen.store(shutdown, std::sync::atomic::Ordering::Relaxed);
            });

            let finished = failure.map_or(Ok(()), |why| Err(anyhow::anyhow!(why)));
            let mut said = Vec::new();
            let say = |line: &str| said.push(line.to_string());
            let ended = end_sync(finished, &commands, sync, &client, say).await;

            assert_eq!(ended.err().map(|e| e.to_string()).as_deref(), failure);
            assert!(shut_down.load(std::sync::atomic::Ordering::Relaxed));
            assert_eq!(said, ["Finishing sign-in…"]);
            assert_eq!(token_of(&client).as_deref(), Some("fresh"));
        }
    }
}
