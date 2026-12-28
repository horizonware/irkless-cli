//! User profile resolution and profile-scoped paths.
//!
//! Profiles isolate local data, workspace/config state, and auth tokens under
//! `~/.irkless/profiles/{slug}/`.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::environment::Environment;
use crate::file_lock::FileLock;
use crate::fs_security::{
    ensure_private_dir, open_private_dir, replace_private_file, set_private_file_permissions,
};

const PROFILE_FILE: &str = "profile.json";
pub(crate) const DEFAULT_PROFILE_SLUG: &str = "default";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ProfileMode {
    Online,
    Offline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProfileConfig {
    pub slug: String,
    pub name: String,
    #[serde(default = "default_mode")]
    pub mode: ProfileMode,
    #[serde(default)]
    pub environment: Option<Environment>,
    #[serde(default)]
    pub username: Option<String>,
}

impl ProfileConfig {
    pub(crate) fn default_profile() -> Self {
        Self {
            slug: DEFAULT_PROFILE_SLUG.to_string(),
            name: "Default".to_string(),
            mode: ProfileMode::Online,
            environment: None,
            username: None,
        }
    }
}

const fn default_mode() -> ProfileMode {
    ProfileMode::Online
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedProfile {
    pub config: ProfileConfig,
    pub root_dir: PathBuf,
    pub data_dir: PathBuf,
    pub environment: Environment,
}

impl ResolvedProfile {
    pub(crate) fn is_offline(&self) -> bool {
        self.config.mode == ProfileMode::Offline
    }

    pub(crate) fn display_name(&self) -> &str {
        &self.config.name
    }

    pub(crate) fn slug(&self) -> &str {
        &self.config.slug
    }
}

pub(crate) fn irkless_dir() -> Result<PathBuf> {
    Ok(dirs::home_dir()
        .context("Could not determine home directory")?
        .join(".irkless"))
}

pub(crate) fn profiles_dir() -> Result<PathBuf> {
    let path = irkless_dir()?.join("profiles");
    open_private_dir(&path)?;
    Ok(path)
}

pub(crate) fn resolve_profile(slug: &str, cli_env: Option<Environment>) -> Result<ResolvedProfile> {
    validate_profile_slug(slug)?;
    let profile_root = profiles_dir()?.join(slug);
    let profile_path = profile_root.join(PROFILE_FILE);

    if !profile_path.exists() {
        if slug == DEFAULT_PROFILE_SLUG {
            create_default_profile_at(&profile_root)?;
        } else {
            anyhow::bail!(
                "Profile '{slug}' does not exist. Create it with `irkless --new-profile \"Name\"`."
            );
        }
    }

    sweep_temps(&profile_root);
    let config = load_profile_config(&profile_root)?;
    let environment = cli_env.or(config.environment).unwrap_or(Environment::Prod);
    migrate_flat_profile_data(
        &profile_root,
        config.environment.unwrap_or(Environment::Prod),
    )?;
    let data_dir = profile_data_dir(&profile_root, environment);
    open_data_dir(&data_dir)
        .with_context(|| format!("Failed to create profile data dir: {}", data_dir.display()))?;

    Ok(ResolvedProfile {
        config,
        root_dir: profile_root,
        data_dir,
        environment,
    })
}

pub(crate) fn create_profile_interactive(
    name: &str,
    cli_env: Option<Environment>,
) -> Result<ResolvedProfile> {
    let base_slug = slugify(name);
    let profile_root = unique_profile_root(&base_slug)?;
    ensure_private_dir(&profile_root.join("data"))
        .with_context(|| format!("Failed to create profile dir: {}", profile_root.display()))?;

    let mode = prompt_profile_mode()?;
    let environment = cli_env.filter(|env| *env != Environment::Prod);
    let username = if mode == ProfileMode::Online {
        let input = prompt("Username/email (optional): ")?;
        if input.is_empty() { None } else { Some(input) }
    } else {
        None
    };

    let config = ProfileConfig {
        slug: profile_root
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&base_slug)
            .to_string(),
        name: name.trim().to_string(),
        mode,
        environment,
        username,
    };
    save_profile_config(&profile_root, &config)?;
    resolve_profile(&config.slug, cli_env)
}

/// Remove what crashed writes of the profile's files left.
fn sweep_temps(profile_root: &Path) {
    let all = [Environment::Prod, Environment::Qa, Environment::Dev];
    let sessions = all.map(|env| format!("auth.{}.json", env.label()));
    let mut names: Vec<&str> = sessions.iter().map(String::as_str).collect();
    names.push(PROFILE_FILE);
    crate::fs_security::sweep_old_temps(profile_root, &names);
}

/// It may be missing because another process is just moving it.
fn open_data_dir(data_dir: &Path) -> Result<()> {
    let _held = if data_dir.exists() {
        None
    } else {
        Some(FileLock::of_data(data_dir).hold()?)
    };
    open_private_dir(data_dir)
}

fn create_default_profile_at(profile_root: &Path) -> Result<()> {
    let _held = FileLock::of_profile(profile_root).hold()?;
    // Another process may have been first.
    if profile_root.join(PROFILE_FILE).exists() {
        return Ok(());
    }
    ensure_private_dir(&profile_root.join("data")).with_context(|| {
        format!(
            "Failed to create default profile dir: {}",
            profile_root.display()
        )
    })?;
    let config = ProfileConfig::default_profile();
    save_profile_config(profile_root, &config)
}

pub(crate) fn load_profile_config(profile_root: &Path) -> Result<ProfileConfig> {
    let path = profile_root.join(PROFILE_FILE);
    let text = fs::read_to_string(&path)
        .with_context(|| format!("Failed to read profile config: {}", path.display()))?;
    let mut config: ProfileConfig = serde_json::from_str(&text)
        .with_context(|| format!("Failed to parse profile config: {}", path.display()))?;
    if config.slug.trim().is_empty() {
        config.slug = DEFAULT_PROFILE_SLUG.to_string();
    }
    if config.name.trim().is_empty() {
        config.name = config.slug.clone();
    }
    Ok(config)
}

/// Change `profile.json` as it is now.
pub(crate) fn update_profile_config(
    profile_root: &Path,
    change: impl FnOnce(&mut ProfileConfig),
) -> Result<()> {
    let _held = FileLock::of_profile(profile_root).hold()?;
    let mut config = load_profile_config(profile_root)?;
    change(&mut config);
    save_profile_config(profile_root, &config)
}

fn save_profile_config(profile_root: &Path, config: &ProfileConfig) -> Result<()> {
    ensure_private_dir(profile_root)
        .with_context(|| format!("Failed to create profile dir: {}", profile_root.display()))?;
    let json = serde_json::to_string_pretty(config)?;
    // Follow a symlinked profile.json (dotfile managers) to the file it
    // names, so the replacement doesn't swap the link for a plain file.
    let path = profile_root.join(PROFILE_FILE);
    let target = fs::canonicalize(&path).unwrap_or(path);
    replace_private_file(&target, json)
}

fn unique_profile_root(base_slug: &str) -> Result<PathBuf> {
    let root = profiles_dir()?;
    ensure_private_dir(&root)?;
    free_dir(&root, base_slug)
}

/// Create the directory `name`, or `name-2` and so on: only this caller gets
/// it, whoever else asks at the same time.
fn free_dir(root: &Path, name: &str) -> Result<PathBuf> {
    let mut candidate = root.join(name);
    let mut n = 2;
    loop {
        match fs::create_dir(&candidate) {
            Ok(()) => {
                ensure_private_dir(&candidate)?;
                return Ok(candidate);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                candidate = root.join(format!("{name}-{n}"));
                n += 1;
            }
            Err(e) => {
                return Err(e).with_context(|| format!("Failed to create {}", candidate.display()));
            }
        }
    }
}

fn validate_profile_slug(slug: &str) -> Result<()> {
    if slug.is_empty()
        || slug == "."
        || slug == ".."
        || !slug
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
    {
        anyhow::bail!("Invalid profile slug '{slug}'. Use letters, numbers, and '-' only.");
    }
    Ok(())
}

pub(crate) fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "profile".to_string()
    } else {
        slug
    }
}

fn prompt_profile_mode() -> Result<ProfileMode> {
    loop {
        let input = prompt("Mode [online/offline] (online): ")?;
        match input.to_ascii_lowercase().as_str() {
            "" | "online" | "o" => return Ok(ProfileMode::Online),
            "offline" | "local" | "l" => return Ok(ProfileMode::Offline),
            _ => println!("Please enter 'online' or 'offline'."),
        }
    }
}

fn prompt(label: &str) -> Result<String> {
    print!("{label}");
    io::stdout().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    Ok(input.trim().to_string())
}

/// A profile's cache directory for one environment.
///
/// Cached entities are per-environment: prod, qa and dev each hold a different
/// copy of "your data", and a profile can be pointed at any of them with `--qa`
/// / `--dev`. They lived in one shared `data/` directory until the layout below
/// replaced it, which meant switching environment on a profile silently
/// replaced the other environment's cache on the next sync.
pub(crate) fn profile_data_dir(profile_root: &Path, env: Environment) -> PathBuf {
    profile_root.join("data").join(env.label())
}

fn files_in(dir: &Path) -> Result<Vec<PathBuf>> {
    let entries = fs::read_dir(dir)?.filter_map(std::result::Result::ok);
    let paths = entries.map(|entry| entry.path());
    Ok(paths.filter(|path| path.is_file()).collect())
}

/// Move a pre-segmentation `data/*.json` cache into `data/<env>/`.
///
/// `env` is the profile's *configured* environment (prod when unset), never the
/// `--qa` / `--dev` override for this run: the flat directory was written before
/// per-environment caches existed, so it belongs to the environment the profile
/// itself points at — filing it under whichever flag happens to be passed today
/// is how the cache got clobbered in the first place.
fn migrate_flat_profile_data(profile_root: &Path, env: Environment) -> Result<()> {
    let flat = profile_root.join("data");
    if !flat.exists() {
        return Ok(());
    }
    if files_in(&flat)?.is_empty() {
        return Ok(());
    }

    let _profile = FileLock::of_profile(profile_root).hold()?;
    let _data = FileLock::of_data(&profile_data_dir(profile_root, env)).hold()?;
    // Another process may have moved them by now.
    let stragglers = files_in(&flat)?;
    let target = profile_data_dir(profile_root, env);
    ensure_private_dir(&target)?;
    for path in stragglers {
        let Some(name) = path.file_name() else {
            continue;
        };
        let dest = target.join(name);
        if dest.exists() {
            // The environment already has its own copy; the flat file is the
            // older of the two, so drop it rather than overwrite.
            fs::remove_file(&path)?;
            continue;
        }
        fs::rename(&path, &dest)
            .with_context(|| format!("Failed to move {} to {}", path.display(), dest.display()))?;
        set_private_file_permissions(&dest)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_normalizes_names() {
        assert_eq!(slugify("Account 2"), "account-2");
        assert_eq!(slugify("  Local-only!  "), "local-only");
        assert_eq!(slugify("..."), "profile");
    }

    #[test]
    fn a_free_directory_goes_to_one_caller_only() {
        let root = tempfile::TempDir::new().unwrap();
        let got: std::collections::HashSet<PathBuf> = std::thread::scope(|s| {
            let all: Vec<_> = (0..8)
                .map(|_| s.spawn(|| free_dir(root.path(), "work").unwrap()))
                .collect();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(got.len(), 8);
    }

    #[test]
    fn changes_to_the_config_at_once_are_all_kept() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut config = ProfileConfig::default_profile();
        config.name = String::from("n");
        save_profile_config(dir.path(), &config).unwrap();
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| update_profile_config(dir.path(), |c| c.name.push('x')).unwrap());
            }
        });
        let name = load_profile_config(dir.path()).unwrap().name;
        assert_eq!(name, "nxxxxxxxx");
    }

    #[test]
    fn saving_the_config_replaces_the_file_instead_of_rewriting_it() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut config = ProfileConfig::default_profile();
        save_profile_config(dir.path(), &config).unwrap();
        let old = dir.path().join("old");
        fs::hard_link(dir.path().join(PROFILE_FILE), &old).unwrap();

        config.username = Some("me@example.com".to_string());
        save_profile_config(dir.path(), &config).unwrap();

        assert!(!fs::read_to_string(&old).unwrap().contains("me@example.com"));
        assert_eq!(load_profile_config(dir.path()).unwrap(), config);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_config_stays_a_symlink() {
        let dir = tempfile::TempDir::new().unwrap();
        let elsewhere = tempfile::TempDir::new().unwrap();
        let real = elsewhere.path().join("mine.json");
        fs::write(&real, "{}").unwrap();
        let link = dir.path().join(PROFILE_FILE);
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let config = ProfileConfig::default_profile();
        save_profile_config(dir.path(), &config).unwrap();

        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(fs::read_to_string(&real).unwrap().contains("Default"));
    }

    #[test]
    fn validate_profile_slug_rejects_path_traversal_and_separators() {
        for slug in [
            "",
            ".",
            "..",
            "../default",
            "work/dev",
            "/tmp/x",
            "work_dev",
        ] {
            assert!(validate_profile_slug(slug).is_err(), "{slug} should fail");
        }
        assert!(validate_profile_slug("default").is_ok());
        assert!(validate_profile_slug("work-2").is_ok());
    }

    #[test]
    fn profile_data_dir_is_scoped_per_environment() {
        let root = Path::new("/tmp/profile");
        assert_eq!(
            profile_data_dir(root, Environment::Prod),
            root.join("data").join("prod")
        );
        assert_ne!(
            profile_data_dir(root, Environment::Prod),
            profile_data_dir(root, Environment::Dev)
        );
    }

    #[test]
    fn flat_cache_migrates_into_the_profiles_configured_environment() {
        let dir = tempfile::TempDir::new().unwrap();
        let flat = dir.path().join("data");
        fs::create_dir_all(&flat).unwrap();
        fs::write(flat.join("tasks.json"), "[{\"id\":\"t1\"}]").unwrap();
        fs::write(flat.join("areas.json"), "[]").unwrap();

        // Configured env is prod even though this run might pass --dev; the
        // flat cache predates per-env dirs, so it belongs to prod.
        migrate_flat_profile_data(dir.path(), Environment::Prod).unwrap();

        let moved = flat.join("prod").join("tasks.json");
        assert_eq!(fs::read_to_string(&moved).unwrap(), "[{\"id\":\"t1\"}]");
        assert!(flat.join("prod").join("areas.json").exists());
        assert!(!flat.join("tasks.json").exists());
        // A dev sync now writes somewhere else entirely.
        assert!(!flat.join("dev").exists());
    }

    #[test]
    fn flat_cache_migration_is_idempotent_and_keeps_existing_env_copy() {
        let dir = tempfile::TempDir::new().unwrap();
        let flat = dir.path().join("data");
        fs::create_dir_all(flat.join("prod")).unwrap();
        fs::write(flat.join("tasks.json"), "old").unwrap();
        fs::write(flat.join("prod").join("tasks.json"), "current").unwrap();

        migrate_flat_profile_data(dir.path(), Environment::Prod).unwrap();
        migrate_flat_profile_data(dir.path(), Environment::Prod).unwrap();

        assert_eq!(
            fs::read_to_string(flat.join("prod").join("tasks.json")).unwrap(),
            "current"
        );
        assert!(!flat.join("tasks.json").exists());
    }

    #[test]
    fn profile_config_defaults_environment_to_none() {
        let cfg: ProfileConfig =
            serde_json::from_str(r#"{"slug":"default","name":"Default","mode":"online"}"#).unwrap();
        assert_eq!(cfg.environment, None);
        assert_eq!(cfg.mode, ProfileMode::Online);
    }

    #[test]
    fn save_and_load_profile_config_roundtrip() {
        let dir = tempfile::TempDir::new().unwrap();
        let cfg = ProfileConfig {
            slug: "work".into(),
            name: "Work".into(),
            mode: ProfileMode::Online,
            environment: Some(Environment::Qa),
            username: Some("me@example.com".into()),
        };
        save_profile_config(dir.path(), &cfg).unwrap();
        let loaded = load_profile_config(dir.path()).unwrap();
        assert_eq!(loaded, cfg);
    }
}
