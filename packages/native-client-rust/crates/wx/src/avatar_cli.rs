//! Self-avatar controls.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};

const MAX_BACKUP: u64 = 8 * 1024 * 1024;

pub(super) async fn backup(r: &Remote, output: &Path) -> Result<Value> {
    let response = r
        .response(reqwest::Method::GET, &r.path("profile/avatar")?, None, None)
        .await?;
    let bytes = bounded_bytes(response, MAX_BACKUP as usize).await?;
    let info = wechat_media::inspect_image(&bytes)?;
    anyhow::ensure!(
        matches!(info.content_type.as_str(), "image/jpeg" | "image/png"),
        "unsupported avatar"
    );
    private_output(output, &bytes)?;
    Ok(
        json!({"width":info.width,"height":info.height,"format":info.content_type,
        "bytes":bytes.len(),"sha256":format!("{:x}",Sha256::digest(&bytes))}),
    )
}

pub(super) async fn upload(
    r: &Remote,
    file: &Path,
    confirm: &str,
    fit: Option<&str>,
    fast: bool,
) -> Result<Value> {
    anyhow::ensure!(
        r.account.as_deref() == Some(confirm) && !confirm.is_empty(),
        "confirm the selected account ID"
    );
    let image = avatar_fit::for_upload(file, fit, fast)?;
    let body = if image.starts_with(b"\x89PNG") {
        json!({"png": STANDARD.encode(image)})
    } else {
        json!({"jpeg": STANDARD.encode(image)})
    };
    // A large picture needs many sequential acknowledgements.
    let response = r
        .response_with_timeout(
            reqwest::Method::POST,
            &r.path("profile/avatar")?,
            Some(body),
            None,
            Duration::from_secs(300),
        )
        .await
        .context("avatar update not confirmed; check the account before any further action")?;
    let result = serde_json::from_slice(&bounded_bytes(response, 1024 * 1024).await?)?;
    verified(result)
}

fn verified(result: Value) -> Result<Value> {
    #[derive(serde::Deserialize)]
    struct Receipt {
        accepted: bool,
    }
    anyhow::ensure!(
        serde_json::from_value::<Receipt>(result).is_ok_and(|r| r.accepted),
        "avatar update unconfirmed; do not retry"
    );
    Ok(json!({"accepted":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn own_avatar_requires_positive_receipt() {
        assert!(verified(json!({"accepted":true})).is_ok());
        for value in [
            json!({}),
            json!({"accepted":false}),
            json!({"accepted":"true"}),
        ] {
            assert!(verified(value).is_err());
        }
    }
}
