//! The account subcommands (`login`, `logout`, `status`) and the online
//! client bootstrap the TUI shares with them: cached-token or credential
//! login, and sign-out that always clears local state.

use anyhow::Result;
use log::info;
use std::io::{self, Read, Write};

use crate::api::Client;
use crate::environment::Environment;
use crate::profile::{self, ResolvedProfile};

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
            // The arrival cutoff is the account's (`update-today-arrivals`
            // D2): never carry the previous account's, read this one's.
            if let Some(store) = forget_arrivals_since(&profile.data_dir) {
                crate::sync::refresh_arrivals_since(&client, &store).await;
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

/// Sign out of the active profile + environment.
///
/// Local state is cleared unconditionally: the user asked to be signed out of
/// this machine, and that part is entirely within our gift. It must not be held
/// hostage to a network. But "revoked" and "cleared locally, credential still
/// live" are different facts about the world, and the second is the one that
/// matters when the reason for signing out is a lost laptop — so the command
/// succeeds either way and says which happened.
pub(crate) async fn handle_logout(profile: &ResolvedProfile, everywhere: bool) -> Result<()> {
    let env = &profile.environment;
    let store = crate::api::token_store::TokenStore::at(profile.root_dir.clone());

    let Some(session) = store.load_auth_session(env)? else {
        println!(
            "Not signed in to {env} (profile: {}). Nothing to do.",
            profile.display_name()
        );
        return Ok(());
    };

    let client = Client::new(env.base_url())
        .with_environment(*env)
        .with_token_dir(profile.root_dir.clone());
    crate::api::token_store::load_client_auth(&client, env)?;

    perform_logout(&client, &store, env, &session, everywhere).await?;
    // The next account must not read this one's arrival cutoff.
    forget_arrivals_since(&profile.data_dir);
    println!("Signed out of {env} (profile: {}).", profile.display_name());
    Ok(())
}

/// Drop the stored arrival cutoff (`account.json`, `update-today-arrivals`
/// D2) when the signed-in account changes: unknown is the exact-day rule
/// until the next `GET /users/me`. Best-effort; returns the store on success.
fn forget_arrivals_since(data_dir: &std::path::Path) -> Option<crate::store::Store> {
    let cleared = crate::store::Store::new_at(data_dir.to_path_buf())
        .and_then(|store| store.save_arrivals_since(None).map(|()| store));
    match cleared {
        Ok(store) => Some(store),
        Err(e) => {
            log::warn!("Could not clear the stored arrivalsSince: {e:#}");
            None
        }
    }
}

/// The part of signing out that does not need a profile: talk to the server,
/// then forget the session regardless of how that went.
///
/// Split out so the failure paths — an unreachable server, a refused
/// sign-out-everywhere — are testable without pointing a test at a real
/// environment's base URL.
async fn perform_logout(
    client: &Client,
    store: &crate::api::token_store::TokenStore,
    env: &Environment,
    session: &crate::api::token_store::AuthSession,
    everywhere: bool,
) -> Result<()> {
    let mut everywhere_done = false;
    if everywhere {
        // This route is authenticated, so unlike plain logout it does need a
        // live token — refresh first, and fall through to the single-device
        // path if the server will not have it.
        match client.sign_out_everywhere().await {
            // Only a completed Cognito global sign-out ends THIS device's
            // credential. The route answers 200 even when Cognito refuses it
            // (SessionController.php:320 logs and carries on), so treating any
            // 200 as success reports "signed out everywhere" while leaving the
            // caller's own refresh token minting — the exact failure this
            // command exists to prevent. Measured: 0 sessions revoked,
            // cognito_signed_out false, token still valid afterwards.
            Ok(result) if result.cognito_signed_out => {
                println!(
                    "✓ Signed out everywhere — {} session(s) revoked, Cognito global sign-out done.",
                    result.sessions_revoked
                );
                everywhere_done = true;
            }
            Ok(result) => {
                eprintln!(
                    "! Ended {} server session(s), but the Cognito global sign-out did not happen.",
                    result.sessions_revoked
                );
                eprintln!("  Other devices may still be signed in.");
                eprintln!("  Revoking this device's own credential instead.");
            }
            Err(e) => {
                eprintln!("! Sign out everywhere failed: {e}");
                eprintln!("  Falling back to signing out this device only.");
                eprintln!("  Other devices may still be signed in.");
            }
        }
    }

    if !everywhere_done {
        match client.logout(session.refresh_token.as_deref()).await {
            Ok(true) => println!("✓ Credential revoked."),
            Ok(false) => println!(
                "✓ Signed out locally. No refresh token was stored, so there was nothing to revoke."
            ),
            Err(e) => {
                eprintln!("! Could not revoke the credential: {e}");
                eprintln!(
                    "  Signing out locally anyway. The stored token stays valid until it expires."
                );
            }
        }
    }

    // Unconditional: the user asked to be signed out of this machine, and that
    // part is entirely within our gift.
    store.delete_auth_session(env)?;
    Ok(())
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
    use crate::api::test_server::serve_seq;
    use crate::profile::{self, ProfileMode};
    use std::path::PathBuf;

    fn logout_test_session() -> crate::api::token_store::AuthSession {
        crate::api::token_store::AuthSession {
            email: "me@example.com".to_string(),
            access_token: "acc".to_string(),
            id_token: Some("idtok".to_string()),
            refresh_token: Some("stored-refresh".to_string()),
            expires_at: chrono::Utc::now().timestamp() + 3600,
        }
    }

    /// 127.0.0.1:1 refuses instantly — a stand-in for "the server is not there".
    fn unreachable_client(token_dir: &std::path::Path) -> Client {
        Client::new("http://127.0.0.1:1".to_string())
            .with_environment(Environment::Qa)
            .with_token_dir(token_dir.to_path_buf())
    }

    #[test]
    fn an_account_change_forgets_the_stored_arrival_cutoff() {
        // Account A's cutoff must never judge account B's arrivals.
        let dir = tempfile::TempDir::new().unwrap();
        let store = crate::store::Store::new_at(dir.path().to_path_buf()).unwrap();
        store.save_arrivals_since(Some("2026-01-01")).unwrap();
        let cleared = forget_arrivals_since(dir.path()).expect("cleared");
        assert_eq!(cleared.arrivals_since(), None);
        assert_eq!(store.arrivals_since(), None, "the file itself");
    }

    #[tokio::test]
    async fn logout_clears_local_state_when_the_server_is_unreachable() {
        // The whole point: a sign-out that an outage can block is worse than
        // one that leaves a token to expire on its own.
        let dir = tempfile::TempDir::new().unwrap();
        let store = crate::api::token_store::TokenStore::at(dir.path().to_path_buf());
        let session = logout_test_session();
        store.save_auth_session(&Environment::Qa, &session).unwrap();

        perform_logout(
            &unreachable_client(dir.path()),
            &store,
            &Environment::Qa,
            &session,
            false,
        )
        .await
        .expect("an unreachable server must not fail the sign-out");

        assert!(
            store.load_auth_session(&Environment::Qa).unwrap().is_none(),
            "local state must be gone even though revocation failed"
        );
    }

    #[tokio::test]
    async fn sign_out_everywhere_failure_falls_back_and_still_clears() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = crate::api::token_store::TokenStore::at(dir.path().to_path_buf());
        let session = logout_test_session();
        store.save_auth_session(&Environment::Qa, &session).unwrap();

        perform_logout(
            &unreachable_client(dir.path()),
            &store,
            &Environment::Qa,
            &session,
            true,
        )
        .await
        .expect("a refused sign-out-everywhere must still sign this device out");

        assert!(
            store.load_auth_session(&Environment::Qa).unwrap().is_none(),
            "the fallback path must still clear local state"
        );
    }

    #[tokio::test]
    async fn a_refused_cognito_sign_out_still_revokes_this_device() {
        // The route answers 200 even when Cognito refuses the global sign-out.
        // Treating that as success reported "signed out everywhere" while this
        // device's refresh token went on minting — verified live before the
        // fix. A 200 with cognito_signed_out:false must fall through to
        // revoking our own credential.
        let dir = tempfile::TempDir::new().unwrap();
        let store = crate::api::token_store::TokenStore::at(dir.path().to_path_buf());
        let session = logout_test_session();
        store.save_auth_session(&Environment::Qa, &session).unwrap();

        let (base_url, server) = serve_seq(vec![
            r#"{"sessions_revoked":0,"cognito_signed_out":false}"#,
            r#"{"message":"Logged out successfully"}"#,
        ])
        .await;
        let client = Client::new(base_url)
            .with_environment(Environment::Qa)
            .with_token_dir(dir.path().to_path_buf());
        crate::api::token_store::load_client_auth(&client, &Environment::Qa).unwrap();

        perform_logout(&client, &store, &Environment::Qa, &session, true)
            .await
            .unwrap();

        let seen = server.await.unwrap();
        assert_eq!(
            seen.len(),
            2,
            "sign-out-everywhere, then the fallback revocation: {seen:?}"
        );
        assert!(
            seen[1].starts_with("POST /auth/logout"),
            "the fallback must revoke this device's token: {}",
            seen[1]
        );
        assert!(
            seen[1].contains("stored-refresh"),
            "and must present the refresh token: {}",
            seen[1]
        );
        assert!(store.load_auth_session(&Environment::Qa).unwrap().is_none());
    }

    #[tokio::test]
    async fn a_completed_cognito_sign_out_needs_no_fallback() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = crate::api::token_store::TokenStore::at(dir.path().to_path_buf());
        let session = logout_test_session();
        store.save_auth_session(&Environment::Qa, &session).unwrap();

        let (base_url, server) =
            serve_seq(vec![r#"{"sessions_revoked":3,"cognito_signed_out":true}"#]).await;
        let client = Client::new(base_url)
            .with_environment(Environment::Qa)
            .with_token_dir(dir.path().to_path_buf());
        crate::api::token_store::load_client_auth(&client, &Environment::Qa).unwrap();

        perform_logout(&client, &store, &Environment::Qa, &session, true)
            .await
            .unwrap();

        let seen = server.await.unwrap();
        assert_eq!(
            seen.len(),
            1,
            "globalSignOut already revoked this device's token: {seen:?}"
        );
    }

    #[tokio::test]
    async fn logout_leaves_other_environments_signed_in() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = crate::api::token_store::TokenStore::at(dir.path().to_path_buf());
        let session = logout_test_session();
        store.save_auth_session(&Environment::Qa, &session).unwrap();
        store
            .save_auth_session(&Environment::Prod, &session)
            .unwrap();

        perform_logout(
            &unreachable_client(dir.path()),
            &store,
            &Environment::Qa,
            &session,
            false,
        )
        .await
        .unwrap();

        assert!(
            store
                .load_auth_session(&Environment::Prod)
                .unwrap()
                .is_some(),
            "signing out of one environment must not touch another"
        );
    }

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
