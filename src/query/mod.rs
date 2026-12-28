//! Non-interactive CLI query interface.
//!
//! Provides subcommands for querying entities and GTD views from
//! the local JSON store, with filtering, sorting, and formatting options.

pub(crate) mod collections;
pub(crate) mod filter;
pub(crate) mod format;
pub(crate) mod recurring;
pub(crate) mod trash;
pub(crate) mod trash_bands;
pub(crate) mod views;

use anyhow::Result;
use clap::{Args, Subcommand, ValueEnum};

use crate::api::Client;
use crate::core::workspace::WorkspaceData;
use crate::models::{Area, Project, Tag, Task};
use crate::profile::ResolvedProfile;
use crate::store::Store;

// ---------------------------------------------------------------------------
// Shared clap Args
// ---------------------------------------------------------------------------

#[derive(Args, Clone, Debug)]
pub(crate) struct FilterArgs {
    /// Text filter (case-insensitive substring match on title/name/notes)
    #[arg(long)]
    pub filter: Option<String>,

    /// Show only flagged items
    #[arg(long)]
    pub flagged: bool,

    /// Show only overdue items
    #[arg(long)]
    pub overdue: bool,

    /// Filter by area (UUID or name substring)
    #[arg(long)]
    pub area: Option<String>,

    /// Filter by project (UUID or name substring)
    #[arg(long)]
    pub project: Option<String>,

    /// Filter by tag (name substring)
    #[arg(long)]
    pub tag: Option<String>,

    /// Show items with due/defer date before this date (YYYY-MM-DD)
    #[arg(long)]
    pub before: Option<String>,

    /// Show items with due/defer date after this date (YYYY-MM-DD)
    #[arg(long)]
    pub after: Option<String>,
}

#[derive(Args, Clone, Debug)]
pub(crate) struct OutputArgs {
    /// Output format
    #[arg(long, value_enum, default_value_t = OutputFormat::Plain)]
    pub format: OutputFormat,

    /// Comma-separated list of fields to include (table/json only)
    #[arg(long)]
    pub fields: Option<String>,

    /// Compact JSON output (one object per line, NDJSON)
    #[arg(long)]
    pub compact: bool,

    /// Output only the count of matching items
    #[arg(long)]
    pub count: bool,
}

#[derive(Args, Clone, Debug)]
pub(crate) struct SortArgs {
    /// Sort field (default: order/lexorank)
    #[arg(long, value_enum)]
    pub sort: Option<SortField>,

    /// Reverse sort order
    #[arg(long)]
    pub reverse: bool,
}

#[derive(Clone, Debug, ValueEnum)]
pub(crate) enum OutputFormat {
    Plain,
    Json,
    Table,
}

#[derive(Clone, Debug, ValueEnum)]
pub(crate) enum SortField {
    Title,
    DueDate,
    CreatedAt,
    Order,
}

/// Which date a `forecast` window is measured against.
#[derive(Clone, Debug, Default, ValueEnum)]
pub(crate) enum DateBasis {
    /// Due date only (default)
    #[default]
    Due,
    /// Defer / start date only
    Defer,
    /// Either due or defer date
    Either,
}

// ---------------------------------------------------------------------------
// Sync flag
// ---------------------------------------------------------------------------

#[derive(Args, Clone, Debug)]
pub(crate) struct SyncFlag {
    /// Pull latest data from API before querying
    #[arg(long)]
    pub sync: bool,
}

// ---------------------------------------------------------------------------
// Subcommands
// ---------------------------------------------------------------------------

#[derive(Subcommand)]
pub(crate) enum QueryCommand {
    /// Query tasks
    Tasks {
        #[command(flatten)]
        filter: FilterArgs,
        #[command(flatten)]
        output: OutputArgs,
        #[command(flatten)]
        sort: SortArgs,
        #[command(flatten)]
        sync_flag: SyncFlag,
    },
    /// Query projects
    Projects {
        #[command(flatten)]
        filter: FilterArgs,
        #[command(flatten)]
        output: OutputArgs,
        #[command(flatten)]
        sort: SortArgs,
        #[command(flatten)]
        sync_flag: SyncFlag,
    },
    /// Query areas
    Areas {
        #[command(flatten)]
        output: OutputArgs,
        #[command(flatten)]
        sort: SortArgs,
        #[command(flatten)]
        sync_flag: SyncFlag,
    },
    /// Query tags
    Tags {
        /// Show task count per tag (plain/json gain a count column/field)
        #[arg(long)]
        counts: bool,
        #[command(flatten)]
        output: OutputArgs,
        #[command(flatten)]
        sort: SortArgs,
        #[command(flatten)]
        sync_flag: SyncFlag,
    },
    /// Tasks carrying a given tag (sugar for `tasks --tag <NAME>`)
    Tag {
        /// Tag name (case-insensitive substring match)
        name: String,
        #[command(flatten)]
        filter: FilterArgs,
        #[command(flatten)]
        output: OutputArgs,
        #[command(flatten)]
        sort: SortArgs,
        #[command(flatten)]
        sync_flag: SyncFlag,
    },
    /// Forecast — tasks due within an interval (default: next 7 days, by due date)
    Forecast {
        /// Horizon in days from today (inclusive)
        #[arg(long, default_value_t = 7)]
        days: i64,
        /// Which date the horizon applies to
        #[arg(long, value_enum, default_value_t = DateBasis::Due)]
        by: DateBasis,
        #[command(flatten)]
        filter: FilterArgs,
        #[command(flatten)]
        output: OutputArgs,
        #[command(flatten)]
        sort: SortArgs,
        #[command(flatten)]
        sync_flag: SyncFlag,
    },
    /// Projects due for review (never-reviewed, overdue, or due soon)
    Review {
        /// Also include projects whose next review falls within this many days
        #[arg(long)]
        within: Option<i64>,
        #[command(flatten)]
        filter: FilterArgs,
        #[command(flatten)]
        output: OutputArgs,
        #[command(flatten)]
        sort: SortArgs,
        #[command(flatten)]
        sync_flag: SyncFlag,
    },
    /// Today view — tasks marked for today
    Today {
        #[command(flatten)]
        filter: FilterArgs,
        #[command(flatten)]
        output: OutputArgs,
        #[command(flatten)]
        sort: SortArgs,
        #[command(flatten)]
        sync_flag: SyncFlag,
    },
    /// Inbox view — unprocessed tasks
    Inbox {
        #[command(flatten)]
        filter: FilterArgs,
        #[command(flatten)]
        output: OutputArgs,
        #[command(flatten)]
        sort: SortArgs,
        #[command(flatten)]
        sync_flag: SyncFlag,
    },
    /// Anytime view — tasks available anytime
    Anytime {
        #[command(flatten)]
        filter: FilterArgs,
        #[command(flatten)]
        output: OutputArgs,
        #[command(flatten)]
        sort: SortArgs,
        #[command(flatten)]
        sync_flag: SyncFlag,
    },
    /// Upcoming view — scheduled tasks
    Upcoming {
        #[command(flatten)]
        filter: FilterArgs,
        #[command(flatten)]
        output: OutputArgs,
        #[command(flatten)]
        sort: SortArgs,
        #[command(flatten)]
        sync_flag: SyncFlag,
    },
    /// Someday view — someday/maybe tasks
    Someday {
        #[command(flatten)]
        filter: FilterArgs,
        #[command(flatten)]
        output: OutputArgs,
        #[command(flatten)]
        sort: SortArgs,
        #[command(flatten)]
        sync_flag: SyncFlag,
    },
    /// Waiting view — tasks waiting on others
    Waiting {
        #[command(flatten)]
        filter: FilterArgs,
        #[command(flatten)]
        output: OutputArgs,
        #[command(flatten)]
        sort: SortArgs,
        #[command(flatten)]
        sync_flag: SyncFlag,
    },
    /// Delegated view — tasks assigned to others
    Delegated {
        #[command(flatten)]
        filter: FilterArgs,
        #[command(flatten)]
        output: OutputArgs,
        #[command(flatten)]
        sort: SortArgs,
        #[command(flatten)]
        sync_flag: SyncFlag,
    },
    /// Logbook view — completed tasks
    Logbook {
        #[command(flatten)]
        filter: FilterArgs,
        #[command(flatten)]
        output: OutputArgs,
        #[command(flatten)]
        sort: SortArgs,
        #[command(flatten)]
        sync_flag: SyncFlag,
    },
}

// ---------------------------------------------------------------------------
// Data loading context
// ---------------------------------------------------------------------------

pub(crate) struct QueryData {
    pub tasks: Vec<Task>,
    pub projects: Vec<Project>,
    pub areas: Vec<Area>,
    pub tags: Vec<Tag>,
}

impl QueryData {
    pub(crate) fn load(store: &Store) -> Result<Self> {
        let workspace = store.load_workspace()?;
        Ok(Self::from_workspace(
            workspace,
            store.trash_retention_days(),
        ))
    }

    /// Headless commands see live rows only — trashed tasks and projects are
    /// partitioned out here so no query has to filter them itself. So are
    /// recurring templates and their checklist rows: the series' hidden
    /// source rows, never listed or counted (only instances are).
    pub(crate) fn from_workspace(workspace: WorkspaceData, retention_days: u32) -> Self {
        let now = chrono::Utc::now();
        let (mut tasks, _) = trash::partition_tasks(workspace.tasks, now, retention_days);
        tasks.retain(|t| !t.is_template);
        let (projects, _) = trash::partition_projects(workspace.projects, now, retention_days);
        Self {
            tasks,
            projects,
            areas: workspace.areas,
            tags: workspace.tags,
        }
    }
}

impl From<WorkspaceData> for QueryData {
    fn from(workspace: WorkspaceData) -> Self {
        Self::from_workspace(workspace, trash::DEFAULT_RETENTION_DAYS)
    }
}

/// Perform a sync pull if --sync was passed.
pub(crate) async fn maybe_sync(profile: &ResolvedProfile, do_sync: bool) -> Result<()> {
    if !do_sync {
        return Ok(());
    }
    if profile.is_offline() {
        anyhow::bail!("--sync is not available for offline profiles.");
    }
    let env = &profile.environment;
    let client = Client::new(env.base_url())
        .with_environment(*env)
        .with_token_dir(profile.root_dir.clone());
    if !crate::api::token_store::load_client_auth(&client, env)? {
        anyhow::bail!("--sync requires authentication. Run 'irkless login' first.");
    }

    crate::auth_commands::note_signs(profile)?;
    let never = crate::auth_commands::Asking::Never;
    let settled = crate::auth_commands::settle_account(profile, &client, never).await?;
    if let Some(notice) = settled.notice {
        eprintln!("{notice}");
    }
    let store = Store::new_at(profile.data_dir.clone())?;
    store.require_owner(&settled.account_id)?;
    let wait = std::time::Duration::from_secs(10);
    let Some(_turn) = crate::sync::wait_for_turn(&profile.data_dir, wait).await else {
        anyhow::bail!(
            "Another irkless window or command is syncing this profile and takes long. Leave out \
             --sync to see the data as it is here, or try again"
        );
    };
    let sync_data = crate::sync::RemoteSyncApi::fetch_full_snapshot(&client).await?;
    let merged = merge_pulled(&store, sync_data);
    if merged.is_ok() {
        eprintln!("✓ Synced from server");
    }
    // Also after a merge that failed part-way: an earlier part may have set
    // changes aside.
    if let Some(notice) = store.take_set_aside_notice() {
        eprintln!("{notice}");
    }
    merged
}

fn merge_pulled(store: &Store, sync_data: crate::api::wire::SyncData) -> Result<()> {
    let _held = store.hold()?;
    store.merge_workspace_from_server(WorkspaceData {
        tasks: sync_data.tasks,
        projects: sync_data.projects,
        areas: sync_data.areas,
        tags: sync_data.tags,
        plans: Vec::new(),
    })?;
    store.adopt_plans_snapshot(sync_data.plans)
}

// ---------------------------------------------------------------------------
// Dispatcher
// ---------------------------------------------------------------------------

pub(crate) async fn execute(cmd: QueryCommand, profile: &ResolvedProfile) -> Result<()> {
    match &cmd {
        QueryCommand::Tasks { sync_flag, .. }
        | QueryCommand::Projects { sync_flag, .. }
        | QueryCommand::Areas { sync_flag, .. }
        | QueryCommand::Tags { sync_flag, .. }
        | QueryCommand::Today { sync_flag, .. }
        | QueryCommand::Inbox { sync_flag, .. }
        | QueryCommand::Anytime { sync_flag, .. }
        | QueryCommand::Upcoming { sync_flag, .. }
        | QueryCommand::Someday { sync_flag, .. }
        | QueryCommand::Waiting { sync_flag, .. }
        | QueryCommand::Delegated { sync_flag, .. }
        | QueryCommand::Logbook { sync_flag, .. }
        | QueryCommand::Tag { sync_flag, .. }
        | QueryCommand::Forecast { sync_flag, .. }
        | QueryCommand::Review { sync_flag, .. } => {
            maybe_sync(profile, sync_flag.sync).await?;
        }
    }

    let mut store = crate::auth_commands::open_shown_store(profile)?;
    let cfg = crate::config::load_config(&profile.data_dir);
    store.resolve_trash_retention_days(cfg.trash_retention_days)?;
    let data = QueryData::load(&store)?;

    run_query(cmd, &data);
    Ok(())
}

/// Entity queries (tasks, projects, areas, tags, forecast, review). Anything
/// else is a view shortcut and is passed on.
fn run_query(cmd: QueryCommand, data: &QueryData) {
    match cmd {
        // -- Entity queries --
        QueryCommand::Tasks {
            filter,
            output,
            sort,
            ..
        } => {
            let tasks = filter::apply_task_filters(data, &filter);
            output_task_view(tasks, true, data, None, &sort, &output);
        }
        QueryCommand::Projects {
            filter,
            output,
            sort,
            ..
        } => {
            let projects = filter::apply_project_filters(data, &filter);
            let projects = filter::sort_projects(projects, &sort);
            format::output_projects(&projects, &output, data);
        }
        QueryCommand::Areas { output, sort, .. } => {
            let areas = filter::sort_areas(data.areas.clone(), &sort);
            format::output_areas(&areas, &output, data);
        }
        QueryCommand::Tags {
            counts,
            output,
            sort,
            ..
        } => {
            let tags = filter::sort_tags(data.tags.clone(), &sort);
            if counts {
                format::output_tag_counts(&tags, &output, data);
            } else {
                format::output_tags(&tags, &output, data);
            }
        }
        QueryCommand::Tag {
            name,
            mut filter,
            output,
            sort,
            ..
        } => {
            filter.tag = Some(name);
            let tasks = filter::apply_task_filters(data, &filter);
            output_task_view(tasks, true, data, None, &sort, &output);
        }
        QueryCommand::Forecast {
            days,
            by,
            filter,
            output,
            sort,
            ..
        } => {
            let tasks = filter::apply_forecast(data.tasks.clone(), days, &by);
            output_task_view(tasks, true, data, Some(&filter), &sort, &output);
        }
        QueryCommand::Review {
            within,
            filter,
            output,
            sort,
            ..
        } => {
            let projects = filter::review_due(&data.projects, within);
            let projects = filter::apply_project_filters_to(projects, data, &filter);
            let projects = filter::sort_projects(projects, &sort);
            format::output_projects(&projects, &output, data);
        }
        other => run_view_query(other, data),
    }
}

/// The GTD view shortcuts, each a stored view over the task list.
fn run_view_query(cmd: QueryCommand, data: &QueryData) {
    match cmd {
        QueryCommand::Today {
            filter,
            output,
            sort,
            ..
        } => output_task_view(
            views::today(&data.tasks),
            false,
            data,
            Some(&filter),
            &sort,
            &output,
        ),
        QueryCommand::Inbox {
            filter,
            output,
            sort,
            ..
        } => output_task_view(
            views::inbox(&data.tasks),
            false,
            data,
            Some(&filter),
            &sort,
            &output,
        ),
        QueryCommand::Anytime {
            filter,
            output,
            sort,
            ..
        } => output_task_view(
            views::anytime(&data.tasks),
            true,
            data,
            Some(&filter),
            &sort,
            &output,
        ),
        QueryCommand::Upcoming {
            filter,
            output,
            sort,
            ..
        } => output_task_view(
            views::upcoming(&data.tasks),
            true,
            data,
            Some(&filter),
            &sort,
            &output,
        ),
        QueryCommand::Someday {
            filter,
            output,
            sort,
            ..
        } => output_task_view(
            views::someday(&data.tasks),
            false,
            data,
            Some(&filter),
            &sort,
            &output,
        ),
        QueryCommand::Waiting {
            filter,
            output,
            sort,
            ..
        } => output_task_view(
            views::waiting(&data.tasks),
            false,
            data,
            Some(&filter),
            &sort,
            &output,
        ),
        QueryCommand::Delegated {
            filter,
            output,
            sort,
            ..
        } => output_task_view(
            views::delegated(&data.tasks),
            false,
            data,
            Some(&filter),
            &sort,
            &output,
        ),
        QueryCommand::Logbook {
            filter,
            output,
            sort,
            ..
        } => output_task_view(
            views::logbook(&data.tasks),
            false,
            data,
            Some(&filter),
            &sort,
            &output,
        ),
        // Entity queries never reach here — `run_query` handles them.
        _ => {}
    }
}

/// Shared tail for every task-listing query: filter, optionally collapse
/// recurring instances down to one row, sort, print.
fn output_task_view(
    tasks: Vec<Task>,
    collapse_recurring: bool,
    data: &QueryData,
    filter: Option<&FilterArgs>,
    sort: &SortArgs,
    output: &OutputArgs,
) {
    let tasks = match filter {
        Some(filter) => filter::apply_task_filters_to(tasks, data, filter),
        // Already filtered by the caller (the entity queries filter first).
        None => tasks,
    };
    let tasks = if collapse_recurring {
        recurring::collapse_recurring(tasks)
    } else {
        tasks
    };
    let tasks = filter::sort_tasks(tasks, sort);
    format::output_tasks(&tasks, output, data);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Task;

    #[test]
    fn a_pull_that_fails_part_way_still_has_its_set_aside_changes_to_tell() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
        let task = Task {
            id: "t1".to_string(),
            ..Task::default()
        };
        store.merge_snapshot(vec![task]).unwrap();
        store
            .update_entity::<Task>("t1", |t| t.title = "Mine".to_string())
            .unwrap();
        std::fs::write(tmp.path().join("plans.json"), "not json").unwrap();
        let pulled = crate::api::wire::SyncData {
            plans: Some(Vec::new()),
            ..Default::default()
        };

        assert!(merge_pulled(&store, pulled).is_err());

        assert!(store.has_set_aside_notice());
    }
}
