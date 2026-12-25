//! Choosing the account a daemon command acts on.

use super::run_startup::Session;
use super::*;

fn official_profile_hint(error: anyhow::Error) -> anyhow::Error {
    let (exit, _) = outcome::classify(&error);
    if matches!(exit, 3 | 4) {
        error
    } else {
        let message = format!("{error}; --official requires the official app to be closed and a supported Linux profile. Use --official=/absolute/path/to/profile on the daemon host. This uses files in place; it does not copy or convert macOS/Windows profiles.");
        error.context(message)
    }
}

fn setup_cancelled() -> anyhow::Error {
    outcome::failure_with_next(
        2,
        "account_not_configured",
        "Setup cancelled; no account was configured.",
        false,
        vec![
            "wx accounts create --alias me".into(),
            "wx auth login --official".into(),
        ],
    )
}

/// `wx auth login --official[=PATH]`: attach the official profile and use its account.
async fn attach_official(cli: &Cli, r: &mut Remote) -> Result<()> {
    if let Command::Auth {
        command: AuthCommand::Login {
            official: Some(path),
            ..
        },
    } = &cli.command
    {
        let selected = r
            .post(
                "v1/profiles/official",
                json!({
                    "path": if path.is_empty() { None } else { Some(path) },
                    "accountId": cli.account,
                }),
            )
            .await
            .map_err(official_profile_hint)?;
        r.account = Some(
            selected["accountId"]
                .as_str()
                .context("invalid official profile selection")?
                .into(),
        );
        if !cli.json {
            eprintln!("Using official files in place (account {}).", r.account()?);
        }
    }
    Ok(())
}

/// The catalog entry the `--account` value names, as (ID, label).
fn named_account(items: &[Value], selected: &str) -> Result<(String, Option<String>)> {
    let matching = items
        .iter()
        .filter(|a| {
            a["id"].as_str() == Some(selected)
                || a["alias"].as_str() == Some(selected)
                || a["aliases"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|v| v.as_str() == Some(selected)))
        })
        .collect::<Vec<_>>();
    if matching.len() != 1 {
        return Err(connection::account_not_found_error(selected));
    }
    let label = matching[0]["alias"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| matching[0]["id"].as_str().map(str::to_owned));
    let id = matching[0]["id"]
        .as_str()
        .context("invalid account identity")?
        .to_string();
    Ok((id, label))
}

/// The daemon has no account: an interactive `wx auth login` offers to create
/// one or to use the official profile.
async fn first_account(
    cli: &Cli,
    session: &Session,
    env: &crate::config::Environment,
) -> Result<(String, Option<String>)> {
    let r = &session.r;
    if !(session.interactive
        && matches!(
            &cli.command,
            Command::Auth {
                command: AuthCommand::Login { official: None, .. }
            }
        ))
    {
        return Err(connection::account_not_configured_error());
    }
    let offer_official = connection::official_choice_available(
        cfg!(target_os = "linux"),
        session.target.is_loopback(),
        env.home.as_deref(),
    );
    let choice = {
        let stdin = std::io::stdin();
        let mut reader = stdin.lock();
        let mut stderr = std::io::stderr();
        connection::prompt_no_account_choice(&mut reader, &mut stderr, offer_official)?
    };
    match choice {
        connection::NoAccountChoice::CreateNew => {
            let created = r.post("v1/accounts", json!({"alias": "me"})).await?;
            let id = created["id"]
                .as_str()
                .context("invalid account identity")?
                .to_string();
            eprintln!("Created account {id} (alias: me).");
            Ok((id, Some("me".into())))
        }
        connection::NoAccountChoice::UseOfficial => {
            let running = port_owner::find_running_wechat_pids();
            let confirmed = {
                let stdin = std::io::stdin();
                let mut reader = stdin.lock();
                let mut stderr = std::io::stderr();
                connection::prompt_official_confirmation(&mut reader, &mut stderr, &running)?
            };
            if !confirmed {
                return Err(setup_cancelled());
            }
            let attached = r
                .post(
                    "v1/profiles/official",
                    json!({ "path": Value::Null, "accountId": Value::Null }),
                )
                .await
                .map_err(official_profile_hint)?;
            let id = attached["accountId"]
                .as_str()
                .context("invalid official profile selection")?
                .to_string();
            eprintln!("Using official files in place (account {id}).");
            Ok((id.clone(), Some(id)))
        }
        connection::NoAccountChoice::Cancel => Err(setup_cancelled()),
    }
}

/// The daemon has several accounts and none was named: an interactive
/// command asks which one, and may save it as the default.
fn choose_account(
    items: &[Value],
    session: &Session,
    settings: &mut settings::File,
) -> Result<(String, Option<String>)> {
    if !session.interactive {
        return Err(connection::account_ambiguous_error());
    }
    let selected_server = &session.selected_server;
    let options: Vec<connection::AccountOption> = items
        .iter()
        .filter_map(|item| {
            let id = item["id"].as_str()?.to_owned();
            let alias = item["alias"].as_str().map(str::to_owned);
            let state = item["connection"].as_str().map(str::to_owned).or_else(|| {
                item["authenticated"].as_bool().map(|authenticated| {
                    if authenticated {
                        "authenticated".into()
                    } else {
                        "logged_out".into()
                    }
                })
            });
            Some(connection::AccountOption { id, alias, state })
        })
        .collect();
    if options.is_empty() {
        return Err(connection::account_ambiguous_error());
    }
    let chosen = {
        let stdin = std::io::stdin();
        let mut reader = stdin.lock();
        let mut stderr = std::io::stderr();
        connection::prompt_select_account(&mut reader, &mut stderr, &options)?
    };
    let Some(chosen) = chosen else {
        return Err(connection::account_ambiguous_error());
    };
    let can_save_local_default = selected_server.is_none() && session.target.is_local_default;
    if selected_server.is_some() || can_save_local_default {
        let save_default = {
            let stdin = std::io::stdin();
            let mut reader = stdin.lock();
            let mut stderr = std::io::stderr();
            connection::prompt_save_default_account(
                &mut reader,
                &mut stderr,
                &chosen.label(),
                selected_server.as_deref(),
            )?
        };
        if save_default {
            if let Some(server_name) = selected_server.as_deref() {
                if let Some(server) = settings.settings.servers.get_mut(server_name) {
                    server.default_account_id = Some(chosen.id.clone());
                    settings.save()?;
                    eprintln!(
                        "Saved {} as the default account for server '{server_name}'.",
                        chosen.label()
                    );
                }
            } else if can_save_local_default {
                settings.settings.default_account_id = Some(chosen.id.clone());
                settings.save()?;
                eprintln!("Saved {} as the default account.", chosen.label());
            }
        }
    }
    let label = Some(chosen.label());
    Ok((chosen.id, label))
}

/// Resolves the account the command acts on and stores its ID in the client.
/// Returns the label to show for it, when one was resolved.
pub(crate) async fn select(
    cli: &Cli,
    session: &mut Session,
    settings: &mut settings::File,
    env: &crate::config::Environment,
) -> Result<Option<String>> {
    attach_official(cli, &mut session.r).await?;
    let requires_account = !matches!(
        &cli.command,
        Command::Status
            | Command::Accounts {
                command: AccountCommand::List
                    | AccountCommand::Create { .. }
                    | AccountCommand::Select { .. }
                    | AccountCommand::Alias { .. }
                    | AccountCommand::Remove { .. }
                    | AccountCommand::Get { id: Some(_) }
            }
            | Command::Tokens { .. }
            | Command::Config { .. }
    );
    // Calling and unsafe grants can target one selected account without also
    // reading the account catalog. The API resolves aliases and checks scope.
    let selected_scoped_account =
        matches!(&cli.command, Command::Calls { .. } | Command::Unsafe { .. })
            && session.r.account.is_some();
    if !requires_account || selected_scoped_account {
        return Ok(None);
    }
    let catalog = session.r.get("v1/accounts").await?;
    let items = catalog["items"]
        .as_array()
        .context("invalid account catalog")?;
    let (selected, label) = if let Some(selected) = session.r.account.as_ref() {
        named_account(items, selected)?
    } else if items.is_empty() {
        first_account(cli, session, env).await?
    } else if items.len() != 1 {
        choose_account(items, session, settings)?
    } else {
        let label = items[0]["alias"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| items[0]["id"].as_str().map(str::to_owned));
        let id = items[0]["id"]
            .as_str()
            .context("invalid account identity")?
            .to_string();
        (id, label)
    };
    session.r.account = Some(selected);
    Ok(label)
}
