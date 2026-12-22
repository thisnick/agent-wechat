//! `wx stickers send`: send a Saved or added-pack sticker, optionally as a reply.
use super::*;

#[derive(clap::Args)]
#[command(group(
    clap::ArgGroup::new("quote_target")
        .args(["quote_message_id", "quote_server_id"])
        .multiple(true)
))]
pub struct StickerSendArgs {
    /// Stable sticker content identity.
    pub id: String,
    /// Official pack identity; omit to select Saved.
    #[arg(long)]
    pub pack: Option<String>,
    /// Intended contact or chat identity.
    #[arg(long)]
    pub to: String,
    /// Stored message ID to reply to; give this, --quote-server-id, or both to cross-check.
    #[arg(long)]
    pub quote_message_id: Option<String>,
    /// Exact server ID of the message to reply to; give this, --quote-message-id, or both to
    /// cross-check.
    #[arg(long)]
    pub quote_server_id: Option<String>,
    /// Exact substring of the quoted message to quote partially.
    #[arg(long, value_name = "TEXT", requires = "quote_target")]
    pub quote_text: Option<String>,
    /// 1-based occurrence number of --quote-text when it appears more than once in the quoted
    /// message.
    #[arg(long, value_name = "N", requires = "quote_text", value_parser = clap::value_parser!(u32).range(1..))]
    pub quote_occurrence: Option<u32>,
    #[command(flatten)]
    pub job: StickerJobOptions,
}

fn sticker_send_body(args: &StickerSendArgs) -> Result<Value> {
    let quote = client_actions::parse_quote_reference_with_partial(
        args.quote_message_id.clone(),
        args.quote_server_id.clone(),
        args.quote_text.clone(),
        args.quote_occurrence,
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
    fn sticker_send_accepts_optional_quote_ids_and_builds_request_body() {
        let plain = parse(&["0123456789abcdef0123456789abcdef", "--to", "peer"]).unwrap();
        let plain_body = sticker_send_body(&plain).unwrap();
        assert_eq!(plain_body["kind"], "sticker");
        assert_eq!(plain_body["threadId"], "peer");
        assert!(plain_body.get("quote").is_none());

        let quoted_both = parse(&[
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
        let quoted_body = sticker_send_body(&quoted_both).unwrap();
        assert_eq!(quoted_body["source"]["kind"], "pack");
        assert_eq!(quoted_body["source"]["packId"], "pack-1");
        assert_eq!(
            quoted_body["quote"],
            json!({"messageId": "msg_1", "serverId": "9000000000000000101"})
        );

        let quoted_msg_only = parse(&[
            "0123456789abcdef0123456789abcdef",
            "--to",
            "peer",
            "--quote-message-id",
            "msg_1",
        ])
        .unwrap();
        let msg_only_body = sticker_send_body(&quoted_msg_only).unwrap();
        assert_eq!(msg_only_body["quote"], json!({"messageId": "msg_1"}));
        assert!(msg_only_body["quote"].get("serverId").is_none());

        let quoted_srv_only = parse(&[
            "0123456789abcdef0123456789abcdef",
            "--to",
            "peer",
            "--quote-server-id",
            "9000000000000000101",
        ])
        .unwrap();
        let srv_only_body = sticker_send_body(&quoted_srv_only).unwrap();
        assert_eq!(
            srv_only_body["quote"],
            json!({"serverId": "9000000000000000101"})
        );
        assert!(srv_only_body["quote"].get("messageId").is_none());

        let bad_msg = parse(&[
            "0123456789abcdef0123456789abcdef",
            "--to",
            "peer",
            "--quote-message-id",
            "",
        ])
        .unwrap();
        assert!(sticker_send_body(&bad_msg).is_err());
        let bad_srv = parse(&[
            "0123456789abcdef0123456789abcdef",
            "--to",
            "peer",
            "--quote-server-id",
            "0",
        ])
        .unwrap();
        assert!(sticker_send_body(&bad_srv).is_err());

        let partial = parse(&[
            "0123456789abcdef0123456789abcdef",
            "--to",
            "peer",
            "--quote-message-id",
            "msg_1",
            "--quote-text",
            "Tuesday",
            "--quote-occurrence",
            "2",
        ])
        .unwrap();
        let partial_body = sticker_send_body(&partial).unwrap();
        assert_eq!(
            partial_body["quote"],
            json!({
                "messageId": "msg_1",
                "partial": {"text": "Tuesday", "occurrence": 1}
            })
        );
        assert!(parse(&[
            "0123456789abcdef0123456789abcdef",
            "--to",
            "peer",
            "--quote-text",
            "Tuesday",
        ])
        .is_err());
    }
}
