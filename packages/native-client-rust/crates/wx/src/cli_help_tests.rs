use super::command;
use clap::Command;

#[test]
fn every_help_level_sorts_commands_and_explains_actions() {
    fn check(mut command: Command) {
        let name = command.get_name().to_owned();
        if name == "help" {
            return;
        }
        assert!(command.get_about().is_some(), "missing description: {name}");
        assert!(
            command.get_after_help().is_some(),
            "missing guidance: {name}"
        );
        let help = command.render_long_help().to_string();
        assert!(!help.contains("[aliases:"), "visible aliases: {help}");
        let mut names = command
            .get_subcommands()
            .filter(|child| !child.is_hide_set())
            .map(|child| child.get_name().to_owned())
            .collect::<Vec<_>>();
        names.sort();
        let positions = names
            .iter()
            .map(|name| {
                help.find(&format!("\n  {name} "))
                    .unwrap_or_else(|| panic!("missing {name} in {help}"))
            })
            .collect::<Vec<_>>();
        assert!(
            positions.windows(2).all(|p| p[0] < p[1]),
            "unsorted: {help}"
        );
        for child in command
            .get_subcommands()
            .filter(|child| !child.is_hide_set())
        {
            check(child.clone());
        }
    }
    let mut root = command();
    root.build();
    check(root);
}

#[test]
fn help_advertises_only_plural_groups_and_select() {
    for (args, included, excluded) in [
        (
            vec![],
            vec!["accounts", "chats", "profiles"],
            vec![
                "account",
                "profile",
                "threads",
                "lookup-contacts",
                "lookup-group",
            ],
        ),
        (
            vec!["accounts"],
            vec!["select", "status", "settings", "connect"],
            vec!["default"],
        ),
        (vec!["profiles"], vec!["select"], vec!["use"]),
        (vec!["auth"], vec!["logout"], vec!["logout-local"]),
        (vec!["contacts"], vec!["lookup"], vec![]),
        (vec!["groups"], vec!["lookup"], vec![]),
        (vec!["config"], vec!["servers"], vec!["server"]),
        (
            vec!["config", "servers"],
            vec!["remove", "select"],
            vec!["use"],
        ),
    ] {
        let error = command()
            .try_get_matches_from(["wx"].into_iter().chain(args).chain(["--help"]))
            .unwrap_err();
        assert_eq!(error.exit_code(), 0);
        let help = error.to_string();
        for name in included {
            assert!(help.contains(&format!("\n  {name} ")), "{help}");
        }
        for name in excluded {
            assert!(!help.contains(&format!("\n  {name} ")), "{help}");
        }
    }
    for args in [
        vec!["accounts", "select"],
        vec!["profiles", "select"],
        vec!["config", "servers", "select"],
    ] {
        let help = command()
            .try_get_matches_from(["wx"].into_iter().chain(args).chain(["--help"]))
            .unwrap_err()
            .to_string();
        assert!(help.contains("Example: wx"));
        assert!(help.contains("saves"));
    }
}

#[test]
fn root_help_leads_with_local_first_run() {
    let help = command()
        .try_get_matches_from(["wx", "--help"])
        .unwrap_err()
        .to_string();
    let login = help.find("wx auth login").expect("missing wx auth login");
    let daemon = help
        .find("wx daemon start")
        .expect("missing wx daemon start");
    assert!(login < daemon, "{help}");
    assert!(!help.contains("wx config servers select box"), "{help}");
}

#[test]
fn messages_list_accepts_optional_thread_search_and_kind_flags() {
    use crate::{Cli, Command, MessageCommand};
    use clap::FromArgMatches;

    let parse = |args: &[&str]| {
        let matches = command().try_get_matches_from(args).unwrap();
        Cli::from_arg_matches(&matches).unwrap()
    };

    let single = parse(&[
        "wx",
        "messages",
        "list",
        "filehelper",
        "--search",
        "invoice",
        "--limit",
        "25",
        "--cursor",
        "cur1",
    ]);
    match single.command {
        Command::Messages {
            command:
                MessageCommand::List {
                    thread,
                    search,
                    kind,
                    cursor,
                    limit,
                },
        } => {
            assert_eq!(thread.as_deref(), Some("filehelper"));
            assert_eq!(search.as_deref(), Some("invoice"));
            assert_eq!(kind, None);
            assert_eq!(cursor.as_deref(), Some("cur1"));
            assert_eq!(limit, Some(25));
        }
        _ => panic!("expected messages list"),
    }

    let account_wide = parse(&[
        "wx",
        "messages",
        "list",
        "--search",
        "季度报告",
        "--kind",
        "group",
    ]);
    match account_wide.command {
        Command::Messages {
            command:
                MessageCommand::List {
                    thread,
                    search,
                    kind,
                    ..
                },
        } => {
            assert_eq!(thread, None);
            assert_eq!(search.as_deref(), Some("季度报告"));
            assert_eq!(kind.as_deref(), Some("group"));
        }
        _ => panic!("expected account-wide messages list"),
    }

    let conflict = command()
        .try_get_matches_from(["wx", "messages", "list", "filehelper", "--kind", "group"])
        .unwrap_err();
    assert_eq!(conflict.kind(), clap::error::ErrorKind::ArgumentConflict);
}
