//! `wx messages translate`, which prints a message's text in another language.
use super::*;

/// The daemon asks WeChat up to twice.
const TRANSLATE_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Args)]
pub(crate) struct TranslateArgs {
    /// Message ID of a text message, a quoted reply or a voice note that was turned into text,
    /// from wx messages list (the id field).
    id: String,
    /// Language to translate to: zh_CN, zh_TW, zh_HK, en, id, ms, es, ko, it, ja, pt, ru, th, vi,
    /// ar, tr, de or fr. Replaces the saved translation.
    #[arg(long, value_name = "LANG", required_unless_present = "clear")]
    to: Option<String>,
    /// Remove the translation saved with the message instead.
    #[arg(long, conflicts_with = "to")]
    clear: bool,
}

/// Ask for a translation and print it: the whole result with `--json`,
/// otherwise the text, with who made it on standard error.
pub(crate) async fn run(r: &Remote, args: TranslateArgs, output: Output) -> Result<()> {
    if args.id.is_empty() || args.id.len() > 8192 {
        bail!("invalid message ID");
    }
    let path = r.path(&format!("messages/{}/translation", encode(&args.id)))?;
    let (method, body) = match args.to {
        Some(to) => {
            let request = wechat_core::MessageTranslationRequest { to };
            (reqwest::Method::POST, Some(serde_json::to_value(request)?))
        }
        None => (reqwest::Method::DELETE, None),
    };
    let response = r
        .response_with_timeout(method, &path, body, None, TRANSLATE_TIMEOUT)
        .await?;
    // Read loosely: a newer daemon may name a provider this build doesn't know.
    let result: Value = serde_json::from_slice(&bounded_bytes(response, 1024 * 1024).await?)?;
    if output.is_json() {
        return output.print(&result);
    }
    if args.clear {
        println!("Translation removed.");
        return Ok(());
    }
    let text = result["text"].as_str().unwrap_or_default();
    println!("{}", article_cli::printable(text));
    let provider = output::provider_name(&result["provider"]);
    eprintln!("Translated by {provider}.");
    Ok(())
}
