//! Route sound through the OS notification service so system quiet settings apply.
use crate::call_notifications::CallActionTarget;
use crate::notifications::Target;
use anyhow::Result;
use std::time::Duration;

#[cfg(windows)]
use tauri_plugin_notification::NotificationExt;

/// The bundled message sound's file name, as the UserNotifications framework looks it up.
#[cfg(target_os = "macos")]
const SOUND_FILE: &str = "AgentWechatSoftPair.wav";
/// The bundled ~24 s incoming-call ringtone's file name, as UserNotifications looks it up.
#[cfg(target_os = "macos")]
const RING_SOUND_FILE: &str = "AgentWechatSoftRingLong.wav";
/// Standard macOS fallback sound name for unbundled `tauri dev` runs where app-bundle
/// WAV files cannot be resolved by `NSUserNotification`.
#[cfg(target_os = "macos")]
const UNBUNDLED_DEFAULT_SOUND: &str = "NSUserNotificationDefaultSoundName";
#[cfg(windows)]
const SOUND_NAME: &str = "Default";

/// Whether an incoming-call OS alert is for a direct call (Answer + Decline) or a
/// group conference invitation (Open only — WeChat has no reject RPC for conferences).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallAlertKind {
    Direct,
    Conference,
}

/// How the OS handles background ringtone audio for a posted incoming-call alert.
///
/// All variants are matched cross-platform; each OS only constructs the variants
/// its notification API can produce.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum CallAlertAudio {
    /// OS notification owns background ringtone audio exclusively (macOS bundled ~24 s
    /// WAV or Windows WinRT `incomingCall` looping toast). No fallback timer to WebAudio.
    OsOwned,
    /// OS played a bounded one-shot clip; after this duration, in-app WebAudio may take
    /// over while the visual notification stays open.
    OsOneShot(Duration),
    /// Notification is intentionally silent (user disabled notification sound or OS
    /// notification settings disabled alerts for this app).
    Silent,
    /// OS notification daemon cannot play sound (for example Linux `dunst`/`mako`);
    /// hand off immediately to in-app WebAudio while unfocused if sound is enabled.
    HandOffToApp,
}

/// Result of posting an incoming-call OS alert.
pub struct PostedCallNotification {
    pub alert: ActiveCallAlert,
    pub audio: CallAlertAudio,
}

/// Handle to a posted incoming-call OS alert so it can be dismissed as soon as
/// the offer expires, is answered, is declined, or the main window is focused.
///
/// On macOS this removes the delivered request via `UNUserNotificationCenter`;
/// on Windows it hides the toast and removes it from Action Center; on Linux it
/// invokes D-Bus `CloseNotification`.
pub struct ActiveCallAlert {
    #[cfg(target_os = "macos")]
    request_id: Option<String>,
    #[cfg(target_os = "linux")]
    cancel: tokio_util::sync::CancellationToken,
    #[cfg(windows)]
    handle: Option<crate::windows_notifications::WindowsCallAlertHandle>,
}

impl ActiveCallAlert {
    #[cfg(test)]
    pub(crate) fn dummy_for_test() -> Self {
        Self {
            #[cfg(target_os = "macos")]
            request_id: None,
            #[cfg(target_os = "linux")]
            cancel: tokio_util::sync::CancellationToken::new(),
            #[cfg(windows)]
            handle: Some(crate::windows_notifications::WindowsCallAlertHandle::dummy_for_test()),
        }
    }

    pub fn clear(self) {
        #[cfg(target_os = "macos")]
        if let Some(request_id) = self.request_id {
            if crate::macos_notifications::available() {
                crate::macos_notifications::remove_request(&request_id);
            }
        }
        #[cfg(target_os = "linux")]
        self.cancel.cancel();
        #[cfg(windows)]
        if let Some(handle) = self.handle {
            handle.clear();
        }
    }
}

/// Fields needed to present one desktop message or due-reminder alert.
pub struct MessageAlert<'a> {
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    pub body: &'a str,
    /// Thread that delivered the event (used for macOS Notification Center grouping).
    pub delivery_thread_id: &'a str,
    /// Destination opened when the user clicks the alert.
    pub target: Target,
    /// WeChat server ID of a quotable message, offered to macOS inline Reply.
    pub server_id: Option<String>,
    pub sound: bool,
}

#[cfg(windows)]
pub async fn show(app: &tauri::AppHandle, alert: MessageAlert<'_>) -> Result<()> {
    let _ = (&alert.delivery_thread_id, &alert.server_id);
    if let Some(subtitle) = alert.subtitle {
        return show_group(
            app,
            alert.title,
            subtitle,
            alert.body,
            Some(alert.target),
            alert.sound,
        );
    }
    let mut notification = app
        .notification()
        .builder()
        .title(alert.title)
        .body(alert.body)
        .extra("target", alert.target);
    if alert.sound {
        notification = notification.sound(SOUND_NAME);
    }
    notification.show()?;
    Ok(())
}

#[cfg(windows)]
pub async fn show_call(
    app: &tauri::AppHandle,
    request_id: &str,
    title: &str,
    body: &str,
    target: CallActionTarget,
    kind: CallAlertKind,
    sound: bool,
) -> Result<PostedCallNotification> {
    let app_handle = app.clone();
    let request_id = request_id.to_owned();
    let title = title.to_owned();
    let body = body.to_owned();
    let (handle, notifier_enabled) = tokio::task::spawn_blocking(move || {
        crate::windows_notifications::show_call(
            &app_handle,
            &request_id,
            &title,
            &body,
            target,
            kind,
            sound,
        )
    })
    .await??;
    let audio = if !sound {
        CallAlertAudio::Silent
    } else if notifier_enabled == Some(false) {
        CallAlertAudio::Silent
    } else if notifier_enabled == Some(true) {
        CallAlertAudio::OsOwned
    } else {
        CallAlertAudio::HandOffToApp
    };
    Ok(PostedCallNotification {
        alert: ActiveCallAlert {
            handle: Some(handle),
        },
        audio,
    })
}

#[cfg(windows)]
fn native_group_notification(
    title: &str,
    subtitle: &str,
    body: &str,
    sound: bool,
) -> notify_rust::Notification {
    let mut notification = notify_rust::Notification::new();
    notification
        .summary(title)
        .subtitle(subtitle)
        .body(body)
        .auto_icon();
    if sound {
        notification.sound_name(SOUND_NAME);
    }
    notification
}

#[cfg(windows)]
fn show_group(
    app: &tauri::AppHandle,
    title: &str,
    subtitle: &str,
    body: &str,
    target: Option<Target>,
    sound: bool,
) -> Result<()> {
    // The Tauri builder omits subtitles. Use its underlying native library for
    // group alerts, preserving the same application identity and click handling.
    let mut notification = native_group_notification(title, subtitle, body, sound);
    let exe = tauri::utils::platform::current_exe()?;
    if exe.parent().is_some_and(|parent| {
        !["debug", "release"]
            .iter()
            .any(|profile| parent.ends_with(std::path::Path::new("target").join(profile)))
    }) {
        notification.app_id(&app.config().identifier);
    }
    let clicked = app.clone();
    std::thread::Builder::new()
        .name("group-notification".into())
        .spawn(move || {
            let Ok(handle) = notification.show() else {
                return;
            };
            let _ = handle.wait_for_response(|response: &notify_rust::NotificationResponse| {
                if response.is_default_action() {
                    if let Some(target) = target {
                        crate::notifications::open_target(clicked, target);
                    }
                }
            });
        })?;
    Ok(())
}

/// Shows the alert; in the bundled app, clicking it opens `target`.
///
/// The bundled app posts through the UserNotifications framework: alerts are grouped
/// by chat, a click works even after the app restarted, and a quotable message offers
/// an inline Reply (see `macos_notifications`). Without a bundle, such as under
/// `tauri dev`, it falls back to `mac-notification-sys`; those alerts do not open
/// the chat when clicked.
#[cfg(target_os = "macos")]
pub async fn show(app: &tauri::AppHandle, alert: MessageAlert<'_>) -> Result<()> {
    if crate::macos_notifications::available() {
        let payload = crate::notifications::Payload {
            target: alert.target.clone(),
            server_id: alert.server_id,
        };
        let category = if alert.target.is_reminder() {
            crate::macos_notifications::AlertCategory::Reminder
        } else if payload.quotable() {
            crate::macos_notifications::AlertCategory::MessageReply
        } else {
            crate::macos_notifications::AlertCategory::Message
        };
        crate::macos_notifications::post(&crate::macos_notifications::Alert {
            request_id: &alert.target.request_id(),
            thread_key: &alert.target.alert_thread_key(alert.delivery_thread_id),
            title: alert.title,
            subtitle: alert.subtitle,
            body: alert.body,
            sound: alert.sound.then_some(SOUND_FILE),
            payload: &serde_json::to_string(&payload)?,
            category,
        });
        return Ok(());
    }
    show_fallback(app, alert.title, alert.subtitle, alert.body, alert.sound)
}

/// Shows an incoming-call alert using the bundled ~24 s ringtone and call actions.
#[cfg(target_os = "macos")]
pub async fn show_call(
    app: &tauri::AppHandle,
    request_id: &str,
    title: &str,
    body: &str,
    target: CallActionTarget,
    kind: CallAlertKind,
    sound: bool,
) -> Result<PostedCallNotification> {
    if crate::macos_notifications::available() {
        crate::macos_notifications::refresh_settings();
        let thread_key = format!("call|{}|{}", target.connection_id, target.account_id);
        let payload = crate::notifications::MacPayload::Call(target);
        let category = match kind {
            CallAlertKind::Direct => crate::macos_notifications::AlertCategory::CallIncoming,
            CallAlertKind::Conference => crate::macos_notifications::AlertCategory::CallConference,
        };
        crate::macos_notifications::post(&crate::macos_notifications::Alert {
            request_id,
            thread_key: &thread_key,
            title,
            subtitle: None,
            body,
            sound: sound.then_some(RING_SOUND_FILE),
            payload: &serde_json::to_string(&payload)?,
            category,
        });
        // Bundled macOS Notification Center owns background audio completely so
        // Focus/Do Not Disturb and System Settings -> Notifications are respected.
        let os_silenced = crate::macos_notifications::permitted() == Some(false)
            || crate::macos_notifications::sound_permitted() == Some(false);
        let audio = if !sound || os_silenced {
            CallAlertAudio::Silent
        } else {
            CallAlertAudio::OsOwned
        };
        return Ok(PostedCallNotification {
            alert: ActiveCallAlert {
                request_id: Some(request_id.to_owned()),
            },
            audio,
        });
    }
    let _ = mac_notification_sys::set_application(if tauri::is_dev() {
        "com.apple.Terminal"
    } else {
        &app.config().identifier
    });
    let (title, body) = (title.to_owned(), body.to_owned());
    std::thread::Builder::new()
        .name("call-notification".into())
        .spawn(move || {
            let mut notification = mac_notification_sys::Notification::new();
            // Not waiting for a click: waiting would hold this thread and a timer
            // until the alert is gone. The thread ends once delivery is confirmed.
            notification.title(&title).message(&body).asynchronous(true);
            if sound {
                notification.sound(UNBUNDLED_DEFAULT_SOUND);
            }
            let _ = notification.send();
        })?;
    let audio = if sound {
        CallAlertAudio::OsOneShot(Duration::from_millis(1500))
    } else {
        CallAlertAudio::Silent
    };
    Ok(PostedCallNotification {
        alert: ActiveCallAlert { request_id: None },
        audio,
    })
}

/// Shows the alert outside a bundle. Clicking it does not open the chat.
///
/// The alert is shown and forgotten (`asynchronous`). Waiting for a click would keep
/// a thread and a half-second timer alive for every alert nobody clicks.
#[cfg(target_os = "macos")]
fn show_fallback(
    app: &tauri::AppHandle,
    title: &str,
    subtitle: Option<&str>,
    body: &str,
    sound: bool,
) -> Result<()> {
    // The first call sets the identity for the life of the process.
    let _ = mac_notification_sys::set_application(if tauri::is_dev() {
        "com.apple.Terminal"
    } else {
        &app.config().identifier
    });
    let (title, subtitle, body) = (
        title.to_owned(),
        subtitle.map(str::to_owned),
        body.to_owned(),
    );
    std::thread::Builder::new()
        .name("notification".into())
        .spawn(move || {
            let mut notification = mac_notification_sys::Notification::new();
            notification
                .title(&title)
                .maybe_subtitle(subtitle.as_deref())
                .message(&body)
                .asynchronous(true);
            if sound {
                notification.sound(UNBUNDLED_DEFAULT_SOUND);
            }
            let _ = notification.send();
        })?;
    Ok(())
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LinuxCapabilities {
    sound: bool,
    actions: bool,
}

#[cfg(target_os = "linux")]
fn parse_linux_capabilities(caps: &[String]) -> LinuxCapabilities {
    LinuxCapabilities {
        sound: caps.iter().any(|cap| cap == "sound"),
        actions: caps.iter().any(|cap| cap == "actions"),
    }
}

#[cfg(target_os = "linux")]
async fn linux_capabilities() -> LinuxCapabilities {
    static CACHED: std::sync::Mutex<Option<LinuxCapabilities>> = std::sync::Mutex::new(None);
    if let Some(caps) = CACHED.lock().ok().and_then(|guard| *guard) {
        return caps;
    }
    let queried = tokio::time::timeout(
        Duration::from_millis(500),
        tokio::task::spawn_blocking(notify_rust::get_capabilities),
    )
    .await;
    if let Ok(Ok(Ok(list))) = queried {
        let caps = parse_linux_capabilities(&list);
        if let Ok(mut guard) = CACHED.lock() {
            *guard = Some(caps);
        }
        return caps;
    }
    LinuxCapabilities {
        sound: false,
        actions: false,
    }
}

#[cfg(target_os = "linux")]
fn resolve_sound_in_dir(dir: &std::path::Path, filename: &str) -> Option<std::path::PathBuf> {
    let candidates = [dir.join("sounds").join(filename), dir.join(filename)];
    candidates.into_iter().find(|path| path.is_file())
}

#[cfg(target_os = "linux")]
fn resolve_linux_sound(app: &tauri::AppHandle, filename: &str) -> Option<std::path::PathBuf> {
    use tauri::Manager;
    let dir = app.path().resource_dir().ok()?;
    resolve_sound_in_dir(&dir, filename)
}

#[cfg(target_os = "linux")]
fn escape_pango(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(target_os = "linux")]
fn linux_notification(
    title: &str,
    subtitle: Option<&str>,
    body: &str,
    sound: Option<&std::path::Path>,
) -> notify_rust::Notification {
    let mut notification = notify_rust::Notification::new();
    // Freedesktop notifications have no subtitle field. Keep the same reading
    // order by putting the group on its own line above the escaped message.
    let body = subtitle.map_or_else(
        || body.to_owned(),
        |group| format!("{}\n{body}", escape_pango(group)),
    );
    notification
        .appname("AgentWechat")
        .summary(title)
        .body(&body)
        .auto_icon();
    if let Some(path) = sound {
        notification.hint(notify_rust::Hint::SoundFile(
            path.to_string_lossy().into_owned(),
        ));
    } else {
        notification.hint(notify_rust::Hint::SuppressSound(true));
    }
    notification
}

#[cfg(target_os = "linux")]
const LINUX_ACTION_CALL_ANSWER: &str = "call-answer";
#[cfg(target_os = "linux")]
const LINUX_ACTION_CALL_DECLINE: &str = "call-decline";
#[cfg(target_os = "linux")]
const LINUX_ACTION_CALL_OPEN: &str = "call-open";

#[cfg(target_os = "linux")]
fn linux_call_notification(
    title: &str,
    body: &str,
    sound_file: Option<&std::path::Path>,
    sound: bool,
    kind: CallAlertKind,
    supports_actions: bool,
) -> notify_rust::Notification {
    use notify_rust::{Hint, Urgency};

    let escaped = escape_pango(body);
    let mut notification = notify_rust::Notification::new();
    notification
        .appname("AgentWechat")
        .summary(title)
        .body(&escaped)
        .auto_icon()
        .urgency(Urgency::Critical)
        .hint(Hint::Category("call.incoming".into()));
    if sound {
        if let Some(path) = sound_file {
            notification.hint(Hint::SoundFile(path.to_string_lossy().into_owned()));
        }
        notification.hint(Hint::SoundName("phone-incoming-call".into()));
    } else {
        notification.hint(Hint::SuppressSound(true));
    }
    notification.action("default", "");
    if supports_actions {
        match kind {
            CallAlertKind::Direct => {
                notification.action(LINUX_ACTION_CALL_ANSWER, &crate::i18n::text("actionAnswer"));
                notification.action(
                    LINUX_ACTION_CALL_DECLINE,
                    &crate::i18n::text("actionDecline"),
                );
            }
            CallAlertKind::Conference => {
                notification.action(LINUX_ACTION_CALL_OPEN, &crate::i18n::text("trayOpen"));
            }
        }
    }
    notification
}

#[cfg(target_os = "linux")]
pub async fn show(app: &tauri::AppHandle, alert: MessageAlert<'_>) -> Result<()> {
    use tauri::Manager;
    let _ = (&alert.delivery_thread_id, &alert.server_id);
    let path = alert
        .sound
        .then(|| resolve_linux_sound(app, "AgentWechatSoftPair.wav"))
        .flatten();
    let mut notification =
        linux_notification(alert.title, alert.subtitle, alert.body, path.as_deref());
    notification.action("default", "");
    let handle = notification.show_async().await?;
    let cancel = app.state::<crate::Desktop>().notifications.cancel.clone();
    let clicked = app.clone();
    let target = alert.target;
    // Retain the handle/connection until dismissal; GNOME closes notifications
    // when their sender disconnects. Cancellation releases listeners on Quit.
    tauri::async_runtime::spawn(async move {
        tokio::select! {
            _ = cancel.cancelled() => {},
            _ = handle.wait_for_action_async(move |response| {
                if matches!(response, notify_rust::NotificationResponse::Default) {
                    crate::notifications::open_target(clicked, target);
                }
            }) => {}
        }
    });
    Ok(())
}

#[cfg(target_os = "linux")]
pub async fn show_call(
    app: &tauri::AppHandle,
    _request_id: &str,
    title: &str,
    body: &str,
    target: CallActionTarget,
    kind: CallAlertKind,
    sound: bool,
) -> Result<PostedCallNotification> {
    use tauri::Manager;
    let caps = linux_capabilities().await;
    let os_sound = sound && caps.sound;
    let path = os_sound
        .then(|| resolve_linux_sound(app, "AgentWechatSoftRing.wav"))
        .flatten();
    let notification =
        linux_call_notification(title, body, path.as_deref(), os_sound, kind, caps.actions);
    let handle = notification.show_async().await?;
    let app_cancel = app.state::<crate::Desktop>().notifications.cancel.clone();
    let alert_cancel = tokio_util::sync::CancellationToken::new();
    let watch_cancel = alert_cancel.clone();
    let clicked = app.clone();
    tauri::async_runtime::spawn(async move {
        let should_close = tokio::select! {
            _ = app_cancel.cancelled() => true,
            _ = watch_cancel.cancelled() => true,
            _ = handle.wait_for_action_async(move |response| {
                handle_linux_call_response(clicked, target, kind, response);
            }) => false,
        };
        if should_close {
            // Send explicit D-Bus CloseNotification so non-GNOME desktops (KDE, XFCE,
            // dunst, mako) dismiss stale incoming-call alerts immediately.
            let _ = tokio::task::spawn_blocking(move || handle.close()).await;
        }
    });
    let audio = if !sound {
        CallAlertAudio::Silent
    } else if caps.sound {
        CallAlertAudio::OsOneShot(Duration::from_secs(3))
    } else {
        CallAlertAudio::HandOffToApp
    };
    Ok(PostedCallNotification {
        alert: ActiveCallAlert {
            cancel: alert_cancel,
        },
        audio,
    })
}

#[cfg(target_os = "linux")]
fn handle_linux_call_response(
    app: tauri::AppHandle,
    mut target: CallActionTarget,
    kind: CallAlertKind,
    response: &notify_rust::NotificationResponse,
) {
    use notify_rust::NotificationResponse;
    match (kind, response) {
        (CallAlertKind::Direct, NotificationResponse::Action(key))
            if key == LINUX_ACTION_CALL_DECLINE =>
        {
            tauri::async_runtime::spawn(async move {
                let _ = crate::call_notifications::decline_call(&app, &target).await;
            });
        }
        (CallAlertKind::Direct, NotificationResponse::Action(key))
            if key == LINUX_ACTION_CALL_ANSWER =>
        {
            target.action = "answer".into();
            crate::call_notifications::open_call_action(app, target);
        }
        (_, NotificationResponse::Default) => {
            target.action = "open".into();
            crate::call_notifications::open_call_action(app, target);
        }
        (_, NotificationResponse::Action(key)) if key == LINUX_ACTION_CALL_OPEN => {
            target.action = "open".into();
            crate::call_notifications::open_call_action(app, target);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn soft_pair_asset_is_short_pcm_without_clipping() {
        let bytes = include_bytes!("../sounds/AgentWechatSoftPair.wav");
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(u16::from_le_bytes(bytes[20..22].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(bytes[22..24].try_into().unwrap()), 1);
        assert_eq!(
            u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
            48_000
        );
        assert_eq!(u16::from_le_bytes(bytes[34..36].try_into().unwrap()), 16);
        assert_eq!(bytes.len() - 44, 48_000 * 36 / 100 * 2);
        assert!(bytes[44..].chunks_exact(2).all(|sample| i16::from_le_bytes(
            sample.try_into().unwrap()
        )
        .unsigned_abs()
            <= 7_210));
    }

    #[test]
    fn soft_ring_asset_is_3s_pcm_without_clipping() {
        let bytes = include_bytes!("../sounds/AgentWechatSoftRing.wav");
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(u16::from_le_bytes(bytes[20..22].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(bytes[22..24].try_into().unwrap()), 1);
        assert_eq!(
            u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
            48_000
        );
        assert_eq!(u16::from_le_bytes(bytes[34..36].try_into().unwrap()), 16);
        assert_eq!(bytes.len() - 44, 48_000 * 3 * 2);
        assert!(bytes[44..].chunks_exact(2).all(|sample| i16::from_le_bytes(
            sample.try_into().unwrap()
        )
        .unsigned_abs()
            <= 8_000));
    }

    #[test]
    fn soft_ring_long_asset_tiles_soft_ring_into_24s_pcm() {
        let base = include_bytes!("../sounds/AgentWechatSoftRing.wav");
        let long = include_bytes!("../sounds/AgentWechatSoftRingLong.wav");
        assert_eq!(&long[..4], b"RIFF");
        assert_eq!(&long[8..12], b"WAVE");
        assert_eq!(u16::from_le_bytes(long[20..22].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(long[22..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(long[24..28].try_into().unwrap()), 48_000);
        assert_eq!(u16::from_le_bytes(long[34..36].try_into().unwrap()), 16);
        assert_eq!(long.len() - 44, 48_000 * 24 * 2);
        let cycle = &base[44..];
        for index in 0..8 {
            let start = 44 + index * cycle.len();
            assert_eq!(&long[start..start + cycle.len()], cycle);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_sound_has_a_file_or_explicit_suppression() {
        use notify_rust::Hint;
        let path = std::path::Path::new("/fixture/AgentWechatSoftPair.wav");
        assert!(
            super::linux_notification("Message", None, "Hello", Some(path))
                .hints
                .contains(&Hint::SoundFile(path.display().to_string()))
        );
        assert!(super::linux_notification("Message", None, "Hello", None)
            .hints
            .contains(&Hint::SuppressSound(true)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_group_context_is_a_separate_escaped_line_above_the_message() {
        let notification =
            super::linux_notification("Alice", Some("Team <Friends>"), "Hello", None);
        assert_eq!(notification.summary, "Alice");
        assert_eq!(notification.body, "Team &lt;Friends&gt;\nHello");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_call_notification_sets_category_urgency_sound_hints_and_actions() {
        use super::{linux_call_notification, parse_linux_capabilities, CallAlertKind};
        use notify_rust::{Hint, Urgency};

        let path = std::path::Path::new("/usr/lib/AgentWechat/sounds/AgentWechatSoftRing.wav");
        let direct = linux_call_notification(
            "Alice",
            "Incoming <voice> call",
            Some(path),
            true,
            CallAlertKind::Direct,
            true,
        );
        assert_eq!(direct.body, "Incoming &lt;voice&gt; call");
        assert!(direct
            .hints
            .contains(&Hint::Category("call.incoming".into())));
        assert!(direct.hints.contains(&Hint::Urgency(Urgency::Critical)));
        assert!(direct
            .hints
            .contains(&Hint::SoundFile(path.display().to_string())));
        assert!(direct
            .hints
            .contains(&Hint::SoundName("phone-incoming-call".into())));
        assert!(direct.actions.iter().any(|item| item == "call-answer"));
        assert!(direct.actions.iter().any(|item| item == "call-decline"));

        let silent_conf = linux_call_notification(
            "Team",
            "Alice invited you",
            None,
            false,
            CallAlertKind::Conference,
            true,
        );
        assert!(silent_conf.hints.contains(&Hint::SuppressSound(true)));
        assert!(!silent_conf
            .hints
            .iter()
            .any(|hint| matches!(hint, Hint::SoundName(_) | Hint::SoundFile(_))));
        assert!(silent_conf
            .actions
            .iter()
            .any(|item| item == super::LINUX_ACTION_CALL_OPEN));
        assert!(!silent_conf
            .actions
            .iter()
            .any(|item| item == super::LINUX_ACTION_CALL_DECLINE));

        let caps = parse_linux_capabilities(&["body".into(), "actions".into()]);
        assert!(!caps.sound);
        assert!(caps.actions);
        let handoff_direct = super::linux_call_notification(
            "Alice",
            "Incoming voice call",
            None,
            caps.sound,
            CallAlertKind::Direct,
            caps.actions,
        );
        assert!(handoff_direct.hints.contains(&Hint::SuppressSound(true)));
        assert!(!handoff_direct
            .hints
            .iter()
            .any(|hint| matches!(hint, Hint::SoundName(_) | Hint::SoundFile(_))));
        let full = parse_linux_capabilities(&["body".into(), "sound".into(), "actions".into()]);
        assert!(full.sound);
        assert!(full.actions);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn resolve_sound_in_dir_checks_sounds_subdir_and_root_fallback() {
        let dir = wechat_platform::private_tempdir("sound-resolve-").unwrap();
        let root_file = dir.path().join("AgentWechatSoftRing.wav");
        std::fs::write(&root_file, b"root").unwrap();
        assert_eq!(
            super::resolve_sound_in_dir(dir.path(), "AgentWechatSoftRing.wav"),
            Some(root_file.clone())
        );
        let sub_dir = dir.path().join("sounds");
        std::fs::create_dir_all(&sub_dir).unwrap();
        let sub_file = sub_dir.join("AgentWechatSoftRing.wav");
        std::fs::write(&sub_file, b"sub").unwrap();
        assert_eq!(
            super::resolve_sound_in_dir(dir.path(), "AgentWechatSoftRing.wav"),
            Some(sub_file)
        );
        assert_eq!(super::resolve_sound_in_dir(dir.path(), "missing.wav"), None);
    }

    #[cfg(windows)]
    #[test]
    fn native_groups_use_separate_title_subtitle_and_body_fields() {
        let notification = super::native_group_notification("Alice", "Team", "Hello", true);
        assert_eq!(notification.summary, "Alice");
        assert_eq!(notification.subtitle.as_deref(), Some("Team"));
        assert_eq!(notification.body, "Hello");
    }

    #[cfg(windows)]
    #[test]
    fn windows_uses_native_default_sound() {
        assert_eq!(super::SOUND_NAME, "Default");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_uses_the_bundled_sound_names() {
        assert_eq!(super::SOUND_FILE, "AgentWechatSoftPair.wav");
        assert_eq!(super::RING_SOUND_FILE, "AgentWechatSoftRingLong.wav");
        assert_eq!(
            super::UNBUNDLED_DEFAULT_SOUND,
            "NSUserNotificationDefaultSoundName"
        );
    }
}
