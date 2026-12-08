use serde::Deserialize;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

const WEBVIEW_WINDOW_LABEL: &str = "wechat-webview";
const MAX_URL_BYTES: usize = 8192;
const MAX_TITLE_CHARS: usize = 120;
const MAX_UA_BYTES: usize = 1024;

const WEIXIN_JS_BRIDGE_SHIM: &str = r#"(function(){
  if (window.__agentWeChatBridgeInstalled) return;
  window.__agentWeChatBridgeInstalled = true;
  if (!window.WeixinJSBridge) {
    var handlers = {};
    window.WeixinJSBridge = {
      invoke: function(api, params, cb) {
        var name = typeof api === 'string' ? api : '';
        if (typeof cb === 'function') {
          setTimeout(function() { cb({ err_msg: name + ':fail_nosupport' }); }, 0);
        }
      },
      call: function(api, params, cb) {
        this.invoke(api, params, cb);
      },
      on: function(ev, fn) {
        if (typeof ev === 'string' && typeof fn === 'function') {
          (handlers[ev] = handlers[ev] || []).push(fn);
        }
      }
    };
  }
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', function() {
      document.dispatchEvent(new Event('WeixinJSBridgeReady'));
    }, { once: true });
  } else {
    document.dispatchEvent(new Event('WeixinJSBridgeReady'));
  }
})();"#;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpenWeChatWebviewRequest {
    pub(crate) url: String,
    #[serde(default)]
    pub(crate) title: Option<String>,
    #[serde(default)]
    pub(crate) user_agent: Option<String>,
}

fn validate_web_url(raw: &str) -> Result<reqwest::Url, String> {
    if raw.is_empty() || raw.len() > MAX_URL_BYTES || raw.chars().any(char::is_control) {
        return Err("Invalid web URL".into());
    }
    let parsed = reqwest::Url::parse(raw).map_err(|_| "Invalid web URL".to_owned())?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none_or(|h| h.is_empty())
    {
        return Err("Only http and https URLs are supported".into());
    }
    Ok(parsed)
}

fn sanitize_title(raw: Option<&str>) -> String {
    let trimmed = raw.unwrap_or("").trim();
    let cleaned: String = trimmed
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE_CHARS)
        .collect();
    if cleaned.is_empty() {
        "WeChat WebViewer".into()
    } else {
        cleaned
    }
}

fn default_desktop_user_agent() -> &'static str {
    if cfg!(target_os = "macos") {
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 \
         (KHTML, like Gecko) MicroMessenger/7.0.20.1781(0x6700143B) \
         MacWechat/3.8.7(0x13080712) UnifiedPCMac NetType/WIFI Language/zh_CN"
    } else if cfg!(target_os = "windows") {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
         Chrome/126.0.0.0 Safari/537.36 MicroMessenger/7.0.20.1781(0x6700143B) \
         UnifiedPCWindows NetType/WIFI Language/zh_CN"
    } else {
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) \
         Chrome/126.0.0.0 Safari/537.36 MicroMessenger/7.0.20.1781(0x6700143B) \
         UnifiedPC NetType/WIFI Language/zh_CN"
    }
}

fn sanitize_user_agent(raw: Option<&str>) -> String {
    match raw.map(str::trim) {
        Some(ua)
            if !ua.is_empty() && ua.len() <= MAX_UA_BYTES && !ua.chars().any(char::is_control) =>
        {
            ua.to_owned()
        }
        _ => default_desktop_user_agent().to_owned(),
    }
}

#[tauri::command]
pub(crate) async fn desktop_open_wechat_webview(
    app: AppHandle,
    request: OpenWeChatWebviewRequest,
) -> Result<(), String> {
    let url = validate_web_url(&request.url)?;
    let title = sanitize_title(request.title.as_deref());
    let user_agent = sanitize_user_agent(request.user_agent.as_deref());

    if let Some(existing) = app.get_webview_window(WEBVIEW_WINDOW_LABEL) {
        let _ = existing.set_title(&title);
        let _ = existing.navigate(url);
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }

    // Dedicated window label (`wechat-webview`) stays isolated from `capabilities/main.json`
    // so external web content never receives Tauri IPC permissions.
    WebviewWindowBuilder::new(&app, WEBVIEW_WINDOW_LABEL, WebviewUrl::External(url))
        .title(title)
        .inner_size(980.0, 760.0)
        .min_inner_size(480.0, 420.0)
        .user_agent(&user_agent)
        .initialization_script(WEIXIN_JS_BRIDGE_SHIM)
        .on_navigation(|target| matches!(target.scheme(), "http" | "https"))
        .build()
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_only_http_and_https_urls() {
        assert!(validate_web_url("https://mp.weixin.qq.com/s/test").is_ok());
        assert!(validate_web_url("http://example.com/a").is_ok());
        for bad in [
            "",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "weixin://dl/moments",
            "data:text/html,hi",
            "https://example.com/\nfoo",
        ] {
            assert!(validate_web_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn sanitizes_title_and_user_agent() {
        assert_eq!(sanitize_title(None), "WeChat WebViewer");
        assert_eq!(sanitize_title(Some("  \n\t ")), "WeChat WebViewer");
        assert_eq!(sanitize_title(Some("Article\nTitle")), "ArticleTitle");
        assert!(sanitize_user_agent(Some("bad\nua")).contains("MicroMessenger"));
        assert_eq!(
            sanitize_user_agent(Some("CustomWechatUA/1.0")),
            "CustomWechatUA/1.0"
        );
    }

    #[test]
    fn bridge_shim_signals_unsupported_apis_cleanly() {
        assert!(WEIXIN_JS_BRIDGE_SHIM.contains("WeixinJSBridge"));
        assert!(WEIXIN_JS_BRIDGE_SHIM.contains(":fail_nosupport"));
        assert!(WEIXIN_JS_BRIDGE_SHIM.contains("WeixinJSBridgeReady"));
    }
}
