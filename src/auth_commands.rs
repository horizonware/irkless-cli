//! The account subcommands (`login`, `logout`, `status`) and the online
//! client bootstrap the TUI shares with them: cached-token or credential
//! login. Signing out is in `sign_out`.

use anyhow::{Context, Result};
use log::{info, warn};
use std::io::{self, IsTerminal, Read, Write};

use crate::api::Client;
use crate::api::session::SessionEnded;
use crate::core::sanitize::sanitize_line;
use crate::environment::Environment;
use crate::profile::{self, ResolvedProfile};

mod claims;
mod own_data;
mod sign_out;
pub(crate) use claims::Asking;
pub(crate) use own_data::{note_signs, open_shown_store, settle_account};
pub(crate) use sign_out::handle_logout;

pub(crate) async fn handle_login(profile: &ResolvedProfile, credential_stdin: bool) -> Result<()> {
    let env = &profile.environment;
    if profile.is_offline() {
        anyhow::bail!(
            "Profile '{}' is offline-only. Use an online profile to log in.",
            profile.display_name()
        );
    }
    // A sign-in replaces what tells whose the data here is.
    note_signs(profile).context(
        "Not signed in: whose data this profile holds has to be written down first, and that \
         failed. Fix what is named below, then run `irkless login` again",
    )?;
    let (email, password) = if credential_stdin {
        let email = profile_username(profile)?.to_string();
        println!(
            "Irkless Login ({env}, profile: {}) — credential stdin",
            sanitize_line(profile.display_name())
        );
        (email, read_credential_stdin()?)
    } else {
        println!(
            "Irkless Login ({env}, profile: {})",
            sanitize_line(profile.display_name())
        );
        println!("{}\n", "=".repeat(14 + env.label().len()));

        let email = if let Some(saved) = &profile.config.username {
            print!("Email [{}]: ", sanitize_line(saved));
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
            save_username(profile, &client, &email)?;
            println!("\n✓ Login successful! Token saved.");
            let asking = if credential_stdin {
                Asking::Never
            } else {
                Asking::Again
            };
            match settle_account(profile, &client, asking).await {
                Ok(settled) => {
                    if let Some(notice) = settled.notice {
                        println!("{notice}");
                    }
                }
                // The next start or sync tries again, and does neither first.
                Err(e) => eprintln!("! {}", sanitize_line(&format!("{e:#}"))),
            }
            Ok(())
        }
        Err(e) => {
            eprintln!("\n✗ Login failed: {}", sanitize_line(&e.to_string()));
            Err(e)
        }
    }
}

/// The username is that of the last sign-in, like the stored session.
fn save_username(profile: &ResolvedProfile, client: &Client, email: &str) -> Result<()> {
    profile::update_profile_config(&profile.root_dir, |config| {
        if !client.is_replaced() {
            config.username = Some(email.to_string());
        }
    })
}

pub(crate) async fn handle_status(profile: &ResolvedProfile) -> Result<()> {
    let env = &profile.environment;
    println!("Irkless CLI Status");
    println!("==================");
    println!(
        "Profile:     {} ({})",
        sanitize_line(profile.display_name()),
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
            let path = crate::api::token_store::auth_session_path(&profile.root_dir, env);
            println!("Auth:        {}", path.display());
            // Verify token by making a request
            match client.get_current_user().await {
                Ok(user) => {
                    println!("✓ Token is valid");
                    println!("  Logged in as: {}", user.email);
                }
                Err(e) => println!(
                    "✗ Token is invalid or API is unreachable: {}",
                    sanitize_line(&e.to_string())
                ),
            }
        }
        Ok(false) => println!("✗ No token found. Please run 'irkless login'"),
        Err(e) => println!("Error loading token: {}", sanitize_line(&e.to_string())),
    }
    Ok(())
}

/// Online mode: load a cached token, or log in from stdin / an interactive
/// prompt using the profile's saved username. Only starting the TUI comes
/// here; other commands report a missing or refused session and never ask.
pub(crate) async fn authenticate_client(
    profile: &ResolvedProfile,
    credential_stdin: bool,
) -> Result<Client> {
    let env = &profile.environment;
    let mut client = Client::new(env.base_url())
        .with_environment(*env)
        .with_token_dir(profile.root_dir.clone());
    let mut ask = |reason: &str, email: &str| ask_password(reason, email, credential_stdin);
    authenticate(&mut client, profile, credential_stdin, &mut ask).await?;
    Ok(client)
}

/// Gets the password for an account, given why it is needed and the email.
/// `None`: there is nobody to ask.
type AskPassword<'a> = dyn FnMut(&str, &str) -> Result<Option<String>> + 'a;

async fn authenticate(
    client: &mut Client,
    profile: &ResolvedProfile,
    credential_stdin: bool,
    ask: &mut AskPassword<'_>,
) -> Result<()> {
    let env = &profile.environment;
    let name = profile.display_name();
    if crate::api::token_store::load_client_auth(client, env)? {
        return match client.refresh_token_if_due().await {
            Err(e) if e.downcast_ref() == Some(&SessionEnded::Refused) => {
                sign_in_again(client, name, ask).await
            }
            // Anything else shows again, with its context, in the first fetch.
            Err(e) => {
                warn!("Could not renew the stored session: {e:#}");
                Ok(())
            }
            Ok(()) => Ok(()),
        };
    }
    let saved = if credential_stdin {
        Some(profile_username(profile)?)
    } else {
        profile.config.username.as_deref()
    };
    let reason = format!("No token found for profile '{name}'.");
    if let Some(email) = saved
        && let Some(password) = ask(&reason, email)?
    {
        return client.login(email, &password, env).await;
    }
    eprintln!(
        "No authentication token found. Please run 'irkless login' first, or use --credential-stdin with a profile that has a saved username."
    );
    Err(missing_online_auth_error(profile, env))
}

/// The server refused the stored session: ask for the password once.
async fn sign_in_again(client: &Client, profile: &str, ask: &mut AskPassword<'_>) -> Result<()> {
    let refused = || anyhow::Error::from(SessionEnded::Refused);
    let email = client.refused_account().ok_or_else(refused)?;
    let reason = format!("The server has ended the session of profile '{profile}'.");
    let signed_in = match ask(&reason, &email) {
        Ok(Some(password)) => client.login_again(&password).await,
        Ok(None) => return Err(refused()),
        Err(e) => Err(e),
    };
    signed_in.map_err(|e| {
        if e.downcast_ref::<SessionEnded>().is_some() {
            return e;
        }
        anyhow::anyhow!("Could not sign in again (`irkless login` lets you try once more): {e}")
    })
}

fn ask_password(reason: &str, email: &str, credential_stdin: bool) -> Result<Option<String>> {
    if credential_stdin {
        info!("{reason} Logging in with the credential from stdin...");
        return read_credential_stdin().map(Some);
    }
    if !io::stdin().is_terminal() {
        return Ok(None);
    }
    print!("{}", password_prompt(reason, email));
    io::stdout().flush()?;
    Ok(Some(rpassword::read_password()?))
}

/// Both come from files: a profile's name and the saved or signed-in email.
fn password_prompt(reason: &str, email: &str) -> String {
    format!(
        "{}\nEmail: {}\nPassword: ",
        sanitize_line(reason),
        sanitize_line(email)
    )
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
    use crate::api::test_server::{client_for, serve_replies};
    use crate::api::token_store::{AuthSession, TokenStore};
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
    fn the_password_prompt_is_three_printable_lines() {
        assert_eq!(
            password_prompt("Profile 'a\u{1b}[2J' ended.", "me@x.io\nforged\u{9b}"),
            "Profile 'a' ended.\nEmail: me@x.io forged\u{fffd}\nPassword: "
        );
    }

    #[test]
    fn missing_online_auth_error_names_profile_environment_and_root() {
        let profile = resolved_profile("/tmp/irkless-profile");
        let message = missing_online_auth_error(&profile, &Environment::Qa).to_string();

        assert!(message.contains("Default"));
        assert!(message.contains("/tmp/irkless-profile"));
        assert!(message.contains("qa environment"));
    }

    const REFUSED: (&str, &str) = ("401 Unauthorized", r#"{"error":"invalid_credentials"}"#);
    const SIGNED_IN: (&str, &str) = (
        "200 OK",
        r#"{"access_token":"a2","id_token":"i2","refresh_token":"r2","expires_in":3600}"#,
    );

    fn stored_session(email: &str, access: &str) -> AuthSession {
        AuthSession {
            email: email.to_string(),
            access_token: access.to_string(),
            id_token: None,
            refresh_token: Some("revoked".to_string()),
            expires_at: 0,
        }
    }

    /// Start up with an expired stored session. `ask` stands in for the
    /// prompt or stdin and gets the store, to act as another process.
    async fn start(
        replies: Vec<(&'static str, &'static str)>,
        ask: impl Fn(&TokenStore, &str) -> Option<String>,
    ) -> (Result<()>, Option<AuthSession>, Vec<String>, usize) {
        let (base, server) = serve_replies(replies).await;
        let (mut client, dir) = client_for(base);
        let store = TokenStore::at(dir.path().to_path_buf());
        let old = stored_session("me@example.com", "a1");
        store.save_auth_session(&Environment::Qa, &old).unwrap();
        let mut asked = 0;
        let profile = resolved_profile("/tmp/irkless-profile");
        let result = authenticate(&mut client, &profile, false, &mut |_, email| {
            asked += 1;
            Ok(ask(&store, email))
        })
        .await;
        let stored = store.load_auth_session(&Environment::Qa).unwrap();
        (result, stored, server.await.unwrap(), asked)
    }

    #[tokio::test]
    async fn a_refused_session_is_replaced_by_signing_in_again() {
        let (result, stored, sent, asked) = start(vec![REFUSED, SIGNED_IN], |_, email| {
            assert_eq!(email, "me@example.com");
            Some("secret".to_string())
        })
        .await;

        result.unwrap();
        assert_eq!(asked, 1);
        assert_eq!(sent.len(), 2);
        assert!(sent[1].contains("/auth/cognito/login"), "{}", sent[1]);
        let stored = stored.unwrap();
        assert_eq!(stored.access_token, "a2");
        assert_eq!(stored.refresh_token.as_deref(), Some("r2"));
    }

    #[tokio::test]
    async fn a_refused_password_is_asked_for_once_and_explained() {
        let wrong = ("401 Unauthorized", r#"{"message":"Wrong password."}"#);
        let (result, stored, sent, asked) =
            start(vec![REFUSED, wrong], |_, _| Some("bad".to_string())).await;

        let err = result.unwrap_err().to_string();
        assert!(err.contains("Wrong password."), "{err}");
        assert!(err.contains("irkless login"), "{err}");
        assert_eq!((asked, sent.len()), (1, 2));
        assert_eq!(stored.unwrap().access_token, "a1");
    }

    #[tokio::test]
    async fn with_nobody_to_ask_a_refused_session_is_an_error() {
        let (result, _, sent, _) = start(vec![REFUSED], |_, _| None).await;

        let err = result.unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&SessionEnded::Refused));
        assert!(err.to_string().contains("irkless login"), "{err}");
        assert_eq!(sent.len(), 1);
    }

    #[tokio::test]
    async fn signing_in_again_never_replaces_a_change_made_meanwhile() {
        let newer = AuthSession {
            expires_at: i64::MAX,
            ..stored_session("me@example.com", "newer")
        };
        let other = stored_session("you@example.com", "yours");
        for (on_disk, expected) in [(newer, None), (other, Some(SessionEnded::OtherAccount))] {
            let (result, stored, ..) = start(vec![REFUSED, SIGNED_IN], |store, _| {
                store.save_auth_session(&Environment::Qa, &on_disk).unwrap();
                Some("secret".to_string())
            })
            .await;

            let ended = result.err().map(|e| *e.downcast_ref().unwrap());
            assert_eq!(ended, expected);
            assert_eq!(stored, Some(on_disk));
        }
    }

    /// An outage is not a reason to ask for a password.
    #[tokio::test]
    async fn only_a_refusal_asks_for_the_password() {
        let down = ("503 Service Unavailable", "{}");
        let (result, _, _, asked) = start(vec![down], |_, _| None).await;
        result.unwrap();
        assert_eq!(asked, 0);
    }
}
