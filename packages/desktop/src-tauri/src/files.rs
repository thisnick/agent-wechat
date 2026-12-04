use crate::Desktop;
use std::io::{Seek, Write};
use std::path::Path;
use tauri::State;
use tauri_plugin_dialog::DialogExt;
use tokio::io::AsyncWriteExt;

fn safe_save_name(name: &str) -> String {
    Path::new(name)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty() && name.len() <= 255 && !name.chars().any(char::is_control))
        .unwrap_or("download")
        .to_owned()
}

fn validate_download_content_path(path: &str) -> Result<(), &'static str> {
    if path.len() > 4096 || path.contains(['?', '#', '\\', '\r', '\n']) {
        return Err("Invalid download path");
    }
    let lower = path.to_ascii_lowercase();
    if lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c") {
        return Err("Invalid download path");
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() != 7
        || !parts[0].is_empty()
        || parts[1] != "v1"
        || parts[2] != "accounts"
        || parts[3].is_empty()
        || parts[4] != "downloads"
        || parts[5].is_empty()
        || parts[6] != "content"
        || parts.iter().any(|part| *part == "." || *part == "..")
    {
        return Err("Invalid download path");
    }
    Ok(())
}

async fn stream_download_to_path(
    http: &reqwest::Client,
    url: reqwest::Url,
    bearer: &str,
    dest_path: &Path,
) -> Result<(), String> {
    let parent = dest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or("Choose a valid destination")?;
    let mut response = http
        .get(url)
        .bearer_auth(bearer)
        .send()
        .await
        .map_err(|_| "Cannot reach the hub to save this download")?;
    if !response.status().is_success() {
        return Err(format!(
            "Download could not be read (HTTP {})",
            response.status().as_u16()
        ));
    }
    let expected_len = response.content_length();
    let temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|_| "Cannot create the destination file")?;
    let std_file = temp
        .as_file()
        .try_clone()
        .map_err(|_| "Cannot open the destination file")?;
    let mut async_file = tokio::fs::File::from_std(std_file);
    let mut received = 0u64;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Download interrupted while saving")?
    {
        received = received
            .checked_add(chunk.len() as u64)
            .ok_or("Download size overflow")?;
        if expected_len.is_some_and(|expected| received > expected) {
            return Err("Download size exceeded expected length".into());
        }
        async_file
            .write_all(&chunk)
            .await
            .map_err(|_| "Cannot write the download")?;
    }
    if expected_len.is_some_and(|expected| received != expected) {
        return Err("Download ended before all bytes were received".into());
    }
    async_file
        .flush()
        .await
        .map_err(|_| "Cannot finish writing the download")?;
    async_file
        .sync_all()
        .await
        .map_err(|_| "Cannot finish writing the download")?;
    drop(async_file);
    temp.persist(dest_path)
        .map_err(|_| "Cannot replace the destination file")?;
    Ok(())
}

#[tauri::command]
pub async fn desktop_save_download(
    app: tauri::AppHandle,
    state: State<'_, Desktop>,
    connection_id: String,
    path: String,
    name: String,
) -> Result<bool, String> {
    validate_download_content_path(&path)?;
    let active = {
        let inner = state.inner.lock().await;
        let active = inner
            .active
            .clone()
            .filter(|active| active.connection.id == connection_id)
            .ok_or("Reconnect to the selected hub")?;
        if active.connection.local {
            state.check_local_hub_running(&inner)?;
        }
        active
    };
    let base =
        crate::config::endpoint(&active.connection.endpoint).map_err(|_| "Invalid hub address")?;
    let url = base.join(&path).map_err(|_| "Invalid download path")?;
    let safe_name = safe_save_name(&name);
    let selected = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_file_name(safe_name)
            .blocking_save_file()
    })
    .await
    .map_err(|_| "Cannot open the save dialog")?;
    let Some(selected) = selected else {
        return Ok(false);
    };
    let dest_path = selected.into_path().map_err(|_| "Choose a local file")?;
    stream_download_to_path(&active.http, url, active.key.as_str(), &dest_path).await?;
    Ok(true)
}

#[tauri::command]
pub async fn desktop_reveal(state: State<'_, Desktop>, id: String) -> Result<String, String> {
    let inner = state.inner.lock().await;
    if !inner.config.connections.iter().any(|value| value.id == id) {
        return Err("Saved hub was not found".into());
    }
    crate::credentials::read(&inner.config.installation_id, &id)
        .map_err(|error| error.to_string())?
        .map(|value| value.to_string())
        .ok_or("The saved access key is missing".into())
}

#[tauri::command]
pub async fn desktop_save_file(
    app: tauri::AppHandle,
    state: State<'_, Desktop>,
    id: String,
    name: String,
) -> Result<bool, String> {
    let mut upload = state
        .uploads
        .lock()
        .await
        .remove(&id)
        .ok_or("Download was cancelled")?;
    tokio::io::AsyncWriteExt::flush(&mut upload.file)
        .await
        .map_err(|_| "Cannot prepare the download")?;
    let name = std::path::Path::new(&name)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty() && name.len() <= 255)
        .unwrap_or("download")
        .to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(selected) = app.dialog().file().set_file_name(name).blocking_save_file() else {
            return Ok(false);
        };
        let path = selected.into_path().map_err(|_| "Choose a local file")?;
        let parent = path.parent().ok_or("Choose a valid destination")?;
        let mut destination = tempfile::NamedTempFile::new_in(parent)
            .map_err(|_| "Cannot create the destination file")?;
        let mut source = upload
            .temp
            .reopen()
            .map_err(|_| "Cannot read the download")?;
        source.rewind().map_err(|_| "Cannot read the download")?;
        std::io::copy(&mut source, &mut destination).map_err(|_| "Cannot save the download")?;
        destination
            .as_file()
            .sync_all()
            .map_err(|_| "Cannot save the download")?;
        destination
            .persist(path)
            .map_err(|_| "Cannot replace the destination file")?;
        Ok(true)
    })
    .await
    .map_err(|_| "Cannot open the save dialog")?
}

#[tauri::command]
pub async fn desktop_export_key(
    app: tauri::AppHandle,
    state: State<'_, Desktop>,
    id: String,
) -> Result<bool, String> {
    let inner = state.inner.lock().await;
    if !inner
        .config
        .connections
        .iter()
        .any(|connection| connection.id == id)
    {
        return Err("Saved hub was not found".into());
    }
    let key = crate::credentials::read(&inner.config.installation_id, &id)
        .map_err(|error| error.to_string())?
        .ok_or("The saved access key is missing")?;
    drop(inner);
    tauri::async_runtime::spawn_blocking(move || {
        let Some(selected) = app
            .dialog()
            .file()
            .set_file_name("agent-wechat-token")
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = selected.into_path().map_err(|_| "Choose a local file")?;
        let parent = path.parent().ok_or("Choose a valid destination")?;
        let mut file = wechat_platform::private_tempfile_in(parent, ".agent-wechat-token-")
            .map_err(|_| "Cannot create the protected token file")?;
        writeln!(file, "{}", key.as_str()).map_err(|_| "Cannot save the token file")?;
        file.as_file()
            .sync_all()
            .map_err(|_| "Cannot save the token file")?;
        file.persist(path)
            .map_err(|_| "Cannot replace the token file")?;
        Ok(true)
    })
    .await
    .map_err(|_| "Cannot open the save dialog")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn validate_download_content_path_accepts_only_account_download_content() {
        assert!(
            validate_download_content_path("/v1/accounts/one/downloads/dl_123/content").is_ok()
        );
        assert!(
            validate_download_content_path("/v1/accounts/one/downloads/../other/content").is_err()
        );
        assert!(validate_download_content_path("/v1/accounts/one/media/a1/content").is_err());
        assert!(
            validate_download_content_path("/v1/accounts/one/downloads/dl_1/content?x=1").is_err()
        );
        assert!(
            validate_download_content_path("/v1/accounts/one/downloads/%2e%2e/content").is_err()
        );
    }

    #[tokio::test]
    async fn stream_download_to_path_writes_bytes_and_cleans_up_on_truncated_stream() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for mode in ["ok", "truncated"] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut req = [0u8; 1024];
                let _ = socket.read(&mut req).await;
                if mode == "ok" {
                    let body = b"streamed-archive-bytes";
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    socket.write_all(header.as_bytes()).await.unwrap();
                    socket.write_all(body).await.unwrap();
                } else {
                    let header =
                        "HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nshort";
                    socket.write_all(header.as_bytes()).await.unwrap();
                }
                let _ = socket.shutdown().await;
            }
        });

        let client = reqwest::Client::new();
        let tmp = tempfile::tempdir().unwrap();
        let ok_dest = tmp.path().join("ok.zip");
        let url = reqwest::Url::parse(&format!(
            "http://{addr}/v1/accounts/one/downloads/dl_1/content"
        ))
        .unwrap();
        stream_download_to_path(&client, url.clone(), "tok", &ok_dest)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&ok_dest).unwrap(), b"streamed-archive-bytes");

        let bad_dest = tmp.path().join("bad.zip");
        assert!(stream_download_to_path(&client, url, "tok", &bad_dest)
            .await
            .is_err());
        assert!(!bad_dest.exists());
        // Only ok.zip should exist; NamedTempFile cleaned up on drop.
        let entries: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().collect();
        assert_eq!(entries.len(), 1);
        server.await.unwrap();
    }
}
