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
) -> Result<Value> {
    anyhow::ensure!(
        r.account.as_deref() == Some(confirm) && !confirm.is_empty(),
        "confirm the selected account ID"
    );
    let jpeg = avatar_fit::for_upload(file, fit)?;
    anyhow::ensure!(
        Core::valid_own_avatar(&jpeg),
        "expected a square JPEG up to 2048 pixels and 256 KiB"
    );
    let body = json!({"jpeg":STANDARD.encode(jpeg)});
    let result = r
        .post(&r.path("profile/avatar")?, body)
        .await
        .context("avatar update not confirmed; check the account before any further action")?;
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
