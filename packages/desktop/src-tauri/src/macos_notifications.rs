//! macOS alerts through the UserNotifications framework.
//!
//! Alerts are grouped by chat, carry what a click or action needs inside the
//! notification itself (so they still work after the app restarts), and offer
//! Mark as Read, plus an inline Reply when the message can be quoted. The
//! framework only works in the bundled app: check [`available`] before calling
//! anything else here.
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread};
use objc2_foundation::{NSArray, NSBundle, NSDictionary, NSError, NSSet, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationAction, UNNotificationActionOptions, UNNotificationCategory,
    UNNotificationCategoryOptions, UNNotificationContent, UNNotificationDefaultActionIdentifier,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNNotificationSetting, UNNotificationSettings, UNNotificationSound,
    UNTextInputNotificationAction, UNTextInputNotificationResponse, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, Once, OnceLock};

/// Identifier of the inline Reply action.
pub const REPLY_ACTION: &str = "reply";
/// Identifier of the Mark as Read action.
pub const MARK_READ_ACTION: &str = "mark-read";
/// Identifier of the foreground Answer Call action.
pub const CALL_ANSWER_ACTION: &str = "call-answer";
/// Identifier of the background Decline Call action.
pub const CALL_DECLINE_ACTION: &str = "call-decline";
/// Identifier of the foreground Open Conference Call action.
pub const CALL_OPEN_ACTION: &str = "call-open";
/// Category of alerts that offer Mark as Read only.
const CATEGORY: &str = "message";
/// Category of alerts that offer Reply and Mark as Read.
const REPLY_CATEGORY: &str = "message-reply";
/// Category of due message reminder alerts (no extra actions; click opens the reminded message).
const REMINDER_CATEGORY: &str = "reminder";
/// Category of direct incoming-call alerts that offer Answer and Decline.
const CALL_CATEGORY: &str = "call-incoming";
/// Category of conference call alerts that offer Open without a Decline action.
const CALL_CONFERENCE_CATEGORY: &str = "call-conference";
/// `userInfo` key holding the alert's JSON payload.
const PAYLOAD_KEY: &str = "agentWechat";

/// Action set presented on a macOS notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertCategory {
    /// Standard message alert with Mark as Read.
    Message,
    /// Quotable message alert with inline Reply and Mark as Read.
    MessageReply,
    /// Due message reminder alert with no extra actions.
    Reminder,
    /// Direct incoming call alert with foreground Answer and background Decline.
    CallIncoming,
    /// Conference call invitation alert with a foreground Open action.
    CallConference,
}

/// One alert to show.
pub struct Alert<'a> {
    /// Unique per message or call offer; posting the same identifier again replaces the alert.
    pub request_id: &'a str,
    /// Alerts with the same key are grouped together in Notification Center.
    pub thread_key: &'a str,
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    pub body: &'a str,
    /// File name of a sound in the app bundle, or `None` for a silent alert.
    pub sound: Option<&'a str>,
    /// Opaque JSON handed back with the response.
    pub payload: &'a str,
    /// Which macOS notification category (action buttons) to attach.
    pub category: AlertCategory,
}

/// What the user did with an alert.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// Clicked the alert itself.
    Open,
    /// Sent this text with the Reply action.
    Reply(String),
    /// Chose Mark as Read.
    MarkRead,
    /// Chose Answer on an incoming call alert.
    CallAnswer,
    /// Chose Decline on an incoming call alert.
    CallDecline,
    /// Chose Open on a conference call alert.
    CallOpen,
    /// Anything else, such as a dismissal.
    Other,
}

/// A response to an alert, with the payload it was posted with.
pub struct Response {
    pub request_id: String,
    pub action: Action,
    pub payload: Option<String>,
}

type Handler = Box<dyn Fn(Response) + Send + Sync>;
static HANDLER: OnceLock<Handler> = OnceLock::new();
static INSTALL: Once = Once::new();
/// 0 while unknown, 1 once permission is granted, 2 when it is refused.
static PERMISSION: AtomicU8 = AtomicU8::new(0);
/// 0 while unknown, 1 when macOS allows notification sound, 2 when disabled.
static SOUND_PERMISSION: AtomicU8 = AtomicU8::new(0);
/// Whether the desktop main window is currently focused (used to suppress call
/// notification delivery if a call alert races with the user focusing the window).
static WINDOW_FOCUSED: AtomicBool = AtomicBool::new(false);
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);

/// Records whether the main desktop window is focused.
pub fn set_window_focused(focused: bool) {
    WINDOW_FOCUSED.store(focused, Ordering::Relaxed);
}

/// Whether this process is a bundled app that UserNotifications can serve. An
/// unbundled binary, such as `tauri dev`, raises an exception on first use.
pub fn available() -> bool {
    let bundle = NSBundle::mainBundle();
    bundle.bundleIdentifier().is_some() && bundle.bundlePath().to_string().ends_with(".app")
}

/// Registers the response handler, the alert categories and the delegate, and asks
/// for permission. Call it once while the app launches, before it finishes
/// launching, so a click that launched the app is delivered. Later calls do nothing.
pub fn install(handler: impl Fn(Response) + Send + Sync + 'static) {
    INSTALL.call_once(|| {
        let _ = HANDLER.set(Box::new(handler));
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let delegate = Delegate::new();
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        // The center keeps only a weak reference; the delegate lives as long as the app.
        std::mem::forget(delegate);
        center.setNotificationCategories(&categories());
        let done = RcBlock::new(|granted: Bool, error: *mut NSError| {
            PERMISSION.store(if granted.as_bool() { 1 } else { 2 }, Ordering::Relaxed);
            // SAFETY: the framework passes a valid error or null.
            if let Some(error) = unsafe { error.as_ref() } {
                record(error.localizedDescription().to_string());
            }
            refresh_settings();
        });
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &done,
        );
    });
}

fn store_settings(settings: &UNNotificationSettings) {
    let status = settings.authorizationStatus();
    let perm = match status {
        UNAuthorizationStatus::Authorized
        | UNAuthorizationStatus::Provisional
        | UNAuthorizationStatus::Ephemeral => 1,
        UNAuthorizationStatus::Denied => 2,
        _ => 0,
    };
    PERMISSION.store(perm, Ordering::Relaxed);
    let sound_perm = if perm == 2 {
        2
    } else if perm == 0 {
        0
    } else {
        match settings.soundSetting() {
            UNNotificationSetting::Enabled => 1,
            UNNotificationSetting::Disabled => 2,
            _ => 0,
        }
    };
    SOUND_PERMISSION.store(sound_perm, Ordering::Relaxed);
}

/// Asynchronously refreshes cached notification authorization and sound settings
/// from `UNUserNotificationCenter` (for example after the user switches back from
/// System Settings).
pub fn refresh_settings() {
    if !available() {
        return;
    }
    let handler = RcBlock::new(|settings: NonNull<UNNotificationSettings>| {
        // SAFETY: the framework passes a valid `UNNotificationSettings` object.
        store_settings(unsafe { settings.as_ref() });
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .getNotificationSettingsWithCompletionHandler(&handler);
}

/// Shows `alert`.
pub fn post(alert: &Alert) {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(alert.title));
    if let Some(subtitle) = alert.subtitle {
        content.setSubtitle(&NSString::from_str(subtitle));
    }
    content.setBody(&NSString::from_str(alert.body));
    if let Some(sound) = alert.sound {
        content.setSound(Some(&UNNotificationSound::soundNamed(&NSString::from_str(
            sound,
        ))));
    }
    content.setThreadIdentifier(&NSString::from_str(alert.thread_key));
    content.setCategoryIdentifier(&NSString::from_str(category(alert.category)));
    let info = NSDictionary::<NSString, NSString>::from_slices(
        &[&*NSString::from_str(PAYLOAD_KEY)],
        &[&*NSString::from_str(alert.payload)],
    );
    // SAFETY: an NSDictionary of strings is a valid `userInfo`; the generic parameters
    // only exist at compile time.
    unsafe { content.setUserInfo(&Retained::cast_unchecked::<NSDictionary>(info)) };
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(alert.request_id),
        &content,
        None,
    );
    let request_id = alert.request_id.to_owned();
    let done = RcBlock::new(move |error: *mut NSError| {
        // SAFETY: the framework passes a valid error or null.
        if let Some(error) = unsafe { error.as_ref() } {
            record(format!("{request_id}: {}", error.localizedDescription()));
        }
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .addNotificationRequest_withCompletionHandler(&request, Some(&done));
}

/// Removes the delivered alerts grouped under `thread_key`, such as once the chat
/// has been read in the app.
pub fn clear_thread(thread_key: &str) {
    let key = thread_key.to_owned();
    let found = RcBlock::new(move |delivered: NonNull<NSArray<UNNotification>>| {
        // SAFETY: the framework passes a valid array for the duration of the call.
        let delivered = unsafe { delivered.as_ref() };
        let ids: Vec<Retained<NSString>> = delivered
            .iter()
            .map(|notification| notification.request())
            .filter(|request| request.content().threadIdentifier().to_string() == key)
            .map(|request| request.identifier())
            .collect();
        if !ids.is_empty() {
            UNUserNotificationCenter::currentNotificationCenter()
                .removeDeliveredNotificationsWithIdentifiers(&NSArray::from_retained_slice(&ids));
        }
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .getDeliveredNotificationsWithCompletionHandler(&found);
}

/// Removes one pending or delivered notification by request ID, such as when an
/// incoming call offer expires, is answered, is rejected elsewhere, or the window focuses.
pub fn remove_request(request_id: &str) {
    let ids = NSArray::from_retained_slice(&[NSString::from_str(request_id)]);
    let center = UNUserNotificationCenter::currentNotificationCenter();
    center.removePendingNotificationRequestsWithIdentifiers(&ids);
    center.removeDeliveredNotificationsWithIdentifiers(&ids);
}

/// Whether the user allowed alerts, once the permission request has been answered.
pub fn permitted() -> Option<bool> {
    match PERMISSION.load(Ordering::Relaxed) {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// Whether macOS System Settings currently allows sound for this app's alerts.
pub fn sound_permitted() -> Option<bool> {
    match SOUND_PERMISSION.load(Ordering::Relaxed) {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// The latest error from asking for permission or showing an alert.
pub fn last_error() -> Option<String> {
    LAST_ERROR.lock().ok().and_then(|error| error.clone())
}

fn record(error: String) {
    if let Ok(mut last) = LAST_ERROR.lock() {
        *last = Some(error);
    }
}

fn category(kind: AlertCategory) -> &'static str {
    match kind {
        AlertCategory::Message => CATEGORY,
        AlertCategory::MessageReply => REPLY_CATEGORY,
        AlertCategory::Reminder => REMINDER_CATEGORY,
        AlertCategory::CallIncoming => CALL_CATEGORY,
        AlertCategory::CallConference => CALL_CONFERENCE_CATEGORY,
    }
}

/// Maps a response's action identifier, and the text of a Reply, to an [`Action`].
/// `default` is the framework's identifier for a click on the alert itself.
fn action(identifier: &str, default: &str, text: Option<String>) -> Action {
    match (identifier, text) {
        (id, _) if id == default => Action::Open,
        (REPLY_ACTION, Some(text)) => Action::Reply(text),
        (MARK_READ_ACTION, _) => Action::MarkRead,
        (CALL_ANSWER_ACTION, _) => Action::CallAnswer,
        (CALL_DECLINE_ACTION, _) => Action::CallDecline,
        (CALL_OPEN_ACTION, _) => Action::CallOpen,
        _ => Action::Other,
    }
}

fn categories() -> Retained<NSSet<UNNotificationCategory>> {
    let none = NSArray::<NSString>::new();
    let reply = UNTextInputNotificationAction::actionWithIdentifier_title_options_textInputButtonTitle_textInputPlaceholder(
        &NSString::from_str(REPLY_ACTION),
        &NSString::from_str(&crate::i18n::text("actionReply")),
        UNNotificationActionOptions::empty(),
        &NSString::from_str(&crate::i18n::text("actionSend")),
        &NSString::from_str(&crate::i18n::text("actionMessage")),
    );
    // Without the foreground option, an action is handled without bringing the app forward.
    let mark_read = || {
        UNNotificationAction::actionWithIdentifier_title_options(
            &NSString::from_str(MARK_READ_ACTION),
            &NSString::from_str(&crate::i18n::text("actionMarkRead")),
            UNNotificationActionOptions::empty(),
        )
    };
    let answer = UNNotificationAction::actionWithIdentifier_title_options(
        &NSString::from_str(CALL_ANSWER_ACTION),
        &NSString::from_str(&crate::i18n::text("actionAnswer")),
        UNNotificationActionOptions::Foreground,
    );
    let decline = UNNotificationAction::actionWithIdentifier_title_options(
        &NSString::from_str(CALL_DECLINE_ACTION),
        &NSString::from_str(&crate::i18n::text("actionDecline")),
        UNNotificationActionOptions::Destructive,
    );
    let open_conference = UNNotificationAction::actionWithIdentifier_title_options(
        &NSString::from_str(CALL_OPEN_ACTION),
        &NSString::from_str(&crate::i18n::text("trayOpen")),
        UNNotificationActionOptions::Foreground,
    );
    let plain = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
        &NSString::from_str(CATEGORY),
        &NSArray::from_retained_slice(&[mark_read()]),
        &none,
        UNNotificationCategoryOptions::empty(),
    );
    let replying = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
        &NSString::from_str(REPLY_CATEGORY),
        &NSArray::from_retained_slice(&[reply.into_super(), mark_read()]),
        &none,
        UNNotificationCategoryOptions::empty(),
    );
    let no_actions = NSArray::<UNNotificationAction>::new();
    let reminder = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
        &NSString::from_str(REMINDER_CATEGORY),
        &no_actions,
        &none,
        UNNotificationCategoryOptions::empty(),
    );
    let call_incoming =
        UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
            &NSString::from_str(CALL_CATEGORY),
            &NSArray::from_retained_slice(&[answer, decline]),
            &none,
            UNNotificationCategoryOptions::empty(),
        );
    let call_conference =
        UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
            &NSString::from_str(CALL_CONFERENCE_CATEGORY),
            &NSArray::from_retained_slice(&[open_conference]),
            &none,
            UNNotificationCategoryOptions::empty(),
        );
    NSSet::from_retained_slice(&[plain, replying, reminder, call_incoming, call_conference])
}

fn payload(content: &UNNotificationContent) -> Option<String> {
    let value = content
        .userInfo()
        .objectForKey(&NSString::from_str(PAYLOAD_KEY))?;
    value
        .downcast::<NSString>()
        .ok()
        .map(|value| value.to_string())
}

fn deliver(response: &UNNotificationResponse) {
    let request = response.notification().request();
    let text = (response as &AnyObject)
        .downcast_ref::<UNTextInputNotificationResponse>()
        .map(|reply| reply.userText().to_string());
    // SAFETY: a framework-provided constant string.
    let default = unsafe { UNNotificationDefaultActionIdentifier }.to_string();
    let response = Response {
        request_id: request.identifier().to_string(),
        action: action(&response.actionIdentifier().to_string(), &default, text),
        payload: payload(&request.content()),
    };
    if let Some(handler) = HANDLER.get() {
        handler(response);
    }
}

fn is_call_category(identifier: &str) -> bool {
    matches!(identifier, CALL_CATEGORY | CALL_CONFERENCE_CATEGORY)
}

fn will_present_options(
    category_id: &str,
    window_focused: bool,
) -> UNNotificationPresentationOptions {
    if window_focused && is_call_category(category_id) {
        UNNotificationPresentationOptions::empty()
    } else {
        UNNotificationPresentationOptions::Banner
            | UNNotificationPresentationOptions::List
            | UNNotificationPresentationOptions::Sound
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "AgentWechatNotificationDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        /// The app only posts alerts the user is not reading, so show them even
        /// while it is in front — except incoming-call alerts that raced with
        /// focusing the main window, where the in-app banner and ringtone own audio.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            notification: &UNNotification,
            handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            let category_id = notification
                .request()
                .content()
                .categoryIdentifier()
                .to_string();
            let options =
                will_present_options(&category_id, WINDOW_FOCUSED.load(Ordering::Relaxed));
            handler.call((options,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            handler: &block2::DynBlock<dyn Fn()>,
        ) {
            deliver(response);
            handler.call(());
        }
    }
);

impl Delegate {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        action, category, will_present_options, Action, AlertCategory,
        UNNotificationPresentationOptions, CALL_ANSWER_ACTION, CALL_CATEGORY,
        CALL_CONFERENCE_CATEGORY, CALL_DECLINE_ACTION, CALL_OPEN_ACTION, CATEGORY,
        MARK_READ_ACTION, REMINDER_CATEGORY, REPLY_ACTION, REPLY_CATEGORY,
    };

    const DEFAULT: &str = "com.apple.UNNotificationDefaultActionIdentifier";

    #[test]
    fn clicks_open_reply_text_replies_and_call_actions_map() {
        assert_eq!(action(DEFAULT, DEFAULT, None), Action::Open);
        assert_eq!(
            action(REPLY_ACTION, DEFAULT, Some("On my way".into())),
            Action::Reply("On my way".into())
        );
        assert_eq!(action(REPLY_ACTION, DEFAULT, None), Action::Other);
        assert_eq!(action(MARK_READ_ACTION, DEFAULT, None), Action::MarkRead);
        assert_eq!(
            action(CALL_ANSWER_ACTION, DEFAULT, None),
            Action::CallAnswer
        );
        assert_eq!(
            action(CALL_DECLINE_ACTION, DEFAULT, None),
            Action::CallDecline
        );
        assert_eq!(action(CALL_OPEN_ACTION, DEFAULT, None), Action::CallOpen);
        assert_eq!(
            action(
                "com.apple.UNNotificationDismissActionIdentifier",
                DEFAULT,
                None
            ),
            Action::Other
        );
    }

    #[test]
    fn alert_categories_match_expected_identifiers() {
        assert_eq!(category(AlertCategory::MessageReply), REPLY_CATEGORY);
        assert_eq!(category(AlertCategory::Message), CATEGORY);
        assert_eq!(category(AlertCategory::Reminder), REMINDER_CATEGORY);
        assert_eq!(category(AlertCategory::CallIncoming), CALL_CATEGORY);
        assert_eq!(
            category(AlertCategory::CallConference),
            CALL_CONFERENCE_CATEGORY
        );
    }

    #[test]
    fn will_present_suppresses_call_alerts_only_when_main_window_is_focused() {
        let full = UNNotificationPresentationOptions::Banner
            | UNNotificationPresentationOptions::List
            | UNNotificationPresentationOptions::Sound;
        assert_eq!(
            will_present_options(CALL_CATEGORY, true),
            UNNotificationPresentationOptions::empty()
        );
        assert_eq!(
            will_present_options(CALL_CONFERENCE_CATEGORY, true),
            UNNotificationPresentationOptions::empty()
        );
        assert_eq!(will_present_options(CALL_CATEGORY, false), full);
        assert_eq!(will_present_options(CALL_CONFERENCE_CATEGORY, false), full);
        assert_eq!(will_present_options(CATEGORY, true), full);
        assert_eq!(will_present_options(REPLY_CATEGORY, true), full);
        assert_eq!(will_present_options(REMINDER_CATEGORY, true), full);
    }
}
