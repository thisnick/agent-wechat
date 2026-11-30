//! Event-driven alerts for macOS processes that cannot use UserNotifications.
//!
//! Foundation does not report every removal from Notification Center. Retain only
//! the newest click targets so alerts that disappear silently cannot grow memory
//! indefinitely. No alert needs a waiting thread or a polling timer.
#![allow(deprecated)] // NSUserNotificationCenter is the fallback for unbundled builds.

use crate::notifications::{self, CallActionTarget, Target};
use objc2::rc::Retained;
use objc2::runtime::{Imp, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, AnyThread, ClassType, DefinedClass};
use objc2_foundation::{
    NSBundle, NSString, NSUserNotification, NSUserNotificationActivationType,
    NSUserNotificationCenter, NSUserNotificationCenterDelegate,
};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Mutex, Once, OnceLock};

const MAX_FALLBACK_TARGETS: usize = 64;

pub(crate) enum FallbackClick {
    Message(Target),
    Call(CallActionTarget),
}

struct FallbackTargets(VecDeque<(String, FallbackClick)>);

impl FallbackTargets {
    const fn new() -> Self {
        Self(VecDeque::new())
    }

    fn insert(&mut self, id: String, click: FallbackClick) {
        if self.0.len() == MAX_FALLBACK_TARGETS {
            self.0.pop_front();
        }
        self.0.push_back((id, click));
    }

    fn take(&mut self, id: &str) -> Option<FallbackClick> {
        let index = self.0.iter().position(|(stored, _)| stored == id)?;
        self.0.remove(index).map(|(_, click)| click)
    }

    fn remove(&mut self, id: &str) {
        self.take(id);
    }
}

fn should_open_on_activation(activation: NSUserNotificationActivationType) -> bool {
    activation == NSUserNotificationActivationType::ContentsClicked
}

static TARGETS: Mutex<FallbackTargets> = Mutex::new(FallbackTargets::new());
static INSTALL: Once = Once::new();

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "AgentWechatFallbackNotificationDelegate"]
    #[ivars = tauri::AppHandle]
    struct FallbackNotificationDelegate;

    unsafe impl NSObjectProtocol for FallbackNotificationDelegate {}

    unsafe impl NSUserNotificationCenterDelegate for FallbackNotificationDelegate {
        // Leave shouldPresentNotification: unimplemented, as in the old fallback,
        // so macOS still controls presentation when the app is in front.
        #[unsafe(method(userNotificationCenter:didActivateNotification:))]
        fn did_activate(
            &self,
            center: &NSUserNotificationCenter,
            notification: &NSUserNotification,
        ) {
            let activation = notification.activationType();
            // Take the target before calling back into Foundation. All activations
            // consume the target, but only clicking the alert itself opens it.
            let click = notification.identifier().and_then(|id| {
                let id = id.to_string();
                TARGETS.lock().ok()?.take(&id)
            });
            center.removeDeliveredNotification(notification);
            if should_open_on_activation(activation) {
                match click {
                    Some(FallbackClick::Message(target)) => {
                        notifications::open_target(self.ivars().clone(), target);
                    }
                    Some(FallbackClick::Call(target)) => {
                        notifications::open_call_action(self.ivars().clone(), target);
                    }
                    None => {}
                }
            }
        }
    }

    impl FallbackNotificationDelegate {
        // Foundation calls this selector on dismissal, but it is not declared
        // in the SDK's public NSUserNotificationCenterDelegate protocol.
        #[unsafe(method(userNotificationCenter:didDismissAlert:))]
        fn did_dismiss(
            &self,
            center: Option<&NSUserNotificationCenter>,
            notification: Option<&NSUserNotification>,
        ) {
            let Some(notification) = notification else {
                return;
            };
            if let Some(id) = notification.identifier() {
                let id = id.to_string();
                if let Ok(mut targets) = TARGETS.lock() {
                    targets.remove(&id);
                }
            }
            if let Some(center) = center {
                center.removeDeliveredNotification(notification);
            }
        }
    }
);

impl FallbackNotificationDelegate {
    fn new(app: tauri::AppHandle) -> Retained<Self> {
        let this = Self::alloc().set_ivars(app);
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

struct BundleIdentifierFallback {
    main_bundle: Retained<NSBundle>,
    identifier: AtomicPtr<NSString>,
}

type BundleIdentifierImp = unsafe extern "C-unwind" fn(*const NSBundle, Sel) -> *const NSString;
static BUNDLE_FALLBACK: OnceLock<BundleIdentifierFallback> = OnceLock::new();
static ORIGINAL_BUNDLE_IDENTIFIER: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

unsafe extern "C-unwind" fn bundle_identifier(
    bundle: *const NSBundle,
    selector: Sel,
) -> *const NSString {
    let original = ORIGINAL_BUNDLE_IDENTIFIER.load(Ordering::Acquire);
    if original.is_null() {
        return ptr::null();
    }
    // SAFETY: Install publishes the original -[NSBundle bundleIdentifier] IMP
    // before installing this hook. It has the same ABI, including a +0 result.
    let original = unsafe { std::mem::transmute::<*mut c_void, BundleIdentifierImp>(original) };
    // SAFETY: The runtime passed the original receiver and selector for this IMP.
    let identifier = unsafe { original(bundle, selector) };
    if let Some(fallback) = BUNDLE_FALLBACK.get().filter(|fallback| {
        identifier.is_null() && ptr::eq(bundle, Retained::as_ptr(&fallback.main_bundle))
    }) {
        return fallback.identifier.load(Ordering::Relaxed);
    }
    identifier
}

/// Give only the unbundled main bundle the identity needed for legacy delivery.
/// Install on the main thread, before acquiring the notification center.
fn install_bundle_identifier_fallback(app: &tauri::AppHandle) {
    let main_bundle = NSBundle::mainBundle();
    if main_bundle.bundleIdentifier().is_some() {
        return;
    }
    let Some(method) = NSBundle::class().instance_method(sel!(bundleIdentifier)) else {
        return;
    };
    BUNDLE_FALLBACK.get_or_init(|| BundleIdentifierFallback {
        main_bundle,
        // Keep one immutable NSString alive for the process; the hook returns
        // it at +0 and does not need to form a Rust reference on other threads.
        identifier: AtomicPtr::new(Retained::into_raw(NSString::from_str(if tauri::is_dev() {
            "com.apple.Terminal"
        } else {
            &app.config().identifier
        }))),
    });
    ORIGINAL_BUNDLE_IDENTIFIER.store(method.implementation() as *mut c_void, Ordering::Release);
    // SAFETY: This hook has the original selector's ABI and ownership convention.
    // It delegates every call to the saved IMP and supplies a +0 pointer to the
    // permanently retained fallback only if that IMP returned nil for the main bundle.
    unsafe {
        method.set_implementation(std::mem::transmute::<BundleIdentifierImp, Imp>(
            bundle_identifier,
        ));
    }
}

/// Queue delivery on the main thread without waiting for delivery or interaction.
pub(crate) fn post(
    app: &tauri::AppHandle,
    title: &str,
    subtitle: Option<&str>,
    body: &str,
    sound: Option<&'static str>,
    click: Option<FallbackClick>,
) -> anyhow::Result<()> {
    let handle = app.clone();
    let (title, subtitle, body) = (
        title.to_owned(),
        subtitle.map(str::to_owned),
        body.to_owned(),
    );
    app.run_on_main_thread(move || {
        INSTALL.call_once(|| {
            install_bundle_identifier_fallback(&handle);
            let center = NSUserNotificationCenter::defaultUserNotificationCenter();
            let delegate = FallbackNotificationDelegate::new(handle);
            // SAFETY: The center does not retain its delegate. Keep our singleton
            // alive for the rest of the process, just like the bundled delegate.
            unsafe { center.setDelegate(Some(ProtocolObject::from_ref(&*delegate))) };
            std::mem::forget(delegate);
        });
        let id = uuid::Uuid::new_v4().to_string();
        let notification = NSUserNotification::new();
        notification.setIdentifier(Some(&NSString::from_str(&id)));
        notification.setTitle(Some(&NSString::from_str(&title)));
        notification.setSubtitle(subtitle.as_deref().map(NSString::from_str).as_deref());
        notification.setInformativeText(Some(&NSString::from_str(&body)));
        notification.setSoundName(sound.map(NSString::from_str).as_deref());
        notification.setHasActionButton(false);
        if let Some(click) = click {
            if let Ok(mut targets) = TARGETS.lock() {
                targets.insert(id, click);
            }
        }
        NSUserNotificationCenter::defaultUserNotificationCenter()
            .deliverNotification(&notification);
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message() -> serde_json::Value {
        json!({
            "connectionId": "connection",
            "serverId": "server",
            "accountId": "account",
            "threadId": "thread",
            "messageId": "message"
        })
    }

    fn message_click() -> FallbackClick {
        FallbackClick::Message(serde_json::from_value(message()).unwrap())
    }

    #[test]
    fn macos_opens_the_conversation_only_for_a_click() {
        use NSUserNotificationActivationType as Activation;
        assert!(should_open_on_activation(Activation::ContentsClicked));
        for activation in [
            Activation::None,
            Activation::ActionButtonClicked,
            Activation::Replied,
            Activation::AdditionalActionClicked,
            Activation(-1),
            Activation(isize::MAX),
        ] {
            assert!(!should_open_on_activation(activation));
        }
    }

    #[test]
    fn targets_evict_the_oldest_when_full() {
        let mut targets = FallbackTargets::new();
        for id in 0..=MAX_FALLBACK_TARGETS {
            targets.insert(id.to_string(), message_click());
        }
        assert!(targets.take("0").is_none());
        for id in 1..=MAX_FALLBACK_TARGETS {
            assert!(targets.take(&id.to_string()).is_some());
        }
    }

    #[test]
    fn targets_return_both_payloads_once_and_discard_dismissals() {
        let mut targets = FallbackTargets::new();
        let call = CallActionTarget {
            connection_id: "connection".into(),
            server_id: "server".into(),
            account_id: "account".into(),
            peer_id: "peer".into(),
            call_id: "call".into(),
            revision: 1,
            call_type: "audio".into(),
            action: "open".into(),
        };
        targets.insert("message".into(), message_click());
        targets.insert("call".into(), FallbackClick::Call(call.clone()));
        targets.insert("dismissed".into(), message_click());
        targets.remove("dismissed");
        assert!(targets.take("dismissed").is_none());
        let Some(FallbackClick::Message(target)) = targets.take("message") else {
            panic!("missing message target");
        };
        assert_eq!(serde_json::to_value(target).unwrap(), message());
        assert!(targets.take("message").is_none());
        let Some(FallbackClick::Call(target)) = targets.take("call") else {
            panic!("missing call target");
        };
        assert_eq!(target, call);
        assert!(targets.take("call").is_none());
    }

    #[test]
    fn delegate_registers_interaction_callbacks_without_forcing_presentation() {
        let class = FallbackNotificationDelegate::class();
        assert!(class
            .instance_method(sel!(userNotificationCenter:didActivateNotification:))
            .is_some());
        assert!(class
            .instance_method(sel!(userNotificationCenter:didDismissAlert:))
            .is_some());
        assert!(class
            .instance_method(sel!(userNotificationCenter:shouldPresentNotification:))
            .is_none());
    }
}
