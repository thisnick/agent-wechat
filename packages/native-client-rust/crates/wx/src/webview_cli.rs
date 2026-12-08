//! WebView authorization commands (`wx webview`).
use super::Remote;
use anyhow::Result;
use clap::Subcommand;
use serde_json::{json, Value};

/// Commands for authorizing URLs for the WeChat WebViewer (`geta8key`).
#[derive(Subcommand)]
pub enum WebviewCommand {
    /// Authorize an HTTP or HTTPS URL for the selected account (`geta8key`).
    Resolve {
        /// Target HTTP or HTTPS URL.
        url: String,
        /// Optional WeChat WebView entry scene (default `2`).
        #[arg(long)]
        scene: Option<u32>,
        /// Optional WeChat WebView trigger reason (default `1`).
        #[arg(long)]
        reason: Option<u32>,
        /// Optional peer or chat username associated with the link.
        #[arg(long)]
        username: Option<String>,
    },
}

pub(super) async fn run(r: &Remote, command: WebviewCommand) -> Result<Value> {
    match command {
        WebviewCommand::Resolve {
            url,
            scene,
            reason,
            username,
        } => {
            let mut body = json!({ "url": url });
            if let Some(scene) = scene {
                body["scene"] = json!(scene);
            }
            if let Some(reason) = reason {
                body["reason"] = json!(reason);
            }
            if let Some(username) = username {
                body["friendUsername"] = json!(username);
            }
            r.post(&r.path("webview/a8key")?, body).await
        }
    }
}
