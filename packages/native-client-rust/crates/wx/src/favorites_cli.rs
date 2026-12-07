//! Read saved Favorites and their tags; remove favorites and change tags.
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
    /// Add tags to a favorite and remove tags from it on WeChat, in one request.
    Set {
        /// Favorite ID from favorites list.
        id: u32,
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
        FavoriteCommand::Set {
            id,
            add_tags,
            remove_tags,
        } => {
            if add_tags.is_empty() && remove_tags.is_empty() {
                bail!("invalid input: give --add-tag or --remove-tag");
            }
            let body = json!({
                "addTags": tag_names(remote, &add_tags).await?,
                "removeTags": tag_names(remote, &remove_tags).await?,
            });
            change(
                remote,
                reqwest::Method::PATCH,
                &format!("favorites/{id}"),
                Some(body),
            )
            .await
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
            change(
                remote,
                reqwest::Method::PATCH,
                &format!("favorite-tags/{id}"),
                Some(body),
            )
            .await
        }
        FavoriteTagCommand::Remove { id } => {
            change(
                remote,
                reqwest::Method::DELETE,
                &format!("favorite-tags/{id}"),
                None,
            )
            .await
        }
    }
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

/// Remove each favorite in turn, stopping at the first failed request.
async fn remove(remote: &Remote, ids: &[u32]) -> Result<Value> {
    let mut results = vec![];
    for id in ids {
        let result = change(
            remote,
            reqwest::Method::DELETE,
            &format!("favorites/{id}"),
            None,
        )
        .await
        .with_context(|| {
            format!(
                "favorites before {id} were handled: {}",
                Value::Array(results.clone())
            )
        })?;
        results.push(result);
    }
    Ok(if ids.len() > 1 {
        Value::Array(results)
    } else {
        results.pop().unwrap_or_default()
    })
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
