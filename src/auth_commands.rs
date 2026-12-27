//! The account subcommands (`login`, `logout`, `status`) and the online
//! client bootstrap the TUI shares with them: cached-token or credential
//! login. Signing out is in `sign_out`.

use anyhow::Result;
use log::info;
use std::io::{self, Read, Write};

use crate::api::Client;
use crate::environment::Environment;
use crate::profile::{self, ResolvedProfile};

mod sign_out;
pub(crate) use sign_out::handle_logout;

pub(crate) async fn handle_login(profile: &ResolvedProfile, credential_stdin: bool) -> Result<()> {
    let env = &profile.environment;
    if profile.is_offline() {
        anyhow::bail!(
            "Profile '{}' is offline-only. Use an online profile to log in.",
            profile.display_name()
        );
    }
    let (email, password) = if credential_stdin {
        let email = profile_username(profile)?.to_string();
        println!(
            "Irkless Login ({env}, profile: {}) — credential stdin",
            profile.display_name()
        );
        (email, read_credential_stdin()?)
    } else {
        println!("Irkless Login ({env}, profile: {})", profile.display_name());
        println!("{}\n", "=".repeat(14 + env.label().len()));

        let email = if let Some(saved) = &profile.config.username {
            print!("Email [{saved}]: ");
            io::stdout().flush()?;
            let mut email = String::new();
            io::stdin().read_line(&mut email)?;
            let email = email.trim();
            if email.is_empty() {
                saved.clone()
            } else {
                email.to_string()
            }
        } else {
            print!("Email: ");
            io::stdout().flush()?;
            let mut email = String::new();
            io::stdin().read_line(&mut email)?;
            email.trim().to_string()
        };

        print!("Password: ");
        io::stdout().flush()?;
        let password = rpassword::read_password()?;
        (email, password)
    };

    let mut client = Client::new(env.base_url())
        .with_environment(*env)
        .with_token_dir(profile.root_dir.clone());

    match client.login(&email, &password, env).await {
        Ok(()) => {
            if profile.config.username.as_deref() != Some(email.as_str()) {
                let mut config = profile.config.clone();
                config.username = Some(email.clone());
                profile::save_profile_config(&profile.root_dir, &config)?;
            }
            println!("\n✓ Login successful! Token saved.");
            Ok(())
        }
        Err(e) => {
            eprintln!("\n✗ Login failed: {e}");
            Err(e)
        }
    }
}

pub(crate) async fn handle_status(profile: &ResolvedProfile) -> Result<()> {
    let env = &profile.environment;
    println!("Irkless CLI Status");
    println!("==================");
    println!(
        "Profile:     {} ({})",
        profile.display_name(),
        profile.slug()
    );
    println!(
        "Mode:        {}",
        if profile.is_offline() {
            "offline"
        } else {
            "online"
        }
    );
    println!("Environment: {env}");
    println!("API:         {}", env.base_url());

    if profile.is_offline() {
        println!("Token:       offline profile (not required)");
        return Ok(());
    }

    let client = Client::new(env.base_url())
        .with_environment(*env)
        .with_token_dir(profile.root_dir.clone());
    match crate::api::token_store::load_client_auth(&client, env) {
        Ok(true) => {
            match crate::api::token_store::auth_session_path(&profile.root_dir, env) {
                Ok(path) => println!("Auth:        {}", path.display()),
                Err(e) => println!("Auth:        cached (path unavailable: {e})"),
            }
            // Verify token by making a request
            match client.get_current_user().await {
                Ok(user) => {
                    println!("✓ Token is valid");
                    println!("  Logged in as: {}", user.email);
                }
                Err(e) => println!("✗ Token is invalid or API is unreachable: {e}"),
            }
        }
        Ok(false) => println!("✗ No token found. Please run 'irkless login'"),
        Err(e) => println!("Error loading token: {e}"),
    }
    Ok(())
}

/// Online mode: load a cached token, or log in from stdin / an interactive
/// prompt using the profile's saved username.
pub(crate) async fn authenticate_client(
    profile: &ResolvedProfile,
    credential_stdin: bool,
) -> Result<Client> {
    let env = &profile.environment;
    let mut client = Client::new(env.base_url())
        .with_environment(*env)
        .with_token_dir(profile.root_dir.clone());
    if crate::api::token_store::load_client_auth(&client, env)? {
    } else if credential_stdin {
        let username = profile_username(profile)?;
        info!("No token found, logging in with credential from stdin...");
        let credential = read_credential_stdin()?;
        client.login(username, &credential, env).await?;
    } else if let Some(saved_username) = &profile.config.username {
        println!("No token found for profile '{}'.", profile.display_name());
        println!("Email: {saved_username}");
        print!("Password: ");
        io::stdout().flush()?;
        let prompted_password = rpassword::read_password()?;
        client
            .login(saved_username, &prompted_password, env)
            .await?;
    } else {
        eprintln!(
            "No authentication token found. Please run 'irkless login' first, or use --credential-stdin with a profile that has a saved username."
        );
        return Err(missing_online_auth_error(profile, env));
    }
    Ok(client)
}

fn missing_online_auth_error(profile: &ResolvedProfile, env: &Environment) -> anyhow::Error {
    anyhow::anyhow!(
        "No authentication token found for online profile '{}' at {} in {env} environment",
        profile.display_name(),
        profile.root_dir.display()
    )
}

fn profile_username(profile: &ResolvedProfile) -> Result<&str> {
    profile
        .config
        .username
        .as_deref()
        .filter(|username| !username.trim().is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "--credential-stdin requires profile '{}' to have a saved username; run interactive login or create the profile with a username first",
                profile.display_name()
            )
        })
}

fn read_credential_stdin() -> Result<String> {
    let mut credential = String::new();
    io::stdin()
        .read_to_string(&mut credential)
        .map_err(anyhow::Error::from)?;
    while credential.ends_with(['\n', '\r']) {
        credential.pop();
    }
    if credential.is_empty() {
        anyhow::bail!("No credential was provided on stdin");
    }
    Ok(credential)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{self, ProfileMode};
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
    fn missing_online_auth_error_names_profile_environment_and_root() {
        let profile = resolved_profile("/tmp/irkless-profile");
        let message = missing_online_auth_error(&profile, &Environment::Qa).to_string();

        assert!(message.contains("Default"));
        assert!(message.contains("/tmp/irkless-profile"));
        assert!(message.contains("qa environment"));
    }
}
