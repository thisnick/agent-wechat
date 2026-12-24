//! `wx messages transcribe`, which prints the text of a voice note.
use super::*;

/// The daemon may download the note first and waits up to a minute for the text.
const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Args)]
pub(crate) struct TranscribeArgs {
    /// Message ID of the voice note, from wx messages list (the id field).
    id: String,
}

/// Ask for the text of a voice note and print it: the whole result with
/// `--json`, otherwise the text, with who made it on standard error.
pub(crate) async fn run(r: &Remote, args: TranscribeArgs, output: Output) -> Result<()> {
    if args.id.is_empty() || args.id.len() > 8192 {
        bail!("invalid message ID");
    }
    let path = r.path(&format!("messages/{}/transcript", encode(&args.id)))?;
    let response = r
        .response_with_timeout(reqwest::Method::POST, &path, None, None, TRANSCRIBE_TIMEOUT)
        .await?;
    // Read loosely: a newer daemon may name a provider this build doesn't know.
    let transcript: Value = serde_json::from_slice(&bounded_bytes(response, 1024 * 1024).await?)?;
    if output.is_json() {
        return output.print(&transcript);
    }
    let provider = output::provider_name(&transcript["provider"]);
    match transcript["text"].as_str().filter(|text| !text.is_empty()) {
        Some(text) => {
            println!("{}", article_cli::printable(text));
            eprintln!("Transcribed by {provider}.");
        }
        None => eprintln!("{provider} found no speech in this voice note."),
    }
    Ok(())
}
