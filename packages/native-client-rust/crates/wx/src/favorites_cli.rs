//! Read saved Favorites and their tags.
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
    /// Read Favorites tags.
    Tags {
        #[command(subcommand)]
        command: FavoriteTagCommand,
    },
}

#[derive(Subcommand)]
pub enum FavoriteTagCommand {
    /// List Favorites tags with how many favorites carry each.
    List,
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
        FavoriteCommand::Tags {
            command: FavoriteTagCommand::List,
        } => remote.get(&remote.path("favorite-tags")?).await,
    }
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
