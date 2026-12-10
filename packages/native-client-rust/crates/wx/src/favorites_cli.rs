//! Read saved Favorites and their tags; add chat messages, text or notes, edit
//! a note's text, remove favorites and change tags.
use super::*;

#[derive(Subcommand)]
pub enum FavoriteCommand {
    /// List favorites, newest change first, and start reading changes from WeChat in the background.
    List {
        /// Only favorites of this type, such as text, image, link, file, location or chat_history.
        #[arg(long = "type", value_name = "TYPE")]
        favorite_type: Option<String>,
        /// Only favorites with this tag, by name or ID.
        #[arg(long)]
        tag: Option<String>,
        /// How many favorites to show, from 1 to 200 (default 50).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=200))]
        limit: Option<u32>,
        /// Continue from the nextCursor of the previous page.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Get one favorite with the fields of its type.
    Get {
        /// Favorite ID from favorites list.
        id: u32,
    },
    /// Add a chat message (a text, link, location, picture or video) or a piece of text with --text to Favorites on WeChat, or make a note with --note. Adding the same message or text again moves its favorite to the top; each note is new.
    Add {
        /// Message ID from wx messages list --json (the id field). Leave out when giving --text or --note.
        #[arg(required_unless_present_any = ["text", "note"], conflicts_with_all = ["text", "note"])]
        message_id: Option<String>,
        /// Save this text as a favorite of its own, from no chat.
        #[arg(long, conflicts_with = "note")]
        text: Option<String>,
        /// Make a note of this text, as WeChat's note editor does: each line is a paragraph. Each add makes a new note.
        #[arg(long)]
        note: Option<String>,
    },
    /// Add tags to a favorite and remove tags from it on WeChat, in one request, or replace a note's text with --note.
    Set {
        /// Favorite ID from favorites list.
        id: u32,
        /// Replace the note's text with this, as WeChat's note editor saves an edit: each line is a paragraph. Only a note of text can be edited, and not together with tags. Exit 0 also covers outcome conflict_copy, where the note changed elsewhere and the text was saved as a new note instead: check outcome.
        #[arg(long, conflicts_with_all = ["add_tags", "remove_tags"])]
        note: Option<String>,
        /// Add this tag, by name or ID; a name no tag has creates the tag (at most 28 characters). Repeat for more.
        #[arg(long = "add-tag", value_name = "NAME_OR_ID")]
        add_tags: Vec<String>,
        /// Remove this tag, by name or ID; removing a tag from its last favorite deletes it. Repeat for more.
        #[arg(long = "remove-tag", value_name = "NAME_OR_ID")]
        remove_tags: Vec<String>,
    },
    /// Remove favorites on WeChat, one request each, stopping at the first that fails.
    Remove {
        /// Favorite IDs from favorites list.
        #[arg(required = true)]
        ids: Vec<u32>,
    },
    /// Read, rename and remove Favorites tags.
    Tags {
        #[command(subcommand)]
        command: FavoriteTagCommand,
    },
}

#[derive(Subcommand)]
pub enum FavoriteTagCommand {
    /// List Favorites tags with how many favorites carry each.
    List,
    /// Rename a Favorites tag on WeChat.
    Rename {
        /// Tag ID from favorites tags list.
        id: u32,
        /// The new name, at most 28 characters.
        name: String,
    },
    /// Remove a Favorites tag on WeChat, which removes it from every favorite.
    Remove {
        /// Tag ID from favorites tags list.
        id: u32,
    },
}

pub async fn run(remote: &Remote, command: FavoriteCommand) -> Result<Value> {
    match command {
        FavoriteCommand::List {
            favorite_type,
            tag,
            limit,
            cursor,
        } => {
            let tag = match tag {
                Some(tag) => Some(tag_id(remote, &tag).await?.to_string()),
                None => None,
            };
            remote
                .get(&query(
                    remote.path("favorites")?,
                    &[
                        ("type", favorite_type),
                        ("tag", tag),
                        ("limit", limit.map(|n| n.to_string())),
                        ("cursor", cursor),
                    ],
                ))
                .await
        }
        FavoriteCommand::Get { id } => remote.get(&remote.path(&format!("favorites/{id}"))?).await,
        FavoriteCommand::Add {
            message_id,
            text,
            note,
        } => {
            let body = match (message_id, text, note) {
                (Some(message_id), None, None) => json!({ "messageId": message_id }),
                (None, Some(text), None) => json!({ "text": text }),
                (None, None, Some(note)) => json!({ "note": { "text": note } }),
                _ => bail!("invalid input: give a message ID, --text or --note"),
            };
            let value = change(remote, reqwest::Method::POST, "favorites", Some(body)).await?;
            if let Some(exit) = add_exit(&value)? {
                outcome::set_exit(exit);
            }
            Ok(value)
        }
        FavoriteCommand::Set {
            id,
            note: Some(note),
            ..
        } => {
            let body = json!({ "text": note });
            let value = change(
                remote,
                reqwest::Method::PUT,
                &format!("favorites/{id}/note"),
                Some(body),
            )
            .await?;
            if let Some(exit) = note_exit(&value)? {
                outcome::set_exit(exit);
            }
            Ok(value)
        }
        FavoriteCommand::Set {
            id,
            note: None,
            add_tags,
            remove_tags,
        } => {
            if add_tags.is_empty() && remove_tags.is_empty() {
                bail!("invalid input: give --add-tag, --remove-tag or --note");
            }
            let body = json!({
                "addTags": tag_names(remote, &add_tags).await?,
                "removeTags": tag_names(remote, &remove_tags).await?,
            });
            let value = change(
                remote,
                reqwest::Method::PATCH,
                &format!("favorites/{id}"),
                Some(body),
            )
            .await?;
            if let Some(exit) = tags_exit(&value)? {
                outcome::set_exit(exit);
            }
            Ok(value)
        }
        FavoriteCommand::Remove { ids } => remove(remote, &ids).await,
        FavoriteCommand::Tags { command } => run_tags(remote, command).await,
    }
}

async fn run_tags(remote: &Remote, command: FavoriteTagCommand) -> Result<Value> {
    match command {
        FavoriteTagCommand::List => remote.get(&remote.path("favorite-tags")?).await,
        FavoriteTagCommand::Rename { id, name } => {
            let body = json!({ "name": name });
            single(
                remote,
                reqwest::Method::PATCH,
                &format!("favorite-tags/{id}"),
                Some(body),
            )
            .await
        }
        FavoriteTagCommand::Remove { id } => {
            single(
                remote,
                reqwest::Method::DELETE,
                &format!("favorite-tags/{id}"),
                None,
            )
            .await
        }
    }
}

/// Send one change to one favorite or tag and exit as `removal_exit` says
/// when WeChat did not apply it.
async fn single(
    remote: &Remote,
    method: reqwest::Method,
    suffix: &str,
    body: Option<Value>,
) -> Result<Value> {
    let value = change(remote, method, suffix, body).await?;
    if let Some(exit) = removal_exit(&value)? {
        outcome::set_exit(exit);
    }
    Ok(value)
}

/// Send one change. It is sent once; after an unknown outcome, check the
/// favorite or tag before sending it again.
async fn change(
    remote: &Remote,
    method: reqwest::Method,
    suffix: &str,
    body: Option<Value>,
) -> Result<Value> {
    remote
        .request(method, &remote.path(suffix)?, body, None)
        .await
}

/// Remove each favorite in turn, stopping at the first request that fails
/// or whose favorite WeChat did not remove.
async fn remove(remote: &Remote, ids: &[u32]) -> Result<Value> {
    let mut results = vec![];
    for id in ids {
        let result = change(
            remote,
            reqwest::Method::DELETE,
            &format!("favorites/{id}"),
            None,
        )
        .await;
        let value = result.map_err(|error| after_earlier(error, *id, &results))?;
        let stop = removal_exit(&value)?;
        results.push(value);
        if let Some(exit) = stop {
            outcome::set_exit(exit);
            break;
        }
    }
    Ok(if ids.len() > 1 {
        Value::Array(results)
    } else {
        results.pop().unwrap_or_default()
    })
}

/// The exit status to stop with when WeChat did not remove the favorite: 9
/// when it refused, 8 when it did not say, as for failed and unknown results.
fn removal_exit(value: &Value) -> Result<Option<i32>> {
    let change: wechat_core::FavoriteChange = serde_json::from_value(value.clone())?;
    Ok(outcome_exit(change.outcome))
}

/// The exit status for a note edit: 9 when WeChat refused, 8 when it did not
/// say; none when it applied the edit or saved a conflict copy.
fn note_exit(value: &Value) -> Result<Option<i32>> {
    let change: wechat_core::FavoriteNoteChange = serde_json::from_value(value.clone())?;
    Ok(match change.outcome {
        wechat_core::FavoriteNoteChangeOutcome::Applied
        | wechat_core::FavoriteNoteChangeOutcome::ConflictCopy => None,
        wechat_core::FavoriteNoteChangeOutcome::Refused => Some(9),
        wechat_core::FavoriteNoteChangeOutcome::Unconfirmed => Some(8),
    })
}

/// The exit status for an add: 9 when WeChat refused, 8 when it did not say.
fn add_exit(value: &Value) -> Result<Option<i32>> {
    let add: wechat_core::FavoriteAdd = serde_json::from_value(value.clone())?;
    Ok(outcome_exit(add.outcome))
}

/// The exit status for a tag change: the most serious outcome among its
/// tags, refused before unconfirmed; none when every tag was applied.
fn tags_exit(value: &Value) -> Result<Option<i32>> {
    let change: wechat_core::FavoriteTagsChange = serde_json::from_value(value.clone())?;
    Ok(change
        .tags
        .iter()
        .filter_map(|tag| outcome_exit(tag.outcome))
        .max())
}

/// 9 when WeChat refused, 8 when it did not say, as for failed and unknown
/// results; none when it applied the change.
fn outcome_exit(outcome: wechat_core::FavoriteChangeOutcome) -> Option<i32> {
    match outcome {
        wechat_core::FavoriteChangeOutcome::Applied => None,
        wechat_core::FavoriteChangeOutcome::Refused => Some(9),
        wechat_core::FavoriteChangeOutcome::Unconfirmed => Some(8),
    }
}

/// A failed removal's error, naming the favorites handled before it when
/// there were any.
fn after_earlier(error: anyhow::Error, id: u32, earlier: &[Value]) -> anyhow::Error {
    if earlier.is_empty() {
        return error;
    }
    let handled = Value::Array(earlier.to_vec());
    error.context(format!("favorites before {id} were handled: {handled}"))
}

/// Each argument as the API takes it: a stored tag's name as that name, else
/// a stored tag's ID as that ID, else a name.
async fn tag_names(remote: &Remote, tags: &[String]) -> Result<Vec<wechat_core::FavoriteTagName>> {
    if tags.is_empty() {
        return Ok(vec![]);
    }
    let stored: wechat_core::FavoriteTags =
        serde_json::from_value(remote.get(&remote.path("favorite-tags")?).await?)?;
    Ok(tags
        .iter()
        .map(|tag| {
            if stored.tags.iter().any(|candidate| candidate.name == *tag) {
                return wechat_core::FavoriteTagName::Name(tag.clone());
            }
            match tag.parse::<u32>() {
                Ok(id) if stored.tags.iter().any(|candidate| candidate.id == id) => {
                    wechat_core::FavoriteTagName::Id(id)
                }
                _ => wechat_core::FavoriteTagName::Name(tag.clone()),
            }
        })
        .collect())
}

/// The ID of the tag named `tag`, or `tag` itself when it is an ID.
async fn tag_id(remote: &Remote, tag: &str) -> Result<u32> {
    let tags: wechat_core::FavoriteTags =
        serde_json::from_value(remote.get(&remote.path("favorite-tags")?).await?)?;
    if let Some(found) = tags.tags.iter().find(|candidate| candidate.name == tag) {
        return Ok(found.id);
    }
    tag.parse()
        .with_context(|| format!("No Favorites tag is named {tag}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(outcome: &str) -> Value {
        json!({"id": 5, "outcome": outcome, "serviceCode": null, "profileError": null})
    }

    #[test]
    fn removal_stops_at_a_favorite_wechat_did_not_remove() {
        assert_eq!(removal_exit(&result("applied")).unwrap(), None);
        assert_eq!(removal_exit(&result("refused")).unwrap(), Some(9));
        assert_eq!(removal_exit(&result("unconfirmed")).unwrap(), Some(8));
        assert!(removal_exit(&json!({"id": 5})).is_err());
    }

    #[test]
    fn a_tag_change_exits_with_its_most_serious_tag_outcome() {
        let tags = |outcomes: &[&str]| {
            json!({
                "id": 7,
                "profileError": null,
                "tags": outcomes.iter().map(|outcome| json!({
                    "id": 3, "name": "Work", "action": "add", "outcome": outcome,
                })).collect::<Vec<_>>(),
            })
        };
        assert_eq!(tags_exit(&tags(&["applied", "applied"])).unwrap(), None);
        assert_eq!(
            tags_exit(&tags(&["applied", "unconfirmed"])).unwrap(),
            Some(8)
        );
        assert_eq!(
            tags_exit(&tags(&["unconfirmed", "refused"])).unwrap(),
            Some(9)
        );
        assert!(tags_exit(&json!({"id": 7})).is_err());
    }

    #[test]
    fn an_add_exits_with_its_outcome() {
        let add = |outcome: &str| json!({"id": null, "outcome": outcome, "serviceCode": null, "favorite": null, "profileError": null});
        assert_eq!(add_exit(&add("applied")).unwrap(), None);
        assert_eq!(add_exit(&add("refused")).unwrap(), Some(9));
        assert_eq!(add_exit(&add("unconfirmed")).unwrap(), Some(8));
        assert!(add_exit(&json!({"id": 5})).is_err());
    }

    #[test]
    fn a_failed_removal_names_earlier_favorites_only_when_there_are_some() {
        let first = after_earlier(anyhow::anyhow!("daemon request failed"), 5, &[]);
        assert_eq!(format!("{first:#}"), "daemon request failed");
        let later = after_earlier(
            anyhow::anyhow!("daemon request failed"),
            6,
            &[result("applied")],
        );
        assert!(format!("{later:#}").starts_with("favorites before 6 were handled: [{"));
    }

    #[test]
    fn set_note_parses_and_conflicts_with_tag_flags() {
        let cli = Cli::try_parse_from(["wx", "favorites", "set", "7", "--note", "line 1\nline 2"])
            .unwrap();
        match cli.command {
            Command::Favorites {
                command:
                    FavoriteCommand::Set {
                        id,
                        note,
                        add_tags,
                        remove_tags,
                    },
            } => {
                assert_eq!(id, 7);
                assert_eq!(note.as_deref(), Some("line 1\nline 2"));
                assert!(add_tags.is_empty());
                assert!(remove_tags.is_empty());
            }
            _ => panic!("expected favorites set"),
        }

        for argv in [
            [
                "wx",
                "favorites",
                "set",
                "7",
                "--note",
                "x",
                "--add-tag",
                "Work",
            ]
            .as_slice(),
            [
                "wx",
                "favorites",
                "set",
                "7",
                "--note",
                "x",
                "--remove-tag",
                "Work",
            ]
            .as_slice(),
            [
                "wx",
                "favorites",
                "set",
                "7",
                "--note",
                "x",
                "--add-tag",
                "A",
                "--remove-tag",
                "B",
            ]
            .as_slice(),
        ] {
            assert!(
                Cli::try_parse_from(argv).is_err(),
                "expected conflict for {argv:?}"
            );
        }
    }

    #[tokio::test]
    async fn set_note_calls_put_note_route_and_sets_outcome_exit_codes() {
        use axum::{extract::State, routing::put, Json, Router};
        use std::sync::{Arc, Mutex};

        #[derive(Clone)]
        struct MockState {
            seen: Arc<Mutex<Vec<Value>>>,
            outcome: Arc<Mutex<&'static str>>,
        }

        let state = MockState {
            seen: Arc::new(Mutex::new(vec![])),
            outcome: Arc::new(Mutex::new("applied")),
        };
        let app = Router::new()
            .route(
                "/v1/accounts/one/favorites/7/note",
                put(
                    |State(state): State<MockState>, Json(body): Json<Value>| async move {
                        state.seen.lock().unwrap().push(body);
                        let status = *state.outcome.lock().unwrap();
                        let copy_id = (status == "conflict_copy").then_some(42);
                        Json(json!({
                            "id": 7,
                            "outcome": status,
                            "conflictCopyId": copy_id,
                            "serviceCode": null,
                            "profileError": null
                        }))
                    },
                ),
            )
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let remote = Remote::from_parts(
            reqwest::Client::new(),
            reqwest::Url::parse(&format!("http://{addr}/")).unwrap(),
            "test-token",
            Some("one".into()),
        );

        for (status, expected_exit) in [
            ("applied", 0),
            ("conflict_copy", 0),
            ("refused", 9),
            ("unconfirmed", 8),
        ] {
            *state.outcome.lock().unwrap() = status;
            outcome::set_exit(0);
            let value = run(
                &remote,
                FavoriteCommand::Set {
                    id: 7,
                    note: Some(format!("body-{status}")),
                    add_tags: vec![],
                    remove_tags: vec![],
                },
            )
            .await
            .unwrap();
            assert_eq!(value["outcome"], status);
            assert_eq!(outcome::exit(), expected_exit);
            if status == "conflict_copy" {
                assert_eq!(value["conflictCopyId"], 42);
            }
        }
        outcome::set_exit(0);
        assert_eq!(
            *state.seen.lock().unwrap(),
            vec![
                json!({ "text": "body-applied" }),
                json!({ "text": "body-conflict_copy" }),
                json!({ "text": "body-refused" }),
                json!({ "text": "body-unconfirmed" }),
            ]
        );
        server.abort();
    }
}
