//! Windows WinRT incoming-call toast notifications (`scenario="incomingCall"`,
//! looping `ms-winsoundevent:Notification.Looping.Call`, Answer/Decline actions,
//! and programmatic dismissal via `ToastNotifier::Hide` + `History().RemoveGroupedTagWithId`).
//!
//! Pure XML/tag helpers are compiled on all platforms so they stay unit-tested in Linux CI.
use sha2::{Digest, Sha256};

/// Action Center group shared by all active incoming-call toasts.
#[cfg(windows)]
pub(crate) const CALL_TOAST_GROUP: &str = "incoming-calls";
/// Activation argument for the foreground Answer button.
pub(crate) const ACTION_CALL_ANSWER: &str = "call-answer";
/// Activation argument for the Decline button.
pub(crate) const ACTION_CALL_DECLINE: &str = "call-decline";
/// Activation argument for opening a conference call invitation.
pub(crate) const ACTION_CALL_OPEN: &str = "call-open";

/// Parsed action from a Windows toast activation callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowsCallAction {
    Open,
    Answer,
    Decline,
}

/// Deterministic 16-char lowercase hex tag derived from `request_id` (fits Windows'
/// 16/64-char WinRT `ToastNotification::SetTag` limit on every Windows version).
pub(crate) fn toast_tag(request_id: &str) -> String {
    let hex = format!("{:x}", Sha256::digest(request_id.as_bytes()));
    hex[..16].to_owned()
}

/// Escapes text for insertion inside an XML element or double-quoted attribute and
/// strips XML 1.0 illegal control characters.
pub(crate) fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

/// Builds a Windows toast XML document for an incoming call:
/// - `looping == true` (direct 1:1 call): `scenario="incomingCall" duration="long"` with
///   looping `Notification.Looping.Call` audio until answered, declined, or dismissed.
/// - `looping == false` (conference invitation): standard single-play alert so long-lived
///   group calls do not loop a ringtone indefinitely.
pub(crate) fn build_call_toast_xml(
    title: &str,
    body: &str,
    sound: bool,
    looping: bool,
    actions: &[(&str, &str)],
) -> String {
    let toast_attrs = if looping {
        r#" scenario="incomingCall" duration="long""#
    } else {
        ""
    };
    let audio = if !sound {
        r#"<audio silent="true"/>"#
    } else if looping {
        r#"<audio src="ms-winsoundevent:Notification.Looping.Call" loop="true"/>"#
    } else {
        r#"<audio src="ms-winsoundevent:Notification.Default"/>"#
    };
    let mut actions_xml = String::new();
    for (label, argument) in actions {
        actions_xml.push_str(&format!(
            r#"<action content="{}" arguments="{}"/>"#,
            escape_xml(label),
            escape_xml(argument),
        ));
    }
    format!(
        r#"<toast{}><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual>{}<actions>{}</actions></toast>"#,
        toast_attrs,
        escape_xml(title),
        escape_xml(body),
        audio,
        actions_xml,
    )
}

/// Maps WinRT `ToastActivatedEventArgs::Arguments()` to a call action.
pub(crate) fn parse_toast_action(arguments: Option<&str>) -> WindowsCallAction {
    match arguments {
        Some(ACTION_CALL_ANSWER) => WindowsCallAction::Answer,
        Some(ACTION_CALL_DECLINE) => WindowsCallAction::Decline,
        _ => WindowsCallAction::Open,
    }
}

#[cfg(windows)]
mod winrt {
    use super::*;
    use crate::call_notifications::{decline_call, open_call_action, CallActionTarget};
    use crate::notification_sound::CallAlertKind;
    use anyhow::Result;
    use windows::{
        core::{IInspectable, Interface, HSTRING},
        Data::Xml::Dom::XmlDocument,
        Foundation::TypedEventHandler,
        UI::Notifications::{
            NotificationSetting, ToastActivatedEventArgs, ToastNotification,
            ToastNotificationManager, ToastNotifier,
        },
    };

    const POWERSHELL_APP_ID: &str =
        "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe";

    /// Resolves the AUMID to post toasts under: installed identifier in packaged
    /// builds, or PowerShell's registered AUMID when running unbundled from `target/`.
    pub(crate) fn app_id(app: &tauri::AppHandle) -> String {
        let is_dev_target = tauri::utils::platform::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
            .is_some_and(|parent| {
                ["debug", "release"]
                    .iter()
                    .any(|profile| parent.ends_with(std::path::Path::new("target").join(profile)))
            });
        if is_dev_target {
            POWERSHELL_APP_ID.to_owned()
        } else {
            app.config().identifier.clone()
        }
    }

    /// Live handle to a posted Windows `incomingCall` toast so it can be hidden
    /// (stopping looping audio immediately) and removed from Action Center.
    pub(crate) struct WindowsCallAlertHandle {
        app_id: String,
        tag: String,
        toast: Option<ToastNotification>,
        notifier: Option<ToastNotifier>,
    }

    impl WindowsCallAlertHandle {
        pub(crate) fn empty() -> Self {
            Self {
                app_id: String::new(),
                tag: String::new(),
                toast: None,
                notifier: None,
            }
        }

        #[cfg(test)]
        pub(crate) fn dummy_for_test() -> Self {
            Self::empty()
        }

        pub(crate) fn clear(self) {
            if let (Some(notifier), Some(toast)) = (self.notifier, self.toast) {
                let _ = notifier.Hide(&toast);
            }
            if !self.tag.is_empty() && !self.app_id.is_empty() {
                if let Ok(history) = ToastNotificationManager::History() {
                    let _ = history.RemoveGroupedTagWithId(
                        &HSTRING::from(&self.tag),
                        &HSTRING::from(CALL_TOAST_GROUP),
                        &HSTRING::from(&self.app_id),
                    );
                }
            }
        }
    }

    /// Posts a Windows `incomingCall` looping toast and returns a handle that stops
    /// and removes it on focus, answer, decline, or expiry.
    pub(crate) fn show_call(
        app: &tauri::AppHandle,
        request_id: &str,
        title: &str,
        body: &str,
        target: CallActionTarget,
        kind: CallAlertKind,
        sound: bool,
    ) -> Result<(WindowsCallAlertHandle, Option<bool>)> {
        let answer_label = crate::i18n::text("actionAnswer");
        let decline_label = crate::i18n::text("actionDecline");
        let open_label = crate::i18n::text("trayOpen");
        let actions: Vec<(&str, &str)> = match kind {
            CallAlertKind::Direct => vec![
                (answer_label.as_str(), ACTION_CALL_ANSWER),
                (decline_label.as_str(), ACTION_CALL_DECLINE),
            ],
            CallAlertKind::Conference => vec![(open_label.as_str(), ACTION_CALL_OPEN)],
        };
        let looping = kind == CallAlertKind::Direct;
        let xml = build_call_toast_xml(title, body, sound, looping, &actions);
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(&xml))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        let tag = toast_tag(request_id);
        toast.SetTag(&HSTRING::from(&tag))?;
        toast.SetGroup(&HSTRING::from(CALL_TOAST_GROUP))?;

        let app_handle = app.clone();
        let handler = TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, insp| {
            let arguments = insp
                .as_ref()
                .and_then(|value| value.cast::<ToastActivatedEventArgs>().ok())
                .and_then(|args| args.Arguments().ok())
                .map(|args| args.to_string())
                .filter(|args| !args.is_empty());
            let action = parse_toast_action(arguments.as_deref());
            let mut target = target.clone();
            let app = app_handle.clone();
            match (kind, action) {
                (CallAlertKind::Direct, WindowsCallAction::Decline) => {
                    tauri::async_runtime::spawn(async move {
                        let _ = decline_call(&app, &target).await;
                    });
                }
                (CallAlertKind::Direct, WindowsCallAction::Answer) => {
                    target.action = "answer".into();
                    open_call_action(app, target);
                }
                _ => {
                    target.action = "open".into();
                    open_call_action(app, target);
                }
            }
            Ok(())
        });
        toast.Activated(&handler)?;

        let id = app_id(app);
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(&id))?;
        let enabled = notifier
            .Setting()
            .ok()
            .map(|setting| setting == NotificationSetting::Enabled);
        if enabled == Some(false) {
            return Ok((WindowsCallAlertHandle::empty(), Some(false)));
        }
        notifier.Show(&toast)?;
        Ok((
            WindowsCallAlertHandle {
                app_id: id,
                tag,
                toast: Some(toast),
                notifier: Some(notifier),
            },
            enabled,
        ))
    }
}

#[cfg(windows)]
pub(crate) use winrt::{show_call, WindowsCallAlertHandle};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_tag_is_deterministic_ascii_hex_within_winrt_limit() {
        let a = toast_tag("call|local|acct-1|very-long-call-identifier-1234567890|2");
        let b = toast_tag("call|local|acct-1|very-long-call-identifier-1234567890|2");
        let c = toast_tag("call|local|acct-1|other-call|1");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.len(), 16);
        assert!(a.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    #[test]
    fn call_toast_xml_sets_incoming_call_scenario_looping_audio_and_escapes_fields() {
        let xml = build_call_toast_xml(
            "Alice <VIP> & \"Co\"\u{0000}",
            "Incoming 'voice' call",
            true,
            true,
            &[
                ("Answer", ACTION_CALL_ANSWER),
                ("Decline", ACTION_CALL_DECLINE),
            ],
        );
        assert!(xml.contains(r#"scenario="incomingCall""#));
        assert!(xml.contains(r#"duration="long""#));
        assert!(xml
            .contains(r#"<audio src="ms-winsoundevent:Notification.Looping.Call" loop="true"/>"#));
        assert!(xml.contains("<text>Alice &lt;VIP&gt; &amp; &quot;Co&quot;</text>"));
        assert!(xml.contains("<text>Incoming &apos;voice&apos; call</text>"));
        assert!(xml.contains(r#"<action content="Answer" arguments="call-answer"/>"#));
        assert!(xml.contains(r#"<action content="Decline" arguments="call-decline"/>"#));
    }

    #[test]
    fn conference_call_toast_xml_uses_single_play_sound_without_incoming_call_loop() {
        let xml = build_call_toast_xml(
            "Team",
            "Alice started a group call",
            true,
            false,
            &[("Open", ACTION_CALL_OPEN)],
        );
        assert!(!xml.contains(r#"scenario="incomingCall""#));
        assert!(!xml.contains(r#"loop="true""#));
        assert!(xml.contains(r#"<audio src="ms-winsoundevent:Notification.Default"/>"#));
        assert!(xml.contains(r#"<action content="Open" arguments="call-open"/>"#));
    }

    #[test]
    fn silent_call_toast_xml_suppresses_audio() {
        let xml = build_call_toast_xml(
            "Team",
            "Group call",
            false,
            false,
            &[("Open", ACTION_CALL_OPEN)],
        );
        assert!(xml.contains(r#"<audio silent="true"/>"#));
        assert!(!xml.contains("Notification.Looping.Call"));
        assert!(!xml.contains("Notification.Default"));
        assert!(xml.contains(r#"<action content="Open" arguments="call-open"/>"#));
    }

    #[test]
    fn parse_toast_action_maps_known_and_default_activations() {
        assert_eq!(
            parse_toast_action(Some(ACTION_CALL_ANSWER)),
            WindowsCallAction::Answer
        );
        assert_eq!(
            parse_toast_action(Some(ACTION_CALL_DECLINE)),
            WindowsCallAction::Decline
        );
        assert_eq!(
            parse_toast_action(Some(ACTION_CALL_OPEN)),
            WindowsCallAction::Open
        );
        assert_eq!(parse_toast_action(None), WindowsCallAction::Open);
        assert_eq!(parse_toast_action(Some("other")), WindowsCallAction::Open);
    }
}
