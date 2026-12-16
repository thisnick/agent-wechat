//! The steps of `run` that come before a command is sent to the daemon:
//! commands that need no daemon, commands that act on the local daemon's own
//! configuration, saved servers and profiles, and connecting the HTTP client.

use super::*;

/// The parent process to watch, for the commands that asked to exit with it.
pub(crate) fn parent_watch(command: &Command) -> Result<Option<parent_watch::ParentWatch>> {
    Ok(match command {
        Command::Serve {
            exit_with_parent: true,
        }
        | Command::Calls {
            command:
                Some(calls_cli::CallsCommand::Session {
                    command:
                        Some(calls_cli::session::SessionCommand::Run {
                            exit_with_parent: true,
                            ..
                        }),
                }),
        } => Some(parent_watch::ParentWatch::new().context("cannot watch the parent process")?),
        _ => None,
    })
}

fn print_subcommand_help(path: &[&str], missing: &'static str) -> Result<()> {
    let mut command = cli_help::command();
    command.build();
    let mut found = Some(&mut command);
    for name in path {
        found = found.and_then(|command| command.find_subcommand_mut(name));
    }
    found.context(missing)?.print_help()?;
    println!();
    Ok(())
}

/// Runs a `wx calls` command that needs no daemon. Returns whether it ran one.
pub(crate) async fn local_calls(cli: &Cli) -> Result<bool> {
    use calls_cli::session::SessionCommand;
    use calls_cli::CallsCommand;
    let Command::Calls { command } = &cli.command else {
        return Ok(false);
    };
    match command {
        Some(CallsCommand::Devices) => calls_cli::devices(cli.json).await?,
        None => print_subcommand_help(&["calls"], "missing calls command")?,
        Some(CallsCommand::Conference { command: None }) => {
            print_subcommand_help(&["calls", "conference"], "missing conference command")?;
        }
        Some(CallsCommand::Session { command: None }) => {
            print_subcommand_help(&["calls", "session"], "missing session command")?;
        }
        Some(CallsCommand::Session {
            command: Some(SessionCommand::Conference { command: None }),
        }) => print_subcommand_help(
            &["calls", "session", "conference"],
            "missing session conference command",
        )?,
        Some(CallsCommand::Session {
            command: Some(SessionCommand::Record { command: None }),
        }) => print_subcommand_help(
            &["calls", "session", "record"],
            "missing session record command",
        )?,
        Some(CallsCommand::Session { command: Some(cmd) }) if !cmd.needs_daemon() => {
            calls_cli::session::run_local(cmd.clone(), cli.json).await?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Runs a command that reads neither configuration nor a daemon. Returns
/// whether it ran one. Also rejects `--token-stdin` for the commands that
/// don't use the HTTP client; the check sits between `version` and
/// `feedback` to keep its old precedence.
pub(crate) fn local_command(cli: &Cli, output: Output) -> Result<bool> {
    if let Command::Accounts {
        command:
            AccountCommand::PrepareAvatar {
                file,
                output: dest,
                fit,
                edge,
                max_kib,
            },
    } = &cli.command
    {
        output.print(&run_commands::avatar_fit::preview(
            file,
            dest,
            fit.as_deref(),
            *edge,
            *max_kib,
        )?)?;
        return Ok(true);
    }
    if matches!(cli.command, Command::Licenses) {
        output.print(
            &json!({"silkProject":include_str!("../../wechat-protocol/vendor/silk/LICENSE-MIT"),"silkSdk":include_str!("../../wechat-protocol/vendor/silk/LICENSE-SDK"),"protocol":include_str!("../../wechat-protocol/NOTICE")}),
        )?;
        return Ok(true);
    }
    if matches!(cli.command, Command::Version) {
        output.print(&wechat_api::version())?;
        return Ok(true);
    }
    if cli.token_stdin
        && matches!(
            &cli.command,
            Command::Daemon { .. }
                | Command::Store { .. }
                | Command::Config { .. }
                | Command::Profiles { .. }
                | Command::Version
                | Command::Feedback { .. }
                | Command::Licenses
                | Command::Completions { .. }
        )
    {
        return Err(failure(
            2,
            "invalid_configuration_or_input",
            "--token-stdin is supported by serve and HTTP client commands",
        ));
    }
    if let Command::Feedback { open } = cli.command {
        feedback::run(open, cli.json)?;
        return Ok(true);
    }
    if let Command::Completions { shell } = cli.command {
        completions::write(shell, &mut std::io::stdout().lock())?;
        return Ok(true);
    }
    Ok(false)
}

fn overrides(cli: &Cli) -> crate::config::Overrides {
    crate::config::Overrides {
        server_config: cli.server_config.clone(),
        data_dir: cli.data_dir.clone(),
        token_file: cli.token_file.clone(),
        listen: cli.listen,
        network_listen: cli.network_listen,
        tls_cert_file: cli.tls_cert_file.clone(),
        tls_key_file: cli.tls_key_file.clone(),
    }
}

/// Whether the command acts on the local daemon's own configuration and data
/// instead of going through the HTTP client.
pub(crate) fn is_host_command(command: &Command) -> bool {
    matches!(
        command,
        Command::Serve { .. }
            | Command::Daemon { .. }
            | Command::Store { .. }
            | Command::Config {
                command: ConfigCommand::Show
            }
    )
}

pub(crate) async fn host_command(
    cli: Cli,
    env: &crate::config::Environment,
    cwd: &Path,
    output: Output,
    parent: Option<parent_watch::ParentWatch>,
) -> Result<()> {
    let overrides = overrides(&cli);
    if let Command::Daemon {
        command: daemon::DaemonCommand::Doctor { all, fix },
    } = cli.command
    {
        return doctor::run_cli(
            &overrides,
            env,
            cwd,
            doctor::DoctorOptions { all, fix },
            output,
            cli.json,
        )
        .await;
    }
    let config = crate::config::resolve(&overrides, env, cwd)?;
    match cli.command {
        Command::Serve { .. } => serve(config, cli.token_stdin, cli.json, parent).await,
        Command::Daemon { command } => daemon::run(config, &overrides, env, command, output).await,
        Command::Store { command } => {
            offline(config, cli.account.unwrap_or_default(), command, output)
        }
        Command::Config {
            command: ConfigCommand::Show,
        } => output.print(&config),
        _ => unreachable!(),
    }
}

/// Whether the command may create the client settings file.
pub(crate) fn creates_settings(command: &Command) -> bool {
    matches!(
        command,
        Command::Profiles {
            command: profile_cli::ProfileCommand::Add { .. }
        } | Command::Config {
            command: ConfigCommand::Servers {
                command: ServerCommand::Add { .. }
            }
        }
    )
}

pub(crate) fn config_servers(
    command: ServerCommand,
    mut settings: settings::File,
    cwd: &Path,
    output: Output,
) -> Result<()> {
    match command {
        ServerCommand::Add {
            name,
            url,
            token_file,
        } => {
            settings::valid_name(&name)?;
            if settings.settings.servers.contains_key(&name) {
                bail!("saved server already exists");
            }
            let endpoint = reqwest::Url::parse(&url)?;
            if !matches!(endpoint.scheme(), "http" | "https")
                || endpoint.username() != ""
                || endpoint.password().is_some()
                || endpoint.query().is_some()
                || endpoint.fragment().is_some()
            {
                bail!("invalid server URL");
            }
            let token_file = if token_file.is_absolute() {
                token_file
            } else {
                cwd.join(token_file)
            };
            settings.settings.servers.insert(
                name.clone(),
                settings::Server {
                    url,
                    token_file,
                    default_account_id: None,
                    local_profile: None,
                },
            );
            settings.save()?;
            output.print(&json!({"server":name,"state":"registered"}))
        }
        ServerCommand::Select { name } => {
            if !settings.settings.servers.contains_key(&name) {
                bail!("saved server not found");
            }
            settings.settings.active_server = Some(name.clone());
            settings.save()?;
            output.print(&json!({"server":name}))
        }
        ServerCommand::Remove { name } => {
            if settings.settings.servers.remove(&name).is_none() {
                bail!("saved server not found");
            }
            if settings.settings.active_server.as_deref() == Some(&name) {
                settings.settings.active_server = None;
            }
            settings.save()?;
            output.print(&json!({
                "server": name,
                "state": "removed",
                "activeServer": settings.settings.active_server,
            }))
        }
        ServerCommand::List => output.print(
            &json!({"items":settings.settings.servers,"activeServer":settings.settings.active_server}),
        ),
    }
}

pub(crate) fn profiles(
    settings: settings::File,
    url: Option<&str>,
    server_name: Option<&str>,
    local_profile: Option<&str>,
    command: profile_cli::ProfileCommand,
    output: Output,
) -> Result<()> {
    let env_url = std::env::var("AGENT_WECHAT_URL").ok();
    let env_name = std::env::var("AGENT_WECHAT_SERVER").ok();
    let url = url.or_else(|| {
        if server_name.is_none() {
            env_url.as_deref()
        } else {
            None
        }
    });
    let name = server_name.or_else(|| {
        if url.is_none() {
            env_name.as_deref()
        } else {
            None
        }
    });
    let server = settings.server_name(name, url)?;
    profile_cli::run(settings, local_profile, server.as_deref(), command, output)
}

/// The client configuration a command will connect with, before any token is read.
pub(crate) struct ClientPlan {
    config: crate::config::ServerConfig,
    pub(crate) client: crate::config::ClientConfig,
    selected_server: Option<String>,
    endpoint_source: settings::EndpointSource,
    has_local_server_override: bool,
}

/// A connected client and what the command needs to know about its target.
pub(crate) struct Session {
    pub(crate) r: Remote,
    pub(crate) target: connection::ClientTarget,
    pub(crate) selected_server: Option<String>,
    pub(crate) env_token: Option<String>,
    pub(crate) resolved_token_file: Option<PathBuf>,
    pub(crate) ca_cert_file: Option<PathBuf>,
    pub(crate) interactive: bool,
}

impl ClientPlan {
    pub(crate) fn resolve(
        cli: &Cli,
        settings: &settings::File,
        env: &crate::config::Environment,
        cwd: &Path,
    ) -> Result<Self> {
        let config = crate::config::resolve(&overrides(cli), env, cwd)?;
        let (mut client, selected_server, endpoint_source) =
            settings.client_with_source(cli.server_name.as_deref(), cli.url.as_deref(), &config)?;
        let has_local_server_override = cli.token_file.is_some()
            || cli.listen.is_some()
            || cli.data_dir.is_some()
            || cli.server_config.is_some()
            || env.data_dir.is_some()
            || env.server_config.is_some();
        if has_local_server_override
            && selected_server.is_none()
            && cli.account.is_none()
            && std::env::var_os("AGENT_WECHAT_ACCOUNT").is_none()
        {
            client.account = None;
        }
        if let Some(url) = &cli.url {
            client.endpoint = url.clone();
        }
        if let Some(path) = &cli.token_file {
            client.token_file = path.clone();
        }
        if let Some(account) = &cli.account {
            client.account = Some(account.clone());
        }
        Ok(Self {
            config,
            client,
            selected_server,
            endpoint_source,
            has_local_server_override,
        })
    }

    pub(crate) async fn connect(self, cli: &Cli) -> Result<Session> {
        let Self {
            config,
            client,
            selected_server,
            endpoint_source,
            has_local_server_override,
        } = self;
        let env_token = if cli.token_stdin {
            Some(stdin_token().await?)
        } else if cli.token_file.is_none() {
            std::env::var("AGENT_WECHAT_TOKEN").ok()
        } else {
            None
        };
        let resolved_token_file = env_token.is_none().then(|| client.token_file.clone());
        let ca_cert_file = cli.ca_cert_file.clone();
        let interactive = connection::is_interactive(cli.json);
        let is_status_command = matches!(cli.command, Command::Status);
        let is_local_default = endpoint_source == settings::EndpointSource::Default
            && env_token.is_none()
            && !has_local_server_override
            && !config.token_explicit
            && std::env::var_os("AGENT_WECHAT_TOKEN_FILE").is_none()
            && config.listen.port() != 0;
        let target = connection::ClientTarget {
            endpoint: client.endpoint.clone(),
            server_name: selected_server.clone(),
            source: endpoint_source,
            token_file: resolved_token_file.clone(),
            configured_token_file: client.token_file.clone(),
            account: client.account.clone(),
            ca_cert_file: ca_cert_file.clone(),
            is_local_default,
        };
        let r = Remote::connect(
            client,
            env_token.clone(),
            target.clone(),
            &config,
            is_status_command,
            interactive,
        )
        .await?;
        Ok(Session {
            r,
            target,
            selected_server,
            env_token,
            resolved_token_file,
            ca_cert_file,
            interactive,
        })
    }
}
