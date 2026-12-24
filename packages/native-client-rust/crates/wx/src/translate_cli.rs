//! `wx messages translate`, which prints a message's text in another language.
use super::*;

/// The daemon asks WeChat up to twice.
const TRANSLATE_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Args)]
pub(crate) struct TranslateArgs {
    /// Message ID of a text message or a quoted reply, from wx messages list (the id field).
    id: String,
    /// Language to translate to, such as en, zh_CN or ja.
    #[arg(long, value_name = "LANG")]
    to: String,
}

/// Ask for a translation and print it: the whole result with `--json`,
/// otherwise the text, with WeChat's credit on standard error.
pub(crate) async fn run(r: &Remote, args: TranslateArgs, output: Output) -> Result<()> {
    if args.id.is_empty() || args.id.len() > 8192 {
        bail!("invalid message ID");
    }
    let path = r.path(&format!("messages/{}/translate", encode(&args.id)))?;
    let body = serde_json::to_value(wechat_core::MessageTranslationRequest { to: args.to })?;
    let response = r
        .response_with_timeout(
            reqwest::Method::POST,
            &path,
            Some(body),
            None,
            TRANSLATE_TIMEOUT,
        )
        .await?;
    let translation: wechat_core::MessageTranslation =
        serde_json::from_slice(&bounded_bytes(response, 1024 * 1024).await?)?;
    if output.is_json() {
        return output.print(&translation);
    }
    println!("{}", article_cli::printable(&translation.text));
    if let Some(credit) = &translation.credit {
        eprintln!("{}", article_cli::printable(credit));
    }
    Ok(())
}
