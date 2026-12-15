//! `wx stickers send`: send a Saved or added-pack sticker, optionally as a reply.
use super::*;

#[derive(clap::Args)]
pub struct StickerSendArgs {
    /// Stable sticker content identity.
    pub id: String,
    /// Official pack identity; omit to select Saved.
    #[arg(long)]
    pub pack: Option<String>,
    /// Intended contact or chat identity.
    #[arg(long)]
    pub to: String,
    /// Reply to a stored message in this chat; also supply its exact server ID.
    #[arg(long, requires = "quote_server_id")]
    pub quote_message_id: Option<String>,
    /// Exact server ID of the quoted message; use it with --quote-message-id.
    #[arg(long, requires = "quote_message_id")]
    pub quote_server_id: Option<String>,
    #[command(flatten)]
    pub job: StickerJobOptions,
}

fn sticker_send_body(args: &StickerSendArgs) -> Result<Value> {
    let quote = client_actions::parse_quote_reference(
        args.quote_message_id.clone(),
        args.quote_server_id.clone(),
    )?;
    let source = if let Some(pack) = &args.pack {
        json!({"kind":"pack","packId":pack,"stickerId":args.id})
    } else {
        json!({"kind":"saved","stickerId":args.id})
    };
    let mut body = json!({"kind":"sticker","threadId":args.to,"source":source});
    if let Some(quote) = quote {
        body["quote"] = serde_json::to_value(quote)?;
    }
    Ok(body)
}

pub(super) async fn send(remote: &Remote, args: StickerSendArgs) -> Result<Value> {
    let body = sticker_send_body(&args)?;
    let key = args.job.key();
    let value = remote
        .request(
            reqwest::Method::POST,
            &remote.path("sends")?,
            Some(body),
            Some(&key),
        )
        .await?;
    args.job.finish(remote, value, &key).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;

    fn parse(flags: &[&str]) -> Result<StickerSendArgs, clap::Error> {
        let argv = ["wx", "stickers", "send"].iter().chain(flags);
        let Command::Stickers {
            command: StickerCommand::Send(args),
        } = Cli::try_parse_from(argv)?.command
        else {
            panic!("expected stickers send");
        };
        Ok(*args)
    }

    #[test]
    fn sticker_send_accepts_optional_quote_pair_and_builds_request_body() {
        let plain = parse(&["0123456789abcdef0123456789abcdef", "--to", "peer"]).unwrap();
        let plain_body = sticker_send_body(&plain).unwrap();
        assert_eq!(plain_body["kind"], "sticker");
        assert_eq!(plain_body["threadId"], "peer");
        assert!(plain_body.get("quote").is_none());

        let quoted = parse(&[
            "0123456789abcdef0123456789abcdef",
            "--pack",
            "pack-1",
            "--to",
            "room@chatroom",
            "--quote-message-id",
            "msg_1",
            "--quote-server-id",
            "9000000000000000101",
        ])
        .unwrap();
        let quoted_body = sticker_send_body(&quoted).unwrap();
        assert_eq!(quoted_body["source"]["kind"], "pack");
        assert_eq!(quoted_body["source"]["packId"], "pack-1");
        assert_eq!(
            quoted_body["quote"],
            json!({"messageId": "msg_1", "serverId": "9000000000000000101"})
        );

        assert!(parse(&[
            "0123456789abcdef0123456789abcdef",
            "--to",
            "peer",
            "--quote-message-id",
            "msg_1",
        ])
        .is_err());
        assert!(parse(&[
            "0123456789abcdef0123456789abcdef",
            "--to",
            "peer",
            "--quote-server-id",
            "42",
        ])
        .is_err());
    }
}
